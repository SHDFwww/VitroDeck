//! 第三方授權全文（Android，從關於面板開）。電腦版寫成暫存檔交給文字編輯器開，
//! 手機不能把暫存檔交給別的 App，所以在這裡捲動看。
//!
//! 全文七千多行：開的時候先折好行（每行等高），每一幀只排看得到的那幾行。

use std::collections::HashMap;

use glyphon::TextBounds;

use crate::gfx::{self, Gpu, Offscreen};
use crate::glass::{Glass, Panel};
use crate::i18n::tr;
use crate::quad::{Quad, QuadRenderer};
use crate::text::Text;
use crate::theme;
use crate::ui::{self, Hit, Rect};

/// 兩版的相依與內建的東西不同，各有一份（`gen_licenses.py` 產生）
#[cfg(target_os = "android")]
pub const TEXT: &str = include_str!("../assets/THIRD-PARTY-LICENSES-android.txt");
#[cfg(not(target_os = "android"))]
pub const TEXT: &str = include_str!("../assets/THIRD-PARTY-LICENSES.txt");

const SIZE: f32 = 13.0;
const LINE: f32 = 19.0;
/// 標題列與底部留白
const HEAD: f32 = 60.0;
const FOOT: f32 = 18.0;
const BTN: f32 = 36.0;
/// 捲動條可以按的寬度（畫出來的只有 4）
const BAR_W: f32 = 32.0;
const THUMB_MIN: f32 = 28.0;
/// 甩完之後慢下來的速度（每秒衰減的指數）
const DRAG: f32 = 1.6;

/// 捲到哪裡、有沒有在甩。每次打開都是新的，從頭看起
#[derive(Default)]
pub struct View {
    rows: Vec<&'static str>,
    /// 折行時的寬度，變了就重折
    wrapped: f32,
    max: f32,
    pub scroll: f32,
    vel: f32,
    /// 正在拖捲動條
    pub drag: bool,
}

impl View {
    pub fn scroll_by(&mut self, dy: f32) {
        self.vel = 0.0;
        self.scroll = (self.scroll + dy).clamp(0.0, self.max);
    }

    /// 拖捲動條：`t` 是 0..1
    pub fn scroll_to(&mut self, t: f32) {
        self.vel = 0.0;
        self.scroll = t.clamp(0.0, 1.0) * self.max;
    }

    /// 手指放開時的速度（邏輯像素／秒，往下捲為正）
    pub fn fling(&mut self, vel: f32) {
        self.vel = vel.clamp(-9000.0, 9000.0);
    }

    pub fn stop(&mut self) {
        self.vel = 0.0;
    }

    /// 甩動的慣性走一步，回傳還有沒有在動
    pub fn tick(&mut self, dt: f32) -> bool {
        if self.vel == 0.0 {
            return false;
        }
        let to = self.scroll + self.vel * dt;
        self.scroll = to.clamp(0.0, self.max);
        self.vel *= (-DRAG * dt).exp();
        if self.vel.abs() < 12.0 || to != self.scroll {
            self.vel = 0.0;
        }
        true
    }
}

pub struct LicensesL {
    pub panel: Rect,
    pub close: Rect,
    pub body: Rect,
    pub bar: Rect,
}

pub fn layout(fw: f32, fh: f32) -> LicensesL {
    let pw = (fw - 40.0).min(860.0);
    let ph = (fh - 32.0).min(760.0);
    let panel = Rect::new((fw - pw) * 0.5, (fh - ph) * 0.5, pw, ph);
    let body = Rect::new(panel.x + 28.0, panel.y + HEAD, pw - 28.0 - BAR_W - 4.0, ph - HEAD - FOOT);
    LicensesL {
        close: Rect::centred(panel.x + pw - 34.0, panel.y + 32.0, BTN, BTN),
        bar: Rect::new(panel.x + pw - BAR_W, body.y, BAR_W, body.h),
        body,
        panel,
    }
}

/// 捲動條上的高度對到 0..1
pub fn bar_t(l: &LicensesL, my: f32) -> f32 {
    ((my - l.bar.y) / l.bar.h.max(1.0)).clamp(0.0, 1.0)
}

