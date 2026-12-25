//! 瀏覽 Spotify 曲庫與改清單的 Web API（瀏覽面板 `hub.rs` 用）：搜尋、歌手、最近播放、最常聽、
//! 收藏、待播清單、清單的新增與編輯。
//!
//! 個人用的 app 有配額（公開文件沒寫多少），所以都是一頁一頁拿，捲到了才拿下一頁。

use reqwest::Method;
use serde_json::{Value, json};

use crate::spotify::{Album, ApiError, Spotify, images, str_of, track_of};

/// 一頁
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub items: Vec<Album>,
    pub total: u32,
    /// 下一頁從第幾筆開始。`None` = 到底了
    pub next: Option<u32>,
}

/// 搜尋分四種
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Track,
    Album,
    Artist,
    Playlist,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Track, Kind::Album, Kind::Artist, Kind::Playlist];

    fn key(self) -> &'static str {
        match self {
            Kind::Track => "track",
            Kind::Album => "album",
            Kind::Artist => "artist",
            Kind::Playlist => "playlist",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    /// 四種各一頁，順序照 [`Kind::ALL`]。沒問的那種是空的
    pub pages: [Page; 4],
    /// Spotify 覺得最像的那一個
    pub best: Option<Album>,
}

/// 搜尋與歌手的專輯一次最多給 10 筆（2026-02 起）
const SMALL: u32 = 10;

fn names(v: &Value) -> String {
    v.as_array().into_iter().flatten().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", ")
}

pub(crate) fn album_of(a: &Value) -> Album {
    let (art, art_sm) = images(&a["images"]);
    Album {
        id: str_of(&a["id"]),
        uri: str_of(&a["uri"]),
        name: str_of(&a["name"]),
        artist: names(&a["artists"]),
        artist_id: str_of(&a["artists"][0]["id"]),
        year: a["release_date"].as_str().unwrap_or_default().chars().take(4).collect(),
        art,
        art_sm,
        tracks: a["total_tracks"].as_u64().unwrap_or(0) as u32,
        kind: "album".into(),
        ..Default::default()
    }
}

fn artist_of(a: &Value) -> Album {
    let (art, art_sm) = images(&a["images"]);
    Album { id: str_of(&a["id"]), uri: str_of(&a["uri"]), name: str_of(&a["name"]), art, art_sm, kind: "artist".into(), ..Default::default() }
}

