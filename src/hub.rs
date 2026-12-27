//! 瀏覽面板：找整個 Spotify 的歌、看歌手與清單、最近播放與最常聽、整理自己的清單。
//! 待播清單是右側另一塊（[`Hub::side`]），兩邊各開各的，共用收藏狀態與網路。
//!
//! 這裡是狀態與網路，畫在 `scene_hub.rs`。面板不碰播放，要播什麼、要講什麼都放進 [`Hub::out`]，
//! 由主程式拿去做。網路在自己的一條執行緒上，第一次打開面板才開；設定關著時這個模組什麼都不做。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use winit::keyboard::{Key, NamedKey};

use crate::catalog::{Found, Kind, Page};
use crate::config;
use crate::i18n::{tk, tr, trf};
use crate::player::{Cmd, Queue, Source};
use crate::search::Input;
use crate::spotify::{Album, ApiError, Spotify};
use crate::ui::Rect;

static ON: AtomicBool = AtomicBool::new(false);

/// 設定有沒有開。控制列要不要多搜尋與待播兩顆鈕、收藏要不要多抓「已按讚的歌曲」都看這個
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_on(v: bool) {
    ON.store(v && !cfg!(target_os = "android"), Ordering::Relaxed);
}

/// 畫面停多久才問看得到的那幾筆有沒有收藏
const SAVED_WAIT: Duration = Duration::from_millis(300);
/// 改完清單多久後重抓收藏。連續改好幾次只抓一次
const REFRESH_WAIT: Duration = Duration::from_secs(2);
/// 刪除要按兩次，隔太久不算
const CONFIRM_FOR: Duration = Duration::from_secs(4);
/// 首頁的內容放多久就算舊了
const HOME_TTL: Duration = Duration::from_secs(600);
/// 記住幾次搜尋的結果
const KEEP_FOUND: usize = 20;
/// 最近搜尋留幾筆
const KEEP_PAST: usize = 10;
/// 離底多少列就先拿下一頁
const AHEAD: usize = 8;

pub const ROW: f32 = 56.0;
pub const HEAD: f32 = 36.0;
/// 最近搜尋只有一行字，矮一點
const PAST: f32 = 44.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Home,
    Search,
}

