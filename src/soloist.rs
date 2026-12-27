//! 內建播放：在背景開官方的 Soloist（沒有介面的 Spotify Connect 播放程式），播放時不必開 Spotify。
//!
//! Soloist 是獨立的執行檔，不能隨程式散布，下載、金鑰與換版在 `solosetup.rs`。
//! 這裡只管三件事：開它、跟著 VitroDeck 一起關；接它的本機 WebSocket 讀播放狀態；把控制指令送過去。
//! 狀態由 `player.rs` 的 poller 來拿，有變化時叫醒它（[`Cmd::Nudge`]）。
//!
//! 設定關著時整個模組不會被叫到：不開執行緒、不開程式、不連線。

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

use crate::config::{self, Config, Paths};
use crate::i18n::{tr, trf};
use crate::mediakeys::{MediaKeys, Show};
use crate::player::{Art, Cmd, NowPlaying, Queue, Shared, SoloStage, Source, Volume};
use crate::smtc::{Repeat, track_key};
use crate::solosetup::{self, Home};
pub use crate::solosetup::{configured, install, save_key, valid_key};
use crate::spotify::{Album, is_liked_songs};
use crate::sync::lock;

/// 產生金鑰的頁面
pub const KEY_URL: &str = "https://developer.spotify.com/dashboard/soloist";
/// Spotify 裝置清單裡的名字
const DEVICE: &str = "VitroDeck";
/// 歌曲快取上限（MB）。不給的話沒有上限，一小時約 130 MB
const CACHE_MB: &str = "1024";
/// 開起來之後多久內要接得上
const UP_WAIT: Duration = Duration::from_secs(15);
/// 接上之後多久還沒登入，就當作還沒配對
const PAIR_WAIT: Duration = Duration::from_secs(8);
/// 撐過這麼久才斷的，不算在「一直起不來」裡
const STEADY: Duration = Duration::from_secs(60);
const MAX_FAILS: u32 = 4;
/// 使用者剛調過音量，多久內不理 Soloist 回報的舊值
const VOL_HOLD: Duration = Duration::from_secs(1);
/// 音量停下來多久才存檔
const VOL_SAVE: Duration = Duration::from_secs(2);
/// 這個版本過期了（官方每個版本只能用 90 天）
const EXIT_EXPIRED: i32 = 10;
/// 待播清單自己送來時只有前十首，要整份得另外問
const QUEUE_PUSHED: usize = 10;
/// 一則訊息最多多大，超過當作壞掉
const MAX_MSG: usize = 16 << 20;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 正在用 Soloist 播放時是它的行程編號，否則 0。只錄播放器聲音的那條要看（`align/spotcap.rs`）
static PID: AtomicU32 = AtomicU32::new(0);

pub fn pid() -> Option<u32> {
    Some(PID.load(Ordering::Relaxed)).filter(|p| *p != 0)
}

/// 設定開著就開。還沒設好時講一聲、回 `None`，播放照沒有這個功能時的方式走
pub fn start(cfg: &Config, paths: &Paths, shared: &Arc<Shared>, wake: &Sender<Cmd>) -> Option<Soloist> {
    let home = Home::of(cfg, paths);
    home.repair();
    if home.exe().is_none() || !home.has_key() {
        shared.toast(tr("內建播放還沒設好，到設定把它重新打開"));
        return None;
    }
    let mut s = Soloist::open(Launch::Program(home.clone()), paths.cache.join("soloist_volume.json"), shared.clone(), wake.clone());
    s.keys = MediaKeys::start(wake.clone());
    s.fresh = Some(solosetup::watch(home, shared.clone()));
    Some(s)
}

/// 怎麼接上 Soloist
pub enum Launch {
    Program(Home),
    /// 測試用：已經在聽的埠
    #[cfg(test)]
    Port(u16),
}

