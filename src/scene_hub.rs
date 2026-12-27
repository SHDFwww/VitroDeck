//! 瀏覽面板與右側待播清單的畫面。狀態在 `hub.rs`。
//!
//! 哪一塊點下去是什麼，跟著畫的時候一起記進 [`Hub::hits`]：列的位置要看捲到哪裡、字多寬，
//! 分開算兩次遲早會對不上。清單的高度全用沒乘字級倍率的像素算，畫的時候才乘。

use glyphon::TextBounds;

use crate::anim::lerp;
use crate::art::ArtCache;
use crate::canvas::Canvas;
use crate::gfx;
use crate::glass::Panel;
use crate::hub::{FOUND, Fail, H, HOME, Hub, Naming, Root, Row, Sub, Tab};
use crate::i18n::{tr, trf};
use crate::icons::Svg;
use crate::quad::{Quad, QuadRenderer};
use crate::scene_search::{FitCache, draw_input};
use crate::spotify::Album;
use crate::text::Text;
use crate::theme::{self, ty};
use crate::ui::{self, Rect};
use crate::widgets::{self, Kind, Paint, State};

const PAD: f32 = 20.0;
/// 面板最寬、離視窗上緣、離控制列
const MAX_W: f32 = 860.0;
const TOP: f32 = 24.0;
const ABOVE_BAR: f32 = 12.0;
/// 待播清單的寬（最多佔視窗這麼多，不要蓋到中間那張封面）、離視窗右緣
const SIDE_W: f32 = 360.0;
const SIDE_PART: f32 = 0.31;
const SIDE_GAP: f32 = 16.0;
/// 旁邊至少剩這麼寬，瀏覽面板與待播清單才並排；再窄就只看得到瀏覽面板
const BESIDE: f32 = 560.0;
/// 列上的小圖示鈕
const BTN: f32 = 34.0;
const COVER: f32 = 42.0;
/// 瀏覽面板進出場時從上面滑多少（從下面來會壓到控制列）。待播清單是整塊從右緣進出
const DROP: f32 = 40.0;
const GRIP: f32 = 24.0;

/// 畫的時候要的、不在 `Hub` 裡的東西
pub struct View<'a> {
    pub art: &'a mut ArtCache,
    pub fit: &'a mut FitCache,
    pub hover: Option<H>,
    /// 正在播的曲目 URI
    pub playing: &'a str,
    pub caret_on: bool,
    /// 出現到幾成：0 還沒來、1 就定位
    pub show: f32,
    /// 待播清單出現到幾成，瀏覽面板跟著讓位
    pub side: f32,
    /// 底下有沒有控制列要讓開
    pub bar: bool,
}

/// `side`：待播清單出現到幾成，跟著往旁邊讓
pub fn panel(fw: f32, fh: f32, k: f32, bar: bool, side: f32) -> Rect {
    let bottom = if bar { fh - 78.0 - ABOVE_BAR } else { fh - TOP };
    let most = MAX_W * k.clamp(1.0, 1.25);
    let room = side_panel(fw, fh, k).x;
    let w = (fw * 0.86).min(most).max(420.0f32.min(fw - 16.0));
    let mut x = (fw - w) * 0.5;
    let mut w = w;
    if side > 0.0 && beside(fw, k) {
        let to = (room - SIDE_GAP * 2.0).min(most);
        x = lerp(x, (room - to) * 0.5, side);
        w = lerp(w, to, side);
    }
    Rect::new(x, TOP, w, (bottom - TOP).max(200.0))
}

/// 兩塊放不放得下並排
pub fn beside(fw: f32, k: f32) -> bool {
    side_panel(fw, 0.0, k).x - SIDE_GAP * 2.0 >= BESIDE
}

/// 待播清單。只在封面流那頁，底下一定有控制列
pub fn side_panel(fw: f32, fh: f32, k: f32) -> Rect {
    let w = (SIDE_W * k.clamp(1.0, 1.25)).min((fw * SIDE_PART).max(300.0)).min(fw - SIDE_GAP * 2.0);
    Rect::new(fw - SIDE_GAP - w, TOP, w, (fh - 78.0 - ABOVE_BAR - TOP).max(200.0))
}

/// 回傳游標的畫面座標（輸入法的候選窗要貼著它），沒有輸入框時是 `None`
pub fn render(cv: Canvas, hub: &mut Hub, v: View) -> anyhow::Result<Option<(f32, f32)>> {
    draw(cv, hub, v, false)
}

/// 右側的待播清單
pub fn render_side(cv: Canvas, hub: &mut Hub, v: View) -> anyhow::Result<()> {
    draw(cv, hub, v, true).map(|_| ())
}

