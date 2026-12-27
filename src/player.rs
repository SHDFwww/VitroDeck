//! 播放狀態來源 —— 對應 Python 版 `app.py` 的 `Poller`。
//!
//! 內建播放開著而且正在播，就看它（`soloist.rs`）；不然
//! 優先 SMTC（本機 Spotify），沒有 session 才退回 Web API —— 後者看得到
//! 遠端裝置，但要花配額，所以只在真的需要時用，而且間隔拉長。
//!
//! 輪詢間隔的取捨：Spotify 有兩套獨立機制，速率限制看「滾動 30 秒視窗」，
//! 配額看總量。會中的是配額（QUOTA_EXCEEDED），所以重點是壓低**總請求數**
//! 而不只是瞬間頻率。播放位置由畫面端自己內插，輪詢只負責抓換歌與修正漂移，
//! 所以間隔可以拉得比直覺長很多，再靠兩個機制補回即時性：
//!
//! 1. **預測曲末**：剩餘時間比間隔短時就排在歌快結束那一刻醒來，
//!    自然換歌會被立刻抓到，不必為此全程高頻輪詢。
//! 2. **看不到時拉長**：最小化或切走時根本沒人在看。
//!
//! SMTC 是本機的、免費的、一次 0.3 毫秒，所以可以打很密。

use crate::i18n::{tr, trf};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::albums::{Matcher, Resolved, Search};
use crate::config::{self, Config, Paths};
use crate::lyrics::{self, Lyrics};
use crate::smtc::{self, Repeat, Smtc};
use crate::soloist::{self, Soloist};
use crate::spotify::{Album, ApiError, Spotify, is_liked_songs};
use crate::sync::lock;
use crate::webjobs::{Jobs, Task};

const SMTC_TICK: Duration = Duration::from_millis(500);
const WEB_IDLE: Duration = Duration::from_secs(30);
const WEB_HIDDEN: Duration = Duration::from_secs(120);
/// 遠端播放時按了控制鍵，隔多久重問 Web API（Spotify 那邊要一下才更新）
const WEB_AFTER_CMD: Duration = Duration::from_millis(800);
const POLL_BLOCKED: Duration = Duration::from_secs(30);
/// 跳轉之後多久內不信任讀回來的位置（見 `seek_hold`）
const SEEK_HOLD: Duration = Duration::from_secs(3);
/// 讀回來的位置跟預期差多少以內，算是播放器已經跳過去了
const SEEK_AGREE_MS: i64 = 1500;
/// 收藏多久自己更新一次（瀏覽面板開著時才有，用不到桌面版就沒有別的地方會叫它更新）
const LIBRARY_EVERY: Duration = Duration::from_secs(6 * 3600);
/// 別的裝置在播時，按了什麼之後隔多久重問待播清單
const QUEUE_SETTLE: Duration = Duration::from_millis(900);
/// 換歌後停留多久才去問曲目 URI／愛心／音量。連續切歌時只有最後停下來的那首會發請求。
const META_SETTLE: Duration = Duration::from_millis(1500);
/// 剛開起來先顯示存著的那首，等內建播放接上（平常約一秒）。等這麼久還沒有就收掉
const SAVED_FOR: Duration = Duration::from_secs(8);
/// 存著的那首的 `NowPlaying::source`
pub const SAVED: &str = "saved";

#[derive(Debug, Clone, PartialEq)]
pub enum Art {
    Url(String),
    /// 比對不到收藏就用 SMTC 那張 300px 縮圖。原生版不需要像 Python 版那樣
    /// 繞一圈自架 HTTP server 供圖，位元組直接進材質。
    SmtcThumb,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NowPlaying {
    pub playing: bool,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_uri: String,
    pub art: Art,
    pub duration_ms: i64,
    pub progress_ms: i64,
    pub device: String,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Spotify 給 SMTC 的原始時間軸（見 `smtc::Track::stamp`），web 來源沒有
    pub smtc_stamp: Option<(i64, i64, i64)>,
    /// 讀到這筆狀態的本機時刻，畫面端拿它內插播放位置。
    pub at: Instant,
    /// smtc / soloist / web / saved（[`SAVED`]）
    pub source: &'static str,
    /// 曲目的 Spotify URI。SMTC 不給，換歌時另外問（見 [`TrackMeta`]）
    pub track_uri: String,
    /// Spotify 裝置的音量。只有 web 來源有
    pub volume: Option<u8>,
    pub supports_volume: bool,
}

impl NowPlaying {
    /// 聲音是不是從這台電腦出來的
    pub fn local(&self) -> bool {
        self.source != "web"
    }
}

/// 上次播放的那首存在本機的樣子
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Last {
    id: String,
    title: String,
    artist: String,
    album: String,
    album_uri: String,
    art: String,
    track_uri: String,
    duration_ms: i64,
    progress_ms: i64,
    shuffle: bool,
    repeat: String,
}

fn last_file(paths: &Paths) -> PathBuf {
    paths.cache.join("last_played.json")
}

/// 記下這首，下次開起來第一個畫面就停在它的專輯。還沒對到 Spotify 專輯的不記
pub fn save_last(paths: &Paths, n: &NowPlaying) {
    let Art::Url(art) = &n.art else { return };
    if n.source == SAVED || !n.album_uri.starts_with("spotify:album:") {
        return;
    }
    let gone = if n.playing { n.at.elapsed().as_millis() as i64 } else { 0 };
    let l = Last {
        id: n.id.clone(),
        title: n.title.clone(),
        artist: n.artist.clone(),
        album: n.album.clone(),
        album_uri: n.album_uri.clone(),
        art: art.clone(),
        track_uri: n.track_uri.clone(),
        duration_ms: n.duration_ms,
        progress_ms: (n.progress_ms + gone).min(n.duration_ms.max(0)),
        shuffle: n.shuffle,
        repeat: n.repeat.as_str().into(),
    };
    let _ = config::write_json(&last_file(paths), &l);
}

fn load_last(paths: &Paths) -> Option<NowPlaying> {
    let l: Last = config::read_json(&last_file(paths));
    if l.id.is_empty() || l.album_uri.is_empty() {
        return None;
    }
    Some(NowPlaying {
        playing: false,
        id: l.id,
        title: l.title,
        artist: l.artist,
        album: l.album,
        album_uri: l.album_uri,
        art: Art::Url(l.art),
        duration_ms: l.duration_ms,
        progress_ms: l.progress_ms,
        device: String::new(),
        shuffle: l.shuffle,
        repeat: match l.repeat.as_str() {
            "track" => Repeat::Track,
            "context" => Repeat::Context,
            _ => Repeat::Off,
        },
        smtc_stamp: None,
        at: Instant::now(),
        source: SAVED,
        track_uri: l.track_uri,
        volume: None,
        supports_volume: true,
    })
}

/// 換歌時補的資料：曲目 URI、有沒有收藏。愛心靠它，拿到之前愛心是灰的，免得收藏到別首。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMeta {
    /// 對應 `NowPlaying::id`
    pub id: String,
    pub uri: String,
    /// `None` = 還不知道
    pub liked: Option<bool>,
    /// 專輯封面的公開網址（Discord 狀態用）。`None` = 還沒問完，`Some("")` = 問了但沒有
    pub art: Option<String>,
}

/// Spotify 的音量。`vol` 是 `None` 代表還沒問到。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume {
    pub vol: Option<u8>,
    pub supported: bool,
}

impl Default for Volume {
    fn default() -> Self {
        Self { vol: None, supported: true }
    }
}

/// 展開專輯／清單的結果。`src` 是那張的 uri，畫面端拿它確認回來的是不是自己要的。
pub struct Tracks {
    pub src: String,
    pub res: Result<Vec<Album>, String>,
}

/// 待播的這首是怎麼來的
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// 手動加入的
    Queued,
    /// 正在播的專輯或清單
    Context,
    /// 播完之後 Spotify 自己接的
    Auto,
}

/// 待播清單
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    pub now: Option<Album>,
    /// 來源、哪一首、Soloist 給的編號（Web API 沒有，是空的）
    pub next: Vec<(Source, Album, String)>,
}

/// 內建播放走到哪裡
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SoloStage {
    #[default]
    Off,
    Starting,
    /// 開著，等使用者在 Spotify 選它
    Waiting,
    Ready,
}

/// 內建播放設定到哪一步。設定精靈看的
#[derive(Clone, Debug, Default)]
pub struct SoloView {
    pub exe: bool,
    pub key: bool,
    /// 下載中，百分之幾
    pub loading: Option<u8>,
    pub stage: SoloStage,
    pub err: String,
    /// 精靈開著：該說的寫在精靈裡，不用另外跳通知
    pub wizard: bool,
}