impl Launch {
    fn home(&self) -> Option<&Home> {
        match self {
            Self::Program(h) => Some(h),
            #[cfg(test)]
            Self::Port(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    uri: String,
    /// 歌詞快取的鑰匙
    id: String,
    title: String,
    artist: String,
    artist_id: String,
    album: String,
    album_uri: String,
    art: String,
    /// 列表用的小張
    art_sm: String,
    duration_ms: i64,
}

impl Item {
    fn album(&self) -> Album {
        let id = self.uri.rsplit(':').next().unwrap_or("").to_string();
        Album {
            id: id.clone(),
            track_id: id,
            uri: self.uri.clone(),
            name: self.title.clone(),
            artist: self.artist.clone(),
            artist_id: self.artist_id.clone(),
            album: self.album.clone(),
            album_uri: self.album_uri.clone(),
            art: self.art.clone(),
            art_sm: self.art_sm.clone(),
            duration: self.duration_ms,
            kind: "track".into(),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
struct State {
    /// WebSocket 接著
    up: bool,
    logged_in: bool,
    /// 現在是 Spotify 選中的播放裝置
    active: bool,
    playing: bool,
    /// 換歌、跳轉後正在緩衝：算在播放中，但位置還沒動
    buffering: bool,
    item: Option<Item>,
    /// 位置與那是什麼時候的
    pos: Option<(i64, Instant)>,
    shuffle: bool,
    repeat: Repeat,
    volume: Option<u8>,
    /// 有人在看時才收
    queue: Vec<(Source, Album, String)>,
}

impl State {
    fn pos_now(&self) -> i64 {
        let Some((ms, at)) = self.pos else { return 0 };
        let p = ms + if self.playing && !self.buffering { at.elapsed().as_millis() as i64 } else { 0 };
        match self.item.as_ref().map_or(0, |i| i.duration_ms) {
            0 => p,
            d => p.min(d),
        }
    }

    /// 給畫面看的樣子
    fn show(&self) -> Option<NowPlaying> {
        let it = self.item.as_ref()?;
        Some(NowPlaying {
            playing: self.playing,
            id: it.id.clone(),
            title: it.title.clone(),
            artist: it.artist.clone(),
            album: it.album.clone(),
            album_uri: it.album_uri.clone(),
            art: Art::Url(it.art.clone()),
            duration_ms: it.duration_ms,
            progress_ms: self.pos_now(),
            device: DEVICE.into(),
            shuffle: self.shuffle,
            repeat: self.repeat,
            smtc_stamp: None,
            at: Instant::now(),
            source: "soloist",
            track_uri: it.uri.clone(),
            // 音量走 `sync_volume`，不跟著換歌補資料那件工作繞一圈（回來時可能已經舊了）
            volume: None,
            supports_volume: true,
        })
    }

    fn set_status(&mut self, s: &str) {
        // 從「會動」換成「不動」時要先把走到哪裡定下來
        self.pos = Some((self.pos_now(), Instant::now()));
        self.playing = matches!(s, "playing" | "buffering");
        self.buffering = s == "buffering";
    }

    fn set_pos(&mut self, p: &Value) {
        let Some(ms) = p["position_ms"].as_f64() else { return };
        let late = p["timestamp_ms"].as_f64().map_or(0.0, |t| (config::now_secs() * 1000.0 - t).max(0.0));
        let moved = if self.playing && !self.buffering { late * p["speed"].as_f64().unwrap_or(1.0) } else { 0.0 };
        self.pos = Some(((ms + moved) as i64, Instant::now()));
    }

    fn set_options(&mut self, o: &Value) {
        if let Some(on) = o["shuffle"].as_bool() {
            self.shuffle = on;
        }
        match o["repeat"].as_str() {
            Some("track") => self.repeat = Repeat::Track,
            Some("context") => self.repeat = Repeat::Context,
            Some(_) => self.repeat = Repeat::Off,
            None => {}
        }
    }

    fn set_volume(&mut self, v: &Value) {
        if let Some(v) = v.as_f64() {
            self.volume = Some(v.round().clamp(0.0, 100.0) as u8);
        }
    }

    /// 收一則訊息。回傳畫面要不要跟著更新
    fn take(&mut self, m: &Value) -> bool {
        match m["type"].as_str().unwrap_or("") {
            "auth_state" => {
                self.logged_in = m["logged_in"].as_bool().unwrap_or(false);
                self.active = m["is_active"].as_bool().unwrap_or(self.active);
            }
            // 換歌、狀態變了都會送整份，所以不看 `track_changed`
            "playback_state" => {
                self.logged_in = true;
                self.active = m["is_active"].as_bool().unwrap_or(self.active);
                self.item = parse_item(&m["item"]);
                let s = m["status"].as_str().unwrap_or("");
                self.playing = matches!(s, "playing" | "buffering");
                self.buffering = s == "buffering";
                self.set_pos(&m["position"]);
                self.set_options(&m["options"]);
                self.set_volume(&m["volume"]);
            }
            "playback_changed" => self.set_status(m["status"].as_str().unwrap_or("")),
            "position_sync" => self.set_pos(&m["position"]),
            "options_changed" => self.set_options(&m["options"]),
            "volume_changed" => self.set_volume(&m["volume"]),
            "device_changed" => self.active = m["is_active"].as_bool().unwrap_or(self.active),
            _ => return false,
        }
        true
    }
}

fn parse_item(it: &Value) -> Option<Item> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let uri = s(&it["uri"]);
    if uri.is_empty() {
        return None;
    }
    let d = &it["decorations"];
    let covers = d["visual_identity"]["cover"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    // large 是 640px，跟 Web API 給的第一張一樣
    let art = |sizes: [&str; 4]| {
        sizes.iter().find_map(|size| covers.iter().find(|c| c["size"] == *size)).or(covers.first()).map_or(String::new(), |c| s(&c["url"]))
    };
    let by: Vec<&str> =
        d["creators"].as_array().into_iter().flatten().filter_map(|c| c["entity"]["decorations"]["identity"]["name"].as_str()).collect();
    let parent = &d["parent"]["entity"];
    let first = d["creators"][0]["entity"]["uri"].as_str().unwrap_or("");
    let (title, album) = (s(&d["identity"]["name"]), s(&parent["decorations"]["identity"]["name"]));
    Some(Item {
        uri,
        // Spotify 給 SMTC 的歌手只有第一位。照著算，用 Spotify 聽過的歌才對得到存好的歌詞、補好的逐字與對齊
        id: track_key(by.first().unwrap_or(&""), &title, &album),
        title,
        artist: by.join(", "),
        artist_id: first.strip_prefix("spotify:artist:").unwrap_or("").to_string(),
        album,
        album_uri: s(&parent["uri"]),
        art: art(["large", "xlarge", "default", "small"]),
        art_sm: art(["default", "large", "small", "xlarge"]),
        duration_ms: d["playback"]["duration_ms"].as_i64().unwrap_or(0),
    })
}

fn parse_queue(m: &Value) -> Vec<(Source, Album, String)> {
    let one = |e: &Value| {
        let from = match e["source"].as_str() {
            Some("queue") => Source::Queued,
            Some("autoplay") => Source::Auto,
            _ => Source::Context,
        };
        Some((from, parse_item(&e["item"])?.album(), e["uid"].as_str().unwrap_or("").to_string()))
    };
    m["upcoming"].as_array().into_iter().flatten().filter_map(one).collect()
}

struct Inner {
    st: Mutex<State>,
    /// 送指令用的那一頭
    out: Mutex<Option<TcpStream>>,
    /// 開著的程式。放這裡是因為要結束時得先關掉它：Windows 上從這頭關連線，叫不醒正在等訊息的那條執行緒
    proc: Mutex<Option<Proc>>,
    stop: AtomicBool,
    want_queue: AtomicBool,
    /// 問了整份待播，還沒回來
    asked_queue: AtomicBool,
    shared: Arc<Shared>,
    wake: Sender<Cmd>,
}

impl Inner {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// 改狀態，然後叫醒 poller
    fn update(&self, f: impl FnOnce(&mut State) -> bool, pid: u32) {
        let mut st = lock(&self.st);
        if f(&mut st) {
            PID.store(if st.up && st.active { pid } else { 0 }, Ordering::Relaxed);
            drop(st);
            let _ = self.wake.send(Cmd::Nudge);
        }
    }

    fn send(&self, op: u8, body: &[u8]) -> bool {
        let mut g = lock(&self.out);
        let ok = g.as_mut().is_some_and(|s| s.write_all(&frame(op, body, rand::random())).is_ok());
        if !ok {
            *g = None;
        }
        ok
    }

    fn command(&self, mut body: Value) -> bool {
        body["type"] = "command".into();
        self.send(1, body.to_string().as_bytes())
    }

    fn ask_queue(&self) -> bool {
        self.asked_queue.store(true, Ordering::Relaxed);
        self.command(json!({ "command": "get_queue", "limit": 0 }))
    }

    /// 回覆與自己送來的長得一樣，只差後者最多十首。正好十首、又沒在等回覆，就再問一次整份
    fn got_queue(&self, m: &Value) {
        let asked = self.asked_queue.swap(false, Ordering::Relaxed);
        if !self.want_queue.load(Ordering::Relaxed) {
            return;
        }
        if !asked && m["upcoming"].as_array().is_some_and(|v| v.len() == QUEUE_PUSHED) {
            self.ask_queue();
            return;
        }
        lock(&self.st).queue = parse_queue(m);
        self.show_queue();
    }

    fn show_queue(&self) {
        let st = lock(&self.st);
        if self.want_queue.load(Ordering::Relaxed) && st.active {
            self.shared.set_queue(Queue { now: st.item.as_ref().map(Item::album), next: st.queue.clone() });
        }
    }

    /// 程式自己結束了的話，結束代碼是多少
    fn exited(&self) -> Option<i32> {
        lock(&self.proc).as_mut()?.child.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1))
    }

    /// 連線斷了：多半是它結束了，等一下拿結束代碼
    fn exited_soon(&self) -> Option<i32> {
        (0..20).find_map(|_| {
            let c = self.exited();
            if c.is_none() {
                self.nap(Duration::from_millis(50));
            }
            c
        })
    }

    fn stage(&self, s: SoloStage) {
        lock(&self.shared.solo).stage = s;
    }

    /// 出問題要讓人知道：精靈開著就寫在精靈裡
    fn tell(&self, msg: String) {
        let mut v = lock(&self.shared.solo);
        if v.wizard {
            v.err = msg;
        } else {
            drop(v);
            self.shared.toast(msg);
        }
    }

    /// 睡一下，要結束時提早醒
    fn nap(&self, d: Duration) {
        let until = Instant::now() + d;
        while !self.stopped() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

pub struct Soloist {
    inner: Arc<Inner>,
    worker: Option<JoinHandle<()>>,
    /// 已經寫進 `Shared::volume` 的值
    vol_shown: Option<u8>,
    vol_hold: Option<(u8, Instant)>,
    vol_file: PathBuf,
    vol_saved: Option<u8>,
    vol_moved: Instant,
    /// 媒體鍵。測試用的那種不登記
    keys: Option<MediaKeys>,
    /// 換版那條執行緒，丟掉就停
    fresh: Option<Sender<()>>,
}

impl Soloist {
    pub fn open(how: Launch, vol_file: PathBuf, shared: Arc<Shared>, wake: Sender<Cmd>) -> Self {
        let inner = Arc::new(Inner { st: Mutex::default(), out: Mutex::new(None), proc: Mutex::new(None), stop: AtomicBool::new(false), want_queue: AtomicBool::new(false), asked_queue: AtomicBool::new(false), shared, wake });
        let vol_saved: Option<u8> = config::read_json(&vol_file);
        let go = inner.clone();
        let worker = std::thread::Builder::new().name("soloist".into()).spawn(move || keep(&go, &how, vol_saved)).ok();
        Self { inner, worker, vol_shown: None, vol_hold: None, vol_file, vol_saved, vol_moved: Instant::now(), keys: None, fresh: None }
    }

    /// 現在播放的裝置是不是它
    pub fn active(&self) -> bool {
        let st = lock(&self.inner.st);
        st.up && st.logged_in && st.active
    }

    /// 接著、登入了，可以叫它播
    pub fn ready(&self) -> bool {
        let st = lock(&self.inner.st);
        st.up && st.logged_in
    }

    /// 正在播的。它不是播放裝置時是 `None`，改看別的來源
    pub fn now(&self) -> Option<NowPlaying> {
        let st = lock(&self.inner.st);
        if !(st.up && st.logged_in && st.active) {
            return None;
        }
        st.show()
    }

    /// 上次停下來的那首，一律是暫停。別的地方都沒在播時拿來顯示，剛開起來就看得到。
    /// 它不是播放裝置卻說在播，代表是別的裝置在播，那就不給
    pub fn last(&self) -> Option<NowPlaying> {
        let st = lock(&self.inner.st);
        if !(st.up && st.logged_in) || st.active || st.playing {
            return None;
        }
        st.show()
    }

    /// 控制指令。回傳有沒有送出去；它做不到的（從某一首開始播）回 false，改走 Web API
    pub fn control(&self, cmd: &Cmd) -> bool {
        let (playing, active) = {
            let st = lock(&self.inner.st);
            (st.playing, st.active)
        };
        let i = &self.inner;
        let one = |c: &str| i.command(json!({ "command": c }));
        // 還不是播放裝置就先接手，不然不知道會播在哪
        let here = |c: &str| (active || one("activate")) && one(c);
        let play = || here("play");
        match cmd {
            Cmd::Play => play(),
            Cmd::Pause => one("pause"),
            Cmd::Toggle if playing && active => one("pause"),
            Cmd::Toggle => play(),
            Cmd::Next => here("skip_next"),
            Cmd::Prev => here("skip_prev"),
            Cmd::Seek(ms) => i.command(json!({ "command": "seek", "position_ms": (*ms).max(0) })),
            Cmd::Shuffle(on) => i.command(json!({ "command": "set_shuffle", "enabled": on })),
            Cmd::Repeat(m) => repeat_steps(*m).into_iter().all(|(c, on)| i.command(json!({ "command": c, "enabled": on }))),
            // 它不認得「已按讚的歌曲」
            Cmd::PlayAlbum(uri, _) if is_liked_songs(uri) => false,
            Cmd::Enqueue(uri, name) => {
                self.claim();
                let ok = i.command(json!({ "command": "add_to_queue", "uri": uri }));
                if ok {
                    i.shared.toast(trf("已加入待播  {0}", &[name]));
                }
                ok
            }
            Cmd::SkipTo { uid, n } if active => {
                // 點下去之後可能剛好換歌了，照編號找；同一首排了兩次就挑近的那個
                let k = lock(&i.st).queue.iter().enumerate().filter(|(_, e)| e.2 == *uid).map(|(k, _)| k + 1).min_by_key(|k| k.abs_diff(*n));
                (0..k.unwrap_or(0)).all(|_| one("skip_next"))
            }
            Cmd::PlayAlbum(uri, name) | Cmd::PlayTrack { uri, name, .. } => {
                let ok = i.command(json!({ "command": "play", "uri": uri }));
                if ok {
                    i.shared.toast(trf("播放  {0}", &[name]));
                }
                ok
            }
            _ => false,
        }
    }

    /// 要不要一直跟著待播清單。說要的時候馬上問一次
    pub fn want_queue(&self, on: bool) {
        self.inner.want_queue.store(on, Ordering::Relaxed);
        if on {
            self.inner.ask_queue();
        }
    }

    /// 要用 Web API 指定從哪一首播之前，先讓它變成播放裝置
    pub fn claim(&self) {
        let shuffle = lock(&self.inner.st).shuffle;
        if self.active() || !self.inner.command(json!({ "command": "activate" })) {
            return;
        }
        let until = Instant::now() + Duration::from_millis(1500);
        while !self.active() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        // 剛接手時伺服器那邊的隨機是關的，不補一次的話上次開著的會不見
        if shuffle {
            self.inner.command(json!({ "command": "set_shuffle", "enabled": true }));
        }
    }

    pub fn set_volume(&mut self, v: u8) -> bool {
        self.vol_hold = Some((v, Instant::now()));
        self.inner.command(json!({ "command": "set_volume", "volume": v }))
    }

    /// 給 Windows 的媒體控制看的。poller 每輪叫，`now` 是畫面上正在播的那首
    pub fn sync_keys(&mut self, now: Option<&NowPlaying>) {
        let show = self.show_for(now);
        if let Some(k) = self.keys.as_mut() {
            k.update(show);
        }
    }

    /// 它在播就給那首；哪裡都沒在播就給上次停下來的那首，按播放鍵才接得下去；別的來源在播就收起來
    fn show_for(&self, now: Option<&NowPlaying>) -> Option<Show> {
        let st = lock(&self.inner.st);
        let pos_ms = match now {
            Some(n) if n.source == "soloist" => n.progress_ms,
            // 本機 Spotify 自己有登記；遠端在播時按鍵不該讓這邊也播起來
            Some(n) if n.source == "smtc" || n.playing => return None,
            _ => st.pos_now(),
        };
        let it = st.item.as_ref().filter(|_| st.up && st.logged_in)?;
        Some(Show {
            title: it.title.clone(),
            artist: it.artist.clone(),
            album: it.album.clone(),
            art: it.art.clone(),
            playing: st.active && st.playing,
            pos_ms,
            len_ms: it.duration_ms,
        })
    }

    /// 把它的音量寫給畫面看，停下來之後存檔（下次開起來用同樣的音量）。poller 每輪叫，
    /// `shown` 是畫面上那首由它給（在播，或上次停下來的）
    pub fn sync_volume(&mut self, shown: bool) {
        let now = lock(&self.inner.st).volume;
        let (true, Some(v)) = (shown || self.active(), now) else {
            self.vol_shown = None;
            return;
        };
        if let Some((want, at)) = self.vol_hold {
            if v != want && at.elapsed() < VOL_HOLD {
                return;
            }
            self.vol_hold = None;
            // 沒調成的話畫面還停在使用者拉的地方，要改回來
            self.vol_shown = None;
        }
        if self.vol_shown != Some(v) {
            self.vol_shown = Some(v);
            self.vol_moved = Instant::now();
            *lock(&self.inner.shared.volume) = Volume { vol: Some(v), supported: true };
            self.inner.shared.volume_rev.fetch_add(1, Ordering::Relaxed);
        }
        if self.vol_saved != Some(v) && self.vol_moved.elapsed() > VOL_SAVE {
            self.vol_saved = Some(v);
            let _ = config::write_json(&self.vol_file, &v);
        }
    }
}

impl Drop for Soloist {
    /// 先暫停再關，Spotify 那邊記得的位置才對。最多等零點幾秒
    fn drop(&mut self) {
        let playing = {
            let st = lock(&self.inner.st);
            st.active && st.playing
        };
        if playing && self.inner.command(json!({ "command": "pause" })) {
            std::thread::sleep(Duration::from_millis(150));
        }
        self.inner.stop.store(true, Ordering::Relaxed);
        if let Some(s) = lock(&self.inner.out).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        drop(lock(&self.inner.proc).take());
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        self.inner.stage(SoloStage::Off);
        PID.store(0, Ordering::Relaxed);
    }
}

/// 重複模式是兩個開關組成的。先關掉不要的那個，中間才不會閃過別的模式
fn repeat_steps(m: Repeat) -> [(&'static str, bool); 2] {
    const TRACK: &str = "set_repeat_track";
    const CONTEXT: &str = "set_repeat_context";
    match m {
        Repeat::Off => [(TRACK, false), (CONTEXT, false)],
        Repeat::Context => [(TRACK, false), (CONTEXT, true)],
        Repeat::Track => [(CONTEXT, false), (TRACK, true)],
    }
}

// ---------------------------- 開著、斷了重開 ----------------------------

enum End {
    /// 斷線或自己結束了
    Lost,
    Expired,
}

fn keep(inner: &Inner, how: &Launch, saved_vol: Option<u8>) {
    let mut fails = 0;
    // 這次換上了新版、這次為了過期抓過新版
    let (mut swapped, mut renewed) = (false, false);
    while !inner.stopped() {
        swapped |= how.home().is_some_and(|h| h.swap());
        inner.stage(SoloStage::Starting);
        let born = Instant::now();
        let vol = lock(&inner.st).volume.or(saved_vol);
        let end = session(inner, how, vol);
        *lock(&inner.out) = None;
        drop(lock(&inner.proc).take());
        inner.update(
            |st| {
                // 音量留著，重開時接著用
                *st = State { volume: st.volume, ..Default::default() };
                true
            },
            0,
        );
        inner.stage(SoloStage::Off);
        if inner.stopped() {
            return;
        }
        if born.elapsed() > STEADY {
            renewed = false;
        }
        if matches!(end, Ok(End::Expired)) {
            crate::warn!("Soloist 這個版本過期了");
            if !renewed && how.home().is_some_and(|h| solosetup::renew(h, &|| inner.stopped())) {
                renewed = true;
                continue;
            }
            if !inner.stopped() {
                inner.tell(tr("內建播放過期了，新版抓不到").into());
            }
            return;
        }
        if let Err(e) = end {
            crate::warn!("Soloist：{e}");
        }
        if born.elapsed() > STEADY {
            fails = 0;
        }
        fails += 1;
        if fails >= MAX_FAILS {
            if swapped && how.home().is_some_and(|h| h.back()) {
                crate::warn!("Soloist 新版起不來，換回舊的");
                (swapped, fails) = (false, 0);
                continue;
            }
            inner.tell(tr("Soloist 起不來，內建播放先停用").into());
            return;
        }
        inner.nap(Duration::from_secs(2 * fails as u64));
    }
}

/// 開一次、接上、讀到斷線為止
fn session(inner: &Inner, how: &Launch, vol: Option<u8>) -> io::Result<End> {
    let pid = match how {
        Launch::Program(h) => {
            let exe = h.exe().ok_or(io::ErrorKind::NotFound)?;
            let p = Proc::spawn(&exe, &h.dir, vol)?;
            let id = p.child.id();
            *lock(&inner.proc) = Some(p);
            id
        }
        #[cfg(test)]
        Launch::Port(_) => 0,
    };
    let port = || match how {
        Launch::Program(h) => std::fs::read_to_string(h.dir.join("data").join("ws.port")).ok()?.trim().parse().ok(),
        #[cfg(test)]
        Launch::Port(p) => Some(*p),
    };
    let until = Instant::now() + UP_WAIT;
    let mut rd = loop {
        if inner.stopped() {
            return Ok(End::Lost);
        }
        if let Some(code) = inner.exited() {
            return if code == EXIT_EXPIRED { Ok(End::Expired) } else { Err(io::Error::other(format!("自己結束了（{code}）"))) };
        }
        match port().map(connect) {
            Some(Ok(s)) => break s,
            Some(Err(e)) if Instant::now() > until => return Err(e),
            None if Instant::now() > until => return Err(io::Error::other("等不到連線埠")),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    *lock(&inner.out) = Some(rd.get_ref().try_clone()?);
    inner.update(
        |st| {
            st.up = true;
            true
        },
        pid,
    );
    // `Drop` 可能剛好在上面那行之前把連線收走
    if inner.stopped() {
        return Ok(End::Lost);
    }

    let up = Instant::now();
    let mut told = false;
    let (mut was_in, mut greeted) = (false, false);
    // 還沒登入時定時醒來看一下，登入之後就一直等到有訊息
    rd.get_ref().set_read_timeout(Some(PAIR_WAIT))?;
    let mut part: Vec<u8> = Vec::new();
    loop {
        let (fin, op, body) = match read_frame(&mut rd) {
            Ok(Some(f)) => f,
            Ok(None) => {
                if !told && up.elapsed() >= PAIR_WAIT && !lock(&inner.st).logged_in {
                    told = true;
                    if let Some(h) = how.home() {
                        h.set_paired(false);
                    }
                    // 精靈的第三步就在講這件事
                    if !lock(&inner.shared.solo).wizard {
                        inner.shared.toast(trf("內建播放還沒配對：到 Spotify 的裝置選單選 {0}", &[&DEVICE]));
                    }
                }
                continue;
            }
            Err(e) => {
                if inner.stopped() {
                    return Ok(End::Lost);
                }
                return match inner.exited_soon() {
                    Some(EXIT_EXPIRED) => Ok(End::Expired),
                    _ => Err(e),
                };
            }
        };
        match op {
            0..=2 => {
                part.extend_from_slice(&body);
                if part.len() > MAX_MSG {
                    return Err(io::Error::other("訊息太大"));
                }
                if !fin {
                    continue;
                }
                let msg: Value = serde_json::from_slice(&part).unwrap_or_default();
                part.clear();
                if msg["type"] == "error" {
                    let why = msg["message"].as_str().unwrap_or("");
                    crate::warn!("Soloist 回報錯誤：{why}");
                    let mut v = lock(&inner.shared.solo);
                    if v.wizard {
                        v.err = format!("Soloist：{why}");
                    }
                }
                inner.update(|st| st.take(&msg), pid);
                match msg["type"].as_str() {
                    Some("queue_changed") => inner.got_queue(&msg),
                    Some("playback_state") => inner.show_queue(),
                    _ => {}
                }
                let ok = lock(&inner.st).logged_in;
                if ok && !was_in {
                    rd.get_ref().set_read_timeout(None)?;
                    if let Some(h) = how.home() {
                        h.settle();
                    }
                }
                if ok != was_in || !greeted {
                    inner.stage(if ok { SoloStage::Ready } else { SoloStage::Waiting });
                }
                (was_in, greeted) = (ok, true);
            }
            8 => return Ok(End::Lost),
            9 => {
                inner.send(10, &body);
            }
            _ => {}
        }
    }
}

/// 開著的 Soloist。丟掉就關
struct Proc {
    child: Child,
    _job: Option<Job>,
}

impl Proc {
    fn spawn(exe: &Path, dir: &Path, vol: Option<u8>) -> io::Result<Self> {
        let data = dir.join("data");
        // 上次被強制結束會留下舊的埠號，不刪會去連不存在的那個
        let _ = std::fs::remove_file(data.join("ws.port"));
        let mut cmd = Command::new(exe);
        cmd.args(["-n", DEVICE, "-w", "127.0.0.1:0", "-z", CACHE_MB])
            .arg("-D")
            .arg(&data)
            .arg("-C")
            .arg(dir.join("cache"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(v) = vol {
            cmd.args(["-i", &v.min(100).to_string()]);
        }
        let child = cmd.spawn()?;
        // 放進工作物件：VitroDeck 不管怎麼結束（當掉、被強制關掉），系統都會一起收掉它
        let _job = Job::holding(HANDLE(child.as_raw_handle()));
        if _job.is_none() {
            crate::warn!("Soloist 綁不到 VitroDeck，不正常結束時可能會留在背景");
        }
        Ok(Self { child, _job })
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 工作物件：控點關掉時，裡面的程式全部結束
struct Job(HANDLE);

// SAFETY: 核心物件的控點，哪條執行緒用、關都可以
unsafe impl Send for Job {}

impl Job {
    fn holding(p: HANDLE) -> Option<Self> {
        // SAFETY: 結構照 API 規定的大小傳；失敗時 `Job` 被丟掉會關掉控點
        unsafe {
            let job = Job(CreateJobObjectW(None, None).ok()?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32).ok()?;
            AssignProcessToJobObject(job.0, p).ok()?;
            Some(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: 控點是自己開的，只關一次
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// ---------------------------- WebSocket ----------------------------
//
// 只連自己開的本機程式、只收發 JSON 文字，所以自己寫最小的一份，不為它多帶一個套件。

fn connect(port: u16) -> io::Result<BufReader<TcpStream>> {
    let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    s.set_nodelay(true)?;
    s.set_write_timeout(Some(Duration::from_secs(1)))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let key = base64::engine::general_purpose::STANDARD.encode(rand::random::<[u8; 16]>());
    write!(
        &s,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )?;
    let mut rd = BufReader::new(s);
    let mut line = String::new();
    rd.read_line(&mut line)?;
    if line.split(' ').nth(1) != Some("101") {
        return Err(io::Error::other("對方不是 WebSocket"));
    }
    loop {
        line.clear();
        if rd.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line.trim().is_empty() {
            return Ok(rd);
        }
    }
}

/// 用戶端送出的一框。規格要求用戶端一定要遮罩
fn frame(op: u8, body: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut f = Vec::with_capacity(body.len() + 14);
    f.push(0x80 | op);
    match body.len() {
        n @ 0..=125 => f.push(0x80 | n as u8),
        n @ 126..=0xffff => {
            f.push(0x80 | 126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(0x80 | 127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(&mask);
    f.extend(body.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
    f
}

/// 讀一框：（是不是最後一段, 種類, 內容）。`Ok(None)` = 等到逾時、一個位元組都還沒來
fn read_frame(rd: &mut BufReader<TcpStream>) -> io::Result<Option<(bool, u8, Vec<u8>)>> {
    match rd.fill_buf() {
        Ok([]) => return Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(_) => {}
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Ok(None),
        Err(e) => return Err(e),
    }
    let mut h = [0u8; 2];
    rd.read_exact(&mut h)?;
    let n = match h[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            rd.read_exact(&mut b)?;
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            rd.read_exact(&mut b)?;
            u64::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    if n > MAX_MSG {
        return Err(io::Error::other("訊息太大"));
    }
    let mut mask = [0u8; 4];
    if h[1] & 0x80 != 0 {
        rd.read_exact(&mut mask)?;
    }
    let mut body = vec![0u8; n];
    rd.read_exact(&mut body)?;
    for (b, m) in body.iter_mut().zip(mask.iter().cycle()) {
        *b ^= m;
    }
    Ok(Some((h[0] & 0x80 != 0, h[0] & 0x0f, body)))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;

    /// 假的 Soloist：接一條連線，照著送、記下收到的指令
    pub struct FakeSolo {
        pub port: u16,
        got: Arc<Mutex<Vec<Value>>>,
        out: Arc<Mutex<Option<TcpStream>>>,
    }

    impl FakeSolo {
        pub fn new(hello: Vec<Value>) -> Self {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let (got, out) = (Arc::<Mutex<Vec<Value>>>::default(), Arc::<Mutex<Option<TcpStream>>>::default());
            let (g, o) = (got.clone(), out.clone());
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let mut rd = BufReader::new(s.try_clone().unwrap());
                    let mut line = String::new();
                    while rd.read_line(&mut line).unwrap() > 0 && !line.ends_with("\r\n\r\n") {}
                    (&s).write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n").unwrap();
                    *lock(&o) = Some(s);
                    for m in &hello {
                        say(&o, m);
                    }
                    while let Ok(Some((_, op, body))) = read_frame(&mut rd) {
                        if op == 1 {
                            lock(&g).push(serde_json::from_slice(&body).unwrap());
                        }
                    }
                    // 對方斷了就跟著關，跟真的一樣
                    *lock(&o) = None;
                }
            });
            Self { port, got, out }
        }

        pub fn say(&self, m: Value) {
            say(&self.out, &m);
        }

        /// 收到的指令：（名字, 整則）
        pub fn got(&self) -> Vec<(String, Value)> {
            lock(&self.got).iter().map(|v| (v["command"].as_str().unwrap_or("").to_string(), v.clone())).collect()
        }

        pub fn names(&self) -> Vec<String> {
            self.got().into_iter().map(|x| x.0).collect()
        }

        /// 斷線，像程式當掉
        pub fn hang_up(&self) {
            let _ = lock(&self.out).as_ref().unwrap().shutdown(Shutdown::Both);
        }
    }

    /// 伺服器送的不遮罩。拆成兩段，順便驗分段
    fn say(o: &Mutex<Option<TcpStream>>, m: &Value) {
        let b = m.to_string().into_bytes();
        let (x, y) = b.split_at(b.len() / 2);
        let mut f = Vec::new();
        for (head, part) in [(0x01u8, x), (0x80, y)] {
            f.push(head);
            f.push(126);
            f.extend_from_slice(&(part.len() as u16).to_be_bytes());
            f.extend_from_slice(part);
        }
        lock(o).as_mut().unwrap().write_all(&f).unwrap();
    }

    pub fn auth(active: bool) -> Value {
        json!({ "type": "auth_state", "logged_in": true, "is_active": active, "device_name": "VitroDeck" })
    }

    pub fn playing(n: u32, status: &str, pos: i64) -> Value {
        json!({
            "type": "playback_state", "status": status, "is_active": true, "volume": 55,
            "options": { "shuffle": true, "repeat": "context" },
            "position": { "position_ms": pos, "timestamp_ms": (config::now_secs() * 1000.0) as i64, "speed": 1.0 },
            "item": { "uri": format!("spotify:track:{n}"), "entity_type": "track", "decorations": {
                "identity": { "name": format!("歌{n}") },
                "visual_identity": { "cover": [{ "url": "s", "size": "small" }, { "url": "L", "size": "large" }, { "url": "x", "size": "xlarge" }] },
                "parent": { "entity": { "uri": "spotify:album:a", "decorations": { "identity": { "name": "專輯" } } } },
                "creators": [
                    { "entity": { "decorations": { "identity": { "name": "甲" } } } },
                    { "entity": { "decorations": { "identity": { "name": "乙" } } } },
                ],
                "playback": { "duration_ms": 200_000 },
            } },
        })
    }

    pub fn open(f: &FakeSolo, dir: &Path, shared: Arc<Shared>, wake: Sender<Cmd>) -> Soloist {
        Soloist::open(Launch::Port(f.port), dir.join("soloist_volume.json"), shared, wake)
    }

    #[test]
    fn 狀態讀得出歌名封面與模式_鑰匙跟_smtc_一樣() {
        let mut st = State { up: true, ..Default::default() };
        assert!(st.take(&playing(1, "playing", 5000)));
        let it = st.item.clone().unwrap();
        assert_eq!((it.title.as_str(), it.artist.as_str(), it.album.as_str()), ("歌1", "甲, 乙", "專輯"));
        assert_eq!(it.id, track_key("甲", "歌1", "專輯"), "跟 SMTC 一樣只算第一位歌手");
        assert_eq!((it.art.as_str(), it.album_uri.as_str(), it.duration_ms), ("L", "spotify:album:a", 200_000));
        assert!(st.playing && st.shuffle && st.repeat == Repeat::Context && st.volume == Some(55));
        assert!((5000..5300).contains(&st.pos_now()));
        // 位置是一秒前的：補上這段時間
        let t = (config::now_secs() * 1000.0) as i64 - 1000;
        st.take(&json!({ "type": "position_sync", "position": { "position_ms": 60_000, "timestamp_ms": t, "speed": 1.0 } }));
        assert!((61_000..61_300).contains(&st.pos_now()), "{}", st.pos_now());
        // 暫停就停在原地，緩衝中算播放但不往前走
        st.take(&json!({ "type": "playback_changed", "status": "paused" }));
        assert!(!st.playing && st.pos_now() >= 61_000);
        st.take(&playing(2, "buffering", 0));
        std::thread::sleep(Duration::from_millis(30));
        assert!(st.playing && st.pos_now() == 0);
        // 沒有歌、不認得的訊息
        st.take(&json!({ "type": "playback_state", "status": "idle", "item": null }));
        assert!(st.item.is_none() && !st.playing);
        assert!(!st.take(&json!({ "type": "queue_changed" })) && !st.take(&Value::Null));
    }

    #[test]
    fn 媒體控制給正在播或上次停下來的那首_別的來源在播就收起來() {
        let f = FakeSolo::new(vec![auth(false)]);
        let (tx, rx) = std::sync::mpsc::channel();
        let s = open(&f, &std::env::temp_dir(), Arc::default(), tx);
        crate::fakeapi::wait("接上", || s.ready());
        assert!(s.show_for(None).is_none(), "還不知道是哪首");
        let mut idle = playing(1, "paused", 7000);
        idle["is_active"] = false.into();
        lock(&s.inner.st).take(&idle);
        let got = s.show_for(None).unwrap();
        assert!(got.title == "歌1" && !got.playing && got.pos_ms == 7000 && got.art == "L");
        lock(&s.inner.st).take(&playing(2, "playing", 0));
        let mut now = s.now().unwrap();
        assert!(s.show_for(Some(&now)).is_some_and(|g| g.playing && g.title == "歌2"));
        now.source = "smtc";
        assert!(s.show_for(Some(&now)).is_none(), "Spotify 開著就讓它自己登記的那份管");
        now.source = "web";
        assert!(s.show_for(Some(&now)).is_none(), "手機在播");
        now.playing = false;
        assert!(s.show_for(Some(&now)).is_some(), "手機停了就由這邊接");
        drop(rx);
    }

    #[test]
    fn 重複模式先關掉不要的那個() {
        assert_eq!(repeat_steps(Repeat::Track), [("set_repeat_context", false), ("set_repeat_track", true)]);
        assert_eq!(repeat_steps(Repeat::Context), [("set_repeat_track", false), ("set_repeat_context", true)]);
        assert_eq!(repeat_steps(Repeat::Off), [("set_repeat_track", false), ("set_repeat_context", false)]);
    }

    #[test]
    fn 三種長度的框都照規格() {
        assert_eq!(frame(1, b"Hi", [1, 2, 3, 4]), [0x81, 0x82, 1, 2, 3, 4, b'H' ^ 1, b'i' ^ 2]);
        assert_eq!(frame(1, &[0; 300], [0; 4])[..4], [0x81, 0xfe, 1, 44]);
        assert_eq!(frame(1, &vec![0; 70_000], [0; 4])[..10], [0x81, 0xff, 0, 0, 0, 0, 0, 1, 0x11, 0x70]);
    }

    #[test]
    fn 精靈看得到配對到哪一步() {
        let f = FakeSolo::new(vec![json!({ "type": "auth_state", "logged_in": false, "is_active": false })]);
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared: Arc<Shared> = Arc::default();
        let s = open(&f, &std::env::temp_dir(), shared.clone(), tx);
        let stage = || lock(&shared.solo).stage;
        crate::fakeapi::wait("等配對", || stage() == SoloStage::Waiting);
        lock(&shared.solo).wizard = true;
        f.say(json!({ "type": "error", "message": "bad key" }));
        crate::fakeapi::wait("講原因", || lock(&shared.solo).err.contains("bad key"));
        f.say(auth(false));
        crate::fakeapi::wait("配對好了", || stage() == SoloStage::Ready);
        drop(s);
        assert_eq!(stage(), SoloStage::Off);
    }
}
