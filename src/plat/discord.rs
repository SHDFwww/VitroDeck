//! Android 版不接 Discord 狀態：介面跟 `src/discord.rs` 一樣，什麼都不做。

#[allow(dead_code)]
pub struct Track<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub art: Option<&'a str>,
    pub art_pending: bool,
    pub playing: bool,
    pub pos_ms: i64,
    pub len_ms: i64,
    pub zh: crate::zh::Mode,
}

pub struct Presence;

impl Presence {
    pub fn start() -> Self {
        Presence
    }

    pub fn update(&mut self, _track: Option<Track>) {}
}
