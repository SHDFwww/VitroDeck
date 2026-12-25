//! 現正播放的共用型別：電腦版的 SMTC（`smtc.rs`）與 Android 版的媒體通知（`plat/smtc.rs`）都回這些。

use md5::{Digest, Md5};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub progress_ms: i64,
    pub duration_ms: i64,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub track_number: i32,
    /// Spotify 給的原始時間軸：（Position 毫秒, LastUpdatedTime, 讀的當下），後兩個是 WinRT 時刻（100 ns）。
    /// 研究位置誤差用（`VITRO_ALIGN_REC`）
    pub stamp: Option<(i64, i64, i64)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Track,
    Context,
}

impl Repeat {
    pub fn as_str(self) -> &'static str {
        match self {
            Repeat::Off => "off",
            Repeat::Track => "track",
            Repeat::Context => "context",
        }
    }
}

/// 跨來源一致的曲目識別。SMTC 沒有平台 ID，而且歌詞快取的檔名不能直接用中文
/// （會被正規化成一堆底線而互相覆蓋），所以統一雜湊。
///
/// 演算法刻意跟 Python 版一模一樣（md5 的前 20 個十六進位字元），
/// 這樣兩邊可以共用同一份歌詞快取。
pub fn track_key(artist: &str, title: &str, album: &str) -> String {
    let raw = format!("{artist}|{title}|{album}").to_lowercase();
    let digest = Md5::digest(raw.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("k{}", &hex[..20])
}