/// 不能印出來的字串
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Cmd {
    /// 播放、暫停只有媒體鍵會分開送，畫面上的都是 Toggle
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek(i64),
    Shuffle(bool),
    Repeat(Repeat),
    /// 前端回報視窗看不看得到，用來決定輪詢間隔。
    Visible(bool),
    /// 主視窗縮到系統列／叫回來。縮著的時候沒人看歌詞與愛心，不抓
    Tray(bool),
    /// 迷你視窗的歌詞模式開著：縮在系統列時也要抓歌詞（曲目資訊照樣不抓）
    WantLyrics(bool),
    /// Discord 狀態開著：縮在系統列時，沒比對到收藏的那首也要問曲目資訊（為了封面網址）
    WantArt(bool),
    RefreshAlbums,
    /// 剛改過清單或收藏：重抓一次，不用講
    RefreshQuiet,
    /// 播一整張專輯（uri, 專輯名）。SMTC 做不到這件事（它只有上一首／下一首），
    /// 所以這條一定走 Web API。名字只拿來寫通知列。
    PlayAlbum(String, String),
    /// 開瀏覽器授權。會把 poller 擋住幾十秒 —— 那段時間本來也沒東西好輪詢。
    Login,
    Logout,
    /// 「關於」面板的中斷連結：登出，再刪掉收藏、清單、比對結果與歌詞快取。
    /// Spotify 條款 I.1.c 要求要有這個（Python 版的 `logout()`）
    Disconnect,
    /// 設定精靈存了新的 client_id。這條執行緒有自己的一份設定，要跟著換
    SetClientId(String),
    /// 抓裝置清單，結果寫進 `Shared::devices`
    Devices,
    /// 把播放轉到這個裝置
    Transfer(String),
    /// 抓專輯或播放清單的曲目，結果寫進 `Shared::tracks`
    LoadTracks(Album),
    /// 以專輯／清單為 context，從某一首開始播。`name` 只拿來寫通知列
    PlayContext { uri: String, track_uri: String, pos: u32, name: String },
    /// 播單獨一首（搜尋結果、最近播放）。內建播放會自己接相似的歌，別的裝置接同一張專輯
    PlayTrack { uri: String, album_uri: String, name: String },
    /// 加到待播（uri, 歌名）
    Enqueue(String, String),
    /// 跳到待播的第 `n` 首（從 1 算）
    SkipTo { uid: String, n: usize },
    /// 畫面在看待播清單：開著時才抓，結果寫進 `Shared::queue`
    WantQueue(bool),
    /// 這張的曲目變了，抓過的不能用
    Forget(String),
    /// Spotify 自己的音量（0..100）
    SetVolume(u8),
    /// 問一次目前的音量（滑鼠移到音量上、換裝置之後）
    SyncVolume,
    /// 收藏／取消收藏一首歌
    SetLiked { uri: String, on: bool },
    /// 內建播放的開關
    Builtin(bool),
    /// 內建播放的金鑰：存好就（重新）開起來
    SoloKey(Secret),
    Quit,
    /// 內建播放的狀態變了，叫醒 poller 重讀
    Nudge,
    // ---- 以下由 `webjobs.rs` 送回來，畫面端不用 ----
    /// 新抓到的收藏專輯，專輯比對要換成這份
    Library { session: u64, list: Vec<Album> },
    /// 專輯搜尋的結果，見 [`Matcher::found`]
    AlbumFound { session: u64, key: String, res: Option<Result<Option<Resolved>, ApiError>> },
}

#[derive(Default)]
pub struct Shared {
    pub now: Mutex<Option<NowPlaying>>,
    /// 放 `Arc`：主視窗每幀都要拿一份，整首逐字歌詞複製一次是上千個小字串。
    /// 要改的人用 `Arc::make_mut`
    pub lyrics: Mutex<Option<Arc<Lyrics>>>,
    pub thumb: Mutex<Option<Vec<u8>>>,
    /// 換歌時 +1，畫面端靠它知道要重抓資源，不必比對整個結構。
    pub generation: AtomicU64,
    /// 被 Spotify 限流到什麼時候（Unix 秒，0 代表沒有）。爆配額是靜默的，
    /// 一定要顯示出來，不然使用者只會覺得「怎麼突然不動了」。
    pub rate_limited_until: Mutex<f64>,
    pub authed: AtomicBool,
    /// 權杖少了 `config::SCOPES` 裡的權限（舊版登入的），要重新授權一次。
    pub need_reauth: AtomicBool,
    /// 登入流程的狀態，給設定面板顯示。空字串代表沒有在進行中。
    pub login_msg: Mutex<String>,
    /// 收藏清單重抓過幾次。畫面端比對這個數字才知道要重讀 `albums.json` ——
    /// 不然抓回來的東西要等下次開程式才看得到。
    pub albums_rev: AtomicU64,
    /// 要給使用者看的一句話（通知列）。畫面端每幀 `take()` 走。
    /// 播放控制失敗是在這條執行緒上才知道的，不送出來的話就是靜默失敗。
    pub toast: Mutex<Option<String>>,
    /// 裝置選單的內容。`None` = 還在抓；`Some(Err)` = 抓不到（講原因）。
    pub devices: Mutex<Option<Result<Vec<crate::spotify::Device>, String>>>,
    /// 播放失敗的原因是「沒有裝置」時 +1。畫面端看到它變了就自己打開裝置選單，
    /// 跟 web 版 `playAlbum` 的行為一樣 —— 光講「找不到裝置」卻不給選，使用者只能乾瞪眼。
    pub no_device_rev: AtomicU64,
    /// 展開的曲目。`tracks_rev` 變了畫面端才去拿
    pub tracks: Mutex<Option<Tracks>>,
    pub tracks_rev: AtomicU64,
    pub meta: Mutex<TrackMeta>,
    pub volume: Mutex<Volume>,
    /// 音量從這條執行緒更新時 +1。畫面端剛動過滑桿的話會先不理
    pub volume_rev: AtomicU64,
    pub solo: Mutex<SoloView>,
    pub queue: Mutex<Queue>,
    pub queue_rev: AtomicU64,
}

impl Shared {
    pub fn toast(&self, msg: impl Into<String>) {
        *lock(&self.toast) = Some(msg.into());
    }