fn draw(cv: Canvas, hub: &mut Hub, v: View, side: bool) -> anyhow::Result<Option<(f32, f32)>> {
    let Canvas { gpu, target, quads, glass, text } = cv;
    let (w, h) = (target.width, target.height);
    let (fw, fh) = gfx::logical(w, h);
    quads.begin(gpu);
    text.begin();
    let k = text.font_scale();
    // 整塊連同裡面的東西一起滑，玻璃跟字才不會各走各的
    let away = 1.0 - v.show;
    let mut pn = if side { side_panel(fw, fh, k) } else { panel(fw, fh, k, v.bar, v.side) };
    if side {
        pn.x += (pn.w + SIDE_GAP) * away;
    } else {
        pn.y -= DROP * away;
    }
    // 玻璃先起霧，字再浮出來：不然途中字會跟後面的封面疊在一起
    let fog = (v.show * 1.6).min(1.0);
    let alpha = ((v.show - 0.25) / 0.6).clamp(0.0, 1.0);

    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("hub") });
    let backdrop = glass.blur_scene(gpu, &mut enc, target, theme::GLASS_PICKER.sigma);
    let sharp = glass.sharp_scene(gpu, &mut enc, target);
    glass.begin();
    glass.push(
        Panel::new(pn.x, pn.y, pn.w, pn.h).radius(theme::radius::SHEET).style(&theme::GLASS_PICKER).tint(theme::sheet_tint()).materialize(fog),
    );
    quads.set_fx(alpha, 0.0);
    text.set_fx(alpha, 0.0);

    let mut p = Page { gpu, quads, text, v, k, side, alpha, hits: vec![(pn, None)] };
    let (caret, top) = if side { (None, p.side_head(&pn)) } else { p.head(hub, &pn) };
    let list = Rect::new(pn.x + PAD - 8.0, top, pn.w - PAD * 2.0 + 16.0, pn.y + pn.h - 12.0 - top);
    if side {
        hub.side_view = list.h / k;
    } else {
        hub.view = list.h / k;
    }
    p.v.fit.tidy(k);
    let Page { quads, text, .. } = &mut p;
    let _ = text;
    {
        let mut pass = gfx::pass(&mut enc, &target.view, "hub-glass", None);
        glass.render(gpu, &mut pass, &backdrop, &sharp, w, h);
        quads.flush(gpu, &mut pass, w, h);
    }
    p.list(hub, &list);
    let Page { quads, text, hits, .. } = p;
    quads.set_fx(1.0, 0.0);
    text.set_fx(1.0, 0.0);
    text.prepare(gpu, w, h)?;
    {
        let mut pass = gfx::pass(&mut enc, &target.view, "hub", None);
        // 封面與反白是方塊，沒有自己的裁切框
        let s = gfx::scale();
        let cut = |a: f32, max: u32| ((a * s).round().max(0.0) as u32).min(max);
        let (x0, y0, x1, y1) = (cut(list.x, w), cut(list.y, h), cut(list.x + list.w + 12.0, w), cut(list.y + list.h, h));
        if x1 > x0 && y1 > y0 {
            pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
            quads.flush(gpu, &mut pass, w, h);
            pass.set_scissor_rect(0, 0, w, h);
        }
        text.render(&mut pass)?;
    }
    quads.upload(gpu, w, h);
    gpu.queue.submit([enc.finish()]);
    if side {
        hub.side_hits = hits;
        return Ok(None);
    }
    hub.hits = hits;
    hub.area = list;
    hub.scale = k;
    Ok(caret)
}

struct Page<'a, 'v> {
    gpu: &'a gfx::Gpu,
    quads: &'a mut QuadRenderer,
    text: &'a mut Text,
    v: View<'v>,
    k: f32,
    /// 畫的是待播清單
    side: bool,
    alpha: f32,
    hits: Vec<(Rect, Option<H>)>,
}

impl Page<'_, '_> {
    fn hot(&self, h: H) -> bool {
        self.v.hover == Some(h)
    }

    fn hit(&mut self, r: Rect, h: H) {
        self.hits.push((r, Some(h)));
    }

    fn icon(&mut self, r: Rect, icon: Svg, on: bool, h: H) {
        let hot = self.hot(h);
        ui::svg_button(self.gpu, self.quads, self.text, &r, BTN, icon, on, false, true, hot, false);
        self.hit(r, h);
    }

    fn button(&mut self, r: Rect, label: &str, kind: Kind, h: H) {
        let st = State { hot: self.hot(h), ..Default::default() };
        widgets::button(&mut Paint::new(self.gpu, self.quads, self.text), &r, label, kind, st);
        self.hit(r, h);
    }

