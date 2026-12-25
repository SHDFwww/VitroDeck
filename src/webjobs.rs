//! 會等網路的 Web API 工作：重抓收藏、展開曲目、裝置清單、音量、愛心、換歌補資料、搜尋專輯。
//!
//! 以前跟播放控制在同一條執行緒（`player.rs` 的 `run`）上輪流跑，網路慢的時候按暫停要等它們跑完。
//! 這裡照送來的順序一件一件做，結果寫進 [`Shared`]，或送回 poller（專輯比對的資料只有它在用）。
//! 播放控制、切換裝置、登入留在 poller：要跟 SMTC 排在一起才不會亂了先後。
//!
//! 登出之後才回來的結果不能用，「中斷連結」刪掉的檔案更不能被寫回來。所以每件工作都帶著
//! 送出當時的 [`Spotify::session`]，寫出去之前握著 `gate` 再對一次；登出也要先拿到 `gate`。

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::albums::Search;
use crate::config::{self, Paths};
use crate::i18n::{tr, trf};
use crate::player::{Cmd, NowPlaying, Queue, Shared, Source, TrackMeta, Tracks, Volume};
use crate::spotify::{Album, ApiError, Spotify, is_liked_songs};
use crate::sync::lock;

/// 展開過的曲目在磁碟上的有效期。清單的首數變了就算過期，不用等到期。
const TRACKS_TTL_PLAYLIST: f64 = 7.0 * 86400.0;
const TRACKS_TTL_ALBUM: f64 = 60.0 * 86400.0;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct CachedTracks {
    updated_at: f64,
    /// 抓的當下清單宣稱的首數；之後收藏清單重抓發現首數不同就當過期
    total: u32,
    tracks: Vec<Album>,
}

#[allow(clippy::large_enum_variant)]
pub enum Task {
    /// 重抓收藏。`quiet` 不說話、內容一樣就當沒事；`probe` 上次讀不到的清單再試一次
    Refresh { quiet: bool, probe: bool },
    /// 這張的曲目變了，快取丟掉
    Forget(String),
    Queue,
    Tracks(Album),
    Devices,
    SetVolume(u8),
    SyncVolume,
    SetLiked { uri: String, on: bool },
    /// 換歌時補曲目 URI、愛心、音量
    Meta(NowPlaying),
    Search(Search),
}

/// poller 手上的這一頭。丟掉它，工作執行緒做完手上那件就結束
pub struct Jobs {
    tx: Sender<(u64, Task)>,
    sp: Spotify,
    gate: Arc<Mutex<()>>,
}

impl Jobs {
    pub fn spawn(sp: Spotify, paths: Paths, shared: Arc<Shared>, back: Sender<Cmd>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let gate = Arc::new(Mutex::new(()));
        let w = Worker {
            tracks: config::read_json(&paths.tracks),
            tracks_of: sp.session(),
            sp: sp.clone(),
            paths,
            shared,
            back,
            gate: gate.clone(),
        };
        std::thread::Builder::new()
            .name("webjobs".into())
            .spawn(move || w.run(rx))
            .expect("Web API 執行緒開不起來");
        Self { tx, sp, gate }
    }

    pub fn send(&self, t: Task) {
        let _ = self.tx.send((self.sp.session(), t));
    }

    /// 登出。握著回傳的鎖時，工作執行緒寫不了任何東西；放掉之後，登出前送的工作也都不會再寫
    pub fn logout(&self) -> MutexGuard<'_, ()> {
        let g = lock(&self.gate);
        self.sp.logout();
        g
    }
}

struct Worker {
    sp: Spotify,
    paths: Paths,
    shared: Arc<Shared>,
    back: Sender<Cmd>,
    gate: Arc<Mutex<()>>,
    tracks: HashMap<String, CachedTracks>,
    /// `tracks` 是哪個工作階段讀的。登出過就重讀檔案（中斷連結會把檔案刪掉）
    tracks_of: u64,
}

