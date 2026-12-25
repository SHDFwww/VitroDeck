//! Android 版的「現正播放」：介面跟 `src/smtc.rs` 一樣，資料來自 Spotify 的媒體工作階段
//! （`MainActivity.media*`，要有通知存取權）。
//!
//! 跟電腦版 SMTC 的差別：
//!   - 系統的媒體工作階段沒有隨機與重複播放的狀態，也設不了。這兩個交給 Web API 做，
//!     狀態記在這裡（[`seed`] 在第一次讀到本機播放時用 Web API 問一次，之後跟著自己按的）。
//!   - 沒有授權時 `read` 一律 `None`，播放執行緒自動退回 Web API。第一次開會帶使用者去授權頁。

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::droid;
pub use crate::media::{Repeat, Track, track_key};

pub fn init_apartment() {}

static SHUFFLE: AtomicBool = AtomicBool::new(false);
static REPEAT: AtomicU8 = AtomicU8::new(0);
static SEEDED: AtomicBool = AtomicBool::new(false);

fn repeat_of(v: u8) -> Repeat {
    match v {
        1 => Repeat::Track,
        2 => Repeat::Context,
        _ => Repeat::Off,
    }
}

fn repeat_id(r: Repeat) -> u8 {
    match r {
        Repeat::Off => 0,
        Repeat::Track => 1,
        Repeat::Context => 2,
    }
}

/// 隨機與重複的狀態還沒從 Web API 問過
pub fn needs_seed() -> bool {
    !SEEDED.load(Ordering::Relaxed)
}

/// 記下 Web API 回的隨機與重複狀態（`None`：問不到，也算問過，不重打）
pub fn seed(st: Option<(bool, Repeat)>) {
    if let Some((s, r)) = st {
        SHUFFLE.store(s, Ordering::Relaxed);
        REPEAT.store(repeat_id(r), Ordering::Relaxed);
    }
    SEEDED.store(true, Ordering::Relaxed);
}

pub struct Smtc {
    hint: String,
}

impl Smtc {
    pub fn new(app_hint: &str) -> anyhow::Result<Self> {
        // 沒授權：第一次（這個安裝）帶去設定頁。之後每次讀都會再看一次，授權後不用重開
        if !droid::media_allowed() {
            let mark = droid::data_dir().map(|d| d.join(".media_asked"));
            if let Some(m) = mark.filter(|m| !m.exists()) {
                let _ = std::fs::write(&m, b"");
                droid::media_ask();
            }
        }
        Ok(Self { hint: app_hint.to_lowercase() })
    }

    pub fn read(&self) -> Option<Track> {
        let raw = droid::media_read(&self.hint)?;
        let f: Vec<&str> = raw.split('\u{1f}').collect();
        if f.len() < 7 {
            return None;
        }
        let (title, artist, album) = (f[0].to_string(), f[1].to_string(), f[2].to_string());
        if title.is_empty() && artist.is_empty() {
            return None;
        }
        let num = |s: &str| s.parse::<i64>().unwrap_or(0);
        Some(Track {
            id: track_key(&artist, &title, &album),
            playing: f[3] == "1",
            progress_ms: num(f[4]).max(0),
            duration_ms: num(f[5]).max(0),
            shuffle: SHUFFLE.load(Ordering::Relaxed),
            repeat: repeat_of(REPEAT.load(Ordering::Relaxed)),
            track_number: num(f[6]) as i32,
            stamp: None,
            title,
            artist,
            album,
        })
    }

    pub fn thumbnail(&self) -> Option<Vec<u8>> {
        droid::media_art(&self.hint)
    }

    pub fn play(&self) -> bool {
        droid::media_cmd(&self.hint, 0, 0)
    }
    pub fn pause(&self) -> bool {
        droid::media_cmd(&self.hint, 1, 0)
    }
    pub fn next(&self) -> bool {
        droid::media_cmd(&self.hint, 2, 0)
    }
    pub fn previous(&self) -> bool {
        droid::media_cmd(&self.hint, 3, 0)
    }
    pub fn seek(&self, ms: i64) -> bool {
        droid::media_cmd(&self.hint, 4, ms)
    }
    /// 系統做不到：記下來，回 `false` 讓播放執行緒改走 Web API 真的去切
    pub fn set_shuffle(&self, on: bool) -> bool {
        SHUFFLE.store(on, Ordering::Relaxed);
        false
    }
    pub fn set_repeat(&self, mode: Repeat) -> bool {
        REPEAT.store(repeat_id(mode), Ordering::Relaxed);
        false
    }
}