/// 點面板外或叉叉關掉
pub fn hit(l: &LicensesL, mx: f32, my: f32) -> Option<Hit> {
    if l.close.contains(mx, my) || !l.panel.contains(mx, my) {
        return Some(Hit::CloseLicenses);
    }
    l.bar.contains(mx, my).then(|| Hit::LicensesBar(bar_t(l, my)))
}

/// 折行。先在空白後面斷，一個字就比整行寬（長網址、分隔線）才從中間斷；中日文每個字都能斷。
/// 回傳的每一行都是 `text` 的一段，不另外配字串
fn wrap(text: &str, width: f32, mut adv: impl FnMut(char) -> f32) -> Vec<&str> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut start = 0;
        // 上一個可以斷的位置，以及到那裡為止的寬度
        let (mut brk, mut brk_w) = (0, 0.0);
        let mut w = 0.0;
        for (i, c) in line.char_indices() {
            let cw = adv(c);
            let wide = !c.is_ascii() && !c.is_whitespace();
            if wide && i > start {
                (brk, brk_w) = (i, w);
            }
            if w + cw > width && i > start && c != ' ' {
                let (at, at_w) = if brk > start { (brk, brk_w) } else { (i, w) };
                out.push(line[start..at].trim_end());
                start = at;
                w -= at_w;
            }
            w += cw;
            // 行首的縮排不算可以斷的地方，不然會多出一行空的
            if wide || (c == ' ' && !line[start..i].trim_start().is_empty()) {
                (brk, brk_w) = (i + c.len_utf8(), w);
            }
        }
        out.push(line[start..].trim_end());
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    gpu: &Gpu,
    target: &Offscreen,
    quads: &mut QuadRenderer,
    glass: &mut Glass,
    text: &mut Text,
    st: &mut View,
    hover: Option<Hit>,
) -> anyhow::Result<()> {
    let (w, h) = (target.width, target.height);
    let (fw, fh) = gfx::logical(w, h);
    let l = layout(fw, fh);

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("licenses") });

    quads.begin(gpu);
    quads.push(Quad::new(0.0, 0.0, fw, fh).color(theme::modal(0.46)));
    {
        let mut pass = gfx::pass(&mut enc, &target.view, "licenses-dim", None);
        quads.flush(gpu, &mut pass, w, h);
    }

    let backdrop = glass.blur_scene(gpu, &mut enc, target, theme::GLASS_PANEL.sigma);
    let sharp = glass.sharp_scene(gpu, &mut enc, target);
    glass.begin();
    glass.push(
        Panel::new(l.panel.x, l.panel.y, l.panel.w, l.panel.h)
            .radius(theme::radius::PANEL)
            .style(&theme::GLASS_PANEL),
    );

    text.begin();
    if st.wrapped != l.body.w {
        st.wrapped = l.body.w;
        // 逐字量寬度（夾在兩個 H 中間量，單獨一個空白量出來是 0），同一個字只量一次
        let base = text.measure("HH", SIZE, LINE, None).0;
        let mut seen: HashMap<char, f32> = HashMap::new();
        st.rows = wrap(TEXT, l.body.w, |c| {
            *seen.entry(c).or_insert_with(|| text.measure(&format!("H{c}H"), SIZE, LINE, None).0 - base)
        });
        st.max = (st.rows.len() as f32 * LINE - l.body.h).max(0.0);
        st.scroll = st.scroll.min(st.max);
    }

    text.push(tr("第三方授權"), l.body.x, l.panel.y + 20.0, theme::ty::TITLE.size, theme::ty::TITLE.line, theme::ink(0.95), 600, None, None);
    ui::button(text, &l.close, "✕", 16.0, 1.0, hover == Some(Hit::CloseLicenses));

    let bounds = TextBounds {
        left: l.panel.x as i32,
        top: l.body.y as i32,
        right: (l.panel.x + l.panel.w) as i32,
        bottom: (l.body.y + l.body.h) as i32,
    };
    let first = (st.scroll / LINE) as usize;
    let count = (l.body.h / LINE) as usize + 2;
    for (i, row) in st.rows.iter().enumerate().skip(first).take(count).filter(|(_, r)| !r.is_empty()) {
        let y = l.body.y + i as f32 * LINE - st.scroll;
        text.push(row, l.body.x, y, SIZE, LINE, theme::ink(0.82), 400, None, Some(bounds));
    }

    if st.max > 0.0 {
        let th = (l.bar.h * l.body.h / (st.max + l.body.h)).max(THUMB_MIN);
        let ty = l.bar.y + (l.bar.h - th) * (st.scroll / st.max);
        let a = if st.drag { 0.6 } else { 0.32 };
        quads.push(Quad::new(l.bar.cx() - 2.0, ty, 4.0, th).radius(2.0).color(theme::ink(a)));
    }
    text.prepare(gpu, w, h)?;

    {
        let mut pass = gfx::pass(&mut enc, &target.view, "licenses-glass", None);
        glass.render(gpu, &mut pass, &backdrop, &sharp, w, h);
        quads.flush(gpu, &mut pass, w, h);
        text.render(&mut pass)?;
    }

    quads.upload(gpu, w, h);
    gpu.queue.submit([enc.finish()]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 中日文 2 格、其他 1 格
    fn cell(c: char) -> f32 {
        if c.is_ascii() { 1.0 } else { 2.0 }
    }

    #[test]
    fn 折行先斷在空白_太長的字才從中間斷() {
        assert_eq!(wrap("aaa bbb ccc", 7.0, cell), ["aaa bbb", "ccc"]);
        assert_eq!(wrap("aaaa bbbb", 6.0, cell), ["aaaa", "bbbb"]);
        assert_eq!(wrap("--------", 3.0, cell), ["---", "---", "--"]);
        assert_eq!(wrap("授權全文見文末", 6.0, cell), ["授權全", "文見文", "末"]);
        assert_eq!(wrap("a\n\nb", 6.0, cell), ["a", "", "b"], "空行要留著");
        assert_eq!(wrap("  縮排 x", 20.0, cell), ["  縮排 x"], "行首的縮排不能吃掉");
        assert_eq!(wrap("  ------", 5.0, cell), ["  ---", "---"], "縮排後面不能多一行空的");
    }

    #[test]
    fn 全文折完一個字都沒少_也不超寬() {
        let rows = wrap(TEXT, 90.0, cell);
        let flat = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        assert_eq!(flat(&rows.concat()), flat(TEXT));
        assert!(rows.iter().all(|r| r.chars().map(cell).sum::<f32>() <= 90.0));
    }

    #[test]
    fn 捲動不超出頭尾() {
        let mut v = View { max: 100.0, ..Default::default() };
        v.scroll_by(-5.0);
        assert_eq!(v.scroll, 0.0);
        v.scroll_to(2.0);
        assert_eq!(v.scroll, 100.0);
        v.fling(500.0);
        assert!(v.tick(0.016));
        assert_eq!(v.scroll, 100.0);
        assert!(!v.tick(0.016), "撞到底就停");
        v.scroll_to(0.0);
        v.fling(500.0);
        let mut n = 0;
        while v.tick(0.016) {
            n += 1;
            assert!(n < 1000, "甩了停不下來");
        }
    }

    #[test]
    fn 點外面或叉叉關掉_右緣是捲動條() {
        for (fw, fh) in [(831.0, 374.0), (914.0, 411.0), (1280.0, 720.0)] {
            let l = layout(fw, fh);
            assert_eq!(hit(&l, 2.0, 2.0), Some(Hit::CloseLicenses));
            assert_eq!(hit(&l, l.close.cx(), l.close.cy()), Some(Hit::CloseLicenses));
            assert_eq!(hit(&l, l.body.cx(), l.body.cy()), None);
            assert_eq!(hit(&l, l.bar.cx(), l.bar.cy()), Some(Hit::LicensesBar(0.5)));
            assert!(l.body.x + l.body.w <= l.bar.x && !l.bar.overlaps(&l.close));
        }
    }

    /// OFL 要求散布時附上著作權行與全文
    #[test]
    fn 手機版的授權檔有內建字型那份() {
        let t = include_str!("../assets/THIRD-PARTY-LICENSES-android.txt");
        assert!(t.contains("Wang, Li-Yu and Liu, Wei-Chen"));
        assert!(t.contains("SIL OPEN FONT LICENSE Version 1.1"));
        assert!(t.contains("OTHER DEALINGS IN THE FONT SOFTWARE."));
    }
}