impl Worker {
    fn run(mut self, rx: Receiver<(u64, Task)>) {
        while let Ok((session, task)) = rx.recv() {
            match task {
                Task::Refresh { quiet, probe } => self.refresh(session, quiet, probe),
                Task::Forget(uri) => self.forget(|u| u == uri),
                Task::Queue => {
                    let (now, next) = self.sp.queue().unwrap_or_default();
                    if let Some(_g) = self.publish(session) {
                        // 分不出哪些是手動加入的
                        self.shared.set_queue(Queue { now, next: next.into_iter().map(|t| (Source::Context, t, String::new())).collect() });
                    }
                }
                Task::Tracks(src) => {
                    let res = self.load_tracks(session, &src).map_err(|e| tracks_error(&e));
                    // 登出了也要回一聲，不然畫面端會一直當作還在抓，再也展不開別張
                    *lock(&self.shared.tracks) = Some(Tracks { src: src.uri, res });
                    self.shared.tracks_rev.fetch_add(1, Ordering::Relaxed);
                }
                Task::Devices => {
                    let got = self.sp.devices().map_err(|e| e.to_string());
                    *lock(&self.shared.devices) = Some(got);
                }
                Task::SetVolume(v) => self.set_volume(v),
                Task::SyncVolume => self.sync_volume(),
                Task::SetLiked { uri, on } => self.set_liked(session, &uri, on),
                Task::Meta(t) => self.track_meta(session, &t),
                Task::Search(s) => {
                    // 排隊的時候已經換到別張專輯了就不查，省一次配額
                    let still = lock(&self.shared.now).as_ref().is_some_and(|n| n.album == s.album);
                    let res = still.then(|| s.run(&self.sp));
                    let _ = self.back.send(Cmd::AlbumFound { session, key: s.key, res });
                }
            }
        }
    }