/// `me` 是自己的 id，用來看是不是自己的清單
pub(crate) fn playlist_of(pl: &Value, me: &str) -> Album {
    let owner = &pl["owner"];
    let owner_id = owner["id"].as_str().unwrap_or("");
    let (art, art_sm) = images(&pl["images"]);
    let edit = (!me.is_empty() && owner_id == me) || pl["collaborative"].as_bool().unwrap_or(false);
    Album {
        id: str_of(&pl["id"]),
        uri: str_of(&pl["uri"]),
        name: str_of(&pl["name"]),
        artist: owner["display_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(owner_id).to_string(),
        art,
        art_sm,
        // 新欄位是 items，舊的叫 tracks；別人的清單兩個都可能沒有
        tracks: pl["items"]["total"].as_u64().or_else(|| pl["tracks"]["total"].as_u64()).unwrap_or(0) as u32,
        kind: "playlist".into(),
        edit,
        own: edit,
        ..Default::default()
    }
}

/// 帶專輯與封面的完整曲目。`pos` 是在原清單裡的位置
pub(crate) fn song_of(t: &Value, pos: usize) -> Album {
    let al = &t["album"];
    let (art, art_sm) = images(&al["images"]);
    Album {
        album: str_of(&al["name"]),
        album_uri: str_of(&al["uri"]),
        art,
        art_sm,
        is_local: t["is_local"].as_bool().unwrap_or(false),
        ..track_of(t, pos, pos)
    }
}

/// 拆一頁。`f` 把每一筆換成要的樣子，不要的（null、單集）回 `None`；位置照算
fn page_of(v: &Value, offset: u32, f: impl Fn(&Value, usize) -> Option<Album>) -> Page {
    let raw = v["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let total = v["total"].as_u64().unwrap_or(0) as u32;
    let end = offset + raw.len() as u32;
    Page {
        items: raw.iter().enumerate().filter(|(_, x)| !x.is_null()).filter_map(|(k, x)| f(x, offset as usize + k)).collect(),
        total,
        next: (!raw.is_empty() && end < total).then_some(end),
    }
}

/// 一頁一頁拿到底，或到了 `max` 首。`f` 收（第幾筆開始, 已經拿到幾首）
pub(crate) fn all_pages(max: usize, f: impl Fn(u32, usize) -> Result<Page, ApiError>) -> Result<Vec<Album>, ApiError> {
    let mut out = Vec::new();
    let mut at = Some(0);
    while let Some(o) = at.filter(|_| out.len() < max) {
        let p = f(o, out.len())?;
        out.extend(p.items);
        at = p.next;
    }
    Ok(out)
}

/// 清單、收藏的一筆：曲目包在 item（舊名 track）裡。單集之類的不要
fn wrapped(it: &Value, pos: usize) -> Option<Album> {
    let t = if it["item"].is_object() { &it["item"] } else { &it["track"] };
    (t.is_object() && t["type"].as_str().unwrap_or("track") == "track").then(|| song_of(t, pos))
}

/// 曲目的 id 帶序號（同一首可能出現兩次）。`had` 是前面幾頁已經有幾首
fn number(mut p: Page, had: usize) -> Page {
    for (i, t) in p.items.iter_mut().enumerate() {
        t.id = format!("t{}:{}", had + i, if t.track_id.is_empty() { &t.uri } else { &t.track_id });
    }
    p
}

fn lim(n: u32, offset: u32) -> [(&'static str, String); 2] {
    [("limit", n.to_string()), ("offset", offset.to_string())]
}

impl Spotify {
    pub fn me(&self) -> Result<(String, String), ApiError> {
        let v = self.get("/me", &[])?.unwrap_or_default();
        let id = str_of(&v["id"]);
        let name = v["display_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&id).to_string();
        Ok((id, name))
    }

    /// 找整個 Spotify。一次問多種只算一個請求
    pub fn search(&self, q: &str, kinds: &[Kind], offset: u32, me: &str) -> Result<Found, ApiError> {
        let types = kinds.iter().map(|k| k.key()).collect::<Vec<_>>().join(",");
        let mut query = vec![("q", q.to_string()), ("type", types)];
        query.extend(lim(SMALL, offset));
        if offset == 0 && kinds.len() > 1 {
            query.push(("best_match", "true".into()));
        }
        let v = self.get("/search", &query)?.unwrap_or_default();
        let any = |x: &Value, k: Kind, pos: usize| match k {
            Kind::Track => song_of(x, pos),
            Kind::Album => album_of(x),
            Kind::Artist => artist_of(x),
            Kind::Playlist => playlist_of(x, me),
        };
        let pages = Kind::ALL.map(|k| page_of(&v[format!("{}s", k.key())], offset, |x, pos| Some(any(x, k, pos))));
        let b = &v["best_match"]["items"][0];
        let best = Kind::ALL.into_iter().find(|k| b["type"] == k.key()).map(|k| any(b, k, 0));
        Ok(Found { pages, best })
    }

    pub fn artist(&self, id: &str) -> Result<Album, ApiError> {
        Ok(artist_of(&self.get(&format!("/artists/{id}"), &[])?.unwrap_or_default()))
    }

    pub fn track(&self, id: &str) -> Result<Album, ApiError> {
        Ok(song_of(&self.get(&format!("/tracks/{id}"), &[])?.unwrap_or_default(), 0))
    }

    pub fn album(&self, id: &str) -> Result<Album, ApiError> {
        Ok(album_of(&self.get(&format!("/albums/{id}"), &[])?.unwrap_or_default()))
    }

    /// 歌手的專輯、單曲與合輯（不含只是客串的）
    pub fn artist_albums(&self, id: &str, offset: u32) -> Result<Page, ApiError> {
        let mut q = vec![("include_groups", "album,single,compilation".to_string())];
        q.extend(lim(SMALL, offset));
        let v = self.get(&format!("/artists/{id}/albums"), &q)?.unwrap_or_default();
        Ok(page_of(&v, offset, |x, _| Some(album_of(x))))
    }

    /// 專輯的曲目。不帶封面與專輯名，呼叫端用專輯那張補
    pub fn album_tracks(&self, id: &str, offset: u32, had: usize) -> Result<Page, ApiError> {
        let v = self.get(&format!("/albums/{id}/tracks"), &lim(50, offset))?.unwrap_or_default();
        Ok(number(page_of(&v, offset, |x, pos| Some(track_of(x, pos, pos))), had))
    }

    /// 清單的曲目。2026-02 起端點改名 `/items`；還沒換過去的帳號退回舊的 `/tracks`
    pub fn playlist_tracks(&self, id: &str, offset: u32, had: usize) -> Result<Page, ApiError> {
        let mut q = lim(100, offset).to_vec();
        q.push(("additional_types", "track".into()));
        let v = match self.get(&format!("/playlists/{id}/items"), &q) {
            Err(ApiError::Status(404)) => self.get(&format!("/playlists/{id}/tracks"), &q)?,
            other => other?,
        }
        .unwrap_or_default();
        if !v["items"].is_array() {
            return Err(ApiError::NotReadable);
        }
        Ok(number(page_of(&v, offset, wrapped), had))
    }

    /// 已按讚的歌曲，新的在前
    pub fn liked_tracks(&self, offset: u32, had: usize) -> Result<Page, ApiError> {
        let v = self.get("/me/tracks", &lim(50, offset))?.unwrap_or_default();
        Ok(number(page_of(&v, offset, wrapped), had))
    }

    /// 最近播放的歌。同一首只留最近那次
    pub fn recent(&self) -> Result<Page, ApiError> {
        let v = self.get("/me/player/recently-played", &[("limit", "50".into())])?.unwrap_or_default();
        let mut p = page_of(&v, 0, wrapped);
        let mut seen = std::collections::HashSet::new();
        p.items.retain(|t| seen.insert(t.uri.clone()));
        p.next = None;
        Ok(p)
    }

    pub fn top_tracks(&self, offset: u32) -> Result<Page, ApiError> {
        let v = self.get("/me/top/tracks", &lim(50, offset))?.unwrap_or_default();
        Ok(page_of(&v, offset, |x, pos| Some(song_of(x, pos))))
    }

    pub fn top_artists(&self, offset: u32) -> Result<Page, ApiError> {
        let v = self.get("/me/top/artists", &lim(50, offset))?.unwrap_or_default();
        Ok(page_of(&v, offset, |x, _| Some(artist_of(x))))
    }

    /// 這些東西收藏了沒。一次最多 40 個
    pub fn saved(&self, uris: &[String]) -> Result<Vec<bool>, ApiError> {
        let v = self.get("/me/library/contains", &[("uris", uris.join(","))])?.unwrap_or_default();
        Ok(v.as_array().into_iter().flatten().map(|b| b.as_bool().unwrap_or(false)).collect())
    }

    /// 接下來要播的，最多二十首。別的裝置在播時用；內建播放直接問 Soloist
    pub fn queue(&self) -> Result<(Option<Album>, Vec<Album>), ApiError> {
        let v = self.get("/me/player/queue", &[])?.unwrap_or_default();
        let song = |t: &Value, i: usize| (t["type"] == "track").then(|| song_of(t, i));
        let next = v["queue"].as_array().into_iter().flatten().enumerate().filter_map(|(i, t)| song(t, i)).collect();
        Ok((song(&v["currently_playing"], 0), next))
    }

    pub fn enqueue(&self, uri: &str) -> Result<(), ApiError> {
        self.api(Method::POST, "/me/player/queue", &[("uri", uri.to_string())], None).map(|_| ())
    }

    /// 播「已按讚的歌曲」。`track` 是從哪一首開始、在第幾個。
    ///
    /// 官方文件沒寫這個 context 能不能播，不收的話改給一串歌（從那首往後一百首）
    pub fn play_liked(&self, uri: &str, track: Option<&str>, pos: u32) -> Result<(), ApiError> {
        match self.play_context(uri, track, pos) {
            Err(ApiError::Status(400..=404 | 500..)) => {}
            other => return other,
        }
        let mut uris: Vec<String> = Vec::new();
        let mut at = Some(pos);
        while let Some(o) = at.filter(|_| uris.len() < 100) {
            let p = self.liked_tracks(o, uris.len())?;
            uris.extend(p.items.into_iter().map(|t| t.uri).filter(|u| u.starts_with("spotify:track:")));
            at = p.next;
        }
        self.api(Method::PUT, "/me/player/play", &[], Some(json!({ "uris": uris }))).map(|_| ())
    }

    // ---------------------------- 改清單 ----------------------------

    /// 新增一張不公開的清單
    pub fn create_playlist(&self, name: &str) -> Result<Album, ApiError> {
        let v = self.api(Method::POST, "/me/playlists", &[], Some(json!({ "name": name, "public": false })))?.unwrap_or_default();
        Ok(Album { edit: true, own: true, ..playlist_of(&v, "") })
    }

    pub fn rename_playlist(&self, id: &str, name: &str) -> Result<(), ApiError> {
        self.api(Method::PUT, &format!("/playlists/{id}"), &[], Some(json!({ "name": name }))).map(|_| ())
    }

    pub fn playlist_add(&self, id: &str, uri: &str) -> Result<(), ApiError> {
        self.api(Method::POST, &format!("/playlists/{id}/items"), &[], Some(json!({ "uris": [uri] }))).map(|_| ())
    }

    /// 同一首出現好幾次的話會全部拿掉（API 只收 URI，指定不了是哪一次）
    pub fn playlist_remove(&self, id: &str, uri: &str) -> Result<(), ApiError> {
        self.api(Method::DELETE, &format!("/playlists/{id}/items"), &[], Some(json!({ "items": [{ "uri": uri }] }))).map(|_| ())
    }

    /// 把第 `from` 首移到第 `before` 首的前面（都是移動前的位置）
    pub fn playlist_move(&self, id: &str, from: u32, before: u32) -> Result<(), ApiError> {
        self.api(Method::PUT, &format!("/playlists/{id}/items"), &[], Some(json!({ "range_start": from, "insert_before": before }))).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakeapi::{Fake, ok, status};

    fn song(id: &str) -> Value {
        json!({ "id": id, "uri": format!("spotify:track:{id}"), "name": id, "type": "track", "duration_ms": 1000,
                "artists": [{ "id": "ar", "name": "甲" }, { "id": "br", "name": "乙" }],
                "album": { "name": "專", "uri": "spotify:album:al", "images": [{ "url": "L" }, { "url": "M" }] } })
    }

    #[test]
    fn 搜尋一次拿四種_空的項目跳過() {
        let f = Fake::new(|_, _| {
            ok(json!({
                "tracks": { "total": 30, "items": [song("a"), null, song("b")] },
                "artists": { "total": 1, "items": [{ "id": "ar", "uri": "spotify:artist:ar", "name": "甲", "images": [] }] },
                "playlists": { "total": 2, "items": [null, { "id": "p", "uri": "spotify:playlist:p", "name": "單", "owner": { "id": "me" } }] },
                "best_match": { "items": [{ "type": "artist", "id": "ar", "uri": "spotify:artist:ar", "name": "甲" }] }
            }))
        });
        let r = f.spotify(3600.0).search("甲", &Kind::ALL, 0, "me").unwrap();
        let [t, al, ar, pl] = &r.pages;
        assert_eq!((t.items.len(), t.total, t.next), (2, 30, Some(3)));
        assert_eq!((t.items[0].artist.as_str(), t.items[0].artist_id.as_str(), t.items[0].album_uri.as_str()), ("甲, 乙", "ar", "spotify:album:al"));
        assert_eq!((t.items[0].art.as_str(), t.items[0].art_sm.as_str()), ("L", "M"));
        assert!(al.items.is_empty() && al.next.is_none());
        assert!(ar.items[0].is_artist() && ar.next.is_none());
        assert!(pl.items[0].edit, "擁有者是自己");
        assert_eq!(r.best.unwrap().uri, "spotify:artist:ar");
    }

    #[test]
    fn 清單逐頁_位置照原清單_單集跳過() {
        let f = Fake::new(|_, _| {
            ok(json!({ "total": 3, "items": [
                { "item": song("a") }, { "item": { "type": "episode", "uri": "e" } }, { "track": song("b") }
            ] }))
        });
        let p = f.spotify(3600.0).playlist_tracks("p", 0, 7).unwrap();
        assert_eq!(p.items.iter().map(|t| (t.id.as_str(), t.pos)).collect::<Vec<_>>(), [("t7:a", Some(0)), ("t8:b", Some(2))]);
        assert!(p.next.is_none());
    }

    #[test]
    fn 官方編輯的清單讀不到內容() {
        let f = Fake::new(|_, _| ok(json!({ "id": "p" })));
        assert!(matches!(f.spotify(3600.0).playlist_tracks("p", 0, 0), Err(ApiError::NotReadable)));
    }

    #[test]
    fn 舊端點還接得上() {
        let f = Fake::new(|w, _| if w.ends_with("/items") { status(404) } else { ok(json!({ "total": 1, "items": [{ "track": song("a") }] })) });
        assert_eq!(f.spotify(3600.0).fetch_playlist_tracks("p").unwrap().len(), 1);
    }

    #[test]
    fn 最近播放同一首只留一次() {
        let f = Fake::new(|_, _| ok(json!({ "items": [{ "track": song("a") }, { "track": song("b") }, { "track": song("a") }] })));
        let p = f.spotify(3600.0).recent().unwrap();
        assert_eq!(p.items.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn 改清單送出的內容() {
        let f = Fake::new(|w, _| match w {
            "POST /me/playlists" => ok(json!({ "id": "n", "uri": "spotify:playlist:n", "name": "新" })),
            _ => ok(json!({ "snapshot_id": "s" })),
        });
        let sp = f.spotify(3600.0);
        assert!(sp.create_playlist("新").unwrap().edit);
        sp.playlist_add("n", "spotify:track:a").unwrap();
        sp.playlist_move("n", 4, 1).unwrap();
        sp.playlist_remove("n", "spotify:track:a").unwrap();
        let sent = |w: &str| serde_json::from_str::<Value>(&f.reqs(w)[0].body).unwrap();
        assert_eq!(sent("POST /me/playlists"), json!({ "name": "新", "public": false }));
        assert_eq!(sent("POST /playlists/n/items"), json!({ "uris": ["spotify:track:a"] }));
        assert_eq!(sent("PUT /playlists/n/items"), json!({ "range_start": 4, "insert_before": 1 }));
        assert_eq!(sent("DELETE /playlists/n/items"), json!({ "items": [{ "uri": "spotify:track:a" }] }));
    }
}