    pub fn set_queue(&self, q: Queue) {
        let mut g = lock(&self.queue);
        if *g != q || self.queue_rev.load(Ordering::Relaxed) == 0 {
            *g = q;
            self.queue_rev.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub struct Handle {
    pub shared: Arc<Shared>,
    pub tx: Sender<Cmd>,
    /// 瀏覽面板用的那份，跟 poller 共用登入。開連線要一點時間，在 poller 上開好才有
    pub sp: Arc<OnceLock<Spotify>>,
}

pub fn spawn(cfg: Config, paths: Paths) -> Handle {
    let shared = Arc::new(Shared::default());
    // 開執行緒之前就放好，第一個畫面才有
    if cfg.builtin_player && !cfg!(target_os = "android") {
        *lock(&shared.now) = load_last(&paths);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (out, back) = (shared.clone(), tx.clone());
    let sp_out = Arc::<OnceLock<Spotify>>::default();
    let sp_in = sp_out.clone();
    std::thread::Builder::new()
        .name("poller".into())
        .spawn(move || {
            // WinRT 物件是執行緒相關的，所以 SMTC 整個生命週期都關在這條執行緒上。
            smtc::init_apartment();
            let smtc = Smtc::new("spotify").ok();
            if smtc.is_none() {
                crate::warn!("SMTC 起不來，只能靠 Web API（會吃配額）");
            }
            let sp = Spotify::new(&cfg, paths.tokens.clone());
            let _ = sp_in.set(sp.clone());
            let lyrics_tx = spawn_lyrics(&cfg, &paths, &out);
            // 歌詞自動對齊：配錯歌時要叫歌詞執行緒重抓
            crate::align::start(&cfg, &paths, out.clone(), lyrics_tx.clone());
            let solo = if cfg.builtin_player { soloist::start(&cfg, &paths, &out, &back) } else { None };
            run(cfg, paths, out, (rx, back), (smtc, solo), sp, lyrics_tx)
        })
        .expect("poller 開不起來");
    Handle { shared, tx, sp: sp_out }
}

/// 播放狀態與播放控制。**這裡不要等網路**，會等的讀取丟給 `webjobs.rs`；
/// 只留跟播放先後有關的：控制指令、切換裝置、遠端的播放狀態，還有登入。
fn run(
    mut cfg: Config,
    paths: Paths,
    shared: Arc<Shared>,
    (rx, back): (Receiver<Cmd>, Sender<Cmd>),
    (smtc, mut solo): (Option<Smtc>, Option<Soloist>),
    sp: Spotify,
    lyrics_tx: Sender<NowPlaying>,
) {
    let jobs = Jobs::spawn(sp.clone(), paths.clone(), shared.clone(), back.clone());
    let sp = sp.impatient();
    let mut matcher = Matcher::load(paths.resolved.clone());
    shared.authed.store(sp.logged_in(), Ordering::Relaxed);
    shared.need_reauth.store(!sp.missing_scopes().is_empty(), Ordering::Relaxed);

    let cached: Vec<Album> = config::read_json(&paths.albums);
    matcher.rebuild_index(&cached);

    let mut visible = true;
    let mut in_tray = false;
    let mut want_lyrics = false;
    let mut want_art = false;
    let mut web_next = Instant::now();
    // 上一次 Web API 讀到的狀態。兩次輪詢之間（30／120 秒）沿用它，
    // 不然 SMTC 那一輪（0.5 秒）讀到 None 就會把遠端裝置的播放狀態清掉
    let mut web_last: Option<NowPlaying> = None;
    let mut last_id = String::new();
    // 縮在系統列時換歌，這首的曲目資訊（愛心、音量）／歌詞被跳過了沒。叫回來時只補跳過的那首：
    // 以前一律當作剛換歌，縮著期間根本沒換歌也要重打 `/me/player` 與 `/me/library/contains`
    let mut meta_skipped = false;
    let mut lyrics_skipped = false;
    // 剛跳轉的目標位置與時刻。Spotify 回報給 SMTC 的位置會晚一下才更新，
    // 這段時間讀到的還是跳轉前的位置；直接照登的話，畫面已經先跳過去的
    // 進度條會閃回原處、再閃回來。
    let mut seek_hold: Option<(i64, Instant)> = None;
    // 自然接歌後 Spotify 給 SMTC 的位置早約半秒，學出來扣掉（見 lead.rs）
    let mut lead = crate::lead::Lead::load(paths.cache.join("smtc_lead.json"));
    // 換歌後等 META_SETTLE 才問曲目資訊：(那首的 id, 到期時間)
    let mut pending_meta: Option<(String, Instant)> = None;
    // 睡覺時被指令叫醒，叫醒它的那個指令先放這，下一輪第一個處理
    let mut woke: Option<Cmd> = None;
    // 上一輪是內建播放在播
    let mut was_solo = false;
    // 畫面上是內建播放上次停下來的那首（哪裡都沒在播）
    let mut idle = false;
    // 遠端本來在播，但最近一次沒問到：不知道停了沒，先別拿停下來的那首出來
    let mut lost = false;
    // 上次播放的那首（`spawn` 放的），內建播放接上之前先用它；這段時間按了播放就記著，接上再播
    let mut saved = lock(&shared.now).clone().map(|n| (n, Instant::now() + SAVED_FOR));
    let mut play_soon = false;
    // 存過的是哪首、在不在播
    let mut kept = (String::new(), false);
    // 有人在看待播清單、什麼時候該重問
    let mut want_queue = false;
    let mut queue_due: Option<Instant> = None;
    // 收藏多舊了。剛開起來先讓別的事做完
    let age = std::fs::metadata(&paths.albums).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    let mut library_due = Instant::now() + LIBRARY_EVERY.saturating_sub(age.unwrap_or(LIBRARY_EVERY)).max(Duration::from_secs(15));

    loop {
        // ---- 先收指令 ----
        while let Some(cmd) = woke.take().or_else(|| rx.try_recv().ok()) {
            match cmd {
                Cmd::Quit => return,
                Cmd::Visible(v) => visible = v,
                Cmd::WantLyrics(v) => {
                    // 縮著的時候才開：這首的歌詞之前被跳過了，當作剛換歌補抓
                    if v && !want_lyrics && in_tray && lyrics_skipped {
                        last_id.clear();
                    }
                    want_lyrics = v;
                }
                Cmd::WantArt(v) => {
                    if v && !want_art && in_tray && meta_skipped {
                        last_id.clear();
                    }
                    want_art = v;
                }
                Cmd::Tray(v) => {
                    in_tray = v;
                    // 叫回來：縮著時跳過了這首的歌詞或曲目資訊，就當作剛換歌補抓
                    if !v && (meta_skipped || lyrics_skipped) {
                        last_id.clear();
                    }
                }
                Cmd::RefreshAlbums => {
                    library_due = Instant::now() + LIBRARY_EVERY;
                    jobs.send(Task::Refresh { quiet: false, probe: true });
                }
                Cmd::RefreshQuiet => jobs.send(Task::Refresh { quiet: true, probe: false }),
                Cmd::Forget(uri) => jobs.send(Task::Forget(uri)),
                Cmd::WantQueue(on) => {
                    if on != want_queue {
                        want_queue = on;
                        queue_due = on.then(Instant::now);
                        if let (false, Some(s)) = (on, solo.as_ref()) {
                            s.want_queue(false);
                        }
                    }
                }
                Cmd::Library { session, list } => {
                    if session == sp.session() {
                        matcher.rebuild_index(&list);
                    }
                }
                Cmd::AlbumFound { session, key, res } => {
                    // 登出過的不寫：中斷連結時比對結果已經刪了
                    matcher.found(key, res.filter(|_| session == sp.session()));
                }
                Cmd::Login => {
                    login(&sp, &cfg, &shared);
                    if sp.logged_in() {
                        jobs.send(Task::Refresh { quiet: false, probe: true });
                    }
                }
                Cmd::SetClientId(id) => {
                    sp.set_client_id(&id);
                    cfg.client_id = id;
                }
                Cmd::Devices => jobs.send(Task::Devices),
                Cmd::Transfer(id) => match sp.transfer(&id) {
                    Ok(()) => shared.toast(tr("已切換裝置")),
                    Err(e) => shared.toast(trf("切換失敗：{0}", &[&e])),
                },
                Cmd::LoadTracks(src) => jobs.send(Task::Tracks(src)),
                // 音量與愛心也排在那邊：要跟「問目前的音量／愛心」照先後做，不然會被舊的答案蓋掉
                // 內建播放在播時兩樣都直接問它，不用網路
                Cmd::SetVolume(v) => {
                    if !solo.as_mut().filter(|s| idle || s.active()).is_some_and(|s| s.set_volume(v)) {
                        jobs.send(Task::SetVolume(v));
                    }
                }
                Cmd::SyncVolume => {
                    if !solo.as_ref().is_some_and(|s| idle || s.active()) {
                        jobs.send(Task::SyncVolume);
                    }
                }
                Cmd::Builtin(on) => {
                    // 先關舊的再開：同一個資料夾一次只能有一個
                    solo = None;
                    cfg.builtin_player = on;
                    if on {
                        solo = soloist::start(&cfg, &paths, &shared, &back);
                    }
                }
                Cmd::SoloKey(k) => {
                    solo = None;
                    if soloist::save_key(&cfg, &paths, &shared, &k.0) {
                        cfg.builtin_player = true;
                        solo = soloist::start(&cfg, &paths, &shared, &back);
                    }
                }
                Cmd::Nudge => {}
                Cmd::Play if saved.is_some() => play_soon = true,
                Cmd::Toggle if saved.is_some() => play_soon = !play_soon,
                Cmd::SetLiked { uri, on } => jobs.send(Task::SetLiked { uri, on }),
                Cmd::Logout => {
                    let _gate = jobs.logout();
                    shared.authed.store(false, Ordering::Relaxed);
                    shared.need_reauth.store(false, Ordering::Relaxed);
                    *lock(&shared.login_msg) = tr("已登出").into();
                }
                Cmd::Disconnect => {
                    // 刪完之前都握著，還在路上的收藏與曲目才不會寫回來
                    let _gate = jobs.logout();
                    saved = None;
                    for p in [&paths.albums, &paths.playlists, &paths.resolved, &paths.tracks, &last_file(&paths)] {
                        let _ = std::fs::remove_file(p);
                    }
                    // 歌詞快取是一首一個 json、封面快取一張一個檔，逐一刪；資料夾本身留著
                    for dir in [paths.lyrics.clone(), paths.cache.join("art")] {
                        if let Ok(rd) = std::fs::read_dir(&dir) {
                            for e in rd.flatten() {
                                if e.path().is_file() {
                                    let _ = std::fs::remove_file(e.path());
                                }
                            }
                        }
                    }
                    matcher.forget_all();
                    pending_meta = None;
                    web_last = None;
                    last_id.clear();
                    shared.authed.store(false, Ordering::Relaxed);
                    shared.need_reauth.store(false, Ordering::Relaxed);
                    *lock(&shared.login_msg) = tr("已中斷連結").into();
                    // 畫面端看到它變了會重讀 albums.json（已經不在了 → 示範封面）
                    shared.albums_rev.fetch_add(1, Ordering::Relaxed);
                    shared.toast(tr("已中斷連結並刪除本機資料"));
                }
                Cmd::Seek(ms) => {
                    seek_hold = Some((ms, Instant::now()));
                    apply_control(&smtc, &solo, &sp, Cmd::Seek(ms), &shared);
                    web_next = web_next.min(Instant::now() + WEB_AFTER_CMD);
                }
                other => {
                    apply_control(&smtc, &solo, &sp, other, &shared);
                    // 遠端裝置在播時畫面靠 Web API 的快照，按了暫停／下一首要早點重問，
                    // 不然要等到下一輪（30 秒）才看得到。本機 SMTC 在播時用不到 web_next
                    web_next = web_next.min(Instant::now() + WEB_AFTER_CMD);
                    queue_due = Some(Instant::now() + QUEUE_SETTLE);
                }
            }
        }

        // ---- 讀狀態 ----
        let mut ask = None;
        // 內建播放先看：Spotify 也開著的話，它的 SMTC 會跟著顯示這邊在播的歌
        let mut np = solo.as_ref().and_then(|s| s.now());
        let is_solo = np.is_some();
        if was_solo && !is_solo {
            // 播放轉到別的裝置，或程式關了：遠端的狀態不要等到下一輪
            web_next = web_next.min(Instant::now() + WEB_AFTER_CMD);
        }
        if was_solo != is_solo {
            queue_due = Some(Instant::now());
        }
        was_solo = is_solo;
        if np.is_none() {
            np = smtc.as_ref().and_then(|s| from_smtc(s, sp.rate_limited_until(), &mut matcher, &mut ask));
        }
        // Android 的媒體工作階段沒有隨機與重複：第一次讀到本機播放時用 Web API 問一次
        #[cfg(target_os = "android")]
        if np.is_some() && smtc::needs_seed() {
            let w = from_web(&sp, &shared).unwrap_or(None);
            smtc::seed(w.as_ref().map(|w| (w.shuffle, w.repeat)));
            if let (Some(t), Some(w)) = (np.as_mut(), w.as_ref()) {
                t.shuffle = w.shuffle;
                t.repeat = w.repeat;
            }
        }
        idle = false;
        if np.is_some() {
            web_last = None;
            lost = false;
        } else {
            // 沿用的快照照時間推進；推到曲末代表遠端換歌了，提早問一次
            if let Some(t) = web_last.as_mut().filter(|t| t.playing) {
                let before = t.progress_ms;
                t.progress_ms += t.at.elapsed().as_millis() as i64;
                t.at = Instant::now();
                // 只在「這一輪跨過曲末」時提早問，問回來還停在曲末的話不會每輪重打
                if t.duration_ms > 0 && before < t.duration_ms && t.progress_ms >= t.duration_ms {
                    web_next = Instant::now();
                }
            }
            if Instant::now() >= web_next {
                let was = lost || web_last.as_ref().is_some_and(|t| t.playing);
                (web_last, lost) = from_web(&sp, &shared).map_or((None, was), |w| (w, false));
                // 沒有本機 session 時才會走到這，那通常代表在手機上播，
                // 拉長間隔省配額。
                web_next = Instant::now() + if visible { WEB_IDLE } else { WEB_HIDDEN };
            }
            np = web_last.clone();
            if np.is_none() && !lost {
                let old = saved.as_ref().filter(|s| Instant::now() < s.1).map(|s| s.0.clone());
                np = solo.as_ref().and_then(|s| s.last().or(old));
                idle = np.is_some();
            }
        }
        if np.as_ref().is_none_or(|t| t.source != SAVED) {
            saved = None;
            if std::mem::take(&mut play_soon) && np.as_ref().is_none_or(|t| !t.playing) {
                apply_control(&smtc, &solo, &sp, Cmd::Play, &shared);
            }
        }
        let lead_ms = np.as_mut().map_or(0, |t| {
            // 這個修正是跟自動對齊一起來的，對齊關著時位置照 Spotify 給的，跟沒有這個功能時一樣
            if !crate::align::enabled() && !crate::alignrec::on() {
                lead.idle();
                return 0;
            }
            let f = lead.fix(&t.id, t.playing, t.duration_ms, t.smtc_stamp);
            t.progress_ms = (t.progress_ms - f).max(0);
            f
        });
        if let (Some((ms, at)), Some(t)) = (seek_hold, np.as_mut()) {
            let expect = ms + if t.playing { at.elapsed().as_millis() as i64 } else { 0 };
            // 對上了、超過時限、或歌已經換了，就放手照實際的
            if (t.progress_ms - expect).abs() < SEEK_AGREE_MS || at.elapsed() > SEEK_HOLD || t.id != last_id {
                seek_hold = None;
            } else {
                t.progress_ms = expect;
                t.at = Instant::now();
            }
        }

        // ---- 換歌 ----
        //
        // **順序很重要**：先把新的這首公開出去，再把 `generation` 加一。
        // 以前是「generation +1 → 抓歌詞（好幾秒）→ 才寫 now」，結果有兩個 bug：
        // 控制列要等歌詞抓完才換（約 10 秒），而展開中的封面流看到 generation 變了
        // 就去找「正在播的那首」，找到的卻還是上一首，被拉回去。
        let changed = np.as_ref().is_some_and(|t| t.id != last_id);
        if changed {
            if let Some(s) = smtc.as_ref() {
                *lock(&shared.thumb) = s.thumbnail();
            }
            // 上一首的歌詞先換成「載入中」，免得新歌配舊詞
            *lock(&shared.lyrics) =
                Some(Arc::new(Lyrics { source: "loading".into(), ..Default::default() }));
        }
        *lock(&shared.now) = np.clone();
        if let Some(s) = solo.as_mut() {
            s.sync_volume(idle);
            s.sync_keys(np.as_ref());
            if let Some(t) = np.as_ref().filter(|t| t.source != SAVED && (kept.0 != t.id || kept.1 != t.playing)) {
                kept = (t.id.clone(), t.playing);
                if sp.logged_in() {
                    save_last(&paths, t);
                }
            }
        }
        // 等 `now` 換好才送：那邊會看它還是不是這張專輯
        if let Some(q) = ask {
            jobs.send(Task::Search(q));
        }
        crate::alignrec::poll(np.as_ref(), lead_ms);
        crate::align::poll(np.as_ref(), lead.sure());
        // 燈條的拾音燈只看本機：遠端裝置在播時 loopback 抓不到聲音
        crate::ledfeed::set_playing(np.as_ref().is_some_and(|t| t.playing && t.local()));
        if let (true, Some(t)) = (changed, np.as_ref()) {
            last_id = t.id.clone();
            queue_due = Some(Instant::now() + QUEUE_SETTLE);
            shared.generation.fetch_add(1, Ordering::Relaxed);
            // 歌詞交給另一條執行緒：一抓好幾秒，擋在這裡的話這段時間
            // 播放狀態不會更新、按暫停也要排隊
            lyrics_skipped = in_tray && !want_lyrics;
            // 收藏裡比對到的已經有封面網址，Discord 不用再問
            let meta_off = in_tray && !(want_art && t.art == Art::SmtcThumb);
            meta_skipped = meta_off;
            if !lyrics_skipped {
                let _ = lyrics_tx.send(t.clone());
            }
            if !meta_off {
                if t.local() {
                    // 要多問一兩個請求，等停下來再問
                    pending_meta = Some((t.id.clone(), Instant::now() + META_SETTLE));
                } else {
                    pending_meta = None;
                    ask_meta(&sp, t, &shared, &jobs);
                }
            }
        }
        if let Some((id, due)) = pending_meta.take() {
            match np.as_ref() {
                // 已經換下一首了（下一輪會重新排）或停播了：不用問
                Some(t) if t.id == id && (!in_tray || want_art) => {
                    if Instant::now() >= due {
                        // 曲目 URI（愛心要用）與音量，兩個請求，幾百毫秒
                        ask_meta(&sp, t, &shared, &jobs);
                    } else {
                        pending_meta = Some((id, due));
                    }
                }
                // 還沒等到就縮進系統列了：記著，叫回來再補
                Some(t) if t.id == id => meta_skipped = true,
                _ => {}
            }
        }
        if !want_queue {
            queue_due = None;
        } else if queue_due.is_some_and(|d| Instant::now() >= d) {
            queue_due = None;
            match solo.as_ref().filter(|s| s.active()) {
                Some(s) => s.want_queue(true),
                None => jobs.send(Task::Queue),
            }
        }
        if crate::hub::on() && Instant::now() >= library_due {
            library_due = Instant::now() + LIBRARY_EVERY;
            if sp.logged_in() {
                jobs.send(Task::Refresh { quiet: true, probe: true });
            }
        }
        // 系統列的提示：滑鼠停在圖示上看得到正在播什麼（圖示沒開就什麼都不做）
        crate::tray::set_tip(&match np.as_ref() {
            Some(t) if !t.title.is_empty() => {
                let tip = format!("{} - {}", t.title, t.artist);
                crate::zh::convert(crate::zh::mode(), &tip).unwrap_or(tip)
            }
            _ => "VitroDeck".into(),
        });

        // ---- 決定睡多久 ----
        let mut wait = if smtc.is_some() { SMTC_TICK } else { WEB_IDLE };
        if idle || np.as_ref().is_none_or(|t| t.source == "web") {
            wait = wait.min(web_next.saturating_duration_since(Instant::now()) + Duration::from_millis(20));
        }
        let until = sp.rate_limited_until();
        let blocked = until - config::now_secs();
        if blocked > 0.0 {
            *lock(&shared.rate_limited_until) = until;
            // 短暫塞車只擋幾秒，不用睡滿
            wait = wait.max(POLL_BLOCKED.min(Duration::from_secs_f64(blocked)));
        } else {
            *lock(&shared.rate_limited_until) = 0.0;
        }
        if !visible {
            wait = wait.max(Duration::from_secs(2));
        }
        for due in pending_meta.as_ref().map(|p| p.1).into_iter().chain(queue_due) {
            wait = wait.min(due.saturating_duration_since(Instant::now()) + Duration::from_millis(20));
        }
        // 預測曲末：剩下的時間比這一輪還短，就排在歌結束那一刻醒來。
        if let Some(ref t) = np
            && t.playing && t.duration_ms > 0 {
                let left = (t.duration_ms - t.progress_ms).max(0) as u64;
                if left < wait.as_millis() as u64 {
                    wait = Duration::from_millis(left + 120);
                }
            }
        // 不能用 sleep：指令送來時要馬上醒。以前睡滿才收，只走 Web API 或被限流時
        // 按暫停要等到 30 秒，主視窗被蓋住時迷你視窗的按鍵也要等 2 秒。
        // 醒來只多讀一次 SMTC；Web API 的輪詢照 `web_next`，不會多打。
        match rx.recv_timeout(wait) {
            Ok(cmd) => woke = Some(cmd),
            Err(RecvTimeoutError::Timeout) => {}
            // `jobs` 那頭也留著一份 `tx`，正常走不到；結束靠 `Cmd::Quit`
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn from_smtc(
    s: &Smtc,
    limited_until: f64,
    matcher: &mut Matcher,
    ask: &mut Option<Search>,
) -> Option<NowPlaying> {
    let d = s.read()?;
    let m = matcher.resolve(limited_until, &d.album, &d.artist, ask);
    let (uri, art) = match m {
        Some(ref m) if !m.art.is_empty() => (m.uri.clone(), Art::Url(m.art.clone())),
        Some(ref m) => (m.uri.clone(), Art::SmtcThumb),
        None => (String::new(), Art::SmtcThumb),
    };
    Some(NowPlaying {
        playing: d.playing,
        // 比對不到真正的 URI 就給一個假的，畫面端仍會把它當幽靈專輯處理。
        album_uri: if uri.is_empty() { format!("smtc:album:{}", d.id) } else { uri },
        id: d.id,
        title: d.title,
        artist: d.artist,
        album: d.album,
        art,
        duration_ms: d.duration_ms,
        progress_ms: d.progress_ms,
        smtc_stamp: d.stamp,
        device: tr("本機 Spotify").into(),
        shuffle: d.shuffle,
        repeat: d.repeat,
        at: Instant::now(),
        source: "smtc",
        track_uri: String::new(),
        volume: None,
        supports_volume: true,
    })
}

/// 哪裡都沒在播是 `Ok(None)`，沒問到是 `Err`
fn from_web(sp: &Spotify, shared: &Arc<Shared>) -> Result<Option<NowPlaying>, ApiError> {
    let got = sp.get("/me/player", &[]).inspect_err(|e| {
        if matches!(e, ApiError::NotAuthed) {
            shared.authed.store(false, Ordering::Relaxed);
        }
    })?;
    let Some(st) = got.filter(|v| !v["item"].is_null()) else { return Ok(None) };
    let it = &st["item"];
    let album = &it["album"];
    let art = album["images"]
        .as_array()
        .and_then(|v| v.first())
        .and_then(|i| i["url"].as_str())
        .unwrap_or("")
        .to_string();
    let artist = it["artists"]
        .as_array()
        .map(|v| {
            v.iter().filter_map(|a| a["name"].as_str()).collect::<Vec<_>>().join(", ")
        })
        .unwrap_or_default();
    let title = it["name"].as_str().unwrap_or("").to_string();
    let album_name = album["name"].as_str().unwrap_or("").to_string();
    Ok(Some(NowPlaying {
        playing: st["is_playing"].as_bool().unwrap_or(false),
        // Web API 有真的 track id，但歌詞快取要跟 SMTC 那條路共用同一把鑰匙，
        // 所以一樣用雜湊算。不然同一首歌會被抓兩次、存成兩份。
        id: smtc::track_key(&artist, &title, &album_name),
        title,
        artist,
        album: album_name,
        album_uri: album["uri"].as_str().unwrap_or("").to_string(),
        art: Art::Url(art),
        duration_ms: it["duration_ms"].as_i64().unwrap_or(0),
        progress_ms: st["progress_ms"].as_i64().unwrap_or(0),
        smtc_stamp: None,
        device: st["device"]["name"].as_str().unwrap_or(tr("遠端裝置")).to_string(),
        shuffle: st["shuffle_state"].as_bool().unwrap_or(false),
        repeat: match st["repeat_state"].as_str() {
            Some("track") => Repeat::Track,
            Some("context") => Repeat::Context,
            _ => Repeat::Off,
        },
        at: Instant::now(),
        source: "web",
        track_uri: it["uri"].as_str().unwrap_or("").to_string(),
        volume: st["device"]["volume_percent"].as_u64().map(|v| v.min(100) as u8),
        supports_volume: st["device"]["supports_volume"].as_bool().unwrap_or(true),
    }))
}

/// 抓歌詞的執行緒。只處理最新的那首 —— 連按下一首的時候，
/// 中間跳過的那幾首就不抓了；抓完之後歌已經換掉的話也不寫回去。
fn spawn_lyrics(cfg: &Config, paths: &Paths, shared: &Arc<Shared>) -> Sender<NowPlaying> {
    let (tx, rx) = std::sync::mpsc::channel::<NowPlaying>();
    let mut cfg = cfg.clone();
    let mut fetcher = lyrics::Fetcher::new(paths.lyrics.clone());
    let shared = shared.clone();
    std::thread::Builder::new()
        .name("lyrics".into())
        .spawn(move || {
            while let Ok(mut t) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    t = newer;
                }
                // cfg 是啟動時的副本；簡轉繁在設定裡切換後要跟著畫面（zh::mode）走
                cfg.lyrics_traditional = crate::zh::mode() == crate::zh::Mode::Trad;
                let got = fetcher.fetch(&cfg, &t.id, &t.artist, &t.title, &t.album, t.duration_ms, None);
                crate::alignrec::lyrics(&t, &got);
                crate::align::lyrics(&t.id, &got);
                let still = lock(&shared.now).as_ref().is_some_and(|n| n.id == t.id);
                if still {
                    *lock(&shared.lyrics) = Some(Arc::new(got));
                }
            }
        })
        .expect("歌詞執行緒開不起來");
    tx
}

/// 換歌時去問曲目 URI、愛心、音量（`webjobs.rs` 的 `track_meta`）
fn ask_meta(sp: &Spotify, t: &NowPlaying, shared: &Shared, jobs: &Jobs) {
    let on = sp.logged_in();
    // 先清掉上一首的，免得查詢那幾百毫秒裡愛心還掛著上一首的狀態
    *lock(&shared.meta) =
        TrackMeta { id: t.id.clone(), art: (!on).then(String::new), ..Default::default() };
    if on {
        jobs.send(Task::Meta(t.clone()));
    }
}

/// 走一次 OAuth。**整條是同步的，會把 poller 擋住** —— 授權那幾十秒
/// 本來也沒有東西好輪詢。
///
/// 埠號不能隨便挑：Spotify 只認註冊時填的那一個 redirect URI。
fn login(sp: &Spotify, cfg: &Config, shared: &Arc<Shared>) {
    let say = |m: &str| {
        *lock(&shared.login_msg) = m.to_string();
    };
    if !cfg.client_id_looks_valid() {
        say(tr("config.json 裡沒有有效的 client_id"));
        return;
    }
    let url = sp.build_auth_url();
    // 瀏覽器開不起來或網址被截斷時，使用者至少可以從主控台自己複製
    println!("授權網址：{url}");
    if let Err(e) = crate::oauth::open_in_browser(&url) {
        say(&trf("開不了瀏覽器：{0}", &[&e]));
        return;
    }
    say(tr("等瀏覽器授權…（兩分鐘內）"));
    match crate::oauth::wait_for_callback(cfg.port, Duration::from_secs(120)) {
        Ok(cb) => match sp.exchange_code(&cb.code, &cb.state) {
            Ok(()) => {
                shared.authed.store(true, Ordering::Relaxed);
                shared
                    .need_reauth
                    .store(!sp.missing_scopes().is_empty(), Ordering::Relaxed);
                say(tr("登入成功，正在抓收藏清單…"));
            }
            Err(e) => say(&trf("換權杖失敗：{0}", &[&e])),
        },
        Err(e) => say(&format!("{e}")),
    }
}

/// 控制指令跟讀取同一套優先序：SMTC 可用就走 SMTC，否則打 Web API。
/// 內建播放在播，或接著而別的地方都沒在播，就交給它。
fn apply_control(smtc: &Option<Smtc>, solo: &Option<Soloist>, sp: &Spotify, cmd: Cmd, shared: &Arc<Shared>) {
    let mut has_session = smtc.as_ref().is_some_and(|s| s.read().is_some());
    let remote = || lock(&shared.now).as_ref().is_some_and(|n| n.source == "web" && n.playing);
    if let Some(s) = solo.as_ref().filter(|s| s.active() || (s.ready() && !has_session && !remote())) {
        if s.control(&cmd) {
            return;
        }
        // 從某一首開始播、播「已按讚的歌曲」只有 Web API 做得到，先讓它變成播放裝置才會播在這裡
        if matches!(cmd, Cmd::PlayContext { .. } | Cmd::PlayAlbum(..)) {
            s.claim();
        }
        has_session = false;
    }
    if has_session {
        let s = smtc.as_ref().unwrap();
        let playing = lock(&shared.now).as_ref().is_some_and(|n| n.playing);
        let ok = match cmd {
            Cmd::Play => s.play(),
            Cmd::Pause => s.pause(),
            Cmd::Toggle => {
                if playing {
                    s.pause()
                } else {
                    s.play()
                }
            }
            Cmd::Next => s.next(),
            Cmd::Prev => s.previous(),
            Cmd::Seek(ms) => s.seek(ms),
            Cmd::Shuffle(on) => s.set_shuffle(on),
            Cmd::Repeat(m) => s.set_repeat(m),
            // SMTC 做不到的（播整張專輯）一定要掉下去走 Web API。
            // 這裡原本是 `true`，等於把 PlayAlbum 當成「SMTC 已處理」直接吞掉 ——
            // 本機 Spotify 開著的時候點封面什麼都不會發生。
            _ => false,
        };
        if ok {
            return;
        }
        // SMTC 拒絕了（有些指令 Spotify 沒實作）就掉下去用 Web API。
    }

    let playing = lock(&shared.now).as_ref().is_some_and(|n| n.playing);
    let said = match &cmd {
        Cmd::PlayAlbum(_, name) | Cmd::PlayContext { name, .. } | Cmd::PlayTrack { name, .. } => Some(trf("播放  {0}", &[name])),
        Cmd::Enqueue(_, name) => Some(trf("已加入待播  {0}", &[name])),
        _ => None,
    };
    let res = match cmd {
        Cmd::PlayAlbum(uri, _) if is_liked_songs(&uri) => sp.play_liked(&uri, None, 0).map(|_| None),
        // 歌手沒有「第幾首」可以指定
        Cmd::PlayAlbum(uri, _) if uri.starts_with("spotify:artist:") => {
            sp.api(reqwest::Method::PUT, "/me/player/play", &[], Some(serde_json::json!({ "context_uri": uri })))
        }
        Cmd::PlayAlbum(uri, _) => sp.api(
            reqwest::Method::PUT,
            "/me/player/play",
            &[],
            Some(serde_json::json!({ "context_uri": uri, "offset": { "position": 0 } })),
        ),
        Cmd::PlayTrack { uri, album_uri, .. } if album_uri.starts_with("spotify:album:") => {
            sp.play_context(&album_uri, Some(&uri), 0).map(|_| None)
        }
        Cmd::PlayTrack { uri, .. } => {
            sp.api(reqwest::Method::PUT, "/me/player/play", &[], Some(serde_json::json!({ "uris": [uri] })))
        }
        Cmd::Enqueue(uri, _) => sp.enqueue(&uri).map(|_| None),
        // 一次只能跳一首
        Cmd::SkipTo { n, .. } => (0..n.min(20)).try_for_each(|_| sp.api(reqwest::Method::POST, "/me/player/next", &[], None).map(|_| ())).map(|_| None),
        Cmd::PlayContext { uri, track_uri, pos, .. } if is_liked_songs(&uri) => {
            sp.play_liked(&uri, Some(&track_uri), pos).map(|_| None)
        }
        Cmd::PlayContext { uri, track_uri, pos, .. } => {
            sp.play_context(&uri, Some(&track_uri), pos).map(|_| None)
        }
        Cmd::Play => sp.api(reqwest::Method::PUT, "/me/player/play", &[], None),
        Cmd::Pause => sp.api(reqwest::Method::PUT, "/me/player/pause", &[], None),
        Cmd::Toggle => sp.api(
            reqwest::Method::PUT,
            if playing { "/me/player/pause" } else { "/me/player/play" },
            &[],
            None,
        ),
        Cmd::Next => sp.api(reqwest::Method::POST, "/me/player/next", &[], None),
        Cmd::Prev => sp.api(reqwest::Method::POST, "/me/player/previous", &[], None),
        Cmd::Seek(ms) => sp.api(
            reqwest::Method::PUT,
            "/me/player/seek",
            &[("position_ms", ms.to_string())],
            None,
        ),
        Cmd::Shuffle(on) => sp.api(
            reqwest::Method::PUT,
            "/me/player/shuffle",
            &[("state", on.to_string())],
            None,
        ),
        Cmd::Repeat(m) => sp.api(
            reqwest::Method::PUT,
            "/me/player/repeat",
            &[("state", m.as_str().to_string())],
            None,
        ),
        _ => return,
    };
    match res {
        Ok(_) => {
            if let Some(s) = said {
                shared.toast(s);
            }
        }
        Err(e) => {
            if matches!(e, ApiError::Status(404)) {
                shared.no_device_rev.fetch_add(1, Ordering::Relaxed);
            }
            shared.toast(control_error(&e));
        }
    }
}

/// Web API 的錯誤翻成使用者看得懂的話。對照 app.py 的 `_cmd` 與 app.js 的 `playAlbum`。
fn control_error(e: &ApiError) -> String {
    match e {
        ApiError::Status(404) => tr("找不到播放裝置，先在 Spotify 播一下任何歌，或按 D 選裝置").into(),
        ApiError::Status(403) => tr("Spotify 拒絕了這個操作（需要 Premium）").into(),
        ApiError::NotAuthed => tr("還沒登入 Spotify（按 , 開設定登入）").into(),
        ApiError::RateLimited { .. } => tr("Spotify 請求配額用完了，暫時無法控制播放").into(),
        other => trf("播放失敗：{0}", &[&other]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakeapi::{Fake, Reply, ok, status, wait};
    use crate::soloist::tests::{FakeSolo, auth as solo_auth, playing};
    use serde_json::json;

    /// 開一條沒有 SMTC 的 poller，全部走假伺服器：不會碰到這台電腦上的 Spotify
    fn poller(f: &Fake) -> Handle {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let (sp, paths, out, back) = (f.spotify(3600.0), f.paths.clone(), shared.clone(), tx.clone());
        std::thread::spawn(move || run(Config::default(), paths, out, (rx, back), (None, None), sp, std::sync::mpsc::channel().0));
        wait("第一次輪詢", || !f.reqs("GET /me/player").is_empty());
        Handle { shared, tx, sp: Default::default() }
    }

    /// 抓收藏、抓曲目很慢，其他馬上回
    fn slow(w: &str, _: &str) -> Reply {
        match w {
            "GET /me/albums" => ok(json!({ "items": [{ "album": { "id": "a", "uri": "spotify:album:a", "name": "A" } }], "total": 1 })).after(700),
            "GET /albums/a/tracks" => ok(json!({ "items": [{ "id": "t", "uri": "spotify:track:t", "name": "T" }], "total": 1 })).after(700),
            "GET /me" => ok(json!({ "id": "me" })),
            "GET /me/playlists" => ok(json!({ "items": [], "total": 0 })),
            _ => status(204),
        }
    }

    fn album() -> Album {
        Album { uri: "spotify:album:a".into(), kind: "album".into(), tracks: 1, ..Default::default() }
    }

    #[test]
    fn 重抓收藏的時候按播放_不用等它抓完() {
        let f = Fake::new(slow);
        let h = poller(&f);
        h.tx.send(Cmd::RefreshAlbums).unwrap();
        h.tx.send(Cmd::LoadTracks(album())).unwrap();
        wait("開始抓收藏", || !f.reqs("GET /me/albums").is_empty());
        let t = Instant::now();
        h.tx.send(Cmd::Toggle).unwrap();
        wait("播放指令", || !f.reqs("PUT /me/player/play").is_empty());
        let took = f.reqs("PUT /me/player/play")[0].at - t;
        assert!(took < Duration::from_millis(300), "{took:?}");
        assert!(f.reqs("GET /me/albums")[0].done.is_none(), "收藏應該還在抓");
        // 收藏與曲目照樣抓完
        wait("曲目", || h.shared.tracks_rev.load(Ordering::Relaxed) == 1);
        assert_eq!(h.shared.albums_rev.load(Ordering::Relaxed), 1);
        assert_eq!(lock(&h.shared.tracks).take().unwrap().res.unwrap().len(), 1);
        assert!(f.paths.albums.exists() && f.paths.playlists.exists() && f.paths.tracks.exists());
        // 第二次展開吃快取
        h.tx.send(Cmd::LoadTracks(album())).unwrap();
        wait("快取的曲目", || h.shared.tracks_rev.load(Ordering::Relaxed) == 2);
        assert_eq!(f.reqs("GET /albums/a/tracks").len(), 1);
        let _ = h.tx.send(Cmd::Quit);
    }

    #[test]
    fn 抓到一半中斷連結_刪掉的檔案不會寫回來() {
        for what in ["GET /me/albums", "GET /albums/a/tracks"] {
            let f = Fake::new(slow);
            let h = poller(&f);
            h.tx.send(if what == "GET /me/albums" { Cmd::RefreshAlbums } else { Cmd::LoadTracks(album()) }).unwrap();
            // 這件還在排隊就登出：不能發請求，但要回一聲
            h.tx.send(Cmd::LoadTracks(album())).unwrap();
            wait("開始抓", || !f.reqs(what).is_empty());
            h.tx.send(Cmd::Disconnect).unwrap();
            wait("中斷", || h.shared.albums_rev.load(Ordering::Relaxed) == 1);
            let n = if what == "GET /me/albums" { 1 } else { 2 };
            wait("曲目回報", || h.shared.tracks_rev.load(Ordering::Relaxed) == n);
            assert!(lock(&h.shared.tracks).take().unwrap().res.is_err());
            for p in [&f.paths.albums, &f.paths.playlists, &f.paths.tracks, &f.paths.tokens] {
                assert!(!p.exists(), "{what}：{} 又跑回來了", p.display());
            }
            assert_eq!(h.shared.albums_rev.load(Ordering::Relaxed), 1);
            assert_eq!(*lock(&h.shared.login_msg), tr("已中斷連結"));
            let _ = h.tx.send(Cmd::Quit);
        }
    }

    /// 開一條接著假 Soloist 的 poller
    fn poller_solo(f: &Fake, solo: &FakeSolo) -> Handle {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let s = crate::soloist::tests::open(solo, &f.paths.cache, shared.clone(), tx.clone());
        let (sp, paths, out, back) = (f.spotify(3600.0), f.paths.clone(), shared.clone(), tx.clone());
        std::thread::spawn(move || run(Config::default(), paths, out, (rx, back), (None, Some(s)), sp, std::sync::mpsc::channel().0));
        Handle { shared, tx, sp: Default::default() }
    }

    fn now_is(h: &Handle, title: &str, source: &str) -> bool {
        lock(&h.shared.now).as_ref().is_some_and(|n| n.title == title && n.source == source)
    }

    #[test]
    fn 內建播放在播時_狀態與控制都走它_不打_web_api() {
        let f = Fake::new(|w, _| if w == "GET /me/library/contains" { ok(json!([true])) } else { status(204) });
        let solo = FakeSolo::new(vec![solo_auth(true), playing(1, "playing", 5000)]);
        let h = poller_solo(&f, &solo);
        wait("第一首", || now_is(&h, "歌1", "soloist"));
        wait("音量", || lock(&h.shared.volume).vol == Some(55));
        let asked = f.reqs("GET /me/player").len();
        // 換歌由事件叫醒，不用等下一次輪詢
        let t = Instant::now();
        solo.say(playing(2, "playing", 0));
        wait("第二首", || now_is(&h, "歌2", "soloist"));
        assert!(t.elapsed() < Duration::from_millis(200), "{:?}", t.elapsed());
        for c in [
            Cmd::Toggle,
            Cmd::Next,
            Cmd::Prev,
            Cmd::Seek(9000),
            Cmd::Shuffle(true),
            Cmd::Repeat(Repeat::Track),
            Cmd::PlayAlbum("spotify:album:b".into(), "B".into()),
            Cmd::SetVolume(20),
            Cmd::SyncVolume,
        ] {
            h.tx.send(c).unwrap();
        }
        wait("指令", || solo.got().len() == 9);
        assert_eq!(
            solo.names(),
            ["pause", "skip_next", "skip_prev", "seek", "set_shuffle", "set_repeat_context", "set_repeat_track", "play", "set_volume"]
        );
        let got = solo.got();
        assert_eq!((&got[3].1["position_ms"], &got[7].1["uri"], &got[8].1["volume"]), (&json!(9000), &json!("spotify:album:b"), &json!(20)));
        // 愛心照樣問得到，而且不用再問一次播放狀態
        wait("愛心", || lock(&h.shared.meta).liked == Some(true));
        assert_eq!(lock(&h.shared.meta).uri, "spotify:track:2");
        assert_eq!(f.reqs("GET /me/player").len(), asked);
        assert!(lock(&f.log).iter().all(|r| !r.what.starts_with("PUT") && !r.what.starts_with("POST")));
        // 調音量時回報的舊值不理，對上了才放手
        assert_ne!(lock(&h.shared.volume).vol, None);
        solo.say(json!({ "type": "volume_changed", "volume": 20 }));
        wait("新音量", || lock(&h.shared.volume).vol == Some(20));
        // 關掉開關：先暫停，之後看不到它的歌
        h.tx.send(Cmd::Builtin(false)).unwrap();
        wait("關掉", || lock(&h.shared.now).is_none());
        assert_eq!(solo.names().last().unwrap(), "pause");
        let _ = h.tx.send(Cmd::Quit);
    }

    #[test]
    fn 內建播放沒在播時_別的裝置在播就照舊_都沒在播才由它來() {
        let remote = Arc::new(AtomicBool::new(true));
        let r = remote.clone();
        let f = Fake::new(move |w, _| match w {
            "GET /me/player" if r.load(Ordering::Relaxed) => ok(json!({
                "is_playing": true, "progress_ms": 0, "device": { "name": "手機" },
                "item": { "uri": "spotify:track:r", "name": "遠端", "duration_ms": 200_000, "artists": [], "album": {} },
            })),
            _ => status(204),
        });
        let solo = FakeSolo::new(vec![solo_auth(false)]);
        let h = poller_solo(&f, &solo);
        wait("遠端", || now_is(&h, "遠端", "web"));
        std::thread::sleep(Duration::from_millis(100));
        remote.store(false, Ordering::Relaxed);
        h.tx.send(Cmd::Toggle).unwrap();
        wait("暫停遠端", || !f.reqs("PUT /me/player/pause").is_empty());
        assert!(solo.got().is_empty());
        wait("遠端停了", || lock(&h.shared.now).is_none());
        h.tx.send(Cmd::Toggle).unwrap();
        wait("由它播", || solo.got().len() == 2);
        assert_eq!(solo.names(), ["activate", "play"]);
        // 從某一首開始：先搶過來，再用 Web API 指定
        h.tx.send(Cmd::PlayContext { uri: "spotify:album:a".into(), track_uri: "spotify:track:3".into(), pos: 2, name: "A".into() }).unwrap();
        wait("搶過來", || solo.got().len() == 3);
        assert!(f.reqs("PUT /me/player/play").is_empty(), "還沒變成播放裝置就送了");
        solo.say(json!({ "type": "device_changed", "is_active": true }));
        wait("從第三首", || !f.reqs("PUT /me/player/play").is_empty());
        let _ = h.tx.send(Cmd::Quit);
    }

    /// 不是播放裝置時送來的，上次停下來的那首
    fn stopped(n: u32, pos: i64) -> serde_json::Value {
        let mut v = playing(n, "paused", pos);
        v["is_active"] = false.into();
        v
    }

    #[test]
    fn 剛開起來就顯示上次停下來的那首_不會自己播() {
        let f = Fake::new(|w, _| if w == "GET /me/library/contains" { ok(json!([true])) } else { status(204) });
        let solo = FakeSolo::new(vec![solo_auth(false), stopped(1, 7000)]);
        let h = poller_solo(&f, &solo);
        wait("上次那首", || now_is(&h, "歌1", "soloist"));
        {
            let n = lock(&h.shared.now).clone().unwrap();
            assert!(!n.playing && n.progress_ms == 7000 && n.album_uri == "spotify:album:a", "{n:?}");
        }
        wait("音量", || lock(&h.shared.volume).vol == Some(55));
        wait("愛心", || lock(&h.shared.meta).liked == Some(true));
        std::thread::sleep(Duration::from_millis(200));
        assert!(solo.got().is_empty(), "沒按就不能送任何指令：{:?}", solo.names());
        // 跳轉與音量不用接手；上下首與播放要先接手
        for c in [Cmd::Seek(9000), Cmd::SetVolume(20), Cmd::SyncVolume, Cmd::Next, Cmd::Toggle] {
            h.tx.send(c).unwrap();
        }
        wait("指令", || solo.got().len() == 6);
        assert_eq!(solo.names(), ["seek", "set_volume", "activate", "skip_next", "activate", "play"]);
        solo.say(playing(1, "playing", 9000));
        wait("播起來", || lock(&h.shared.now).as_ref().is_some_and(|n| n.playing));
        assert!(lock(&f.log).iter().all(|r| r.what.starts_with("GET")), "都不該走 Web API");
        let _ = h.tx.send(Cmd::Quit);
    }

    /// 存著一首、內建播放還沒登入的 poller
    fn poller_saved(f: &Fake, solo: &FakeSolo) -> Handle {
        let shared = Arc::new(Shared::default());
        *lock(&shared.now) = load_last(&f.paths);
        let (tx, rx) = std::sync::mpsc::channel();
        let s = crate::soloist::tests::open(solo, &f.paths.cache, shared.clone(), tx.clone());
        let (sp, paths, out, back) = (f.spotify(3600.0), f.paths.clone(), shared.clone(), tx.clone());
        std::thread::spawn(move || run(Config::default(), paths, out, (rx, back), (None, Some(s)), sp, std::sync::mpsc::channel().0));
        Handle { shared, tx, sp: Default::default() }
    }

    #[test]
    fn 上次播放的存在本機_接上之前先顯示() {
        let f = Fake::new(|_, _| status(204));
        // 播過一首就會存
        let solo = FakeSolo::new(vec![solo_auth(true), playing(1, "paused", 7000)]);
        let h = poller_solo(&f, &solo);
        wait("存檔", || load_last(&f.paths).is_some());
        let _ = h.tx.send(Cmd::Quit);
        let l = load_last(&f.paths).unwrap();
        assert_eq!((l.title.as_str(), l.album_uri.as_str(), l.progress_ms, l.playing, l.source), ("歌1", "spotify:album:a", 7000, false, SAVED));
        assert!(l.shuffle && l.repeat == Repeat::Context && l.art == Art::Url("L".into()));

        // 重開：還沒登入前就有，不送指令
        let solo = FakeSolo::new(vec![json!({ "type": "auth_state", "logged_in": false, "is_active": false })]);
        let h = poller_saved(&f, &solo);
        wait("問過 Web API", || !f.reqs("GET /me/player").is_empty());
        std::thread::sleep(Duration::from_millis(150));
        assert!(now_is(&h, "歌1", SAVED) && solo.got().is_empty());
        // 這時按播放：先記著，接上才播
        h.tx.send(Cmd::Toggle).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(solo.got().is_empty() && f.reqs("PUT /me/player/play").is_empty());
        solo.say(stopped(1, 7000));
        wait("接上就播", || solo.names() == ["activate", "play"]);
        wait("換成真的", || now_is(&h, "歌1", "soloist"));
        // 接上後按的就照平常走
        h.tx.send(Cmd::Next).unwrap();
        wait("下一首", || solo.names().last().is_some_and(|n| n == "skip_next"));
        // 中斷連結：檔案刪掉，不會再存回來
        h.tx.send(Cmd::Disconnect).unwrap();
        wait("刪檔", || !last_file(&f.paths).exists());
        solo.say(playing(2, "playing", 0));
        wait("第二首", || now_is(&h, "歌2", "soloist"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!last_file(&f.paths).exists());
        let _ = h.tx.send(Cmd::Quit);
    }

    #[test]
    fn 別的裝置在播就不顯示上次那首_問不到時也不冒出來() {
        // 0 在播、1 問不到、2 都停了
        let step = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let r = step.clone();
        let f = Fake::new(move |w, _| match (w, r.load(Ordering::Relaxed)) {
            ("GET /me/player", 0) => ok(json!({
                "is_playing": true, "progress_ms": 0, "device": { "name": "手機" },
                "item": { "uri": "spotify:track:r", "name": "遠端", "duration_ms": 200_000, "artists": [], "album": {} },
            })),
            ("GET /me/player", 1) => status(500),
            _ => status(204),
        });
        let solo = FakeSolo::new(vec![solo_auth(false), stopped(1, 7000)]);
        let h = poller_solo(&f, &solo);
        wait("遠端", || now_is(&h, "遠端", "web"));
        std::thread::sleep(Duration::from_millis(100));
        assert!(now_is(&h, "遠端", "web"));
        step.store(1, Ordering::Relaxed);
        h.tx.send(Cmd::Seek(0)).unwrap();
        wait("問不到", || lock(&h.shared.now).is_none());
        // 再問一次還是問不到
        let n = f.reqs("GET /me/player").len();
        h.tx.send(Cmd::Pause).unwrap();
        wait("又問", || f.reqs("GET /me/player").len() > n);
        std::thread::sleep(Duration::from_millis(100));
        assert!(lock(&h.shared.now).is_none(), "不知道手機停了沒");
        step.store(2, Ordering::Relaxed);
        h.tx.send(Cmd::Pause).unwrap();
        wait("都停了", || now_is(&h, "歌1", "soloist"));
        // 它自己說別的裝置正在播：也不顯示
        let mut other = playing(2, "playing", 0);
        other["is_active"] = false.into();
        solo.say(other);
        wait("別的裝置在播", || lock(&h.shared.now).is_none());
        let _ = h.tx.send(Cmd::Quit);
    }

    #[test]
    fn 內建播放斷線後自己接回來() {
        let f = Fake::new(|_, _| status(204));
        let solo = FakeSolo::new(vec![solo_auth(true), playing(1, "playing", 0)]);
        let h = poller_solo(&f, &solo);
        wait("接上", || now_is(&h, "歌1", "soloist"));
        solo.hang_up();
        wait("斷了就不顯示", || lock(&h.shared.now).is_none());
        wait("接回來", || now_is(&h, "歌1", "soloist"));
        let t = Instant::now();
        h.tx.send(Cmd::Builtin(false)).unwrap();
        wait("關掉", || lock(&h.shared.now).is_none());
        assert!(t.elapsed() < Duration::from_millis(600), "{:?}", t.elapsed());
        let _ = h.tx.send(Cmd::Quit);
    }

    #[test]
    fn 待播清單_看的時候才抓_內建播放給整份() {
        let f = Fake::new(|_, _| status(204));
        let solo = FakeSolo::new(vec![solo_auth(true), playing(1, "playing", 0)]);
        let h = poller_solo(&f, &solo);
        wait("第一首", || now_is(&h, "歌1", "soloist"));
        let entry = |n: u32, from: &str| json!({ "uid": format!("u{n}"), "source": from, "item": playing(n, "", 0)["item"] });
        let list = |n: u32| json!({ "type": "queue_changed", "previous": [], "upcoming": (2..n + 2).map(|i| entry(i, if i == 2 { "queue" } else { "context" })).collect::<Vec<_>>() });
        solo.say(list(10));
        std::thread::sleep(Duration::from_millis(50));
        assert!(solo.got().is_empty(), "沒人在看就不問");
        h.tx.send(Cmd::WantQueue(true)).unwrap();
        wait("問整份", || solo.names() == ["get_queue"]);
        solo.say(list(12));
        wait("整份", || lock(&h.shared.queue).next.len() == 12);
        {
            let q = lock(&h.shared.queue);
            assert_eq!((q.next[0].0, q.next[1].0, q.next[1].2.as_str()), (Source::Queued, Source::Context, "u3"));
            assert_eq!((q.now.as_ref().unwrap().name.as_str(), q.next[0].1.album_uri.as_str()), ("歌1", "spotify:album:a"));
        }
        // 自動送來的只有前十首：再問一次整份
        solo.say(list(10));
        wait("再問", || solo.names().iter().filter(|n| *n == "get_queue").count() >= 2);
        // 正好十首的回覆不能一直問下去
        solo.say(list(10));
        wait("十首", || lock(&h.shared.queue).next.len() == 10);
        // 跳到第三首＝按三次；加入待播走它
        let before = solo.got().len();
        h.tx.send(Cmd::SkipTo { uid: "u4".into(), n: 3 }).unwrap();
        h.tx.send(Cmd::Enqueue("spotify:track:9".into(), "九".into())).unwrap();
        wait("加入", || solo.names().last().is_some_and(|n| n == "add_to_queue"));
        assert_eq!(solo.names()[before..].iter().filter(|n| *n == "skip_next").count(), 3);
        let _ = h.tx.send(Cmd::Quit);
    }

    #[test]
    fn 別的裝置在播_待播與加入走_web_api() {
        let f = Fake::new(|w, _| match w {
            "GET /me/player/queue" => ok(json!({ "currently_playing": null, "queue": [{ "type": "track", "uri": "spotify:track:q", "name": "Q" }] })),
            _ => status(204),
        });
        let h = poller(&f);
        h.tx.send(Cmd::WantQueue(true)).unwrap();
        wait("待播", || lock(&h.shared.queue).next.len() == 1);
        h.tx.send(Cmd::Enqueue("spotify:track:9".into(), "九".into())).unwrap();
        wait("加入", || f.reqs("POST /me/player/queue").len() == 1);
        wait("重問", || f.reqs("GET /me/player/queue").len() == 2);
        h.tx.send(Cmd::PlayTrack { uri: "spotify:track:9".into(), album_uri: "spotify:album:a".into(), name: "九".into() }).unwrap();
        wait("播", || f.reqs("PUT /me/player/play").len() == 1);
        let b: serde_json::Value = serde_json::from_str(&f.reqs("PUT /me/player/play")[0].body).unwrap();
        assert_eq!(b, json!({ "context_uri": "spotify:album:a", "offset": { "uri": "spotify:track:9" } }));
        let _ = h.tx.send(Cmd::Quit);
    }
}