    /// 要寫檔或寫 `Shared` 之前拿。`None` = 這件工作送出之後登出過，結果不能用
    fn publish(&self, session: u64) -> Option<MutexGuard<'_, ()>> {
        let g = lock(&self.gate);
        (self.sp.session() == session).then_some(g)
    }

    /// 重抓收藏清單，寫檔，然後**通知畫面端**。
    ///
    /// 少了最後那一步，抓回來的東西要等下次開程式才看得到 —— 這種「做了
    /// 但看起來沒做」最容易被當成沒反應而重按好幾次。
    fn refresh(&self, session: u64, quiet: bool, probe: bool) {
        let (sp, paths, shared) = (&self.sp, &self.paths, &self.shared);
        let list = match sp.fetch_all_albums(|_, _| {}) {
            Ok(list) => list,
            Err(_) if quiet => return,
            Err(e) => {
                let Some(_g) = self.publish(session) else { return };
                *lock(&shared.login_msg) = trf("收藏清單抓不到：{0}", &[&e]);
                shared.toast(trf("收藏清單抓不到：{0}", &[&e]));
                return;
            }
        };
        let n = list.len();
        let mut same = quiet;
        {
            let Some(_g) = self.publish(session) else { return };
            same = same && config::read_json::<Vec<Album>>(&paths.albums) == list;
            let _ = config::write_json(&paths.albums, &list);
            // 專輯比對只看收藏的專輯，播放清單不算
            let _ = self.back.send(Cmd::Library { session, list });
        }
        let had: Vec<Album> = config::read_json(&paths.playlists);
        // 播放清單抓不到（缺 scope、被限流）就維持舊的那份，
        // 專輯照常 —— 一邊壞掉不該拖垮另一邊
        let lists = if sp.missing_scopes().iter().any(|s| s.starts_with("playlist-")) {
            Err(tr("需要重新授權才讀得到").to_string())
        } else {
            let known = had.iter().filter(|a| a.own || !probe).map(|a| (a.id.clone(), a.own)).collect();
            let get = || {
                let me = sp.me()?.0;
                let mut pl = sp.fetch_all_playlists(&me, &known)?;
                if crate::hub::on()
                    && let Some(a) = liked_songs(sp, &me)?
                {
                    pl.insert(0, a);
                }
                Ok(pl)
            };
            get().map_err(|e: ApiError| e.to_string())
        };
        let Some(_g) = self.publish(session) else { return };
        let msg = match lists {
            Ok(pl) => {
                same = same && had == pl;
                let _ = config::write_json(&paths.playlists, &pl);
                trf("{0} 張專輯、{1} 個播放清單", &[&n, &pl.len()])
            }
            Err(e) => trf("{0} 張專輯（播放清單{1}）", &[&n, &e]),
        };
        if quiet {
            if !same {
                shared.albums_rev.fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
        shared.albums_rev.fetch_add(1, Ordering::Relaxed);
        *lock(&shared.login_msg) = trf("已登入 · {0}", &[&msg]);
        shared.toast(trf("已更新：{0}", &[&msg]));
    }

    /// 丟掉這幾張抓過的曲目
    fn forget(&mut self, which: impl Fn(&str) -> bool) {
        let n = self.tracks.len();
        self.tracks.retain(|u, _| !which(u));
        if self.tracks.len() != n && self.tracks_of == self.sp.session() {
            let _g = lock(&self.gate);
            let _ = config::write_json(&self.paths.tracks, &self.tracks);
        }
    }

    fn load_tracks(&mut self, session: u64, src: &Album) -> Result<Vec<Album>, ApiError> {
        if self.sp.session() != session {
            return Err(ApiError::NotAuthed);
        }
        if self.tracks_of != session {
            self.tracks = config::read_json(&self.paths.tracks);
            self.tracks_of = session;
        }
        let ttl = if src.is_playlist() { TRACKS_TTL_PLAYLIST } else { TRACKS_TTL_ALBUM };
        if let Some(c) = self.tracks.get(&src.uri).filter(|c| {
            !c.tracks.is_empty() && c.total == src.tracks && config::now_secs() - c.updated_at < ttl
        }) {
            return Ok(c.tracks.clone());
        }
        let id = src.uri.rsplit(':').next().unwrap_or("");
        let v = if src.is_liked_songs() { self.sp.fetch_liked_tracks() } else if src.is_playlist() { self.sp.fetch_playlist_tracks(id) } else { self.sp.fetch_album_tracks(id) }?;
        // 不走 `publish`：它借整個 `self`，這裡還要改 `tracks`
        let _g = lock(&self.gate);
        if self.sp.session() != session {
            return Err(ApiError::NotAuthed);
        }
        if !v.is_empty() {
            self.tracks.insert(
                src.uri.clone(),
                CachedTracks { updated_at: config::now_secs(), total: src.tracks, tracks: v.clone() },
            );
            let _ = config::write_json(&self.paths.tracks, &self.tracks);
        }
        Ok(v)
    }

    fn set_volume(&self, v: u8) {
        let shared = &self.shared;
        match self.sp.set_volume(v) {
            Ok(()) => {}
            Err(ApiError::Status(403)) => {
                lock(&shared.volume).supported = false;
                shared.volume_rev.fetch_add(1, Ordering::Relaxed);
                shared.toast(tr("這個裝置不允許遠端調整音量"));
            }
            Err(ApiError::Status(404)) => shared.toast(tr("找不到播放裝置")),
            Err(ApiError::RateLimited { .. }) => shared.toast(tr("Spotify 請求配額用完了，暫時無法調整音量")),
            Err(e) => shared.toast(trf("調整音量失敗：{0}", &[&e])),
        }
    }

    fn sync_volume(&self) {
        let was = lock(&self.shared.volume).vol;
        if let Ok(Some((vol, ok))) = self.sp.volume() {
            let mut g = lock(&self.shared.volume);
            // 問的這段時間使用者自己調過就不蓋，回來的是調之前的值
            if g.vol == was {
                *g = Volume { vol, supported: ok };
                self.shared.volume_rev.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn set_liked(&mut self, session: u64, uri: &str, on: bool) {
        // 登出又登入別的帳號：不能收藏到那邊去
        let res = if self.sp.session() == session { self.sp.set_liked(uri, on) } else { Err(ApiError::NotAuthed) };
        if res.is_ok() {
            self.forget(is_liked_songs);
        }
        let shared = &self.shared;
        {
            let mut m = lock(&shared.meta);
            if m.uri == uri {
                // 畫面端是先改了再送的，失敗要改回去
                m.liked = Some(if res.is_ok() { on } else { !on });
            }
        }
        match res {
            Ok(()) => shared.toast(if on { tr("已加入收藏") } else { tr("已從收藏移除") }),
            Err(ApiError::RateLimited { .. }) => shared.toast(tr("Spotify 請求配額用完了，暫時無法收藏")),
            Err(ApiError::Status(403)) => shared.toast(tr("Spotify 拒絕了收藏操作")),
            Err(e) => shared.toast(trf("收藏失敗：{0}", &[&e])),
        }
    }

    /// 換歌時補一次曲目 URI、是否已收藏、Spotify 自己的音量（Python 版的 `_track_meta`）。
    /// 送來之前 poller 已經把 `Shared::meta` 換成這首的空白資料。
    ///
    /// SMTC 不給任何 Spotify ID，也沒有 Spotify 的音量，所以 SMTC 來源時
    /// 多問一次 `/me/player`（每首歌一次）。拿到的曲目要跟 SMTC 那首對得上
    /// 才算數 —— 遠端裝置在播別的、或剛好換歌的時間差，都會讓愛心掛到別首。
    fn track_meta(&self, session: u64, t: &NowPlaying) {
        // 排隊的時候已經換歌了：那首會自己再送一件
        if lock(&self.shared.now).as_ref().is_none_or(|n| n.id != t.id) {
            return;
        }
        let mut uri = t.track_uri.clone();
        let mut art = String::new();
        let mut vol = Volume { vol: t.volume, supported: t.supports_volume };
        if uri.is_empty()
            && let Ok(Some(st)) = self.sp.get("/me/player", &[]) {
                let it = &st["item"];
                if !it.is_null()
                    && crate::albums::norm_name(it["name"].as_str().unwrap_or(""))
                        == crate::albums::norm_name(&t.title)
                {
                    uri = it["uri"].as_str().unwrap_or("").to_string();
                    // 大到小排，第一張通常是 640px
                    art = it["album"]["images"][0]["url"].as_str().unwrap_or("").to_string();
                    vol = Volume {
                        vol: st["device"]["volume_percent"].as_u64().map(|v| v.min(100) as u8),
                        supported: st["device"]["supports_volume"].as_bool().unwrap_or(true),
                    };
                }
            }
        let liked = if uri.starts_with("spotify:track:") { self.sp.liked(&uri).ok() } else { None };
        let fresh = self.publish(session);
        {
            let mut m = lock(&self.shared.meta);
            if m.id != t.id {
                return;
            }
            *m = if fresh.is_some() {
                TrackMeta { id: t.id.clone(), uri, liked, art: Some(art) }
            } else {
                // 登出了：當作問過但沒有，Discord 那邊才不會一直等封面
                TrackMeta { id: t.id.clone(), art: Some(String::new()), ..Default::default() }
            };
        }
        if fresh.is_some() && (vol.vol.is_some() || !vol.supported) {
            *lock(&self.shared.volume) = vol;
            self.shared.volume_rev.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// 「已按讚的歌曲」當成一張清單放進收藏，封面用最近那首的。一首都沒有就不放
fn liked_songs(sp: &Spotify, me: &str) -> Result<Option<Album>, ApiError> {
    let p = sp.liked_tracks(0, 0)?;
    Ok(p.items.first().map(|t| Album {
        id: "liked".into(),
        uri: format!("spotify:user:{me}:collection"),
        art: t.art.clone(),
        art_sm: t.art_sm.clone(),
        tracks: p.total,
        kind: "playlist".into(),
        order: Some(0),
        own: true,
        ..Default::default()
    }))
}

/// 展開失敗的原因，翻成使用者看得懂的話（web 版的 `DRILL_ERR`）。
fn tracks_error(e: &ApiError) -> String {
    match e {
        ApiError::NotReadable | ApiError::Status(403) | ApiError::Status(404) => {
            tr("Spotify 不開放讀取這個播放清單的內容").into()
        }
        ApiError::RateLimited { .. } => tr("Spotify 請求配額用完了，暫時讀不到曲目").into(),
        ApiError::NotAuthed => tr("需要重新授權才能讀取曲目").into(),
        e => trf("讀取失敗：{0}", &[&e]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakeapi::{Fake, ok, status, wait};
    use crate::player::Art;
    use serde_json::json;

    fn song(id: &str) -> NowPlaying {
        NowPlaying {
            playing: true,
            id: id.into(),
            title: "歌".into(),
            artist: String::new(),
            album: "A".into(),
            album_uri: String::new(),
            art: Art::SmtcThumb,
            duration_ms: 0,
            progress_ms: 0,
            device: String::new(),
            shuffle: false,
            repeat: crate::smtc::Repeat::Off,
            smtc_stamp: None,
            at: std::time::Instant::now(),
            source: "smtc",
            track_uri: String::new(),
            volume: None,
            supports_volume: true,
        }
    }

    fn jobs(f: &Fake) -> (Jobs, Arc<Shared>, Receiver<Cmd>) {
        let shared = Arc::new(Shared::default());
        let (back, rx) = std::sync::mpsc::channel();
        (Jobs::spawn(f.spotify(3600.0), f.paths.clone(), shared.clone(), back), shared, rx)
    }

    #[test]
    fn 換歌補資料_已經換走的那首不問() {
        let f = Fake::new(|w, _| match w {
            "GET /me/player" => ok(json!({
                "item": { "name": "歌", "uri": "spotify:track:t", "album": { "images": [{ "url": "art" }] } },
                "device": { "volume_percent": 30, "supports_volume": true }
            })),
            "GET /me/library/contains" => ok(json!([true])),
            _ => status(204),
        });
        let (j, sh, _rx) = jobs(&f);
        *lock(&sh.now) = Some(song("新"));
        *lock(&sh.meta) = TrackMeta { id: "新".into(), ..Default::default() };
        j.send(Task::Meta(song("舊")));
        j.send(Task::Meta(song("新")));
        wait("愛心", || lock(&sh.meta).liked == Some(true));
        assert_eq!(f.reqs("GET /me/player").len(), 1);
        assert_eq!(lock(&sh.meta).art.as_deref(), Some("art"));
        wait("音量", || lock(&sh.volume).vol == Some(30));
    }

    #[test]
    fn 登出前送的愛心不會收藏到新帳號() {
        let f = Fake::new(|_, _| status(204).after(150));
        let (j, sh, _rx) = jobs(&f);
        *lock(&sh.meta) = TrackMeta { uri: "u".into(), liked: Some(true), ..Default::default() };
        j.send(Task::Devices);
        j.send(Task::SetLiked { uri: "u".into(), on: true });
        drop(j.logout());
        wait("愛心改回去", || lock(&sh.meta).liked == Some(false));
        assert!(f.reqs("PUT /me/library").is_empty());
    }

    #[test]
    fn 專輯搜尋的結果送回_poller() {
        let f = Fake::new(|w, _| match w {
            "GET /search" => ok(json!({ "albums": { "items": [{ "name": "A", "uri": "u", "images": [{ "url": "a" }] }] } })),
            _ => status(204),
        });
        let (j, sh, rx) = jobs(&f);
        let ask = |al: &str| Search { key: al.into(), album: al.into(), artist: "甲".into() };
        *lock(&sh.now) = Some(song("x"));
        j.send(Task::Search(ask("別張")));
        j.send(Task::Search(ask("A")));
        let t = std::time::Duration::from_secs(5);
        assert!(matches!(rx.recv_timeout(t), Ok(Cmd::AlbumFound { res: None, .. })));
        let Ok(Cmd::AlbumFound { res: Some(Ok(Some(r))), .. }) = rx.recv_timeout(t) else { panic!("沒有結果") };
        assert_eq!((r.uri.as_str(), r.art.as_str()), ("u", "a"));
        assert_eq!(f.reqs("GET /search").len(), 1);
    }

    #[test]
    fn 安靜更新_內容一樣就不吵_知道讀得到的不重問() {
        let f = Fake::new(|w, _| match w {
            "GET /me/albums" => ok(json!({ "items": [{ "album": { "id": "a", "uri": "spotify:album:a", "name": "A" } }], "total": 1 })),
            "GET /me" => ok(json!({ "id": "me" })),
            "GET /me/playlists" => ok(json!({ "items": [
                { "id": "mine", "uri": "spotify:playlist:mine", "owner": { "id": "me" } },
                { "id": "open", "uri": "spotify:playlist:open", "owner": { "id": "x" } },
                { "id": "shut", "uri": "spotify:playlist:shut", "owner": { "id": "x" } }
            ], "total": 3 })),
            "GET /playlists/open/items" => ok(json!({ "items": [] })),
            _ => status(403),
        });
        let (j, sh, _rx) = jobs(&f);
        let rev = || sh.albums_rev.load(Ordering::Relaxed);
        j.send(Task::Refresh { quiet: true, probe: true });
        wait("第一次有變", || rev() == 1);
        assert!(lock(&sh.toast).is_none());
        j.send(Task::Refresh { quiet: true, probe: false });
        j.send(Task::Refresh { quiet: true, probe: true });
        wait("三次都抓完", || f.reqs("GET /playlists/shut/items").len() == 2);
        assert_eq!(f.reqs("GET /playlists/open/items").len(), 1);
        j.send(Task::Refresh { quiet: false, probe: false });
        wait("自己按的照樣說一聲", || rev() == 2 && lock(&sh.toast).is_some());
        let pl: Vec<Album> = config::read_json(&f.paths.playlists);
        assert_eq!(pl.iter().map(|a| (a.own, a.edit)).collect::<Vec<_>>(), [(true, true), (true, false), (false, false)]);
    }

    #[test]
    fn 清單改過就重抓曲目() {
        let f = Fake::new(|_, _| ok(json!({ "items": [{ "item": { "id": "t", "uri": "spotify:track:t", "name": "T" } }], "total": 1 })));
        let (j, sh, _rx) = jobs(&f);
        let pl = Album { uri: "spotify:playlist:p".into(), kind: "playlist".into(), tracks: 1, ..Default::default() };
        for _ in 0..2 {
            j.send(Task::Tracks(pl.clone()));
        }
        j.send(Task::Forget(pl.uri.clone()));
        j.send(Task::Tracks(pl.clone()));
        wait("三次", || sh.tracks_rev.load(Ordering::Relaxed) == 3);
        assert_eq!(f.reqs("GET /playlists/p/items").len(), 2);
    }
}