    /// 一行字，截到放得下。回傳畫了多寬
    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, s: &str, x: f32, cy: f32, t: theme::Type, w: f32, c: [f32; 4], weight: u16, clip: Option<TextBounds>) -> f32 {
        if w < 8.0 || s.is_empty() {
            return 0.0;
        }
        let s = self.v.fit.get(self.text, s, t.size, t.line, w, weight);
        self.text.push(&s, x, cy - t.line * 0.5, t.size, t.line, c, weight, None, clip);
        self.text.measure_weight(&s, t.size, t.line, None, weight).0
    }

    fn cover(&mut self, a: &Album, r: Rect) {
        let round = if a.is_artist() { r.h * 0.5 } else { theme::radius::SM };
        let url = if a.art_sm.is_empty() { &a.art } else { &a.art_sm };
        let tex = self.v.art.get(url);
        let size = tex.texture().size();
        let q = Quad::new(r.x, r.y, r.w, r.h).radius(round);
        // 歌手照片與有些清單封面不是正方形
        self.quads.push_tex(q.textured().cover(size.width as f32, size.height as f32), &tex);
    }

    // ---------------------------------------------------------------- 上半

    /// 待播清單的標題與關閉鈕。回傳清單從哪裡開始
    fn side_head(&mut self, pn: &Rect) -> f32 {
        let bh = 36.0 * self.k.min(1.3);
        let (x, y) = (pn.x + PAD, pn.y + 16.0);
        let close = Rect::new(pn.x + pn.w - PAD - BTN + 6.0, y + (bh - BTN) * 0.5, BTN, BTN);
        self.icon(close, Svg::Close, false, H::Close);
        self.line(tr("待播"), x, y + bh * 0.5, ty::TITLE, close.x - 8.0 - x, theme::ink(0.95), 600, None);
        y + bh + 4.0
    }

    /// 回傳（游標, 清單從哪裡開始）
    fn head(&mut self, hub: &Hub, pn: &Rect) -> (Option<(f32, f32)>, f32) {
        let k = self.k;
        let (left, right) = (pn.x + PAD, pn.x + pn.w - PAD);
        let bh = 36.0 * k.min(1.3);
        let y = pn.y + 16.0;
        let close = Rect::new(right - BTN + 6.0, y + (bh - BTN) * 0.5, BTN, BTN);
        self.icon(close, Svg::Close, false, H::Close);
        let end = close.x - 10.0;
        let Some(sub) = hub.stack.last() else { return self.root_head(hub, Rect::new(left, y, end - left, bh), right) };

        let back = Rect::new(left - 6.0, y + (bh - BTN) * 0.5, BTN, BTN);
        self.icon(back, Svg::ChevronLeft, false, H::Back);
        let x = back.x + BTN + 8.0;
        let (cy, title) = (y + bh * 0.5, ty::TITLE);
        match sub {
            Sub::Pick { song, .. } => {
                let s = trf("加入清單  {0}", &[&song.name]);
                self.line(&s, x, cy, title, end - x, theme::ink(0.95), 600, None);
                (None, y + bh + 12.0)
            }
            Sub::Name { why, input } => {
                let s = if matches!(why, Naming::New(_)) { tr("新增清單") } else { tr("重新命名") };
                self.line(s, x, cy, title, end - x, theme::ink(0.95), 600, None);
                let r = Rect::new(left, y + bh + 16.0, right - left, bh);
                let label = tr("完成");
                let bw = widgets::button_width(self.text, label).max(76.0);
                let caret = self.field(Rect::new(r.x, r.y, r.w - bw - 10.0, r.h), input, tr("清單名稱"), hub.picked, false);
                self.button(Rect::new(r.x + r.w - bw, r.y, bw, r.h), label, Kind::Primary, H::Done);
                (Some(caret), r.y + bh + 12.0)
            }
            Sub::Detail { what, .. } => {
                let c = 84.0 * k.min(1.3);
                let r = Rect::new(x, y, c, c);
                self.cover(what, r);
                let tx = r.x + c + 16.0;
                let name = if what.is_liked_songs() { tr("已按讚的歌曲") } else { &what.name };
                self.line(name, tx, y + 14.0 * k, title, end - tx, theme::ink(0.95), 600, None);
                // 副標：專輯是歌手與年份，清單是建立的人與首數
                let sy = y + 39.0 * k;
                let mut sx = tx;
                if !what.artist.is_empty() {
                    let link = !what.artist_id.is_empty();
                    let hot = link && self.hot(H::HeadArtist);
                    let w = self.line(&what.artist, sx, sy, ty::BODY_S, (end - tx) * 0.6, theme::ink(if hot { 1.0 } else { 0.6 }), 400, None);
                    if link {
                        self.hit(Rect::new(sx, sy - 10.0 * k, w, 20.0 * k), H::HeadArtist);
                    }
                    sx += w;
                }
                let mut rest = Vec::new();
                if !what.year.is_empty() {
                    rest.push(what.year.clone());
                }
                if what.tracks > 0 && !what.is_artist() {
                    rest.push(trf("{0} 首", &[&what.tracks]));
                }
                if !rest.is_empty() {
                    let s = format!("{}{}", if sx > tx { "  ·  " } else { "" }, rest.join("  ·  "));
                    self.line(&s, sx, sy, ty::BODY_S, end - sx, theme::ink(0.6), 400, None);
                }
                let by = y + c - 30.0 * k.min(1.2);
                let bh = 30.0 * k.min(1.2);
                let label = if what.is_artist() { tr("播放熱門歌曲") } else { tr("播放全部") };
                let bw = widgets::button_width(self.text, label).max(76.0);
                self.button(Rect::new(tx, by.max(sy + 14.0 * k), bw, bh), label, Kind::Primary, H::Play);
                let mut bx = tx + bw + 8.0;
                let mut next = |w: f32| {
                    let r = Rect::new(bx, by.max(sy + 14.0 * k) + (bh - BTN) * 0.5, w, BTN);
                    bx += w + 2.0;
                    r
                };
                if hub.editable() {
                    self.icon(next(BTN), Svg::Pencil, false, H::Rename);
                    if hub.confirming() {
                        let s = tr("再按一次刪除");
                        let w = widgets::button_width(self.text, s);
                        let r = next(w);
                        self.button(Rect::new(r.x + 4.0, r.cy() - bh * 0.5, w, bh), s, Kind::Danger, H::Delete);
                    } else {
                        self.icon(next(BTN), Svg::Trash, false, H::Delete);
                    }
                } else if !what.is_liked_songs() {
                    let on = hub.saved.get(&what.uri).copied().unwrap_or(false);
                    self.icon(next(BTN), if on { Svg::HeartFilled } else { Svg::Heart }, on, H::Save);
                }
                (None, (y + c).max(by.max(sy + 14.0 * k) + bh) + 14.0)
            }
        }
    }

    /// 分頁＋搜尋框＋搜尋鈕，底下一排種類
    fn root_head(&mut self, hub: &Hub, r: Rect, right: f32) -> (Option<(f32, f32)>, f32) {
        let labels = Tab::LABELS.map(tr);
        let sel = Tab::ALL.iter().position(|t| *t == hub.tab).unwrap_or(0);
        let sw = widgets::segmented_width(self.text, &labels).min(r.w * 0.5);
        let seg = Rect::new(r.x, r.y, sw, r.h);
        let hot = (0..labels.len()).find(|i| self.hot(H::Tab(*i)));
        let st = State { hot: hot.is_some(), ..Default::default() };
        widgets::segmented(&mut Paint::new(self.gpu, self.quads, self.text), &seg, &labels, sel as f32, hot, st);
        for (i, s) in widgets::segments(&seg, labels.len()).into_iter().enumerate() {
            self.hit(s, H::Tab(i));
        }
        let go = tr("搜尋");
        let gw = widgets::button_width(self.text, go).max(68.0);
        let f = Rect::new(seg.x + sw + 12.0, r.y, r.x + r.w - seg.x - sw - 20.0 - gw, r.h);
        let caret = self.field(f, &hub.input, tr("想聽什麼"), hub.picked, true);
        self.button(Rect::new(f.x + f.w + 8.0, r.y, gw, r.h), go, Kind::Primary, H::Search);

        let mut top = r.y + r.h + 12.0;
        let (chips, on): (&[(Root, &str)], usize) = match hub.tab {
            Tab::Home => (&HOME, hub.home),
            Tab::Search => (&FOUND, hub.found),
        };
        let ch = 28.0 * self.k.min(1.3);
        if hub.on_past() {
            // 還沒有結果可以分種類，那一排換成標題與全部清除
            let label = tr("全部清除");
            let w = widgets::button_width(self.text, label);
            self.button(Rect::new(right - w, top, w, ch), label, Kind::Normal, H::Wipe);
            self.line(tr("最近搜尋"), r.x + 2.0, top + ch * 0.5, ty::CAPTION, right - w - r.x - 12.0, theme::ink(0.5), 600, None);
            return (Some(caret), top + ch + 10.0);
        }
        let mut x = r.x;
        for (i, (_, label)) in chips.iter().enumerate() {
            let label = tr(label);
            let w = widgets::button_width(self.text, label);
            if x + w > right && x > r.x {
                x = r.x;
                top += ch + 6.0;
            }
            self.button(Rect::new(x, top, w, ch), label, if i == on { Kind::Primary } else { Kind::Normal }, H::Chip(i));
            x += w + 8.0;
        }
        (Some(caret), top + ch + 10.0)
    }

    /// `clear`：有字的時候右邊多一顆清空
    fn field(&mut self, r: Rect, input: &crate::search::Input, hint: &str, picked: bool, clear: bool) -> (f32, f32) {
        self.quads.push(Quad::new(r.x, r.y, r.w, r.h).radius(r.h * 0.5).color(theme::field(0.45)).border(1.0, theme::ink(0.15)));
        let x = r.x + 16.0;
        let mut w = r.x + r.w - 16.0 - x;
        if clear && !(input.text.is_empty() && input.preedit.is_empty()) {
            let b = Rect::new(r.x + r.w - BTN - 3.0, r.cy() - BTN * 0.5, BTN, BTN);
            self.icon(b, Svg::Close, false, H::Clear);
            w = b.x - 4.0 - x;
        }
        if picked && !input.text.is_empty() {
            let tw = self.text.measure(&input.text, 15.0, 19.5, None).0.min(w);
            let c = theme::accent();
            let th = 22.0 * self.k;
            self.quads.push(Quad::new(x - 2.0, r.cy() - th * 0.5, tw + 4.0, th).radius(3.0).color([c[0], c[1], c[2], 0.4]));
        }
        let caret = draw_input(self.text, self.quads, input, x, r.cy(), w, 15.0, hint, self.v.caret_on && !picked);
        (caret, r.cy())
    }

    // ---------------------------------------------------------------- 清單

    fn list(&mut self, hub: &Hub, area: &Rect) {
        let k = self.k;
        let Some(l) = (if self.side { hub.side_list() } else { hub.list() }) else {
            if self.side {
                self.say(area, tr("沒有待播的歌"), None);
            }
            return;
        };
        if let Some(e) = &l.err {
            let (msg, label) = match e {
                Fail::Scope => (tr("這裡需要新的權限"), tr("重新授權")),
                Fail::Msg(m) => (m.as_str(), tr("再試一次")),
            };
            self.say(area, msg, Some(label));
            return;
        }
        if l.rows.is_empty() {
            let searching = !self.side && hub.stack.is_empty() && hub.tab == Tab::Search;
            let msg = match () {
                () if l.loading => tr("讀取中…"),
                // 還沒找過東西
                () if searching && !hub.searched() => return,
                () if searching => tr("找不到符合的結果"),
                () if self.side => tr("沒有待播的歌"),
                () => tr("這裡是空的"),
            };
            self.say(area, msg, None);
            return;
        }
        let clip = TextBounds {
            left: area.x as i32,
            top: area.y as i32,
            right: (area.x + area.w) as i32,
            bottom: (area.y + area.h) as i32,
        };
        for (i, y, h) in l.visible(area.h / k) {
            let r = Rect::new(area.x, area.y + y * k, area.w, h * k);
            let start = self.hits.len();
            let dragged = !self.side && hub.drag.as_ref().is_some_and(|d| d.from == i);
            if dragged {
                self.quads.set_fx(0.35 * self.alpha, 0.0);
                self.text.set_fx(0.35 * self.alpha, 0.0);
            }
            self.row(hub, i, &l.rows[i], &r, l.keyed && l.at == i, clip);
            if dragged {
                self.quads.set_fx(self.alpha, 0.0);
                self.text.set_fx(self.alpha, 0.0);
            }
            // 捲到一半露出來的那列，外面的部分不能點
            for (hr, _) in &mut self.hits[start..] {
                let (a, b) = (hr.y.max(area.y), (hr.y + hr.h).min(area.y + area.h));
                (hr.y, hr.h) = (a, (b - a).max(0.0));
            }
        }
        if let Some(d) = hub.drag.as_ref().filter(|_| !self.side) {
            let y = area.y + (l.y(d.to) - l.scroll) * k;
            self.quads.push(Quad::new(area.x + 6.0, y - 1.0, area.w - 12.0, 2.0).radius(1.0).color(theme::accent()));
        }
        let all = l.height() * k;
        if all > area.h + 1.0 {
            let th = (area.h * area.h / all).max(28.0);
            let y = area.y + (area.h - th) * (l.scroll * k / (all - area.h)).clamp(0.0, 1.0);
            self.quads.push(Quad::new(area.x + area.w + 3.0, y, 3.0, th).radius(1.5).color(theme::ink(0.26)));
        }
    }

    fn say(&mut self, area: &Rect, msg: &str, button: Option<&str>) {
        let cy = area.y + area.h * 0.4;
        let t = ty::BODY;
        let msg = self.text.fit(msg, t.size, t.line, area.w - 40.0);
        let w = self.text.measure(&msg, t.size, t.line, None).0;
        self.text.push(&msg, area.cx() - w * 0.5, cy - t.line * 0.5, t.size, t.line, theme::ink(0.55), 400, None, None);
        if let Some(b) = button {
            let bw = widgets::button_width(self.text, b).max(96.0);
            let bh = 34.0 * self.k.min(1.3);
            self.button(Rect::new(area.cx() - bw * 0.5, cy + 24.0 * self.k, bw, bh), b, Kind::Primary, H::Retry);
        }
    }

    fn row(&mut self, hub: &Hub, i: usize, row: &Row, r: &Rect, keyed: bool, clip: TextBounds) {
        let k = self.k;
        let a = match row {
            Row::Head(s) => {
                self.line(s, r.x + 10.0, r.y + r.h - 13.0 * k, ty::CAPTION, r.w - 20.0, theme::ink(0.5), 600, Some(clip));
                return;
            }
            Row::New | Row::Past(_) => None,
            Row::Item(a) | Row::Next { item: a, .. } => Some(a),
        };
        let hot = matches!(
            self.v.hover,
            Some(H::Row(n) | H::Like(n) | H::Queue(n) | H::Add(n) | H::Remove(n) | H::Grip(n) | H::Artist(n) | H::Album(n)) if n == i
        ) && hub.drag.is_none();
        if keyed || hot {
            let c = theme::ink(if keyed { 0.14 } else { 0.07 });
            self.quads.push(Quad::new(r.x, r.y + 1.0, r.w, r.h - 2.0).radius(theme::radius::ROW).color(c));
        }
        self.hit(*r, H::Row(i));
        if let Row::Past(q) = row {
            let b = Rect::new(r.x + r.w - 12.0 - BTN, r.cy() - BTN * 0.5, BTN, BTN);
            if hot || keyed {
                self.icon(b, Svg::Close, false, H::Remove(i));
            }
            self.line(q, r.x + 10.0, r.cy(), ty::BODY, b.x - r.x - 18.0, theme::ink(0.95), 500, Some(clip));
            return;
        }

        let side = self.side;
        let editable = !side && hub.editable();
        let mut x = r.x + 10.0;
        if editable {
            if hot || keyed {
                self.quads.svg(self.gpu, Svg::Grip, 18.0, x + 7.0, r.cy(), theme::ink(0.45));
            }
            self.hit(Rect::new(r.x, r.y, GRIP + 10.0, r.h), H::Grip(i));
            x += GRIP;
        }
        let c = COVER * k.min(1.3);
        let cover = Rect::new(x, r.cy() - c * 0.5, c, c);
        x += c + 12.0;
        let Some(a) = a else {
            self.quads.push(Quad::new(cover.x, cover.y, c, c).radius(theme::radius::SM).color(theme::ink(0.1)));
            self.quads.svg(self.gpu, Svg::Plus, 20.0, cover.cx(), cover.cy(), theme::ink(0.8));
            self.line(tr("新增清單"), x, r.cy(), ty::BODY, r.x + r.w - x - 10.0, theme::ink(0.92), 500, Some(clip));
            return;
        };
        self.cover(a, cover);

        // 右邊：長度，再往左是小圖示鈕。鈕只在指著時出現，收藏過的愛心一直亮著
        let picking = !side && matches!(hub.stack.last(), Some(Sub::Pick { .. }));
        let song = a.is_track();
        let shown = hot || keyed;
        let mut end = r.x + r.w - 12.0;
        // 待播清單窄，指著的時候圖示鈕蓋掉長度，平常只留長度
        if song && !(side && shown) {
            let s = crate::scene_flow::fmt_ms(a.duration);
            let w = self.text.measure(&s, ty::CAPTION.size, ty::CAPTION.line, None).0;
            if a.duration > 0 {
                self.line(&s, end - w, r.cy(), ty::CAPTION, w + 2.0, theme::ink(0.5), 400, Some(clip));
            }
            end -= 46.0 * k;
        }
        let mut slot = || {
            end -= BTN;
            Rect::new(end, r.cy() - BTN * 0.5, BTN, BTN)
        };
        if side {
            if shown && song && !a.is_local {
                let on = hub.saved.get(&a.uri).copied().unwrap_or(false);
                self.icon(slot(), if on { Svg::HeartFilled } else { Svg::Heart }, on, H::Like(i));
                self.icon(slot(), Svg::Plus, false, H::Add(i));
            }
        } else if !picking && !a.is_local {
            // 自己的清單本來就在收藏裡
            if !(a.is_playlist() && a.edit) && !a.is_liked_songs() {
                let on = hub.saved.get(&a.uri).copied().unwrap_or(false);
                let s = slot();
                if shown || on {
                    self.icon(s, if on { Svg::HeartFilled } else { Svg::Heart }, on, H::Like(i));
                }
            }
            if song {
                let (add, queue) = (slot(), slot());
                if shown {
                    self.icon(add, Svg::Plus, false, H::Add(i));
                    self.icon(queue, Svg::Enqueue, false, H::Queue(i));
                }
            }
        }
        if editable {
            let s = slot();
            if shown {
                self.icon(s, Svg::Trash, false, H::Remove(i));
            }
        }

        // 兩行字
        let w = end - 8.0 - x;
        let now = song && !self.v.playing.is_empty() && a.uri == self.v.playing;
        let name = if a.is_liked_songs() { tr("已按讚的歌曲") } else { &a.name };
        let fg = if now { accent_ink() } else { theme::ink(0.95) };
        let sub = self.sub_parts(hub, a);
        if sub.is_empty() {
            self.line(name, x, r.cy(), ty::BODY, w, fg, 500, Some(clip));
            return;
        }
        self.line(name, x, r.cy() - 10.0 * k, ty::BODY, w, fg, 500, Some(clip));
        let cy = r.cy() + 11.0 * k;
        let mut sx = x;
        let last = sub.len() - 1;
        for (n, (s, link)) in sub.into_iter().enumerate() {
            if n > 0 {
                sx += self.line("  ·  ", sx, cy, ty::CAPTION, 40.0 * k, theme::ink(0.4), 400, Some(clip));
            }
            // 歌手名太長時留一點給後面的
            let room = (x + w - sx) * if n < last { 0.6 } else { 1.0 };
            let h = match link {
                Link::Artist => Some(H::Artist(i)),
                Link::Album => Some(H::Album(i)),
                Link::None => None,
            };
            let lit = h.is_some_and(|h| self.hot(h));
            let sw = self.line(&s, sx, cy, ty::CAPTION, room, theme::ink(if lit { 1.0 } else { 0.55 }), 400, Some(clip));
            if let Some(h) = h {
                self.hit(Rect::new(sx, cy - 9.0 * k, sw, 18.0 * k), h);
            }
            sx += sw;
        }
    }

    /// 第二行寫什麼、哪一段點得下去
    fn sub_parts(&self, hub: &Hub, a: &Album) -> Vec<(String, Link)> {
        let mut out = Vec::new();
        // 專輯頁裡每首都是同一張，不用再寫
        let inside = match hub.stack.last().filter(|_| !self.side) {
            Some(Sub::Detail { what, .. }) => what.kind.as_str(),
            _ => "",
        };
        if a.is_artist() {
            out.push((tr("歌手").to_string(), Link::None));
        } else if a.is_track() {
            if !a.artist.is_empty() {
                out.push((a.artist.clone(), Link::Artist));
            }
            if !a.album.is_empty() && inside != "album" {
                out.push((a.album.clone(), Link::Album));
            }
        } else {
            // 歌手頁裡每張都是他的
            if !a.artist.is_empty() && inside != "artist" {
                out.push((a.artist.clone(), Link::None));
            }
            if a.is_playlist() {
                if a.tracks > 0 {
                    out.push((trf("{0} 首", &[&a.tracks]), Link::None));
                }
            } else if !a.year.is_empty() {
                out.push((a.year.clone(), Link::None));
            }
        }
        out
    }
}