impl Tab {
    pub const ALL: [Tab; 2] = [Tab::Home, Tab::Search];
    pub const LABELS: [&'static str; 2] = [tk("首頁"), tk("搜尋")];
}

/// 首頁的四種
pub const HOME: [(Root, &str); 4] = [
    (Root::Recent, tk("最近播放")),
    (Root::TopTracks, tk("常聽的歌")),
    (Root::TopArtists, tk("常聽的歌手")),
    (Root::Lists, tk("我的清單")),
];

/// 搜尋的五種
pub const FOUND: [(Root, &str); 5] = [
    (Root::All, tk("全部")),
    (Root::Found(Kind::Track), tk("歌曲")),
    (Root::Found(Kind::Album), tk("專輯")),
    (Root::Found(Kind::Artist), tk("歌手")),
    (Root::Found(Kind::Playlist), tk("清單")),
];

/// 不用返回鍵的那幾頁，各有一份清單
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Root {
    Recent,
    TopTracks,
    TopArtists,
    Lists,
    All,
    Found(Kind),
    /// 最近搜尋：搜尋頁的框是空的時候
    Past,
    Queue,
}

/// 點到什麼
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum H {
    Close,
    Tab(usize),
    Chip(usize),
    /// 送出打字框裡的字
    Search,
    /// 清空打字框，找到的還留著
    Clear,
    /// 列本身：播、打開
    Row(usize),
    Like(usize),
    Queue(usize),
    /// 加入清單
    Add(usize),
    /// 從這張清單拿掉；最近搜尋是刪掉那筆
    Remove(usize),
    /// 列前面的把手：拖著改順序
    Grip(usize),
    Artist(usize),
    Album(usize),
    Back,
    // 以下是內頁上方的
    Play,
    Save,
    Rename,
    Delete,
    HeadArtist,
    /// 出錯時的那顆：重試，或重新授權
    Retry,
    /// 取好名字了
    Done,
    /// 最近搜尋全部清除
    Wipe,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Head(&'static str),
    Item(Album),
    /// 待播的，`uid` 是 Soloist 給的編號
    Next { item: Album, uid: String },
    /// 「新增清單」
    New,
    /// 搜尋過的字
    Past(String),
}

impl Row {
    pub fn item(&self) -> Option<&Album> {
        match self {
            Row::Item(a) | Row::Next { item: a, .. } => Some(a),
            _ => None,
        }
    }

    fn h(&self) -> f32 {
        match self {
            Row::Head(_) => HEAD,
            Row::Past(_) => PAST,
            _ => ROW,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    Msg(String),
    /// 少了權限，要重新授權
    Scope,
}

/// 一份可以捲的清單
#[derive(Default)]
pub struct List {
    pub rows: Vec<Row>,
    next: Option<u32>,
    ticket: u64,
    pub loading: bool,
    pub err: Option<Fail>,
    pub at: usize,
    /// 用鍵盤選過才畫反白
    pub keyed: bool,
    /// 捲到哪裡（沒乘字級倍率的像素），`to` 是要去的地方
    pub scroll: f32,
    to: f32,
    loaded: Option<Instant>,
}

impl List {
    /// 第 `i` 列的上緣
    pub fn y(&self, i: usize) -> f32 {
        self.rows[..i.min(self.rows.len())].iter().map(Row::h).sum()
    }

    pub fn height(&self) -> f32 {
        self.y(self.rows.len())
    }

    /// 看得到的那幾列與各自的上緣（扣掉捲動）
    pub fn visible(&self, view: f32) -> Vec<(usize, f32, f32)> {
        let mut y = -self.scroll;
        let mut out = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            let h = r.h();
            if y + h > 0.0 && y < view {
                out.push((i, y, h));
            }
            y += h;
        }
        out
    }

    /// `y`（清單範圍內的位置）落在哪個縫，拖曳改順序用
    fn gap_at(&self, y: f32) -> usize {
        let y = y + self.scroll;
        let mut top = 0.0;
        for (i, r) in self.rows.iter().enumerate() {
            if y < top + r.h() * 0.5 {
                return i;
            }
            top += r.h();
        }
        self.rows.len()
    }

    /// 每一幀往要去的地方滑
    fn glide(&mut self, dt: f32, view: f32) {
        self.to = self.to.clamp(0.0, (self.height() - view).max(0.0));
        self.scroll += (self.to - self.scroll) * (1.0 - (-dt * 18.0).exp());
        if (self.to - self.scroll).abs() < 0.3 {
            self.scroll = self.to;
        }
    }

    fn scroll_by(&mut self, d: f32, view: f32) {
        self.to = (self.to + d).clamp(0.0, (self.height() - view).max(0.0));
    }

    /// 讓第 `at` 列看得到
    fn follow(&mut self, view: f32) {
        let (a, b) = (self.y(self.at), self.y(self.at + 1));
        // 選到第一個就把上面的標題也帶出來
        let a = if self.at > 0 && matches!(self.rows.get(self.at - 1), Some(Row::Head(_))) { a - HEAD } else { a };
        self.to = self.to.min(a).max(b - view).max(0.0);
    }

    fn step(&mut self, d: i32, view: f32) {
        let can: Vec<usize> = (0..self.rows.len()).filter(|i| !matches!(self.rows[*i], Row::Head(_))).collect();
        let Some(last) = can.len().checked_sub(1) else { return };
        let here = can.iter().position(|i| *i >= self.at).unwrap_or(last);
        // 第一次按上下只是把反白叫出來
        let k = if self.keyed || d.abs() > 1 { (here as i32).saturating_add(d).clamp(0, last as i32) as usize } else { here };
        self.at = can[k];
        self.keyed = true;
        self.follow(view);
    }

    fn put(&mut self, rows: Vec<Row>) {
        *self = List { rows, ticket: self.ticket, loaded: Some(Instant::now()), ..Default::default() };
        self.at = self.rows.iter().position(|r| !matches!(r, Row::Head(_))).unwrap_or(0);
    }

    fn songs(&self) -> usize {
        self.rows.iter().filter(|r| r.item().is_some()).count()
    }
}

/// 取名字是要做什麼
#[derive(Clone, Debug, PartialEq)]
pub enum Naming {
    /// 新增清單，順便放進這首
    New(Option<Album>),
    Rename(Album),
}

/// 有返回鍵的內頁
pub enum Sub {
    /// 專輯、播放清單的曲目；歌手的專輯
    Detail { what: Album, list: List, confirm: Option<Instant> },
    /// 這首要放進哪張清單
    Pick { song: Album, list: List },
    Name { why: Naming, input: Input },
}

pub struct Drag {
    pub from: usize,
    /// 放開會插在第幾列前面
    pub to: usize,
    /// 游標在清單範圍內的位置
    y: f32,
}

/// 要主程式做的事
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // 一次只有幾個，不值得多包一層
pub enum Act {
    Cmd(Cmd),
    Toast(String),
    /// 這張清單的曲目變了，展開過的快取不能用
    Forget(String),
    /// 收藏狀態變了：控制列的愛心要跟著換
    Liked(String, bool),
}

/// 點在哪一塊上
fn at(hits: &[(Rect, Option<H>)], x: f32, y: f32) -> Option<Option<H>> {
    hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h)
}

#[derive(Default)]
pub struct Hub {
    pub open: bool,
    /// 右側的待播清單開著
    pub side: bool,
    /// 從待播清單直接打開內頁的：退出那頁就整個關掉，不要冒出首頁
    guest: bool,
    pub tab: Tab,
    pub home: usize,
    pub found: usize,
    pub input: Input,
    /// 整串選取中：下一個字會把原本的蓋掉
    pub picked: bool,
    roots: HashMap<Root, List>,
    pub stack: Vec<Sub>,
    pub saved: HashMap<String, bool>,
    asked: HashSet<String>,
    pub drag: Option<Drag>,
    pub out: Vec<Act>,
    /// 清單範圍的高（沒乘倍率），畫的那邊每幀填
    pub view: f32,
    /// 上一幀畫在哪、點下去是什麼。`None` 是面板的空白處；後面的疊在上面
    pub hits: Vec<(Rect, Option<H>)>,
    pub area: Rect,
    pub scale: f32,
    /// 待播清單的 `view` 與 `hits`
    pub side_view: f32,
    pub side_hits: Vec<(Rect, Option<H>)>,
    lists: Vec<Album>,
    link: Option<Link>,
    session: u64,
    ticket: u64,
    /// 上次送出去找的
    query: String,
    cache: VecDeque<(String, Found)>,
    /// 搜尋過的字，新的在前。存在 `past_file`，`None` 就不存（測試、截圖）
    past: Vec<String>,
    past_file: Option<PathBuf>,
    still: Option<Instant>,
    refresh: Option<Instant>,
    queue_rev: u64,
}

impl Hub {
    /// `past_file`：最近搜尋存在哪
    pub fn new(past_file: PathBuf) -> Self {
        let mut past: Vec<String> = config::read_json(&past_file);
        past.truncate(KEEP_PAST);
        let mut h = Self { past, past_file: Some(past_file), ..Default::default() };
        h.fill_past();
        h
    }

    // ---------------------------------------------------------------- 開關

    pub fn show(&mut self, tab: Option<Tab>, sp: &Spotify, library: &[Album]) {
        self.open = true;
        self.sync_session(sp);
        self.set_library(library);
        if let Some(t) = tab {
            self.stack.clear();
            self.guest = false;
            self.tab = t;
            self.picked = t == Tab::Search && !self.input.text.is_empty();
        }
        self.entered();
    }

    pub fn close(&mut self) {
        (self.open, self.guest) = (false, false);
        self.drag = None;
        self.input.preedit.clear();
    }

    pub fn show_side(&mut self, sp: &Spotify, library: &[Album]) {
        self.side = true;
        self.sync_session(sp);
        self.set_library(library);
        self.still = Some(Instant::now());
        self.out.push(Act::Cmd(Cmd::WantQueue(true)));
    }

    pub fn close_side(&mut self) {
        self.side = false;
        self.out.push(Act::Cmd(Cmd::WantQueue(false)));
    }

    /// 登出、換帳號：看過的東西都不算數，還在路上的也丟掉
    fn sync_session(&mut self, sp: &Spotify) {
        if self.link.is_some() && self.session == sp.session() {
            return;
        }
        self.session = sp.session();
        self.link = Some(Link::spawn(sp.clone()));
        self.roots.clear();
        self.stack.clear();
        self.saved.clear();
        self.asked.clear();
        self.cache.clear();
        self.query.clear();
        self.fill_past();
        // 待播的也清掉了，下一幀重填
        self.queue_rev = u64::MAX;
    }

    /// 收藏更新了。自己的清單從這裡來，不用再抓一次
    pub fn set_library(&mut self, library: &[Album]) {
        self.lists = library.iter().filter(|a| a.is_playlist()).cloned().collect();
        self.lists.sort_by_key(|a| a.order);
        let rows = std::iter::once(Row::New).chain(self.lists.iter().cloned().map(Row::Item)).collect();
        let l = self.roots.entry(Root::Lists).or_default();
        let (scroll, at, keyed) = (l.scroll, l.at, l.keyed);
        l.put(rows);
        (l.scroll, l.to, l.at, l.keyed) = (scroll, scroll, at.min(l.rows.len() - 1), keyed);
    }

    /// 點在哪。外層 `None` = 不在面板上
    pub fn hit(&self, x: f32, y: f32) -> Option<Option<H>> {
        at(&self.hits, x, y)
    }

    pub fn side_hit(&self, x: f32, y: f32) -> Option<Option<H>> {
        at(&self.side_hits, x, y)
    }

    /// 還有東西在動或在等，要繼續重畫
    pub fn busy(&self) -> bool {
        let main = self.list().filter(|_| self.open);
        let side = self.side_list().filter(|_| self.side);
        let moving = main.into_iter().chain(side).any(|l| l.loading || l.scroll != l.to);
        moving || self.still.is_some() || self.drag.is_some() || self.confirming()
    }

    // ---------------------------------------------------------------- 現在在哪

    pub fn root(&self) -> Root {
        match self.tab {
            Tab::Home => HOME[self.home].0,
            Tab::Search if !self.past.is_empty() && self.input.text.is_empty() && !self.input.composing() => Root::Past,
            Tab::Search => FOUND[self.found].0,
        }
    }

    pub fn list(&self) -> Option<&List> {
        match self.stack.last() {
            Some(Sub::Detail { list, .. } | Sub::Pick { list, .. }) => Some(list),
            Some(Sub::Name { .. }) => None,
            None => self.roots.get(&self.root()),
        }
    }

    pub fn side_list(&self) -> Option<&List> {
        self.roots.get(&Root::Queue)
    }

    /// 現在看的是最近搜尋
    pub fn on_past(&self) -> bool {
        self.stack.is_empty() && self.root() == Root::Past
    }

    fn list_mut(&mut self) -> Option<&mut List> {
        let r = self.root();
        match self.stack.last_mut() {
            Some(Sub::Detail { list, .. } | Sub::Pick { list, .. }) => Some(list),
            Some(Sub::Name { .. }) => None,
            None => Some(self.roots.entry(r).or_default()),
        }
    }

    /// 現在打的字進哪個框。內頁沒有框
    pub fn field(&mut self) -> Option<&mut Input> {
        match self.stack.last_mut() {
            Some(Sub::Name { input, .. }) => Some(input),
            Some(_) => None,
            None => Some(&mut self.input),
        }
    }

    pub fn typing(&self) -> bool {
        self.open && matches!(self.stack.last(), None | Some(Sub::Name { .. }))
    }

    /// 這張清單能不能改（自己的，而且不是「已按讚的歌曲」）
    pub fn editable(&self) -> bool {
        matches!(self.stack.last(), Some(Sub::Detail { what, .. }) if what.is_playlist() && what.edit && !what.is_liked_songs())
    }

    fn item(&self, i: usize) -> Option<Album> {
        self.list()?.rows.get(i)?.item().cloned()
    }

    // ---------------------------------------------------------------- 換頁

    fn send(&self, a: Ask) {
        if let Some(l) = &self.link {
            let _ = l.tx.send(a);
        }
    }

    fn next_ticket(&mut self) -> u64 {
        self.ticket += 1;
        self.ticket
    }

    /// 進到一頁：該拿的去拿
    fn entered(&mut self) {
        if self.guest && self.stack.is_empty() {
            self.close();
            return;
        }
        self.still = Some(Instant::now());
        self.drag = None;
        if !self.stack.is_empty() {
            return;
        }
        let r = self.root();
        if !matches!(r, Root::Recent | Root::TopTracks | Root::TopArtists) {
            return;
        }
        let l = self.roots.entry(r).or_default();
        // 最近播放每次進來都重拿，其他的放一陣子
        let ttl = if r == Root::Recent { Duration::from_secs(20) } else { HOME_TTL };
        if !l.loading && l.loaded.is_none_or(|t| t.elapsed() > ttl) {
            self.load_root(r, 0);
        }
    }

    fn load_root(&mut self, r: Root, offset: u32) {
        let ticket = self.next_ticket();
        let l = self.roots.entry(r).or_default();
        (l.ticket, l.loading, l.err) = (ticket, true, None);
        let ask = match r {
            Root::Recent => Ask::Recent(ticket),
            Root::TopTracks => Ask::TopTracks(ticket, offset),
            Root::TopArtists => Ask::TopArtists(ticket, offset),
            Root::Found(k) => Ask::Search { ticket, q: self.query.clone(), kinds: vec![k], offset },
            Root::All | Root::Lists | Root::Past | Root::Queue => return,
        };
        self.send(ask);
    }

    /// 打開專輯、清單、歌手
    pub fn open_item(&mut self, a: Album) {
        // 收藏裡有的那份才知道能不能改
        let what = match self.lists.iter().find(|x| x.uri == a.uri) {
            Some(x) => x.clone(),
            None => a,
        };
        let mut list = List { ticket: self.next_ticket(), loading: true, ..Default::default() };
        list.loaded = Some(Instant::now());
        let ticket = list.ticket;
        // 從曲目那行連過來的只有名字，封面與年份另外拿
        if (what.is_artist() && what.art.is_empty()) || (what.kind == "album" && what.year.is_empty()) {
            self.send(Ask::Info(ticket, what.clone()));
        }
        self.send(Ask::Inside { ticket, what: what.clone(), offset: 0, had: 0 });
        self.stack.push(Sub::Detail { what, list, confirm: None });
        self.entered();
    }

    /// 這首歌的歌手。舊快取與別處來的曲目沒有歌手的 id，先問這首是誰唱的
    pub fn open_artist(&mut self, song: &Album) {
        if song.artist_id.is_empty() {
            self.open_of(&song.uri, true);
            return;
        }
        self.open_item(Album {
            id: song.artist_id.clone(),
            uri: format!("spotify:artist:{}", song.artist_id),
            name: song.artist.split(", ").next().unwrap_or("").to_string(),
            kind: "artist".into(),
            ..Default::default()
        });
    }

    pub fn open_album(&mut self, song: &Album) {
        let Some(id) = song.album_uri.strip_prefix("spotify:album:") else {
            self.open_of(&song.uri, false);
            return;
        };
        self.open_item(Album {
            id: id.to_string(),
            uri: song.album_uri.clone(),
            name: song.album.clone(),
            artist: song.artist.clone(),
            artist_id: song.artist_id.clone(),
            art: song.art.clone(),
            art_sm: song.art_sm.clone(),
            kind: "album".into(),
            ..Default::default()
        });
    }

    /// 只知道曲目 URI：先問這首的資料再打開
    fn open_of(&mut self, uri: &str, artist: bool) {
        match uri.strip_prefix("spotify:track:") {
            Some(id) => self.send(Ask::Of { id: id.to_string(), artist }),
            None => self.out.push(Act::Toast(tr("這首歌在 Spotify 上找不到對應的頁面").into())),
        }
    }

    fn back(&mut self) {
        self.leave(1);
    }

    /// 退 `n` 層。退到底、或本來就只是來看這一頁的，整個關掉；那時頁面留著不清，
    /// 退場的動畫還要畫它（下次打開才換掉）
    fn leave(&mut self, n: usize) {
        if self.stack.is_empty() || (self.guest && n >= self.stack.len()) {
            self.close();
            return;
        }
        self.stack.truncate(self.stack.len().saturating_sub(n));
        self.entered();
    }

    // ---------------------------------------------------------------- 搜尋

    pub fn type_str(&mut self, s: &str) {
        let fresh = std::mem::take(&mut self.picked);
        if let Some(i) = self.field() {
            if fresh {
                i.text.clear();
            }
            i.push_str(s);
        }
    }

    /// 直接找這串字
    pub fn search_for(&mut self, q: &str) {
        self.stack.clear();
        self.guest = false;
        self.input.text = q.to_string();
        self.submit();
    }

    /// 按了搜尋鈕或 Enter
    fn submit(&mut self) {
        if self.input.text.trim().is_empty() {
            return;
        }
        self.picked = false;
        self.tab = Tab::Search;
        self.remember();
        self.run_search();
        self.entered();
    }

    // ---------------------------------------------------------------- 最近搜尋

    /// 框裡的字記到最前面。只差大小寫的算同一筆
    fn remember(&mut self) {
        let q = self.input.text.trim().to_string();
        if self.past.first() == Some(&q) {
            return;
        }
        let same = q.to_lowercase();
        self.past.retain(|p| p.to_lowercase() != same);
        self.past.insert(0, q);
        self.past.truncate(KEEP_PAST);
        self.save_past();
    }

    fn save_past(&mut self) {
        if let Some(p) = &self.past_file
            && let Err(e) = config::write_json(p, &self.past)
        {
            crate::warn!("最近搜尋存不起來：{e}");
        }
        self.fill_past();
    }

    fn fill_past(&mut self) {
        let rows = self.past.iter().cloned().map(Row::Past).collect();
        self.roots.entry(Root::Past).or_default().put(rows);
    }

    fn forget_past(&mut self, i: usize) {
        if i >= self.past.len() {
            return;
        }
        let q = self.past.remove(i);
        self.cache.retain(|(k, _)| *k != q);
        let old = self.roots.remove(&Root::Past).unwrap_or_default();
        self.save_past();
        if let Some(l) = self.roots.get_mut(&Root::Past) {
            // 停在原處，才能接著刪下一筆
            (l.scroll, l.to, l.keyed) = (old.scroll, old.to, old.keyed);
            l.at = old.at.min(l.rows.len().saturating_sub(1));
        }
        if self.past.is_empty() || q == self.query {
            self.drop_found();
        }
    }

    /// 最近搜尋全部清除，檔案也刪掉
    pub fn wipe_past(&mut self) {
        self.past.clear();
        self.cache.clear();
        if let Some(p) = &self.past_file {
            let _ = std::fs::remove_file(p);
        }
        self.fill_past();
        self.drop_found();
    }

    /// 上次找到的也不留，不然紀錄清掉後又冒出來
    fn drop_found(&mut self) {
        self.query.clear();
        for (r, _) in FOUND {
            self.roots.remove(&r);
        }
    }

    /// 框裡的字還沒送出去找
    fn pending(&self) -> bool {
        let q = self.input.text.trim();
        !q.is_empty() && q != self.query
    }

    /// 找過東西了（還沒的話搜尋頁是空的，不是「找不到」）
    pub fn searched(&self) -> bool {
        !self.query.is_empty()
    }

    fn run_search(&mut self) {
        let q = self.input.text.trim().to_string();
        if q == self.query && self.roots.get(&Root::All).is_some_and(|l| l.err.is_none()) {
            return;
        }
        self.query = q.clone();
        if let Some((_, f)) = self.cache.iter().find(|(k, _)| *k == q) {
            let f = f.clone();
            self.fill_found(f);
            return;
        }
        let ticket = self.next_ticket();
        for (r, _) in FOUND {
            let l = self.roots.entry(r).or_default();
            (l.ticket, l.loading, l.err) = (ticket, true, None);
        }
        self.send(Ask::Search { ticket, q, kinds: Kind::ALL.to_vec(), offset: 0 });
    }

    fn fill_found(&mut self, f: Found) {
        let mut all = Vec::new();
        if let Some(b) = f.best.clone() {
            all.extend([Row::Head(tr("最佳結果")), Row::Item(b)]);
        }
        for ((k, (_, label)), n) in Kind::ALL.into_iter().zip(&FOUND[1..]).zip([5, 4, 3, 4]) {
            let p = &f.pages[Kind::ALL.iter().position(|x| *x == k).unwrap_or(0)];
            if !p.items.is_empty() {
                all.push(Row::Head(tr(label)));
                all.extend(p.items.iter().take(n).cloned().map(Row::Item));
            }
        }
        for (p, k) in f.pages.into_iter().zip(Kind::ALL) {
            let l = self.roots.entry(Root::Found(k)).or_default();
            l.put(p.items.into_iter().map(Row::Item).collect());
            l.next = p.next;
        }
        self.roots.entry(Root::All).or_default().put(all);
        self.still = Some(Instant::now());
    }

    /// 按 Enter 時：框裡的字還沒找過就去找，找過了才是播選到的那筆
    fn enter(&mut self, queue: bool) {
        if matches!(self.stack.last(), Some(Sub::Name { .. })) {
            self.name_done();
            return;
        }
        if self.stack.is_empty() && self.pending() {
            self.submit();
            return;
        }
        let Some(l) = self.list() else { return };
        if l.loading && l.rows.is_empty() || (self.stack.is_empty() && self.tab == Tab::Search && l.loading) {
            return;
        }
        // 框是空的按 Enter，沒選就不要自己挑一筆去找
        if self.on_past() && !l.keyed {
            return;
        }
        let at = l.at;
        self.act(if queue { H::Queue(at) } else { H::Row(at) });
    }

    // ---------------------------------------------------------------- 按鍵

    pub fn key(&mut self, key: &Key, ctrl: bool, alt: bool) {
        if self.field().is_some_and(|i| i.composing()) {
            return;
        }
        let view = self.view;
        let page = (view / ROW).floor().max(1.0) as i32;
        let step = match key {
            Key::Named(NamedKey::ArrowDown) => 1,
            Key::Named(NamedKey::ArrowUp) => -1,
            Key::Named(NamedKey::PageDown) => page,
            Key::Named(NamedKey::PageUp) => -page,
            Key::Named(NamedKey::End) => i32::MAX / 2,
            Key::Named(NamedKey::Home) => i32::MIN / 2,
            _ => 0,
        };
        if step != 0 {
            if alt && step.abs() == 1 {
                self.nudge(step);
            } else if let Some(l) = self.list_mut() {
                l.step(step, view);
                self.still = Some(Instant::now());
            }
            return;
        }
        match key {
            Key::Named(NamedKey::Escape) => self.back(),
            Key::Named(NamedKey::Enter) => self.enter(ctrl),
            Key::Named(NamedKey::Tab) if self.stack.is_empty() => {
                let i = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0);
                self.act(H::Tab((i + 1) % Tab::ALL.len()));
            }
            Key::Named(NamedKey::Backspace) => {
                let fresh = std::mem::take(&mut self.picked);
                match self.field() {
                    Some(i) if i.text.is_empty() => {}
                    Some(i) => {
                        if fresh || ctrl {
                            i.text.clear();
                        } else {
                            i.backspace();
                        }
                    }
                    None => self.back(),
                }
            }
            Key::Named(NamedKey::Delete) if self.editable() || self.on_past() => {
                if let Some(at) = self.list().filter(|l| l.keyed).map(|l| l.at) {
                    self.act(H::Remove(at));
                }
            }
            Key::Named(NamedKey::Space) if self.field().is_some() => self.type_str(" "),
            Key::Named(NamedKey::Space) => self.out.push(Act::Cmd(Cmd::Toggle)),
            Key::Character(c) if ctrl => {
                if c.as_str().eq_ignore_ascii_case("a") {
                    self.picked = self.field().is_some_and(|i| !i.text.is_empty());
                }
            }
            Key::Character(c) => self.type_str(c.as_str()),
            _ => {}
        }
    }

    pub fn wheel(&mut self, d: f32) {
        let view = self.view;
        if let Some(l) = self.list_mut() {
            l.scroll_by(d * ROW * 1.5, view);
            self.still = Some(Instant::now());
        }
    }

    pub fn wheel_side(&mut self, d: f32) {
        let view = self.side_view;
        if let Some(l) = self.roots.get_mut(&Root::Queue) {
            l.scroll_by(d * ROW * 1.5, view);
            self.still = Some(Instant::now());
        }
    }

    // ---------------------------------------------------------------- 點擊

    /// 點了待播清單裡的東西
    pub fn act_side(&mut self, h: H) {
        let row = |i: usize| self.side_list().and_then(|l| l.rows.get(i)).cloned();
        let item = |i: usize| row(i).and_then(|r| r.item().cloned());
        match h {
            H::Close => self.close_side(),
            H::Row(i) => match row(i) {
                Some(Row::Next { uid, .. }) => {
                    // 第幾首：前面還有幾首待播的就要跳幾次
                    let n = self.side_list().map_or(0, |l| l.rows[..=i].iter().filter(|r| matches!(r, Row::Next { .. })).count());
                    self.out.push(Act::Cmd(Cmd::SkipTo { uid, n }));
                }
                // 最上面那列就是正在播的這首
                Some(Row::Item(_)) => self.out.push(Act::Cmd(Cmd::Toggle)),
                _ => {}
            },
            H::Like(i) => {
                if let Some(a) = item(i) {
                    self.toggle_saved(a);
                }
            }
            H::Add(i) => {
                if let Some(a) = item(i).filter(Album::is_track) {
                    self.visit();
                    self.pick_list(a);
                }
            }
            H::Artist(i) => {
                if let Some(a) = item(i) {
                    self.visit();
                    self.open_artist(&a);
                }
            }
            H::Album(i) => {
                if let Some(a) = item(i) {
                    self.visit();
                    self.open_album(&a);
                }
            }
            _ => {}
        }
    }

    /// 要從待播清單打開內頁：面板沒開的話先開起來
    fn visit(&mut self) {
        if !self.open {
            self.stack.clear();
            (self.open, self.guest) = (true, true);
        }
    }

    /// 選要放進哪張清單
    fn pick_list(&mut self, song: Album) {
        let mut list = List::default();
        // 確定能改的排前面。用邀請連結加入的共同編輯，API 分不出來，讀得到的都列
        let mut to: Vec<Album> = self.lists.iter().filter(|a| a.own && !a.is_liked_songs()).cloned().collect();
        to.sort_by_key(|a| !a.edit);
        list.put(std::iter::once(Row::New).chain(to.into_iter().map(Row::Item)).collect());
        self.stack.push(Sub::Pick { song, list });
        self.entered();
    }

    pub fn act(&mut self, h: H) {
        match h {
            H::Close => self.close(),
            H::Back => self.back(),
            H::Tab(i) => {
                self.tab = Tab::ALL[i.min(Tab::ALL.len() - 1)];
                self.picked = false;
                self.entered();
            }
            H::Search => self.submit(),
            H::Clear => {
                self.input = Input::default();
                self.picked = false;
            }
            H::Chip(i) => {
                if self.tab == Tab::Search {
                    self.found = i.min(FOUND.len() - 1);
                } else {
                    self.home = i.min(HOME.len() - 1);
                }
                self.entered();
            }
            H::Row(i) => self.pick_row(i),
            H::Like(i) => {
                if let Some(a) = self.item(i) {
                    self.toggle_saved(a);
                }
            }
            H::Save => {
                if let Some(Sub::Detail { what, .. }) = self.stack.last() {
                    self.toggle_saved(what.clone());
                }
            }
            H::Queue(i) => {
                if let Some(a) = self.item(i).filter(|a| a.uri.starts_with("spotify:track:")) {
                    self.out.push(Act::Cmd(Cmd::Enqueue(a.uri, a.name)));
                }
            }
            H::Add(i) => {
                if let Some(song) = self.item(i).filter(Album::is_track) {
                    self.pick_list(song);
                }
            }
            H::Remove(i) if self.on_past() => self.forget_past(i),
            H::Remove(i) => self.remove(i),
            H::Wipe => self.wipe_past(),
            H::Grip(i) => self.drag = Some(Drag { from: i, to: i, y: 0.0 }),
            H::Artist(i) => {
                if let Some(a) = self.item(i) {
                    self.open_artist(&a);
                }
            }
            H::Album(i) => {
                if let Some(a) = self.item(i) {
                    self.open_album(&a);
                }
            }
            H::HeadArtist => {
                if let Some(Sub::Detail { what, .. }) = self.stack.last() {
                    let a = what.clone();
                    if !a.artist_id.is_empty() {
                        self.open_artist(&a);
                    }
                }
            }
            H::Play => {
                if let Some(Sub::Detail { what, .. }) = self.stack.last() {
                    self.out.push(Act::Cmd(Cmd::PlayAlbum(what.uri.clone(), what.name.clone())));
                }
            }
            H::Rename => {
                if let Some(Sub::Detail { what, .. }) = self.stack.last() {
                    let input = Input { text: what.name.clone(), ..Default::default() };
                    self.stack.push(Sub::Name { why: Naming::Rename(what.clone()), input });
                    self.picked = true;
                }
            }
            H::Delete => self.delete(),
            H::Retry => self.retry(),
            H::Done => self.name_done(),
        }
    }

    fn pick_row(&mut self, i: usize) {
        let Some(row) = self.list().and_then(|l| l.rows.get(i)).cloned() else { return };
        if let Some(l) = self.list_mut() {
            l.at = i;
        }
        let pick = match self.stack.last() {
            Some(Sub::Pick { song, .. }) => Some(song.clone()),
            _ => None,
        };
        match row {
            // `Next` 只在待播清單裡，那邊是 `act_side`
            Row::Head(_) | Row::Next { .. } => {}
            Row::Past(q) => self.search_for(&q),
            Row::New => {
                self.stack.push(Sub::Name { why: Naming::New(pick), input: Input::default() });
                self.picked = false;
            }
            Row::Item(a) => {
                if let Some(song) = pick {
                    self.send(Ask::Edit(Edit::Add { list: a, song }));
                    self.back();
                } else if a.is_track() {
                    let cmd = match self.stack.last() {
                        Some(Sub::Detail { what, .. }) => {
                            Cmd::PlayContext { uri: what.uri.clone(), track_uri: a.uri, pos: a.pos.unwrap_or(0), name: a.name }
                        }
                        _ => Cmd::PlayTrack { uri: a.uri, album_uri: a.album_uri, name: a.name },
                    };
                    self.out.push(Act::Cmd(cmd));
                } else {
                    self.open_item(a);
                }
            }
        }
    }

    fn toggle_saved(&mut self, a: Album) {
        let on = !self.saved.get(&a.uri).copied().unwrap_or(false);
        // 先改畫面再送，失敗的話改回去
        self.saved.insert(a.uri.clone(), on);
        self.send(Ask::Edit(Edit::Save { what: a, on }));
    }

    fn retry(&mut self) {
        let scope = self.list().is_some_and(|l| l.err == Some(Fail::Scope));
        if scope {
            self.out.push(Act::Cmd(Cmd::Login));
            return;
        }
        self.reload();
    }

    /// 重拿這一頁
    fn reload(&mut self) {
        let ticket = self.next_ticket();
        match self.stack.last_mut() {
            Some(Sub::Detail { what, list, .. }) => {
                let ask = Ask::Inside { ticket, what: what.clone(), offset: 0, had: 0 };
                *list = List { ticket, loading: true, ..Default::default() };
                self.send(ask);
            }
            Some(_) => {}
            None if self.tab == Tab::Search => {
                self.query.clear();
                self.run_search();
            }
            None => self.load_root(self.root(), 0),
        }
    }

    // ---------------------------------------------------------------- 改清單

    fn name_done(&mut self) {
        let Some(Sub::Name { why, input }) = self.stack.last() else { return };
        let name = input.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        let why = why.clone();
        self.picked = false;
        let mut n = 1;
        let under = self.stack.len().checked_sub(2);
        match why {
            Naming::New(song) => {
                if song.is_some() && under.is_some_and(|i| matches!(self.stack[i], Sub::Pick { .. })) {
                    n = 2;
                }
                self.send(Ask::Edit(Edit::Create { name, song }));
            }
            Naming::Rename(list) if list.name == name => {}
            Naming::Rename(list) => {
                if let Some(Sub::Detail { what, .. }) = under.and_then(|i| self.stack.get_mut(i)) {
                    what.name = name.clone();
                }
                self.send(Ask::Edit(Edit::Rename { list, name }));
            }
        }
        self.leave(n);
    }

    fn remove(&mut self, i: usize) {
        if !self.editable() {
            return;
        }
        let Some(song) = self.item(i) else { return };
        let ticket = self.next_ticket();
        let Some(Sub::Detail { what, list, .. }) = self.stack.last_mut() else { return };
        // 還在路上的下一頁是移除前的位置，不要了，照新的位置重拿
        (list.ticket, list.loading) = (ticket, false);
        what.tracks = what.tracks.saturating_sub(1);
        let what = what.clone();
        // 同一首會一起被拿掉；後面的位置往前補
        let mut gone = 0;
        list.rows.retain_mut(|r| match r {
            Row::Item(a) if a.uri == song.uri => {
                gone += 1;
                false
            }
            Row::Item(a) => {
                a.pos = a.pos.map(|p| p - gone);
                true
            }
            _ => true,
        });
        list.next = list.next.map(|n| n - gone.min(n));
        list.at = list.at.min(list.rows.len().saturating_sub(1));
        list.scroll_by(0.0, self.view);
        self.send(Ask::Edit(Edit::Remove { list: what, song }));
    }

    /// 刪掉自己的清單（別人的是取消追蹤）。要按兩次
    fn delete(&mut self) {
        let Some(Sub::Detail { what, confirm, .. }) = self.stack.last_mut() else { return };
        if !what.edit || what.is_liked_songs() {
            return;
        }
        if confirm.is_none_or(|t| t.elapsed() > CONFIRM_FOR) {
            *confirm = Some(Instant::now());
            return;
        }
        let what = what.clone();
        self.send(Ask::Edit(Edit::Delete(what)));
        self.back();
    }

    /// 等著第二次按刪除
    pub fn confirming(&self) -> bool {
        matches!(self.stack.last(), Some(Sub::Detail { confirm: Some(t), .. }) if t.elapsed() <= CONFIRM_FOR)
    }

    /// Alt＋上下：把選到的那首往上、往下移一格
    fn nudge(&mut self, d: i32) {
        if !self.editable() {
            return;
        }
        let Some(at) = self.list().filter(|l| l.keyed).map(|l| l.at) else { return };
        let to = if d > 0 { at + 2 } else { at.saturating_sub(1) };
        self.move_row(at, to);
    }

    /// 把第 `from` 列插到第 `to` 列前面
    fn move_row(&mut self, from: usize, to: usize) {
        let view = self.view;
        let Some(Sub::Detail { what, list, .. }) = self.stack.last_mut() else { return };
        let n = list.rows.len();
        if from >= n || to > n || to == from || to == from + 1 {
            return;
        }
        let pos = |i: usize| list.rows.get(i).and_then(Row::item).and_then(|a| a.pos);
        let Some(p) = pos(from) else { return };
        // 插在最後面：最後那首的後面一格
        let Some(before) = (if to < n { pos(to) } else { pos(n - 1).map(|p| p + 1) }) else { return };
        let what = what.clone();
        let row = list.rows.remove(from);
        let at = if to > from { to - 1 } else { to };
        list.rows.insert(at, row);
        // 位置重排：搬走的那首換到新位置，中間的補上
        let landed = if before > p { before - 1 } else { before };
        for (i, r) in list.rows.iter_mut().enumerate() {
            let Row::Item(a) = r else { continue };
            a.pos = a.pos.map(|q| match () {
                () if i == at => landed,
                () if q > p && q < before => q - 1,
                () if q >= before && q < p => q + 1,
                () => q,
            });
        }
        if list.keyed {
            list.at = at;
            list.follow(view);
        }
        self.send(Ask::Edit(Edit::Move { list: what, from: p, before }));
    }

    /// 拖曳中：`y` 是游標在清單範圍內的位置
    pub fn drag_to(&mut self, y: f32) {
        let gap = self.list().map(|l| l.gap_at(y));
        if let (Some(d), Some(g)) = (self.drag.as_mut(), gap) {
            (d.to, d.y) = (g, y);
        }
    }

    pub fn drop_row(&mut self) {
        if let Some(d) = self.drag.take() {
            self.move_row(d.from, d.to);
        }
    }

    // ---------------------------------------------------------------- 每一幀

    pub fn tick(&mut self, dt: f32, sp: &Spotify, queue: (u64, &dyn Fn() -> Queue)) {
        if self.refresh.is_some_and(|t| t.elapsed() > REFRESH_WAIT) {
            self.refresh = None;
            self.out.push(Act::Cmd(Cmd::RefreshQuiet));
        }
        // 關著也要收：送出去的編輯成不成功要講
        while let Some(g) = self.link.as_ref().and_then(|l| l.rx.try_recv().ok()) {
            self.take(g);
        }
        if !self.open && !self.side {
            return;
        }
        if self.session != sp.session() {
            self.sync_session(sp);
            if self.open {
                self.entered();
            }
        }
        if self.queue_rev != queue.0 {
            self.queue_rev = queue.0;
            self.fill_queue(queue.1());
        }
        let view = self.side_view;
        if let Some(l) = self.roots.get_mut(&Root::Queue) {
            l.glide(dt, view);
        }
        if self.open {
            self.tick_main(dt, sp);
        }
        if self.still.is_some_and(|t| t.elapsed() > SAVED_WAIT) {
            self.still = None;
            self.ask_saved();
        }
    }

    fn tick_main(&mut self, dt: f32, sp: &Spotify) {
        if self.list().is_some_and(|l| l.err == Some(Fail::Scope)) && sp.granted(crate::config::SCOPES_HUB) {
            self.reload();
        }
        let view = self.view;
        // 拖到上下緣就跟著捲
        let edge = self.drag.as_ref().map_or(0.0, |d| if d.y < ROW { d.y - ROW } else { (d.y - (view - ROW)).max(0.0) });
        if edge != 0.0 {
            if let Some(l) = self.list_mut() {
                l.scroll_by(edge.clamp(-ROW, ROW) * dt * 12.0, view);
            }
            let y = self.drag.as_ref().map_or(0.0, |d| d.y);
            self.drag_to(y);
        }
        let mut more = None;
        if let Some(l) = self.list_mut() {
            l.glide(dt, view);
            if !l.loading && l.err.is_none() && l.scroll + view + ROW * AHEAD as f32 > l.height() {
                more = l.next;
            }
        }
        if let Some(offset) = more {
            self.load_more(offset);
        }
    }

    fn load_more(&mut self, offset: u32) {
        if self.stack.is_empty() {
            self.load_root(self.root(), offset);
            return;
        }
        let ticket = self.next_ticket();
        if let Some(Sub::Detail { what, list, .. }) = self.stack.last_mut() {
            (list.ticket, list.loading) = (ticket, true);
            let ask = Ask::Inside { ticket, what: what.clone(), offset, had: list.songs() };
            self.send(ask);
        }
    }

    /// 看得到的那幾筆收藏了沒，沒問過的一次問完
    fn ask_saved(&mut self) {
        let mut want: Vec<Album> = Vec::new();
        if let Some(Sub::Detail { what, .. }) = self.stack.last().filter(|_| self.open) {
            want.push(what.clone());
        }
        let main = self.list().filter(|_| self.open && !matches!(self.stack.last(), Some(Sub::Pick { .. })));
        let side = self.side_list().filter(|_| self.side);
        for (l, view) in main.map(|l| (l, self.view)).into_iter().chain(side.map(|l| (l, self.side_view))) {
            want.extend(l.visible(view).into_iter().filter_map(|(i, ..)| l.rows[i].item().cloned()));
            // 多問底下幾筆，慢慢捲的時候才不會一筆問一次
            let last = l.visible(view).last().map_or(0, |v| v.0 + 1);
            want.extend(l.rows.iter().skip(last).take(16).filter_map(|r| r.item().cloned()));
        }
        let mut uris: Vec<String> = Vec::new();
        for a in want {
            // 自己的清單本來就在，「已按讚的歌曲」不是能收藏的東西
            let skip = (a.is_playlist() && a.edit) || a.is_liked_songs() || !a.uri.starts_with("spotify:") || a.is_local;
            if !skip && !self.saved.contains_key(&a.uri) && self.asked.insert(a.uri.clone()) {
                uris.push(a.uri);
            }
        }
        for c in uris.chunks(40) {
            self.send(Ask::Saved(c.to_vec()));
        }
    }

    fn fill_queue(&mut self, q: Queue) {
        let mut rows = Vec::new();
        if let Some(n) = q.now {
            rows.extend([Row::Head(tr("正在播放")), Row::Item(n)]);
        }
        let mut last = None;
        for (from, item, uid) in q.next {
            if last != Some(from) {
                last = Some(from);
                rows.push(Row::Head(match from {
                    Source::Queued => tr("手動加入的"),
                    Source::Context => tr("接下來"),
                    Source::Auto => tr("自動接著播"),
                }));
            }
            rows.push(Row::Next { item, uid });
        }
        let l = self.roots.entry(Root::Queue).or_default();
        let (scroll, to, at, keyed) = (l.scroll, l.to, l.at, l.keyed);
        l.put(rows);
        (l.scroll, l.to, l.keyed) = (scroll, to, keyed);
        if keyed {
            l.at = at.min(l.rows.len().saturating_sub(1));
        }
        self.still = Some(Instant::now());
    }

    // ---------------------------------------------------------------- 網路回來的

    fn by_ticket(&mut self, ticket: u64) -> Option<&mut List> {
        let inner = self.stack.iter_mut().filter_map(|s| match s {
            Sub::Detail { list, .. } => Some(list),
            _ => None,
        });
        inner.chain(self.roots.values_mut()).find(|l| l.ticket == ticket)
    }

    fn take(&mut self, g: Got) {
        match g {
            Got::Page { ticket, offset, what, res } => {
                let Some(l) = self.by_ticket(ticket) else { return };
                l.loading = false;
                match res {
                    Ok(mut p) => {
                        if let Some(al) = what.filter(|a| a.kind == "album") {
                            for t in &mut p.items {
                                (t.album, t.album_uri) = (al.name.clone(), al.uri.clone());
                                (t.art, t.art_sm) = (al.art.clone(), al.art_sm.clone());
                            }
                        }
                        let rows = p.items.into_iter().map(Row::Item);
                        if offset == 0 {
                            l.put(rows.collect());
                        } else {
                            l.rows.extend(rows);
                        }
                        l.next = p.next;
                        // 清單頁上方寫的首數以這裡為準
                        if let Some(Sub::Detail { what, list, .. }) = self.stack.last_mut()
                            && list.ticket == ticket
                            && what.is_playlist()
                        {
                            what.tracks = p.total;
                        }
                    }
                    Err(e) => l.err = Some(e),
                }
                self.still = Some(Instant::now());
            }
            Got::Found { ticket, q, offset, res } => {
                if offset > 0 {
                    // 等這一頁的時候改找別的（找過的直接從快取填，號碼沒換）：不是這份的下一頁
                    if q != self.query {
                        return;
                    }
                    let Some(l) = self.by_ticket(ticket) else { return };
                    l.loading = false;
                    // 再往下拿不到就停在這裡，前面的照樣看得到
                    l.next = None;
                    if let Ok(f) = res {
                        for p in f.pages {
                            l.rows.extend(p.items.into_iter().map(Row::Item));
                            l.next = l.next.or(p.next);
                        }
                    }
                    self.still = Some(Instant::now());
                    return;
                }
                match res {
                    Ok(f) => {
                        if self.cache.len() >= KEEP_FOUND {
                            self.cache.pop_front();
                        }
                        self.cache.push_back((q.clone(), f.clone()));
                        // 後來又改了字：這份先收著，等新的
                        if q == self.query {
                            self.fill_found(f);
                        }
                    }
                    Err(e) if q == self.query => {
                        for (r, _) in FOUND {
                            let l = self.roots.entry(r).or_default();
                            l.put(Vec::new());
                            l.err = Some(e.clone());
                        }
                    }
                    Err(_) => {}
                }
            }
            Got::Info(ticket, a) => {
                for s in &mut self.stack {
                    if let Sub::Detail { what, list, .. } = s
                        && (list.ticket == ticket || what.uri == a.uri)
                    {
                        let edit = what.edit;
                        *what = Album { edit, ..a.clone() };
                    }
                }
            }
            Got::Open(Ok((song, artist))) => {
                if self.open {
                    if artist {
                        self.open_artist(&song);
                    } else {
                        self.open_album(&song);
                    }
                }
            }
            Got::Open(Err(e)) => self.out.push(Act::Toast(msg(&e))),
            Got::Saved(uris, res) => {
                for (u, on) in uris.into_iter().zip(res) {
                    self.saved.entry(u).or_insert(on);
                }
            }
            Got::Did(e, res) => self.did(e, res),
        }
    }

    fn did(&mut self, e: Edit, res: Result<Option<Album>, Fail>) {
        if let Err(f) = res {
            match &e {
                Edit::Save { what, on } => {
                    self.saved.insert(what.uri.clone(), !on);
                }
                // 畫面已經先改了，重拿一次才對
                Edit::Remove { list, .. } | Edit::Move { list, .. } | Edit::Rename { list, .. }
                    if matches!(self.stack.last(), Some(Sub::Detail { what, .. }) if what.uri == list.uri) =>
                {
                    if let (Edit::Rename { list, .. }, Some(Sub::Detail { what, .. })) = (&e, self.stack.last_mut()) {
                        what.name = list.name.clone();
                    } else {
                        self.reload();
                    }
                }
                _ => {}
            }
            self.out.push(Act::Toast(msg(&f)));
            return;
        }
        let said = match e {
            Edit::Save { what, on } => {
                if what.is_track() {
                    self.out.push(Act::Liked(what.uri.clone(), on));
                } else {
                    self.refresh = Some(Instant::now());
                }
                match (what.is_artist(), on) {
                    (true, true) => trf("已追蹤  {0}", &[&what.name]),
                    (true, false) => trf("已取消追蹤  {0}", &[&what.name]),
                    (_, true) => tr("已加入收藏").into(),
                    (_, false) => tr("已從收藏移除").into(),
                }
            }
            Edit::Add { list, .. } => {
                self.changed(&list.uri);
                trf("已加入  {0}", &[&list.name])
            }
            Edit::Create { name, song } => {
                if let Some(a) = res.ok().flatten() {
                    self.changed(&a.uri);
                    self.lists.insert(0, a.clone());
                    if song.is_none() && self.open && self.stack.is_empty() {
                        self.open_item(a);
                    }
                }
                trf("已新增  {0}", &[&name])
            }
            Edit::Rename { list, .. } => {
                self.changed(&list.uri);
                return;
            }
            Edit::Remove { list, song } => {
                self.changed(&list.uri);
                trf("已移除  {0}", &[&song.name])
            }
            Edit::Move { list, .. } => {
                self.changed(&list.uri);
                return;
            }
            Edit::Delete(list) => {
                self.changed(&list.uri);
                trf("已刪除  {0}", &[&list.name])
            }
        };
        self.out.push(Act::Toast(said));
    }

    fn changed(&mut self, uri: &str) {
        self.refresh = Some(Instant::now());
        self.out.push(Act::Forget(uri.to_string()));
    }

    /// 示範資料（截圖用）
    pub fn demo(&mut self, root: Root, rows: Vec<Row>) {
        self.roots.entry(root).or_default().put(rows);
    }

    pub fn demo_past(&mut self, past: &[&str]) {
        self.past = past.iter().map(|s| s.to_string()).collect();
        self.fill_past();
    }

    pub fn demo_searched(&mut self) {
        self.query = self.input.text.clone();
    }

    pub fn demo_list(&mut self) -> Option<&mut List> {
        self.list_mut()
    }
}

pub fn demo_detail(what: Album, rows: Vec<Row>) -> Sub {
    let mut list = List::default();
    list.put(rows);
    Sub::Detail { what, list, confirm: None }
}

fn msg(f: &Fail) -> String {
    match f {
        Fail::Msg(m) => m.clone(),
        Fail::Scope => tr("需要重新授權一次（設定 → 帳號）").into(),
    }
}

// ---------------------------------------------------------------- 網路

/// 改東西。做完連同結果送回來，畫面才知道要改回去的是哪一筆
#[derive(Clone, Debug)]
pub enum Edit {
    Save { what: Album, on: bool },
    Add { list: Album, song: Album },
    Create { name: String, song: Option<Album> },
    Rename { list: Album, name: String },
    Remove { list: Album, song: Album },
    Move { list: Album, from: u32, before: u32 },
    Delete(Album),
}

#[allow(clippy::large_enum_variant)]
enum Ask {
    Search { ticket: u64, q: String, kinds: Vec<Kind>, offset: u32 },
    Recent(u64),
    TopTracks(u64, u32),
    TopArtists(u64, u32),
    /// 專輯、清單、歌手的內容
    Inside { ticket: u64, what: Album, offset: u32, had: usize },
    Info(u64, Album),
    /// 這首歌的歌手（或專輯）
    Of { id: String, artist: bool },
    Saved(Vec<String>),
    Edit(Edit),
}

#[allow(clippy::large_enum_variant)]
enum Got {
    Page { ticket: u64, offset: u32, what: Option<Album>, res: Result<Page, Fail> },
    Found { ticket: u64, q: String, offset: u32, res: Result<Found, Fail> },
    Info(u64, Album),
    Open(Result<(Album, bool), Fail>),
    Saved(Vec<String>, Vec<bool>),
    Did(Edit, Result<Option<Album>, Fail>),
}

/// 丟掉就停：執行緒做完手上那件就結束，還沒收的結果跟著不見
struct Link {
    tx: Sender<Ask>,
    rx: Receiver<Got>,
}

impl Link {
    fn spawn(sp: Spotify) -> Self {
        let (tx, asks) = channel();
        let (out, rx) = channel();
        let _ = std::thread::Builder::new().name("hub".into()).spawn(move || work(&sp, &asks, &out));
        Self { tx, rx }
    }
}

fn work(sp: &Spotify, asks: &Receiver<Ask>, out: &Sender<Got>) {
    let mut me = String::new();
    while let Ok(first) = asks.recv() {
        let mut todo: Vec<Ask> = std::iter::once(first).chain(asks.try_iter()).collect();
        // 打字很快時前面幾次搜尋已經沒用了，只做最後那次
        let last = todo.iter().rposition(|a| matches!(a, Ask::Search { offset: 0, .. }));
        let mut i = 0;
        todo.retain(|a| {
            i += 1;
            !matches!(a, Ask::Search { offset: 0, .. }) || Some(i - 1) == last
        });
        for a in todo {
            if out.send(answer(sp, a, &mut me)).is_err() {
                return;
            }
        }
    }
}

fn answer(sp: &Spotify, a: Ask, me: &mut String) -> Got {
    let page = |ticket, offset, res: Result<Page, ApiError>, need: &str| Got::Page { ticket, offset, what: None, res: res.map_err(|e| fail(sp, &e, need)) };
    match a {
        Ask::Search { ticket, q, kinds, offset } => {
            // 只有清單要看是不是自己的；問不到不影響搜尋
            if me.is_empty() && kinds.contains(&Kind::Playlist) {
                *me = sp.me().map(|m| m.0).unwrap_or_default();
            }
            let res = sp.search(&q, &kinds, offset, me).map_err(|e| fail(sp, &e, ""));
            Got::Found { ticket, q, offset, res }
        }
        Ask::Recent(t) => page(t, 0, sp.recent(), "user-read-recently-played"),
        Ask::TopTracks(t, o) => page(t, o, sp.top_tracks(o), "user-top-read"),
        Ask::TopArtists(t, o) => page(t, o, sp.top_artists(o), "user-top-read"),
        Ask::Inside { ticket, what, offset, had } => {
            let res = if what.is_liked_songs() {
                sp.liked_tracks(offset, had)
            } else if what.is_artist() {
                sp.artist_albums(&what.id, offset)
            } else if what.is_playlist() {
                sp.playlist_tracks(&what.id, offset, had)
            } else {
                sp.album_tracks(&what.id, offset, had)
            };
            Got::Page { ticket, offset, res: res.map_err(|e| fail(sp, &e, "")), what: Some(what) }
        }
        Ask::Info(t, a) => {
            let got = if a.is_artist() { sp.artist(&a.id) } else { sp.album(&a.id) };
            Got::Info(t, got.ok().filter(|x| !x.name.is_empty()).unwrap_or(a))
        }
        Ask::Of { id, artist } => Got::Open(sp.track(&id).map(|t| (t, artist)).map_err(|e| fail(sp, &e, ""))),
        Ask::Saved(uris) => {
            // 歌手要另一個權限，混在一起問會整批被拒
            let ok: Vec<String> = if sp.granted("user-follow-read") { uris } else { uris.into_iter().filter(|u| !u.starts_with("spotify:artist:")).collect() };
            let res = if ok.is_empty() { Vec::new() } else { sp.saved(&ok).unwrap_or_default() };
            Got::Saved(ok, res)
        }
        Ask::Edit(e) => {
            let (res, need) = edit(sp, &e);
            Got::Did(e, res.map_err(|x| fail(sp, &x, need)))
        }
    }
}

/// 回傳結果，與這件事需要的權限
fn edit(sp: &Spotify, e: &Edit) -> (Result<Option<Album>, ApiError>, &'static str) {
    const LIST: &str = "playlist-modify-private playlist-modify-public";
    let none = |r: Result<(), ApiError>| r.map(|()| None);
    match e {
        Edit::Save { what, on } => {
            let need = if what.is_artist() { "user-follow-modify" } else if what.is_playlist() { LIST } else { "" };
            (none(sp.set_liked(&what.uri, *on)), need)
        }
        Edit::Add { list, song } => (none(sp.playlist_add(&list.id, &song.uri)), LIST),
        Edit::Create { name, song } => {
            let res = sp.create_playlist(name).and_then(|a| {
                if let Some(s) = song {
                    sp.playlist_add(&a.id, &s.uri)?;
                }
                Ok(Some(a))
            });
            (res, LIST)
        }
        Edit::Rename { list, name } => (none(sp.rename_playlist(&list.id, name)), LIST),
        Edit::Remove { list, song } => (none(sp.playlist_remove(&list.id, &song.uri)), LIST),
        Edit::Move { list, from, before } => (none(sp.playlist_move(&list.id, *from, *before)), LIST),
        // Spotify 沒有「刪除」：自己的清單取消追蹤就等於刪掉，90 天內在官網救得回來
        Edit::Delete(list) => (none(sp.set_liked(&list.uri, false)), LIST),
    }
}

fn fail(sp: &Spotify, e: &ApiError, need: &str) -> Fail {
    if matches!(e, ApiError::Status(401 | 403)) && !need.is_empty() && !sp.granted(need) {
        return Fail::Scope;
    }
    Fail::Msg(match e {
        ApiError::NotAuthed => tr("還沒登入 Spotify（按 , 開設定登入）").into(),
        ApiError::RateLimited { .. } => tr("Spotify 請求配額用完了，晚點再試").into(),
        ApiError::NotReadable => tr("Spotify 不開放讀取這個播放清單的內容").into(),
        ApiError::Status(403) => tr("Spotify 不允許這個動作").into(),
        ApiError::Status(404) => tr("Spotify 上找不到這個項目").into(),
        e => trf("讀取失敗：{0}", &[e]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakeapi::{Fake, Reply, ok, status, wait};
    use serde_json::{Value, json};

    fn song(id: &str) -> Value {
        json!({ "id": id, "uri": format!("spotify:track:{id}"), "name": id, "type": "track", "artists": [{ "id": "ar", "name": "甲" }],
                "album": { "name": "專", "uri": "spotify:album:al", "images": [] } })
    }

    fn mine() -> Album {
        Album { id: "p".into(), uri: "spotify:playlist:p".into(), name: "我的".into(), kind: "playlist".into(), own: true, edit: true, tracks: 4, ..Default::default() }
    }

    fn spin(h: &mut Hub, sp: &Spotify) {
        h.tick(0.05, sp, (h.queue_rev, &Queue::default));
    }

    fn until(h: &mut Hub, sp: &Spotify, what: &str, f: impl Fn(&Hub) -> bool) {
        wait(what, || {
            spin(h, sp);
            f(h)
        });
    }

    fn names(h: &Hub) -> Vec<String> {
        h.list().unwrap().rows.iter().map(|r| r.item().map_or("-".into(), |a| a.name.clone())).collect()
    }

    fn opened(rule: impl Fn(&str, &str) -> Reply + Send + Sync + 'static) -> (Fake, Spotify, Hub) {
        let f = Fake::new(rule);
        let sp = f.spotify(3600.0);
        let mut h = Hub { view: 400.0, ..Default::default() };
        h.show(None, &sp, &[mine()]);
        (f, sp, h)
    }

    /// 四首歌的清單
    fn with_list() -> (Fake, Spotify, Hub) {
        let (f, sp, mut h) = opened(|w, _| match w {
            "GET /playlists/p/items" => ok(json!({ "total": 4, "items": (["a", "b", "c", "d"].map(|i| json!({ "item": song(i) }))) })),
            w if w.contains("/playlists/p/items") => ok(json!({})),
            _ => ok(json!([])),
        });
        h.open_item(mine());
        until(&mut h, &sp, "曲目", |h| h.list().unwrap().rows.len() == 4);
        (f, sp, h)
    }

    #[test]
    fn 按了搜尋才找_清空只清框() {
        let (f, sp, mut h) = opened(|w, _| match w {
            "GET /search" => ok(json!({ "tracks": { "total": 1, "items": [song("x")] } })),
            _ => ok(json!({ "id": "me" })),
        });
        for c in ["a", "b", "c"] {
            h.type_str(c);
            spin(&mut h, &sp);
        }
        std::thread::sleep(Duration::from_millis(400));
        spin(&mut h, &sp);
        assert!(f.reqs("GET /search").is_empty() && !h.searched());
        assert_eq!(h.tab, Tab::Home, "送出之前留在原本那頁");
        h.act(H::Search);
        assert_eq!(h.tab, Tab::Search);
        until(&mut h, &sp, "結果", |h| h.list().is_some_and(|l| !l.rows.is_empty()));
        assert_eq!(names(&h), ["-", "x"]);
        assert_eq!(f.reqs("GET /search").len(), 1);
        // 清空：換成最近搜尋，空的不會送出去；結果還留著，打字就回來
        h.act(H::Clear);
        h.act(H::Search);
        assert!(h.input.text.is_empty() && h.on_past());
        h.type_str("d");
        assert_eq!(names(&h), ["-", "x"]);
        // 找過的不用再問
        h.search_for("d");
        h.search_for("abc");
        assert_eq!(names(&h), ["-", "x"]);
        wait("只多問了 d", || f.reqs("GET /search").len() == 2);
    }

    fn past(h: &Hub) -> Vec<String> {
        let l = h.list().unwrap();
        l.rows.iter().map(|r| if let Row::Past(q) = r { q.clone() } else { "?".into() }).collect()
    }

    #[test]
    fn 最近搜尋_新的在前_存得住_刪得掉() {
        let (f, sp, mut h) = opened(|w, _| match w {
            "GET /search" => ok(json!({ "tracks": { "total": 1, "items": [song("x")] } })),
            _ => ok(json!({ "id": "me" })),
        });
        let file = f.paths.cache.join("searches.json");
        h.past_file = Some(file.clone());
        h.show(Some(Tab::Search), &sp, &[]);
        assert!(!h.on_past(), "還沒找過就是空的一頁");
        for q in ["a", "Bee", "c", " bee ", "c"] {
            h.search_for(q);
        }
        assert!(!h.on_past(), "框裡有字就看結果");
        until(&mut h, &sp, "結果", |h| h.list().is_some_and(|l| !l.loading && !l.rows.is_empty()));
        h.act(H::Clear);
        assert_eq!(past(&h), ["c", "bee", "a"]);
        // 重開程式還在，換帳號也在
        let mut h = Hub { view: 400.0, ..Hub::new(file.clone()) };
        h.show(Some(Tab::Search), &sp, &[]);
        assert_eq!(past(&h), ["c", "bee", "a"]);
        // 沒選就按 Enter 不會自己挑一筆；選了才找
        h.key(&Key::Named(NamedKey::Enter), false, false);
        assert!(h.input.text.is_empty());
        h.act(H::Row(2));
        assert_eq!((h.input.text.as_str(), h.searched(), h.on_past()), ("a", true, false));
        h.act(H::Clear);
        assert_eq!(past(&h), ["a", "c", "bee"]);
        // 鍵盤：↓ 亮出來、Delete 刪掉，停在原處
        h.key(&Key::Named(NamedKey::ArrowDown), false, false);
        h.key(&Key::Named(NamedKey::ArrowDown), false, false);
        h.key(&Key::Named(NamedKey::Delete), false, false);
        assert_eq!(past(&h), ["a", "bee"]);
        assert_eq!(h.list().map(|l| (l.at, l.keyed)), Some((1, true)));
        assert_eq!(config::read_json::<Vec<String>>(&file), ["a", "bee"]);
        // 刪掉剛剛找的那筆，它的結果也不留
        h.act(H::Remove(0));
        assert!(!h.searched());
        for i in 0..KEEP_PAST + 3 {
            h.search_for(&format!("q{i}"));
        }
        h.act(H::Clear);
        assert_eq!((past(&h).len(), past(&h)[0].as_str()), (KEEP_PAST, "q12"));
        h.act(H::Wipe);
        assert!(!h.on_past() && !h.searched() && h.list().is_none_or(|l| l.rows.is_empty()));
        assert!(!file.exists());
    }

    #[test]
    fn 第一次_enter_是找_第二次才播() {
        let (_f, sp, mut h) = opened(|w, _| if w == "GET /search" { ok(json!({ "tracks": { "total": 1, "items": [song("x")] } })) } else { ok(json!({})) });
        h.type_str("a");
        h.key(&Key::Named(NamedKey::Enter), false, false);
        assert!(!h.out.iter().any(|a| matches!(a, Act::Cmd(Cmd::PlayTrack { .. }))));
        until(&mut h, &sp, "結果", |h| !h.list().unwrap().loading);
        h.key(&Key::Named(NamedKey::Enter), false, false);
        assert!(matches!(h.out.last(), Some(Act::Cmd(Cmd::PlayTrack { uri, .. })) if uri == "spotify:track:x"));
    }

    #[test]
    fn 少權限的頁面說要重新授權() {
        let (_f, sp, mut h) = opened(|_, _| status(403));
        until(&mut h, &sp, "錯誤", |h| h.list().unwrap().err.is_some());
        assert_eq!(h.list().unwrap().err, Some(Fail::Scope));
        h.act(H::Retry);
        assert!(matches!(h.out.last(), Some(Act::Cmd(Cmd::Login))));
    }

    #[test]
    fn 移動_位置跟著換_送出的是移動前的位置() {
        let (f, sp, mut h) = with_list();
        // a b c d：把 a 拖到 c 後面
        h.act(H::Grip(0));
        h.drag_to(ROW * 3.0 - 5.0);
        assert_eq!(h.drag.as_ref().unwrap().to, 3);
        h.drop_row();
        assert_eq!(names(&h), ["b", "c", "a", "d"]);
        let pos = |h: &Hub| h.list().unwrap().rows.iter().map(|r| r.item().unwrap().pos.unwrap()).collect::<Vec<_>>();
        assert_eq!(pos(&h), [0, 1, 2, 3]);
        // 再把 d 用鍵盤往上移一格
        h.key(&Key::Named(NamedKey::End), false, false);
        h.key(&Key::Named(NamedKey::ArrowUp), false, true);
        assert_eq!(names(&h), ["b", "c", "d", "a"]);
        assert_eq!((pos(&h), h.list().unwrap().at), (vec![0, 1, 2, 3], 2));
        wait("兩次都送出", || f.reqs("PUT /playlists/p/items").len() == 2);
        let body = |i: usize| serde_json::from_str::<Value>(&f.reqs("PUT /playlists/p/items")[i].body).unwrap();
        assert_eq!(body(0), json!({ "range_start": 0, "insert_before": 3 }));
        assert_eq!(body(1), json!({ "range_start": 3, "insert_before": 2 }));
        until(&mut h, &sp, "重抓收藏", |h| h.out.iter().any(|a| matches!(a, Act::Cmd(Cmd::RefreshQuiet))));
        assert!(h.out.iter().any(|a| matches!(a, Act::Forget(u) if u == "spotify:playlist:p")));
    }

    #[test]
    fn 移除一首_後面的補上() {
        let (f, _sp, mut h) = with_list();
        h.act(H::Remove(1));
        assert_eq!(names(&h), ["a", "c", "d"]);
        assert_eq!(h.item(2).unwrap().pos, Some(2));
        wait("送出", || f.reqs("DELETE /playlists/p/items").len() == 1);
    }

    #[test]
    fn 移除時還在路上的下一頁不算數() {
        let (_f, _sp, mut h) = with_list();
        let page = |ticket, id: &str, pos| Got::Page {
            ticket,
            offset: 4,
            what: Some(mine()),
            res: Ok(Page { items: vec![Album { uri: format!("spotify:track:{id}"), name: id.into(), kind: "track".into(), pos: Some(pos), ..Default::default() }], next: None, total: 5 }),
        };
        let l = h.list_mut().unwrap();
        l.next = Some(4);
        h.load_more(4);
        let old = h.list().unwrap().ticket;
        h.act(H::Remove(1));
        h.take(page(old, "e", 4));
        assert_eq!(names(&h), ["a", "c", "d"], "移除前的那頁位置不對，不能接上");
        let l = h.list().unwrap();
        assert!(!l.loading && l.next == Some(3), "照新的位置重拿");
        h.load_more(3);
        h.take(page(h.list().unwrap().ticket, "e", 3));
        assert_eq!(names(&h), ["a", "c", "d", "e"]);
        assert_eq!(h.item(3).unwrap().pos, Some(3));
    }

    #[test]
    fn 改找別的之後_上一個搜尋的下一頁不接上來() {
        let (_f, sp, mut h) = opened(|w, _| if w == "GET /search" { ok(json!({ "tracks": { "total": 1, "items": [song("x")] } })) } else { ok(json!({})) });
        for q in ["b", "a"] {
            h.search_for(q);
            until(&mut h, &sp, "結果", |h| !h.list().unwrap().loading && !h.list().unwrap().rows.is_empty());
        }
        h.act(H::Chip(1));
        assert_eq!(names(&h), ["x"]);
        // a 的下一頁還在路上，換回找過的 b
        let ticket = h.next_ticket();
        h.list_mut().unwrap().ticket = ticket;
        h.search_for("b");
        h.act(H::Chip(1));
        let mut late = h.cache.back().unwrap().1.clone();
        late.best = None;
        let got = |q: &str| Got::Found { ticket, q: q.into(), offset: 20, res: Ok(late.clone()) };
        h.take(got("a"));
        assert_eq!(names(&h), ["x"]);
        h.take(got("b"));
        assert_eq!(names(&h), ["x", "x"], "同一個搜尋的照樣接");
    }

    #[test]
    fn 改不動就換回原樣() {
        let (_f, sp, mut h) = opened(|w, _| match w {
            "GET /playlists/p/items" => ok(json!({ "total": 2, "items": [{ "item": song("a") }, { "item": song("b") }] })),
            "DELETE /playlists/p/items" => status(403),
            _ => ok(json!([])),
        });
        h.open_item(mine());
        until(&mut h, &sp, "曲目", |h| h.list().unwrap().rows.len() == 2);
        h.act(H::Remove(0));
        assert_eq!(names(&h), ["b"]);
        until(&mut h, &sp, "換回來", |h| h.list().unwrap().rows.len() == 2);
        assert!(h.out.iter().any(|a| matches!(a, Act::Toast(_))));
    }

    #[test]
    fn 刪清單要按兩次_別人的不能改() {
        let (f, _sp, mut h) = with_list();
        h.act(H::Delete);
        assert!(h.confirming() && !h.stack.is_empty());
        h.act(H::Delete);
        assert!(h.stack.is_empty());
        wait("送出", || f.reqs("DELETE /me/library").len() == 1);
        h.open_item(Album { uri: "spotify:playlist:q".into(), id: "q".into(), edit: false, ..mine() });
        assert!(!h.editable());
        h.act(H::Delete);
        h.act(H::Delete);
        assert_eq!(h.stack.len(), 1);
    }

    #[test]
    fn 加進新的清單() {
        let (f, sp, mut h) = with_list();
        h.act(H::Add(2));
        assert_eq!(names(&h), ["-", "我的"]);
        h.act(H::Row(0));
        assert!(h.typing());
        h.type_str("新的");
        h.key(&Key::Named(NamedKey::Enter), false, false);
        assert!(matches!(h.stack.last(), Some(Sub::Detail { .. })), "回到原本那頁");
        until(&mut h, &sp, "做完", |h| h.out.iter().any(|a| matches!(a, Act::Toast(_))));
        assert_eq!(f.reqs("POST /me/playlists").len(), 1);
    }

    #[test]
    fn 待播分段_點第三首跳三次() {
        let (_f, sp, mut h) = opened(|_, _| ok(json!([])));
        h.close();
        h.show_side(&sp, &[]);
        assert!(matches!(h.out.last(), Some(Act::Cmd(Cmd::WantQueue(true)))));
        let s = |n: &str| Album { name: n.into(), uri: format!("spotify:track:{n}"), kind: "track".into(), ..Default::default() };
        let q = || Queue {
            now: Some(s("n")),
            next: vec![(Source::Queued, s("a"), "1".into()), (Source::Context, s("b"), "2".into()), (Source::Context, s("c"), "3".into())],
        };
        h.tick(0.05, &sp, (7, &q));
        let rows: Vec<_> = h.side_list().unwrap().rows.iter().map(|r| r.item().map_or("-", |a| a.name.as_str())).collect();
        assert_eq!(rows, ["-", "n", "-", "a", "-", "b", "c"]);
        h.act_side(H::Row(6));
        assert!(matches!(h.out.last(), Some(Act::Cmd(Cmd::SkipTo { n: 3, uid })) if uid == "3"));
        h.act_side(H::Row(1));
        assert!(matches!(h.out.last(), Some(Act::Cmd(Cmd::Toggle))));
    }

    #[test]
    fn 從待播打開的內頁_退出就關掉_待播還在() {
        let (_f, sp, mut h) = opened(|_, _| ok(json!([])));
        let s = Album { name: "a".into(), uri: "spotify:track:a".into(), kind: "track".into(), artist_id: "ar".into(), ..Default::default() };
        let q = || Queue { now: Some(s.clone()), next: Vec::new() };
        h.close();
        h.show_side(&sp, &[mine()]);
        h.tick(0.05, &sp, (7, &q));
        h.act_side(H::Artist(1));
        assert!(h.open && matches!(h.stack.last(), Some(Sub::Detail { what, .. }) if what.is_artist()));
        h.act(H::Back);
        assert!(!h.open && h.side);
        assert!(!h.stack.is_empty(), "退場時還要畫這一頁，不能閃出首頁");
        h.act_side(H::Add(1));
        assert_eq!((h.stack.len(), names(&h)), (1, vec!["-".into(), "我的".into()]));
        h.act(H::Row(1));
        assert!(!h.open && h.side);
        h.act_side(H::Add(1));
        h.act(H::Row(0));
        h.type_str("新的");
        h.act(H::Done);
        assert!(!h.open && matches!(h.stack.last(), Some(Sub::Name { .. })));
        // 面板本來就開著的話回到原本那頁
        h.show(Some(Tab::Search), &sp, &[mine()]);
        h.act_side(H::Artist(1));
        h.act(H::Back);
        assert!(h.open && h.tab == Tab::Search);
    }

    #[test]
    fn 換帳號後待播重填() {
        let (_f, sp, mut h) = opened(|_, _| ok(json!([])));
        let s = Album { name: "a".into(), uri: "spotify:track:a".into(), kind: "track".into(), ..Default::default() };
        let q = || Queue { now: Some(s.clone()), next: Vec::new() };
        h.show_side(&sp, &[]);
        h.tick(0.05, &sp, (7, &q));
        sp.logout();
        h.tick(0.05, &sp, (7, &q));
        assert_eq!(h.side_list().unwrap().rows.len(), 2);
    }

    #[test]
    fn 收藏先亮_失敗改回來() {
        let (_f, sp, mut h) = opened(|w, _| if w == "PUT /me/library" { status(500) } else { ok(json!([])) });
        h.demo(Root::Recent, vec![Row::Item(Album { uri: "spotify:track:a".into(), kind: "track".into(), ..Default::default() })]);
        h.act(H::Like(0));
        assert_eq!(h.saved.get("spotify:track:a"), Some(&true));
        until(&mut h, &sp, "改回來", |h| h.saved.get("spotify:track:a") == Some(&false));
    }

    #[test]
    fn 換帳號後看過的都清掉() {
        let (_f, sp, mut h) = with_list();
        h.saved.insert("x".into(), true);
        sp.logout();
        spin(&mut h, &sp);
        assert!(h.stack.is_empty() && h.saved.is_empty());
    }

    #[test]
    fn 鍵盤選列跳過標題() {
        let mut l = List::default();
        let it = || Row::Item(Album::default());
        l.put(vec![Row::Head("甲"), it(), Row::Head("乙"), it(), it()]);
        l.step(1, 100.0);
        assert_eq!(l.at, 1, "第一下只是亮出來");
        l.step(1, 100.0);
        assert_eq!(l.at, 3);
        l.step(i32::MAX / 2, 100.0);
        assert_eq!((l.at, l.to), (4, l.height() - 100.0));
        l.step(i32::MIN / 2, 100.0);
        assert_eq!((l.at, l.to), (1, 0.0), "回到頂要看得到標題");
    }
}