/// 強調色的字。字會多過一次 sRGB→線性，先抵銷掉才跟同色的圖示、按鈕一樣亮
fn accent_ink() -> [f32; 4] {
    let c = theme::accent();
    let up = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    [up(c[0]), up(c[1]), up(c[2]), c[3]]
}

enum Link {
    None,
    Artist,
    Album,
}

/// 給 `--shot hub…` 用的假資料。`what` 是哪一頁
pub fn demo(what: &str, covers: &[String]) -> Hub {
    let art = |i: usize| covers.get(i % covers.len().max(1)).cloned().unwrap_or_default();
    let song = |i: usize| {
        const N: [(&str, &str, &str); 7] = [
            ("晴天", "周杰倫", "葉惠美"),
            ("Midnight City", "M83", "Hurry Up, We're Dreaming"),
            ("一首名字特別特別長、長到右邊放不下、一定會被截掉的歌（Live at Taipei Arena 2026）", "某個名字也很長的樂團, 另一位客座歌手, 第三位", "現場專輯"),
            ("夜に駆ける", "YOASOBI", "THE BOOK"),
            ("小幸運", "田馥甄", "我的少女時代"),
            ("Bohemian Rhapsody", "Queen", "A Night at the Opera"),
            ("好不容易", "告五人", "運氣來得若有似無"),
        ];
        let (n, by, al) = N[i % 7];
        Album {
            uri: format!("spotify:track:{i}"),
            name: n.into(),
            artist: by.into(),
            artist_id: "x".into(),
            album: al.into(),
            album_uri: "spotify:album:x".into(),
            art_sm: art(i),
            duration: 180_000 + i as i64 * 7_300,
            pos: Some(i as u32),
            kind: "track".into(),
            ..Default::default()
        }
    };
    let list = |i: usize, n: &str, edit: bool| Album {
        uri: format!("spotify:playlist:{i}"),
        name: n.into(),
        artist: "示範帳號".into(),
        art_sm: art(i + 3),
        tracks: 40 + i as u32 * 13,
        kind: "playlist".into(),
        own: true,
        edit,
        ..Default::default()
    };
    let who = |i: usize, n: &str| Album { uri: format!("spotify:artist:{i}"), name: n.into(), art_sm: art(i + 5), kind: "artist".into(), ..Default::default() };
    let disc = |i: usize, n: &str| Album {
        uri: format!("spotify:album:{i}"),
        id: "x".into(),
        name: n.into(),
        artist: "周杰倫".into(),
        artist_id: "x".into(),
        year: format!("{}", 2003 + i),
        art_sm: art(i),
        tracks: 11,
        kind: "album".into(),
        ..Default::default()
    };
    let item = Row::Item;
    let songs = |n: usize| (0..n).map(|i| item(song(i))).collect::<Vec<_>>();
    let mut h = Hub::default();
    (h.open, h.view) = (true, 500.0);
    h.saved.insert("spotify:track:1".into(), true);
    if what == "queue" || what == "both" {
        (h.side, h.open) = (true, what == "both");
        let next = |i: usize| Row::Next { item: song(i), uid: String::new() };
        let mut rows = vec![Row::Head(tr("正在播放")), item(song(1)), Row::Head(tr("手動加入的")), next(4), Row::Head(tr("接下來"))];
        rows.extend((0..12).map(next));
        h.demo(Root::Queue, rows);
    }
    match what {
        "queue" => {}
        "blank" => h.tab = Tab::Search,
        "past" => {
            h.tab = Tab::Search;
            h.demo_past(&["周杰倫", "YOASOBI", "Hurry Up, We're Dreaming", "告五人 運氣來得若有似無", "lo-fi beats"]);
        }
        "search" | "both" => {
            h.tab = Tab::Search;
            h.input.text = "周杰倫".into();
            h.demo_searched();
            let mut rows = vec![Row::Head(tr("最佳結果")), item(who(0, "周杰倫")), Row::Head(tr("歌曲"))];
            rows.extend(songs(5));
            rows.extend([Row::Head(tr("專輯")), item(disc(0, "葉惠美")), item(disc(1, "七里香"))]);
            h.demo(Root::All, rows);
        }
        "none" => {
            h.tab = Tab::Search;
            h.input.text = "zzzz".into();
            h.demo_searched();
            h.demo(Root::All, Vec::new());
        }
        "list" | "drag" | "delete" => {
            h.stack.push(crate::hub::demo_detail(list(1, "深夜開車", true), songs(30)));
            if what == "drag" {
                h.act(H::Grip(1));
                h.drag_to(crate::hub::ROW * 4.2);
            }
            if what == "delete" {
                h.act(H::Delete);
            }
        }
        "album" => h.stack.push(crate::hub::demo_detail(disc(0, "葉惠美"), songs(11))),
        "artist" => {
            let rows = (0..8).map(|i| item(disc(i, ["葉惠美", "七里香", "十一月的蕭邦", "依然范特西"][i % 4]))).collect();
            h.stack.push(crate::hub::demo_detail(who(0, "周杰倫"), rows));
        }
        "pick" => {
            let rows = std::iter::once(Row::New).chain((0..6).map(|i| item(list(i, ["深夜開車", "讀書", "跑步"][i % 3], true)))).collect();
            let crate::hub::Sub::Detail { list, .. } = crate::hub::demo_detail(song(0), rows) else { unreachable!() };
            h.stack.push(Sub::Pick { song: song(0), list });
        }
        "name" => h.stack.push(Sub::Name { why: Naming::New(None), input: Default::default() }),
        "lists" => {
            h.home = 3;
            h.demo(Root::Lists, std::iter::once(Row::New).chain((0..9).map(|i| item(list(i, ["深夜開車", "讀書", "跑步"][i % 3], i % 4 != 3)))).collect());
        }
        "scope" => {
            h.demo(Root::Recent, Vec::new());
            if let Some(l) = h.demo_list() {
                l.err = Some(Fail::Scope);
            }
        }
        _ => h.demo(Root::Recent, songs(20)),
    }
    h
}
