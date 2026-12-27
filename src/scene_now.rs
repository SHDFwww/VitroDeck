//! 歌詞畫面 —— 對應 web 版的 `#now` 視圖。
//!
//! 逐句捲動，目前這句放大並提高亮度，前後幾句淡出。
//! 有 `words`（LyricsPlus 那條來源）而且設定開著逐字的話，正在唱的那行
//! 會有掃光。

use crate::canvas::Canvas;
use crate::i18n::tr;
use crate::gfx;
use crate::lyrics::Lyrics;
use crate::quad::{Quad, QuadRenderer};
use crate::text::Text;
use crate::theme;
use crate::ui::{self, Hit};
use std::sync::Arc;

#[derive(Clone)]
pub struct Now<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub art: Arc<wgpu::TextureView>,
    pub position_ms: i64,
    /// 拿去比對歌詞的位置 = 播放位置 ＋ 使用者設的補償。
    /// 跟 `position_ms` 分開是故意的：進度條要顯示真的位置。
    pub lyric_ms: i64,
    pub duration_ms: i64,
    pub lyrics: Option<&'a Lyrics>,
    pub playing: bool,
    /// 隨機播放、重複播放開著的話，那顆鍵是綠的、底下多一顆小圓點（CSS 的 `.barbtn.on`）
    pub shuffle: bool,
    pub repeat: crate::smtc::Repeat,
    /// 逐字歌詞。有 `words` 才有效，沒有的話照樣整行畫。
    pub ktv: bool,
    /// 每句下面畫翻譯（有 `trans` 的才畫）
    pub show_trans: bool,
    /// 第二排的愛心與音量
    pub tools: ui::Tools,
    pub vol_drag: bool,
    /// 正在拖進度條（手機上把手放大）
    pub seek_drag: bool,
    /// 唱片模式。`None` 就是原本的方形封面
    pub vinyl: Option<&'a crate::vinyl::Vinyl>,
    /// 背景換歌時的交叉淡化：上一張與它還剩多少（1 → 0）
    pub bg_prev: Option<(&'a Arc<wgpu::TextureView>, f32)>,
    /// 歌詞捲到哪（句的索引，小數＝捲動中）。由呼叫端補間
    pub lyric_scroll: f32,
    pub pick: LyricPick,
    /// 曲名、歌手、專輯放不下時來回捲動的時鐘（秒，換歌歸零）。`None` 停在開頭（截圖）
    pub roll: Option<f32>,
    pub fx: NowFx,
    /// 一般歌詞頁的左欄收起來多少（0 = 都在，1 = 整欄淡掉、唱片縮到左上角、歌詞移過去）。
    /// 設定「自動收起左側面板」沒開就一直是 0
    pub fold: f32,
    /// 收起來時唱片放大（設定「收起時放大唱片」），不縮在左上角。PV 演出時不算
    pub big: bool,
    /// 放大的唱片擺左邊（設定「大唱片位置」），不然在右邊
    pub big_left: bool,
    /// 流動背景（設定「流動背景」）。`None` 就是原本那張不動的
    pub flow: Option<Flow>,
    /// 換歌時的換片動作（設定「換歌時更換唱片」）。沒在換、也沒寫著曲名就是 `None`
    pub change: Option<Changing<'a>>,
}

/// 大唱片正在換片：唱片伸出來、歌詞讓開，換上新歌之後在歌詞的位置寫一下曲名
#[derive(Clone, Copy)]
pub struct Changing<'a> {
    pub by: &'a crate::changer::Changer,
    /// 曲名出現了多少；歌詞同時退掉。0 是歌詞、1 是曲名，正中間兩個都看不到
    pub card: f32,
    pub title: &'a str,
    pub artist: &'a str,
    /// 上一首的歌詞還沒淡完，剩多少（`Now::lyrics` 這時給的是上一首的）
    pub gone: Option<f32>,
}

/// 流動背景這一幀要的東西
#[derive(Clone, Copy, Debug)]
pub struct Flow {
    /// 流了幾秒（暫停時不走）
    pub t: f64,
    /// 封面的主要色相（[`hues`]），換歌時補間過
    pub hues: Hues,
}

/// 四個主要顏色的色相與彩度，OKLab 的 (a, b)，由多到少。明暗不看封面，見 [`flow_blobs`]
pub type Hues = [[f32; 2]; 4];
/// 還沒取到、或解不開：灰階
pub const HUES_NONE: Hues = [[0.0; 2]; 4];

/// 從封面取流動背景用的顏色。`px` 是縮小後的 RGBA8（`mini::small_pixels`）。
/// 封面顏色不夠四種就拿有的往兩旁偏一點補，單色封面也要有層次；灰階的回傳全 0
pub fn hues(px: &[u8]) -> Hues {
    use std::f32::consts::{PI, TAU};
    const BINS: usize = 12;
    let (mut bins, mut n) = ([[0.0f32; 4]; BINS], 0.0f32);
    for [r, g, b, _] in px.as_chunks::<4>().0 {
        let [_, c, h] = theme::to_oklch([*r, *g, *b].map(|v| v as f32 / 255.0));
        let e = &mut bins[(((h + PI) / TAU * BINS as f32) as usize).min(BINS - 1)];
        // 越鮮豔的越算數，幾乎是灰的不會把色相拉走
        for (e, v) in e.iter_mut().zip([c * h.cos() * c, c * h.sin() * c, c * c, c]) {
            *e += v;
        }
        n += 1.0;
    }
    // 整張平均多鮮豔：接近灰階的漸漸退成灰，不要硬上色
    let vivid = (bins.iter().map(|b| b[3]).sum::<f32>() / n.max(1.0) / 0.03).min(1.0);
    bins.sort_by(|a, b| b[3].total_cmp(&a[3]));
    let main = bins[0][3];
    let mut found: Vec<[f32; 2]> = Vec::new(); // 彩度、色相
    for b in bins.iter().filter(|b| b[3] > main * 0.08 && b[3] > 0.0) {
        let h = b[1].atan2(b[0]);
        // 隔壁格常常是同一個顏色被切成兩半
        if found.len() < 4 && found.iter().all(|f| ((h - f[1] + PI).rem_euclid(TAU) - PI).abs() > 0.35) {
            // 占比小的淡一點，不要搶過主色
            found.push([(b[2] / b[3] * 1.1).clamp(0.05, 0.12) * (b[3] / main).sqrt().max(0.4), h]);
        }
    }
    if found.is_empty() {
        return HUES_NONE;
    }
    let k = found.len();
    for i in k..4 {
        let [c, h] = found[i % k];
        found.push([c, h + if i % 2 == 1 { 0.35 } else { -0.3 }]);
    }
    std::array::from_fn(|i| [found[i][0] * vivid * found[i][1].cos(), found[i][0] * vivid * found[i][1].sin()])
}

/// 流動背景的一團光
#[derive(Clone, Copy, Debug)]
struct Blob {
    x: f32,
    y: f32,
    r: f32,
    rgb: [f32; 3],
}

/// 流動背景這一刻的底色與光團。明暗是固定分配的，亮的暗的都有：照封面的明暗來的話，
/// 大多數封面模糊之後只剩一種顏色，怎麼動都看不出來。最亮的也有上限，字才都讀得到
fn flow_blobs(f: &Flow, dark: bool, fw: f32, fh: f32) -> ([f32; 3], [Blob; 6]) {
    let rgb = |slot: usize, l: f32| {
        let [a, b] = f.hues[slot];
        let c = a.hypot(b);
        // 淺色的彩度小一點；深色的暗團也不用那麼鮮豔
        let c = if dark { c * (l / 0.36).min(1.0) } else { c * 0.6 };
        theme::from_oklch(l, c, b.atan2(a)).map(|v| v.clamp(0.0, 1.0))
    };
    // (哪個顏色, 深色的明度, 淺色的明度, 中心, 擺幅, 一趟幾秒, 起點, 大小)。位置是畫面寬高的比例
    type Spec = (usize, f32, f32, [f32; 2], [f32; 2], [f64; 2], f64, f32);
    const SPECS: [Spec; 6] = [
        (0, 0.43, 0.82, [0.30, 0.35], [0.30, 0.32], [17.0, 13.0], 0.0, 0.62),
        (1, 0.12, 0.98, [0.62, 0.62], [0.32, 0.30], [21.0, 15.0], 1.3, 0.60),
        (2, 0.40, 0.84, [0.45, 0.80], [0.36, 0.26], [19.0, 14.0], 2.6, 0.52),
        (0, 0.11, 0.99, [0.22, 0.60], [0.24, 0.36], [16.0, 18.0], 4.0, 0.48),
        (1, 0.42, 0.81, [0.60, 0.22], [0.34, 0.26], [15.0, 20.0], 5.1, 0.46),
        (3, 0.36, 0.86, [0.40, 0.50], [0.38, 0.40], [23.0, 12.0], 3.3, 0.36),
    ];
    let s = (fw * fh).sqrt();
    let wave = |period: f64, phase: f64| ((f.t / period + phase / 6.3).fract() * std::f64::consts::TAU).sin() as f32;
    let blobs = SPECS.map(|(slot, ld, ll, at, amp, period, phase, r)| Blob {
        x: (at[0] + amp[0] * wave(period[0], phase)) * fw,
        y: (at[1] + amp[1] * wave(period[1], phase * 1.7 + 1.0)) * fh,
        r: r * s,
        rgb: rgb(slot, if dark { ld } else { ll }),
    });
    (rgb(0, if dark { 0.22 } else { 0.92 }), blobs)
}

/// 流動背景，蓋在原本的背景上。`a` 是濃度：換成 PV 的途中淡掉，露出 PV 要的那張
fn flow_bg(quads: &mut QuadRenderer, f: &Flow, a: f32, fw: f32, fh: f32) {
    let (base, blobs) = flow_blobs(f, theme::mode() == theme::Mode::Dark, fw, fh);
    let with = |c: [f32; 3], a: f32| [c[0], c[1], c[2], a];
    // 往外多蓋一點：矩形最外面那個像素是抗鋸齒的，剛好貼齊的話畫面邊上會有一條線
    quads.push(Quad::new(-2.0, -2.0, fw + 4.0, fh + 4.0).color(with(base, a)));
    for b in blobs {
        quads.push(Quad::new(b.x - b.r, b.y - b.r, b.r * 2.0, b.r * 2.0).blob().color(with(b.rgb, 0.92 * a)));
    }
}

/// 進出歌詞頁的轉場（Python 版 style.css 的 `#now.v-in` 與 `#now.v-out.shared`）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NowFx {
    /// 轉場開始後幾秒
    pub t: f32,
    /// 正在進場
    pub enter: bool,
    /// 正在跟封面流共用元素離場（只有這種離場要逐項淡出；其他的整頁一起淡）
    pub leave: bool,
    /// 封面交給替身在飛，這裡不畫
    pub hide_art: bool,
}

/// 滾輪自己捲、點一句跳過去要的狀態。全部由呼叫端補間好再交進來
#[derive(Clone, Copy, Debug, Default)]
pub struct LyricPick {
    /// 亮度與放大跟著它走（補間過的「正在唱第幾句」）。平常跟 `lyric_scroll` 一樣；
    /// 用滾輪捲走的時候畫面停在別處，亮的仍然是正在唱的那句
    pub focus: f32,
    /// 自己捲的程度 0..1：遠處的句子跟著亮起來，看得清楚才知道要點哪句
    pub browse: f32,
    /// 滑鼠停著的那句與底色淡入到哪（0..1）；剛離開的那句在淡出
    pub hover: Option<(usize, f32)>,
    pub unhover: Option<(usize, f32)>,
    /// 剛點的那句、點下去後幾秒
    pub flash: Option<(usize, f32)>,
    /// 沒有時間軸的純文字歌詞捲了幾 px
    pub plain_y: f32,
}

/// 文字 PV 模式（實驗中）要的東西。有給就是 PV 模式：歌詞換成全螢幕演出，
/// 左欄的封面、曲目資訊與按鍵跟著 `chrome`（滑鼠一陣子沒動就淡出）
pub struct PvIn<'a> {
    pub pv: &'a mut crate::pv::Pv,
    /// 演的是哪份歌詞、唱到哪（已加補償）。平常就是這首的；剛切歌、要退回一般歌詞頁的那一段，
    /// 是上一首留下來的（`Now::lyrics` 已經換成「載入中」了）。
    /// v2 演著的時候切歌、新歌的歌詞還沒到，給的是空的（只演片頭曲名卡）
    pub lyrics: &'a Lyrics,
    pub ms: i64,
    /// 一般歌詞頁換成 PV 的進度（0..1，補間過）。0 與 1 之間兩邊都畫：PV 從右邊漫過來、
    /// 一般的歌詞淡掉；左欄從一般的樣子換成跟著 `chrome`
    pub mix: f32,
    pub track: &'a str,
    pub pulse: crate::pv::beat::Pulse,
    pub now: std::time::Instant,
    pub chrome: f32,
    /// 鎖定的演出風格，`None` 照段落自動換
    pub look: Option<crate::pv::style::Look>,
    /// 設定裡的「文字PV_v2」
    pub v2: bool,
    /// v2 的片頭、片尾曲名卡、間奏光帶要的：歌名、歌手、整首多長（毫秒）、頻譜
    pub title: &'a str,
    pub artist: &'a str,
    pub duration: i64,
    pub spec: [f32; crate::pv::idle::SPEC],
    /// 設定的「背景幾何圖形」與它跟的五個頻段（`audio::Spectrum::bands`，[`crate::pv::geo`]）
    pub geo: bool,
    /// 設定的「唱到才出現的字」（v2）：還沒唱到的字不先擺出來
    pub word: bool,
    pub bands: [f32; 5],
    /// 設定的「翻譯字幕」（v2）：還要歌詞頁的「顯示翻譯」開著
    pub caption: bool,
    /// 設定視窗「PV」分頁的取捨
    pub tw: crate::pv::Tweak,
    /// 這一幀演出層畫完先存起來：v2 下一幀要換一份歌詞了（[`crate::pv::Pv::freeze`]）
    pub freeze: bool,
}

/// PV 模式左欄後面那片磨砂：模糊多重（跟其他模糊錯開，快取才不會互蓋）、右緣淡出多寬
const FROST_SIGMA: f32 = 24.0;
const FROST_FADE: f32 = 260.0;

/// 這一幀每句歌詞畫在哪，下一次點擊拿來比對。純文字歌詞順便回報最多能捲多少
#[derive(Clone, Debug, Default)]
pub struct LyricHits {
    pub lines: Vec<(usize, ui::Rect)>,
    pub plain_max: f32,
    /// 左欄的歌手、專輯名寫在哪。瀏覽開著才有
    pub artist: ui::Rect,
    pub album: ui::Rect,
}

impl LyricHits {
    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        self.lines.iter().find(|(_, r)| r.contains(x, y)).map(|(i, _)| *i)
    }
}

/// 滑鼠停留的底色淡入淡出、點下去那一閃的長度
pub const HOVER_S: f32 = 0.18;
pub const FLASH_S: f32 = 0.7;

/// CSS 的 `--view-anim`
const VIEW_S: f32 = theme::dur::VIEW;


impl NowFx {
    /// rise-in：從下面 30px 浮上來並淡入。回傳 (透明度, 位移)
    fn rise(&self, delay: f32, dur: f32) -> (f32, f32) {
        use crate::anim::{phase, OUT, EASE};
        if self.enter {
            let p = OUT.at(phase(self.t, delay, dur));
            (p, 30.0 * (1.0 - p))
        } else if self.leave {
            (1.0 - EASE.at(phase(self.t, 0.0, VIEW_S * 0.45)), 0.0)
        } else {
            (1.0, 0.0)
        }
    }

    /// 左欄的文字、進度、按鈕
    fn left(&self) -> (f32, f32) {
        self.rise(0.09, VIEW_S * 0.85)
    }

    /// 右欄的歌詞，晚一拍
    fn lyrics(&self) -> (f32, f32) {
        self.rise(0.15, VIEW_S * 0.9)
    }

    fn vinyl(&self) -> crate::vinyl::Fx {
        use crate::anim::{phase, OUT, EASE};
        let mut fx = crate::vinyl::Fx { label: !self.hide_art, ..Default::default() };
        if self.enter {
            let g = OUT.at(phase(self.t, 0.12, VIEW_S * 1.1));
            fx.disc_scale = 0.62 + 0.38 * g;
            fx.disc_alpha = g;
            fx.arm_alpha = EASE.at(phase(self.t, 0.2, VIEW_S * 0.8));
        } else if self.leave {
            let a = 1.0 - EASE.at(phase(self.t, 0.0, VIEW_S * 0.45));
            fx.disc_alpha = a;
            fx.arm_alpha = a;
        }
        fx
    }
}

/// 這一行唱到哪了：回傳「唱到第幾個位元組」，正在唱的那個字照時間給小數。
/// 整行都唱完了回 `None`（照一般的整行畫就好）。
///
/// 逐字不是把每個字分開畫再各自變色 —— 那樣字距會跑掉，中文尤其明顯。
/// 做法是整行畫兩次：暗的一份打底、亮的一份用裁切框切出已經唱過的部分；
/// 每個排版行各切一次，所以折行的句子也做得了（`Text::lit_runs`）。
fn ktv_progress(line: &str, words: &[crate::lyrics::Word], pos_ms: i64) -> Option<f32> {
    let end = words.iter().map(|w| w.t + w.d.max(1)).max()?;
    if pos_ms >= end {
        return None;
    }
    // `text` 是 trim 過的，字串接起來可能多了開頭的空白
    let joined: String = words.iter().map(|w| w.text.as_str()).collect();
    let lead = (joined.len() - joined.trim_start().len()) as f32;
    let mut at = 0.0f32;
    for w in words {
        let n = w.text.len() as f32;
        if pos_ms >= w.t + w.d.max(1) {
            at += n;
            continue;
        }
        if pos_ms >= w.t {
            at += n * ((pos_ms - w.t) as f32 / w.d.max(1) as f32).clamp(0.0, 1.0);
        }
        break;
    }
    Some((at - lead).clamp(0.0, line.len() as f32))
}

/// 目前落在哪一句。回傳在 `synced` 裡的索引。
pub fn current_line(ly: &Lyrics, pos_ms: i64) -> Option<usize> {
    if ly.synced.is_empty() {
        return None;
    }
    // 二分找最後一個 t <= pos
    let mut lo = 0usize;
    let mut hi = ly.synced.len();
    while lo < hi {
        let mid = (lo + hi) / 2;
        if ly.synced[mid].t <= pos_ms {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 { None } else { Some(lo - 1) }
}

/// 封面（唱片）這一幀畫在哪。左欄收起來時（PV 模式、或開了自動收起），封面不跟著淡掉，
/// 縮成左上角一小格繼續轉；`left` 是左欄的 chrome（[`left_chrome`]），一直都在就給 `None`。
/// 封面流 ⇄ 歌詞頁的替身也照這個飛，落點才接得上
pub fn art_box(l: &ui::NowL, fh: f32, left: Option<f32>) -> ui::Rect {
    let a = l.art;
    let Some(c) = left else { return a };
    let g = smooth(c);
    let (m, small) = ui::art_corner(fh);
    let s = small + (a.w - small) * g;
    ui::Rect::new(m + (a.x - m) * g, m + (a.y - m) * g, s, s)
}

/// 歌詞頁這一刻看得到的是哪張唱片、在哪：放大的那張，或左欄（左上角）那張。
/// 封面流 ⇄ 歌詞頁的替身照這個飛。`big` 是大唱片那一格，沒有就給 `None`
pub fn art_seen(l: &ui::NowL, fh: f32, big: Option<ui::Rect>, mix: f32, chrome: f32, fold: f32) -> ui::Rect {
    match big {
        Some(b) => art_fly(l, fh, &b, mix, chrome, fold),
        None => art_box(l, fh, (mix > 0.0 || fold > 0.0).then(|| left_chrome(mix, chrome, fold))),
    }
}

/// 有大唱片時，那張唱片離大位置多近：0 在左欄或 PV 的左上角，1 在大位置
fn fly(fold: f32, mix: f32) -> f32 {
    fold * (1.0 - mix.min(1.0))
}

/// 有大唱片（`big`）時唱片這一刻在哪。從頭到尾只有一張：左欄收起來（`fold`）、收著的時候開關 PV（`mix`）
/// 都是同一張在兩個位置之間飛。大位置在右邊時先往上緣走再往下彎，直直飛過去會從歌詞中間穿過；
/// 在左邊就在旁邊而已，直直過去
fn art_fly(l: &ui::NowL, fh: f32, big: &ui::Rect, mix: f32, chrome: f32, fold: f32) -> ui::Rect {
    let e = fly(fold, mix);
    if e >= 1.0 {
        return *big;
    }
    // 左邊那一端：左欄放著時從封面的位置慢慢縮到 PV 的左上角；收著時早早就定在左上角，弧線才不會被拉低
    let m = mix + ((1.0 - (1.0 - mix.min(1.0)).powi(3)) - mix) * fold;
    let a = art_box(l, fh, (mix > 0.0).then(|| left_chrome(m, chrome, 0.0)));
    if e <= 0.0 {
        return a;
    }
    let d = 1.0 - e;
    let s = a.w + (big.w - a.w) * e;
    let (m0, small) = ui::art_corner(fh);
    let ctrl = if ui::big_on_left(l, big) {
        ((a.cx() + big.cx()) * 0.5, (a.cy() + big.cy()) * 0.5)
    } else {
        (a.cx() + (big.cx() - a.cx()) * 0.8, m0 + small * 0.5)
    };
    let at = |p: f32, c: f32, q: f32| p * d * d + 2.0 * c * d * e + q * e * e;
    ui::Rect::new(at(a.cx(), ctrl.0, big.cx()) - s * 0.5, at(a.cy(), ctrl.1, big.cy()) - s * 0.5, s, s)
}

/// 唱片從左欄飛到右邊時會從歌詞後面經過，那段歌詞先淡下去，過了再亮回來。回傳歌詞剩多少
fn pass_dim(fold: f32) -> f32 {
    1.0 - 0.7 * smooth((fold / 0.2).clamp(0.0, 1.0)) * smooth(((0.9 - fold) / 0.35).clamp(0.0, 1.0))
}

/// 左欄收起來時歌詞滑了多遠（0..1）
fn fold_slide(fold: f32) -> f32 {
    smooth(((fold - 0.2) / 0.8).clamp(0.0, 1.0))
}

fn smooth(c: f32) -> f32 {
    c * c * (3.0 - 2.0 * c)
}

/// 左欄的 chrome。`mix` 是換成 PV 的進度：換過來的途中，左欄從一般歌詞頁的樣子慢慢變成跟著 `chrome`；
/// `fold` 是一般歌詞頁自己收起來多少（[`Now::fold`]）。兩個取收得多的那個，開關 PV 時已經收著的就不會彈出來
pub fn left_chrome(mix: f32, chrome: f32, fold: f32) -> f32 {
    1.0 - (mix.min(1.0) * (1.0 - chrome)).max(fold)
}

/// 換唱片時的曲名與歌手，寫在歌詞那一欄、垂直置中
fn title_card(text: &mut Text, (title, artist): (&str, &str), (x, w): (f32, f32), mid: f32, size: f32, a: f32, dy: f32) {
    let k = text.font_scale();
    // 只差一點點就放得下一行的，縮小一點，不要折一個字到下一行
    let one = text.measure_weight(title, size * 1.12, size, None, 700).0;
    let ts = size * 1.12 * if one > w && one * 0.72 <= w { w / (one + 2.0) } else { 1.0 };
    let tl = ts * 1.26;
    let (as_, al) = (size * 0.56, size * 0.56 * 1.4);
    let gap = size * 0.34;
    let th = text.measure_weight(title, ts, tl, Some(w), 700).1;
    let ah = if artist.is_empty() { 0.0 } else { text.measure_weight(artist, as_, al, Some(w), 400).1 };
    // 淡入時從下面一點點浮上來
    text.set_fx(a, dy + 14.0 * (1.0 - a));
    let y = mid - (th + gap + ah) * 0.5;
    // `push` 照原本的行高對中線，這裡是照放大後的高度排的
    let fix = |line: f32| line * (k - 1.0) * 0.5;
    text.push(title, x, y + fix(tl), ts, tl, theme::ink(1.0), 700, Some(w), None);
    text.push(artist, x, y + th + gap + fix(al), as_, al, theme::ink(0.62), 400, Some(w), None);
}

/// `pv` 有給就是文字 PV 模式
pub fn render(
    Canvas { gpu, target, quads, glass, text }: Canvas<'_>,
    now: &Now<'_>,
    bar_alpha: f32,
    hover: Option<Hit>,
    mut pv: Option<PvIn<'_>>,
) -> anyhow::Result<LyricHits> {
    let mut hits = LyricHits::default();
    // PV 只演有時間軸的歌詞；沒有的照原本的右欄說明（v2 換歌等歌詞的那段例外）。完全退回去了也不畫
    if pv.as_ref().is_some_and(|p| (p.lyrics.synced.is_empty() && !p.v2) || p.mix <= 0.0) {
        pv = None;
    }
    let pv_on = pv.is_some();
    // 一般歌詞頁還看得到多少（換成 PV 的途中兩邊都畫）
    let mix = pv.as_ref().map_or(0.0, |p| p.mix.min(1.0));
    let (w, h) = (target.width, target.height);
    let (fw, fh) = crate::gfx::logical(w, h);
    let l = ui::now(fw, fh);

    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("now") });

    quads.begin(gpu);

    // ---- 背景：封面鋪滿 → 模糊 ----
    // 換歌時上一張墊底，新的那張淡進來
    let k = now.bg_prev.map_or(1.0, |(_, w)| 1.0 - w);
    let refs: Vec<&Arc<wgpu::TextureView>> = now.bg_prev.map(|(p, _)| p).into_iter().chain([&now.art]).collect();
    let key = crate::scene_flow::backdrop_key(w, h, k, true);
    let bg = if let Some(v) = glass.backdrop_cached(1, key, &refs) {
        Arc::new(v)
    } else {
        let bg_src = glass.backdrop_src(gpu, 1, w, h);
        {
            if let Some((prev, _)) = now.bg_prev {
                quads.push_tex(Quad::new(0.0, 0.0, fw, fh).cover(1.0, 1.0), prev);
            }
            quads.push_tex(Quad::new(0.0, 0.0, fw, fh).cover(1.0, 1.0).color(theme::tex(k)), &now.art);
            let mut pass = gfx::pass(&mut enc, &bg_src.view, "now-bg", Some(crate::scene_flow::empty_bg()));
            quads.flush(gpu, &mut pass, w, h);
        }
        Arc::new(glass.backdrop_blur(gpu, &mut enc, 1, key, &refs, &bg_src))
    };

    // 深色壓暗再蓋一層黑；淺色補飽和度再蓋一層白（`theme::Backdrop`）
    let bd = theme::backdrop();
    let m = bd.now_mul;
    let bgq = Quad::new(0.0, 0.0, fw, fh).textured().color([m, m, m, 1.0]);
    quads.push_tex(if bd.now_sat != 1.0 { bgq.saturate(bd.now_sat) } else { bgq }, &bg);
    quads.push(Quad::new(0.0, 0.0, fw, fh).color(bd.now_wash));
    // PV 的明暗是照上面那張調的，整個換過去就不流動了
    let flow = now.flow.filter(|_| mix < 1.0);
    if let Some(f) = &flow {
        flow_bg(quads, f, 1.0 - mix, fw, fh);
    }

    // ---- 文字 PV：先畫好背景再疊演出層（壓暗也在演出層裡），左欄跟著 chrome 淡入淡出 ----
    let ly_a0 = now.fx.lyrics().0;
    let mut chrome = 1.0 - now.fold;
    let mut pv_chrome = 1.0;
    let mut frost_a = 0.0;
    if let Some(p) = pv.as_mut() {
        {
            let mut pass = gfx::pass(&mut enc, &target.view, "now-bg-pv", Some(wgpu::Color::BLACK));
            quads.flush(gpu, &mut pass, w, h);
        }
        chrome = left_chrome(mix, p.chrome, now.fold);
        pv_chrome = p.chrome;
        p.pv.render(gpu, &mut enc, target, text, &crate::pv::Input {
            lyrics: p.lyrics,
            track: p.track,
            ms: p.ms,
            pulse: p.pulse,
            now: p.now,
            accent: theme::accent(),
            alpha: ly_a0,
            inset: l.lyrics_x * chrome,
            look: p.look,
            mix,
            v2: p.v2,
            title: p.title,
            artist: p.artist,
            duration: p.duration,
            trans: now.show_trans && p.caption,
            spec: p.spec,
            geo: p.geo,
            word: p.word,
            bands: p.bands,
            tw: p.tw,
        });
        // v2 換一份歌詞：換之前那一幀存起來，換之後疊在演出上面淡掉（左欄與磨砂不在裡面）
        if p.freeze {
            p.pv.freeze(gpu, &mut enc, target, p.now);
        } else if let Some((view, a, s)) = p.pv.ghost((w, h), p.now) {
            let (gw, gh) = (fw * s, fh * s);
            quads.push_tex(Quad::new((fw - gw) * 0.5, (fh - gh) * 0.5, gw, gh).textured().color([1.0, 1.0, 1.0, a * mix]), &view);
        }
        // 控制項出來的時候，左欄後面墊一片淺灰磨砂：把演出那一格模糊掉再蒙一層灰，
        // 右緣很寬地淡進演出裡，看不出一條邊。演出換成米白底的風格時左欄的字也還讀得到
        frost_a = chrome * mix;
        if frost_a > 0.0 {
            // 手機：在剛畫完的演出上再做一次模糊，GPU 一幀要多 14 ms（實測，轉場時兩頁疊著畫就掉到 25 幀）。
            // 控制項出來時演出的鏡頭本來就讓到右邊，左欄後面幾乎只有背景，直接拿背景那張模糊圖墊
            let frost = if cfg!(target_os = "android") {
                bg.clone()
            } else {
                Arc::new(glass.blur_scene(gpu, &mut enc, target, FROST_SIGMA))
            };
            let mut pw = (l.lyrics_x + FROST_FADE * 0.35).min(fw);
            let mut fade = FROST_FADE.min(pw);
            // 左欄（進度條右端的總長度）要整個落在不透明的那段：窄的版面（手機）左欄跟歌詞貼得近，
            // 照上面算淡出會從左欄中間就開始，總長度落在變暗的地方看不到。淡出縮短、必要時往右延一點
            let col_r = l.progress.x + l.progress.w;
            if pw - fade < col_r {
                fade = (pw - col_r).clamp(FROST_FADE * 0.55, FROST_FADE);
                pw = (col_r + fade).min(fw);
                fade = fade.min(pw);
            }
            // 模糊那層先壓暗、灰那層蓋得厚：底下是黑底還是米白底，磨砂都落在差不多的灰，白字一直讀得到
            let mut q = Quad::new(0.0, 0.0, pw, fh).fade_right(fade).saturate(0.6).color([0.55, 0.55, 0.57, frost_a]);
            q.uv = [0.0, 0.0, pw / fw, 1.0];
            quads.push_tex(q, &frost);
            quads.push(Quad::new(0.0, 0.0, pw, fh).fade_right(fade).color([0.47, 0.48, 0.51, 0.6 * frost_a]));
        }
    }

    let pv_debug = pv.as_ref().filter(|_| pv_debug()).map(|p| p.pulse);

    // ---- 左側：封面與曲目資訊 ----
    let art_px = l.art.w;
    let (left_a, left_dy) = now.fx.left();
    // 自己收起來的時候（不是 PV）左欄先淡掉，歌詞才滑過來：同時動的話字會疊在還看得到的按鍵上
    let hide = now.fold + ((now.fold / 0.5).min(1.0) - now.fold) * (1.0 - mix);
    let left_a = left_a * chrome.min(1.0 - hide);
    // 背景有顏色時左欄後面墊一層淡淡的暗，小字與按鍵才讀得清楚
    if flow.is_some() && left_a > 0.0 && theme::mode() == theme::Mode::Dark {
        quads.push(Quad::new(-2.0, -2.0, l.lyrics_x, fh + 4.0).fade_right(l.lyrics_x * 0.6).color(theme::scrim(0.3 * left_a * (1.0 - mix))));
    }
    let ext = now.change.map_or(0.0, |c| c.by.ext());
    let mut art = |b: ui::Rect, a: f32, big: f32| match now.vinyl {
        _ if a <= 0.0 => {}
        Some(v) => {
            let fx = crate::vinyl::Fx { alpha: a, big, big_left: now.big_left, rest: ext, ..now.fx.vinyl() };
            let label = now.change.and_then(|c| c.by.label()).unwrap_or(&now.art);
            // 唱片往哪邊拿、拿多遠才整張離開畫面：大唱片往它靠的那一邊，其他的往左
            let (cx, r) = (b.x + b.w * 0.43, b.w * 0.43 * 1.35);
            let travel = if big > 0.0 && !now.big_left { fw - cx + r } else { -(cx + r) };
            crate::vinyl::draw(quads, v, b.x, b.y, b.w, label, fx, now.change.and_then(|c| c.by.change(travel)));
        }
        None if now.fx.hide_art => {}
        None => {
            let q = Quad::new(b.x, b.y, b.w, b.w)
                .radius(theme::radius::CARD * (b.w / art_px))
                .cover(1.0, 1.0)
                .shadow_of(&theme::SHADOW_ART, a);
            quads.push_tex(if a < 1.0 { q.color(theme::tex(a)) } else { q }, &now.art);
        }
    };
    // 收起來時唱片放大，從左欄飛過去
    let big = now.big.then(|| ui::art_big(fw, fh, now.vinyl.is_some(), now.big_left)).flatten();
    if let Some(b) = big {
        let b = ui::pull_out(b, now.big_left, ext);
        art(art_fly(&l, fh, &b, mix, pv_chrome, now.fold), 1.0, fly(now.fold, mix));
    } else {
        art(art_box(&l, fh, (pv_on || now.fold > 0.0).then_some(chrome)), 1.0, 0.0);
    }

    let (ly_a, ly_dy) = now.fx.lyrics();
    // 換成 PV 的途中，一般的歌詞比 PV 漫過來早一點淡掉、往上飄一點（淡到一點點就不給點了）
    let (ly_a, ly_dy) = if pv_on { (ly_a * (1.0 - mix * 1.4).max(0.0), ly_dy - 24.0 * mix) } else { (ly_a, ly_dy) };
    let ly_a = if big.is_some_and(|b| !ui::big_on_left(&l, &b)) { ly_a * pass_dim(now.fold) } else { ly_a };
    // 曲名與歌詞擺在同一個地方：一個退完另一個才出來，不疊著
    let (ly_a, card_a) = match now.change {
        Some(Changing { gone: Some(g), .. }) => (ly_a * g, 0.0),
        Some(c) => (ly_a * (1.0 - 2.0 * c.card).max(0.0), ly_a * (2.0 * c.card - 1.0).max(0.0)),
        None => (ly_a, 0.0),
    };
    quads.set_fx(left_a, left_dy);

    // 進度條
    let pw = l.progress.w;
    let py = l.progress.y;
    let ax = l.progress.x;
    let frac = if now.duration_ms > 0 {
        (now.position_ms as f32 / now.duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    // CSS 的 `#np-progress`：3px、底 .13、填滿 --fg
    quads.push(Quad::new(ax, py, pw, 3.0).radius(1.5).color(theme::ink(0.13)));
    if frac > 0.0 {
        quads.push(Quad::new(ax, py, (pw * frac).max(3.0), 3.0).radius(1.5).color(theme::fg()));
    }
    // 停在上面或拖著的時候給一顆 11px 的圓鈕（Python 版的 #np-knob）
    if matches!(hover, Some(Hit::Seek(_))) {
        let kx = ax + pw * frac;
        let d = ui::seek_knob(11.0, now.seek_drag);
        quads.push(
            Quad::new(kx - d * 0.5, py + 1.5 - d * 0.5, d, d)
                .radius(d * 0.5)
                .color(theme::ink(1.0))
                .shadow_of(&theme::SHADOW_KNOB, 1.0),
        );
    }

    quads.set_fx(1.0, 0.0);

    // ---- 文字 ----
    text.begin();
    text.set_fx(left_a, left_dy);
    // 曲名只給一行 —— 兩行會把下面整欄往下推，撞到進度條。放不下的在封面寬度裡來回捲動
    // 字級與顏色照 CSS：曲名 30px／700／--fg，演出者 17px #c2c3cc，專輯 13.5px --dim
    let roll = |text: &mut Text, s: &str, y: f32, (size, line, weight): (f32, f32, u16), color| {
        crate::widgets::roll_line(text, now.roll, 1.0, s, (l.text_x, y, l.text_w), (size, line, weight), color, None, None);
    };
    roll(text, now.title, l.title_y, (30.0, 37.5, 700), theme::fg());
    roll(text, now.artist, l.artist_y, (17.0, 23.0, 400), if hover == Some(Hit::NowArtist) { theme::fg() } else { theme::soft() });
    // 深色主題的 --dim 經過字的 sRGB→線性轉換後比 PV 磨砂的灰還暗，變成暗字壓灰底看不到。
    // 磨砂出來時專輯與時間改用淡一點的 soft（還是比演出者暗一階）
    // 流動背景有顏色，一樣要亮一點
    let lift = if flow.is_some() { frost_a.max(1.0 - mix) } else { frost_a };
    let dim = if theme::mode() == theme::Mode::Dark && lift > 0.0 {
        let (d, s) = (theme::dim(), theme::soft());
        let to = [s[0], s[1], s[2], 0.8];
        std::array::from_fn(|i| d[i] + (to[i] - d[i]) * lift)
    } else {
        theme::dim()
    };
    // 專輯名。跟曲名重複的話就不畫 —— 單曲很常兩者一樣，寫兩次很蠢。
    if !now.album.is_empty() && now.album != now.title {
        roll(text, now.album, l.album_y, (13.5, 18.0, 400), if hover == Some(Hit::NowAlbum) { theme::fg() } else { dim });
    }
    if crate::hub::on() {
        let mut at = |s: &str, y: f32, size: f32, line: f32| {
            let w = text.measure(s, size, line, None).0.min(l.text_w);
            if s.is_empty() { ui::Rect::default() } else { ui::Rect::new(l.text_x, y, w, line) }
        };
        hits.artist = at(now.artist, l.artist_y, 17.0, 23.0);
        if now.album != now.title {
            hits.album = at(now.album, l.album_y, 13.5, 18.0);
        }
    }
    text.push(&fmt_ms(now.position_ms), ax, l.times_y, 11.5, 15.0, dim, 400, None, None);
    let (dw, _) = text.measure(&fmt_ms(now.duration_ms), 11.5, 15.0, None);
    text.push(&fmt_ms(now.duration_ms), ax + pw - dw, l.times_y, 11.5, 15.0, dim, 400, None, None);
    // `VITRO_PV_DEBUG=1`：右下角寫出抓到的節拍，實測時判斷準不準
    if let Some(p) = pv_debug {
        text.set_fx(1.0, 0.0);
        let bpm = if p.period > 0.0 { 60.0 / p.period } else { 0.0 };
        let s = format!("BPM {bpm:.1}　信心 {:.2}　鼓點 {:.2}　響度 {:.2}（可信 {:.2}）", p.conf, p.hit, p.energy, p.energy_conf);
        let (tw, _) = text.measure(&s, 12.0, 16.0, None);
        text.push(&s, fw - tw - 16.0, fh - 28.0, 12.0, 16.0, theme::ink(0.7), 400, None, None);
        text.set_fx(left_a, left_dy);
    }

    // ---- 右側：歌詞 ----
    text.set_fx(ly_a, ly_dy);
    quads.set_fx(ly_a, ly_dy);
    let (lw, mid_y) = (l.lyrics_w, l.lyrics_mid);
    // 左欄收起來：歌詞移到空出來的地方。左緣跟著唱片一起動；欄變寬之後折行會不一樣，
    // 途中寬度不補間（每幀重排，字會一直跳行），而是兩種排法各畫一份交叉淡化
    let em = ui::lyric_size(fw) * text.font_scale();
    let (fold_x, fold_w) = match &big {
        Some(b) => ui::lyrics_beside(&l, fw, em, b, now.vinyl.is_some()),
        None => ui::lyrics_folded(&l, fw, fh, em),
    };
    let slide = fold_slide(now.fold);
    // 流動背景時正在唱的那句放大多一點；欄寬先讓出來，放大之後才不會超出去
    let grow = if flow.is_some() { 0.10 } else { 0.03 };
    let (lw, fold_w) = if flow.is_some() { (lw * 1.03 / 1.10, fold_w * 1.03 / 1.10) } else { (lw, fold_w) };
    let lx = l.lyrics_x + (fold_x - l.lyrics_x) * slide;
    // 換唱片時唱片伸出來，歌詞再往旁邊讓。跟左欄收起來同一套：從一種排法換到另一種
    let (lx, lw, fold_w, slide) = match &big {
        Some(b) if ext > 0.0 && slide > 0.0 => {
            let (px, pw) = ui::lyrics_pulled(&l, fw, b, fold_x);
            let pw = if flow.is_some() { pw * 1.03 / 1.10 } else { pw };
            let lx = lx + (px - fold_x) * ext * slide;
            if slide >= 1.0 { (lx, fold_w, pw, ext) } else { (lx, lw, fold_w, slide) }
        }
        _ => (lx, lw, fold_w, slide),
    };
    // 唱片退回去之後歌詞還沒到的話，曲名留著等。左欄出來就跟著淡掉，那邊有寫
    // 欄寬一律照唱片伸出來時的，不然退到底那一刻會重新折行
    if let (Some(c), Some(b)) = (now.change.filter(|_| card_a > 0.0), &big) {
        let (pw, a) = (ui::lyrics_pulled(&l, fw, b, fold_x).1, card_a * fold_slide(now.fold));
        let pw = if flow.is_some() { pw * 1.03 / 1.10 } else { pw };
        if a > 0.0 {
            title_card(text, (c.title, c.artist), (lx, pw), l.lyrics_mid, ui::lyric_size(fw), a, ly_dy);
            text.set_fx(ly_a, ly_dy);
        }
    }
    match now.lyrics {
        // 文字 PV 已經畫過了，而且整個換過去了
        _ if pv_on && mix >= 1.0 => {}
        Some(ly) if !ly.synced.is_empty() => {
            let cur = current_line(ly, now.lyric_ms);
            let cur_i = cur.map(|i| i as i64).unwrap_or(-1);
            // 字級照 Python 版歌詞頁的 CSS：clamp(30px, 3.3vw, 52px)、行高 1.32、
            // 上下留白 clamp(10px, 1.1vh, 18px)。每一句一樣大，當前句只放大 3%。
            //
            // 捲動：`scroll` 是呼叫端補間過的「目前捲到第幾句」，換句時從上一句滑過來
            // （CSS 的 transform .45s）。每句的高度看它折成幾行，所以位置是逐句累加的；
            // 大小與亮度看它離 `scroll` 多遠，換句時是漸變的（.35s 那組）
            const SPAN: i64 = 5;
            let fs = ui::lyric_size(fw);
            let flh = fs * 1.32;
            let pad = (fh * 0.011).clamp(10.0, 18.0);
            let scroll = now.lyric_scroll;
            let k0 = scroll.floor() as i64;
            let (lo, hi) = (k0 - SPAN - 1, k0 + SPAN + 2);
            let n = ly.synced.len() as i64;
            // 翻譯：原文下面一行小字。字級是原文的一半多一點，沒有 `trans` 的句子高度不變
            let (tsize, tgap) = ((fs * 0.52).max(15.0), fs * 0.12);
            let tlh = tsize * 1.4;
            let trans_of = |i: i64| -> Option<&str> {
                if !now.show_trans || i < 0 || i >= n {
                    return None;
                }
                ly.synced[i as usize].trans.as_deref().filter(|s| !s.trim().is_empty())
            };
            // 這一幀要畫的排法：（欄寬, 濃度）。平常只有一種，左欄收起來的途中兩種都畫。
            // 窄的先淡掉、寬的晚一點才出來：兩份疊著是糊的，左緣還沒移到位時寬的右端也會超出畫面
            let (narrow, wide) = (1.0 - (slide / 0.5).min(1.0), ((slide - 0.4) / 0.5).clamp(0.0, 1.0));
            let cols: &[(f32, f32)] = match slide {
                s if s <= 0.0 => &[(lw, 1.0)],
                s if s >= 1.0 => &[(fold_w, 1.0)],
                _ => &[(lw, narrow), (fold_w, wide)],
            };
            // 每句（含上下留白）的高度。空行照 CSS 的 `.lyric.blank` 只留一小段
            // `rows` 是每種排法的（整句, 只有原文那一段），畫翻譯時要知道從哪裡接下去；
            // `one` 是兩種排法都不折行，畫一份就好
            let mut heights = Vec::with_capacity((hi - lo + 1) as usize);
            let mut rows = Vec::with_capacity((hi - lo + 1) as usize);
            let mut one = Vec::with_capacity((hi - lo + 1) as usize);
            for i in lo..=hi {
                let mut r = [(0.0f32, 0.0f32); 2];
                let mut single = true;
                if i < 0 || i >= n {
                    r = [(flh, 0.0); 2];
                } else if ly.synced[i as usize].text.is_empty() {
                    r = [(flh * 0.5 - 2.0 * pad, 0.0); 2];
                } else {
                    for (r, &(cw, _)) in r.iter_mut().zip(cols) {
                        // 要用畫的時候的字重（600）量：粗體比較寬，用 400 量會一行放得下、
                        // 畫出來卻折成兩行，第二行就壓到下一句上（實際發生過）
                        let oh = text.measure_weight(&ly.synced[i as usize].text, fs, flh, Some(cw), 600).1;
                        let th = match trans_of(i) {
                            Some(t) => {
                                let th = text.measure_weight(t, tsize, tlh, Some(cw), 400).1;
                                single &= th < tlh * text.font_scale() * 1.5;
                                tgap + th
                            }
                            None => 0.0,
                        };
                        single &= oh < flh * text.font_scale() * 1.5;
                        *r = (oh + th, oh);
                    }
                }
                let h = if cols.len() == 1 { r[0].0 } else { r[0].0 + (r[1].0 - r[0].0) * slide };
                heights.push(h + 2.0 * pad);
                rows.push(r);
                one.push(single);
            }
            let hgt = |i: i64| heights[(i - lo) as usize];
            // 每句中心相對於第 k0 句中心的位移
            let mut centers = vec![0.0f32; heights.len()];
            for i in k0 + 1..=hi {
                centers[(i - lo) as usize] = centers[(i - 1 - lo) as usize] + (hgt(i - 1) + hgt(i)) * 0.5;
            }
            for i in (lo..k0).rev() {
                centers[(i - lo) as usize] = centers[(i + 1 - lo) as usize] - (hgt(i) + hgt(i + 1)) * 0.5;
            }
            let at = |i: i64| centers[(i - lo) as usize];
            let shift = at(k0) + (at(k0 + 1) - at(k0)) * (scroll - k0 as f32);

            for i in lo..=hi {
                if i < 0 || i >= n {
                    continue;
                }
                let l = &ly.synced[i as usize];
                if l.text.is_empty() {
                    continue;
                }
                // 畫不畫看它離畫面中線（`scroll`）多遠；亮度與放大看它離正在唱的那句（`focus`）多遠。
                // 跟著唱的時候兩個一樣，用滾輪捲走時才分開
                let dist_s = (i as f32 - scroll).abs();
                if dist_s > SPAN as f32 + 0.5 {
                    continue;
                }
                let dist = (i as f32 - now.pick.focus).abs();
                let e = (1.0 - dist).clamp(0.0, 1.0);
                let mut alpha = if dist < 1.0 { 1.0 + (0.43 - 1.0) * dist } else { (0.52 - dist * 0.09).max(0.10) };
                // 底下有顏色時同樣的濃度看起來更淡，其他句提亮一點
                if flow.is_some() {
                    alpha = alpha.powf(0.75);
                }
                // 自己捲的時候：中線附近的句子都提亮到看得清楚，上下邊緣照樣淡出
                alpha = alpha.max((0.62 - dist_s * 0.08).max(0.14) * now.pick.browse);
                let fade = |p: Option<(usize, f32)>| p.filter(|(j, _)| *j == i as usize).map_or(0.0, |(_, a)| a);
                let hov = fade(now.pick.hover).max(fade(now.pick.unhover));
                alpha = alpha.max(0.8 * hov);
                // 點下去那一下：先縮一點再彈回來，底色亮一下再慢慢退掉
                let flash = now.pick.flash.filter(|(j, _)| *j == i as usize).map(|(_, t)| t);
                let press = flash.map_or(0.0, |t| (std::f32::consts::PI * (t / 0.28).min(1.0)).sin());
                let k = (1.0 + grow * e) * (1.0 - 0.025 * press);
                let (size, lh) = (fs * k, flh * k);
                // 放大時排版寬度跟著放大，折行位置才會跟原本一樣（CSS 的 scale 不會重排）
                // （多給 1 px：字形寬度放大後的捨入，可能讓剛好貼齊的句子多折一行）
                let mw = (if slide > 0.5 { fold_w } else { lw }) * k + 1.0;
                let th = (hgt(i) - 2.0 * pad) * k;
                let ty = mid_y + at(i) - shift - th * 0.5;

                // 點得到的範圍＝滑鼠停著時的底色：字的寬度往外留一點、上下吃掉一半留白。
                // 太淡的（快捲出畫面的）不給點
                if alpha > 0.12 && ty + th > 0.0 && ty < fh {
                    let mut tw = text.measure_weight(&l.text, size, lh, Some(mw), 600).0;
                    if let Some(t) = trans_of(i) {
                        tw = tw.max(text.measure_weight(t, tsize * k, tlh * k, Some(mw), 400).0);
                    }
                    let r = ui::Rect::new(lx - 16.0, ty - pad * 0.7, tw + 32.0, th + pad * 1.4);
                    let glow = 0.07 * crate::anim::EASE.at(hov)
                        + flash.map_or(0.0, |t| 0.12 * (1.0 - crate::anim::OUT.at((t / FLASH_S).min(1.0))));
                    if glow > 0.002 {
                        quads.push(Quad::new(r.x, r.y, r.w, r.h).radius(theme::radius::CARD).color(theme::ink(glow)));
                    }
                    // 進場還在浮上來時位置不準，先不給點
                    if ly_a > 0.9 {
                        hits.lines.push((i as usize, r));
                    }
                }

                // 逐字：正在唱的那一句，加上剛換走、最後一個字還沒唱完的上一句
                // （有些來源最後一個字會拖過下一句的開頭約 300 ms，換句時不能就這樣停在半途）。
                // 捲動途中也要走這條：不然新的一句會先照「離中線多近」漸亮到全白，
                // 停穩那一刻才換成暗底，看起來就是閃一下白
                let lit = if now.ktv && (i == cur_i || i == cur_i - 1) {
                    l.words.as_ref().and_then(|ws| ktv_progress(&l.text, ws, now.lyric_ms))
                } else {
                    None
                };

                for (c, &(cw, ca)) in cols.iter().enumerate() {
                    // 兩種排法都是一行的話長得一樣，畫寬的那份、不淡
                    let single = one[(i - lo) as usize];
                    if single && c + 1 < cols.len() {
                        continue;
                    }
                    let ca = if single { 1.0 } else { ca };
                    if ca <= 0.0 {
                        continue;
                    }
                    let (full, orig) = rows[(i - lo) as usize][c];
                    let mw = cw * k + 1.0;
                    let ty = mid_y + at(i) - shift - full * k * 0.5;

                    // 翻譯：原文下面接一行小字、亮度打六五折，不跟著逐字掃光
                    if let Some(t) = trans_of(i) {
                        let ty2 = ty + (orig + tgap) * k;
                        text.push(t, lx, ty2, tsize * k, tlh * k, theme::ink(alpha * 0.65 * ca), 400, Some(mw), None);
                    }

                    if let Some(lit) = lit {
                        // 暗的打底。從下面滑上來時 alpha 比 0.38 還低，取小的才不會亮一下
                        let dim = alpha.min(if flow.is_some() { 0.46 } else { 0.38 });
                        text.push(&l.text, lx, ty, size, lh, theme::ink(dim * ca), 600, Some(mw), None);
                        // 亮的只露出已經唱過的那一段，每個排版行各切一次
                        for (top, bottom, right) in text.lit_runs(&l.text, size, lh, Some(mw), 600, lit) {
                            text.push(
                                &l.text,
                                lx,
                                ty,
                                size,
                                lh,
                                theme::ink(alpha * ca),
                                600,
                                Some(mw),
                                Some(glyphon::TextBounds {
                                    left: (lx - 4.0) as i32,
                                    top: (ty + top).floor() as i32,
                                    right: (lx + right).round() as i32,
                                    bottom: (ty + bottom).ceil() as i32,
                                }),
                            );
                        }
                        continue;
                    }

                    text.push(
                        &l.text,
                        lx,
                        ty,
                        size,
                        lh,
                        theme::ink(alpha * ca),
                        600, // CSS 的 .lyric 每句都是 600；換字重會在換句時跳一下
                        Some(mw),
                        None,
                    );
                }
            }
        }
        // 還在抓：留白，不要閃一下「不知道這首的歌詞」
        Some(ly) if ly.source == "loading" => {}
        Some(ly) if ly.source == "instrumental" => {
            notice(text, &l, tr("這是演奏曲。"), tr("沒有歌詞可以顯示。"));
        }
        Some(ly) if ly.source == "error" => {
            notice(text, &l, tr("歌詞連線失敗。"), tr("檢查一下網路，或稍後再回到這首。"));
        }
        Some(ly) if !ly.plain.is_empty() => {
            // 沒有時間軸，只能用滾輪捲。底部留 10% 才不會最後一行貼著視窗邊
            let top = fh * 0.2;
            // 大唱片在右邊時不能超過它
            let lw = if big.is_some() && slide > 0.0 { lw.min(fold_w) } else { lw };
            let th = text.measure(&ly.plain, 19.0, 30.0, Some(lw)).1;
            hits.plain_max = (top + th - fh * 0.9).max(0.0);
            let y = top - now.pick.plain_y.min(hits.plain_max);
            text.push(&ly.plain, lx, y, 19.0, 30.0, theme::ink(0.6), 400, Some(lw), None);
        }
        _ => {
            // 用語照 web 版。附一顆「前往 LRCLIB」—— 歌詞是社群投稿的，
            // 缺的話能補的只有使用者自己
            notice(text, &l, tr("嗯，我們也不知道這首歌曲的歌詞。"), tr("或許你可以考慮向 LRCLIB 提交？"));
            let r = l.lrclib;
            let hot = hover == Some(Hit::OpenLrclib);
            quads.push(Quad::new(r.x, r.y, r.w, r.h).radius(theme::radius::CONTROL)
                .color(theme::ink(if hot { 0.14 } else { 0.07 })));
            let label = tr("前往 LRCLIB");
            let (bw, _) = text.measure_weight(label, 12.0, 15.0, None, 600);
            let c = if hot { theme::pick([0.93, 0.93, 0.95, 1.0], theme::fg()) } else { theme::pick([0.76, 0.77, 0.80, 1.0], theme::soft()) };
            text.push(label, r.cx() - bw * 0.5, r.cy() - 7.5, 12.0, 15.0, c, 600, None, None);
        }
    }

    text.set_fx(left_a, left_dy);
    quads.set_fx(left_a, left_dy);
    {
        // PV 模式的背景與演出層已經在上面畫好了，不能清掉
        let clear = if pv_on { None } else { Some(wgpu::Color::BLACK) };
        let mut pass = gfx::pass(&mut enc, &target.view, "now-main", clear);
        quads.flush(gpu, &mut pass, w, h);
    }

    // ---- 傳輸鍵 ----
    //
    // **歌詞頁沒有浮動控制列。** 原版是整條往下收出畫面，傳輸鍵改由左欄的
    // `#np-controls` 接手 —— 所以這一排一直都在，不會自動隱藏。
    // 播放鍵是白色實心圓，圖示反過來是深色的。
    // 外觀全部照 CSS 的 `.barbtn`：40px 圓形、圖示 19px、平常 #c2c3cc，
    // 滑鼠停著變 --fg 並墊一層 .1 的白底；開著的模式鍵是綠色加底下一顆 3px 小圓點；
    // 不能按的（還不知道是哪首的愛心、不給調的音量）透明度 .35。
    use crate::icons::Svg;
    use crate::smtc::Repeat;
    text.set_fx(left_a, left_dy);
    let t = &now.tools;
    let vol_ok = !t.vol_locked;
    let liked = t.liked == Some(true);
    for (r, ic, hit, on, dot, enabled) in [
        (l.shuffle, Svg::Shuffle, Hit::Shuffle, now.shuffle, true, true),
        (l.prev, Svg::Prev, Hit::Prev, false, false, true),
        (l.next, Svg::Next, Hit::Next, false, false, true),
        (l.repeat, Svg::Repeat, Hit::Repeat, now.repeat != Repeat::Off, true, true),
        // 收藏是填滿，不加小圓點（`.js-like.on::after { display: none }`）
        (l.like, if liked { Svg::HeartFilled } else { Svg::Heart }, Hit::Like, liked, false, t.liked.is_some()),
        (l.devices, Svg::Device, Hit::Devices, false, false, true),
        (l.mute, ui::vol_icon(t.volume), Hit::Mute, false, false, vol_ok),
        (l.settings, Svg::Gear, Hit::Settings, false, false, true),
    ] {
        let one = hit == Hit::Repeat && now.repeat == Repeat::Track;
        ui::svg_button(gpu, quads, text, &r, r.w, ic, on, dot, enabled, hover == Some(hit), one);
    }
    // Android 的第三排（電腦版這幾顆是零大小）
    if l.back.w > 0.0 {
        for (r, ic, hit, on) in [
            (l.back, Svg::ChevronLeft, Hit::LyricsBack, false),
            (l.trans, Svg::Translate, Hit::Translate, now.show_trans),
            (l.off_minus, Svg::Minus, Hit::OffsetMinus, false),
            (l.off_reset, Svg::Reset, Hit::OffsetReset, false),
            (l.off_plus, Svg::Plus, Hit::OffsetPlus, false),
        ] {
            ui::svg_button(gpu, quads, text, &r, r.w, ic, on, on, true, hover == Some(hit), false);
        }
    }

    // 播放鍵：54px 的 --fg 實心圓，圖示 24px 深色；滑鼠停著放大 1.06、變純白
    let hot = hover == Some(Hit::PlayPause);
    let s = if hot { l.play.w * 1.06 } else { l.play.w };
    quads.push(
        Quad::new(l.play.cx() - s * 0.5, l.play.cy() - s * 0.5, s, s)
            .radius(s * 0.5)
            .color(if hot { theme::ink(1.0) } else { theme::fg() }),
    );
    let ic = if now.playing { Svg::Pause } else { Svg::Play };
    quads.svg(gpu, ic, 24.0, l.play.cx(), l.play.cy(), theme::on_ink());

    // 音量滑桿：4px、底 .16、填滿 --fg，停著或拖著時給 12px 圓鈕
    let r = l.volume;
    let va = if vol_ok { 1.0 } else { 0.35 };
    let v = t.volume.unwrap_or(0) as f32 / 100.0;
    quads.push(Quad::new(r.x, r.cy() - 2.0, r.w, 4.0).radius(theme::radius::TRACK).color(theme::ink(0.16 * va)));
    if v > 0.0 {
        quads.push(Quad::new(r.x, r.cy() - 2.0, (r.w * v).max(4.0), 4.0).radius(theme::radius::TRACK)
            .color({ let f = theme::fg(); [f[0], f[1], f[2], va] }));
    }
    if vol_ok && (now.vol_drag || matches!(hover, Some(Hit::Volume(_)) | Some(Hit::Mute))) {
        let kx = r.x + r.w * v;
        quads.push(
            Quad::new(kx - 6.0, r.cy() - 6.0, 12.0, 12.0)
                .radius(theme::radius::SM)
                .color(theme::ink(1.0))
                .shadow_of(&theme::SHADOW_KNOB, 1.0),
        );
    }

    {
        text.prepare(gpu, w, h)?;
        let mut pass = gfx::pass(&mut enc, &target.view, "now-controls", None);
        quads.flush(gpu, &mut pass, w, h);
        text.render(&mut pass)?;
    }
    let _ = bar_alpha;

    quads.upload(gpu, w, h);
    gpu.queue.submit([enc.finish()]);
    Ok(hits)
}

/// `VITRO_PV_DEBUG` 有沒有設（只讀一次）
fn pv_debug() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VITRO_PV_DEBUG").is_some())
}

pub fn fmt_ms(ms: i64) -> String {
    let s = (ms.max(0) / 1000) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// 右欄的說明文字（`.lyric-empty`）：一行標題、一行副標，對齊歌詞的左緣。
fn notice(text: &mut Text, l: &ui::NowL, title: &str, sub: &str) {
    text.push(title, l.lyrics_x, l.empty_title_y, l.empty_title, l.empty_title * 1.5,
              theme::pick([0.925, 0.93, 0.95, 0.82], { let f = theme::fg(); [f[0], f[1], f[2], 0.82] }), 600, Some(l.lyrics_w), None);
    text.push(sub, l.lyrics_x, l.empty_sub_y, l.empty_sub, l.empty_sub * 1.6,
              theme::ink(0.5), 400, Some(l.lyrics_w), None);
}

/// 右欄有沒有歌詞可以看（有時間軸的、或純文字的）。沒有的話左欄是整頁唯一的內容，不收
pub fn has_text(ly: Option<&Lyrics>) -> bool {
    ly.is_some_and(|l| !l.synced.is_empty() || !l.plain.is_empty())
}

/// 右欄現在是不是「不知道這首的歌詞」（有「前往 LRCLIB」那顆鈕）。
/// 命中測試要跟上面 `match` 的分支一致 —— 條件改了兩邊要一起改。
pub fn shows_lrclib(ly: Option<&Lyrics>) -> bool {
    match ly {
        Some(ly) => ly.synced.is_empty()
            && ly.source != "instrumental"
            && ly.source != "loading"
            && ly.source != "error"
            && ly.plain.is_empty(),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::{art_seen, flow_blobs, hues, ktv_progress, Flow, HUES_NONE};
    use crate::lyrics::Word;

    /// 上半 `a`、下半 `b` 的假封面
    fn cover(a: [u8; 3], b: [u8; 3]) -> Vec<u8> {
        (0..24 * 24).flat_map(|i| if i < 24 * 12 { [a[0], a[1], a[2], 255] } else { [b[0], b[1], b[2], 255] }).collect()
    }

    #[test]
    fn 流動背景什麼封面都壓得住字而且看得出在動() {
        let lum = |c: [f32; 3]| {
            let l = c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
            0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
        };
        for c in [[255, 255, 255], [255, 230, 0], [255, 90, 0], [0, 160, 255], [0, 255, 60], [128, 128, 128], [10, 10, 10]] {
            let hues = hues(&cover(c, c));
            for dark in [true, false] {
                let at = |t: f64| flow_blobs(&Flow { t, hues }, dark, 1920.0, 1080.0);
                let (base, blobs) = at(0.0);
                let ls: Vec<f32> = blobs.iter().map(|b| lum(b.rgb)).chain([lum(base)]).collect();
                let (lo, hi) = (ls.iter().copied().fold(1.0, f32::min), ls.iter().copied().fold(0.0, f32::max));
                // 白字（黑字）對最不利的那團
                let ratio = if dark { 1.05 / (hi + 0.05) } else { (lo + 0.05) / 0.05 };
                assert!(ratio >= 7.0, "{c:?} 深色={dark} 對比只有 {ratio}");
                assert!((hi + 0.05) / (lo + 0.05) > 1.5, "{c:?} 深色={dark} 亮團與暗團分不出來");
                // 四秒內至少有一團走了畫面寬的一成以上
                let far = at(4.0).1.iter().zip(&blobs).map(|(a, b)| (a.x - b.x).hypot(a.y - b.y)).fold(0.0, f32::max);
                assert!(far > 192.0, "四秒只走了 {far}");
            }
        }
    }

    #[test]
    fn 流動背景的顏色從封面來() {
        assert!(hues(&cover([90, 90, 90], [200, 200, 200])).iter().all(|[a, b]| a.hypot(*b) < 0.01), "灰階不上色");
        // 紅與藍各半：兩個都要取到，而且差很開
        let h = hues(&cover([220, 30, 30], [30, 60, 220]));
        let ang = |i: usize| h[i][1].atan2(h[i][0]);
        let d = (ang(0) - ang(1) + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        assert!(d.abs() > 1.0, "{h:?}");
        assert_eq!(hues(&[]), HUES_NONE);
    }

    #[test]
    fn 替身飛往看得到的那張唱片() {
        let (fw, fh) = (1920.0, 1080.0);
        let l = crate::ui::now(fw, fh);
        let big = crate::ui::art_big(fw, fh, true, false);
        assert_eq!(art_seen(&l, fh, big, 0.0, 1.0, 0.0), l.art); // 左欄還在
        assert_eq!(art_seen(&l, fh, big, 0.0, 0.0, 1.0), big.unwrap()); // 收起來了
        let corner = art_seen(&l, fh, None, 0.0, 0.0, 1.0);
        assert!(corner.w < l.art.w); // 沒開放大：縮在左上角
        assert_eq!(art_seen(&l, fh, big, 1.0, 0.0, 1.0), corner); // PV 演出時也是
    }

    /// 從頭到尾只有一張唱片：左欄收起來、收著時開關 PV，都是連著飛到大位置，不跳
    #[test]
    fn 唱片連著飛到大位置() {
        for (vinyl, left) in [(true, false), (false, false), (true, true), (false, true)] {
            let (fw, fh) = (1920.0, 1080.0);
            let l = crate::ui::now(fw, fh);
            let big = crate::ui::art_big(fw, fh, vinyl, left).unwrap();
            let corner = art_seen(&l, fh, None, 0.0, 0.0, 1.0);
            // (起點, 進度 → 開關 PV 的 mix、控制列的 chrome、左欄收起的 fold)
            let pv = |e: f32| (1.0 - e, 0.0, 1.0);
            let fold = |e: f32| (0.0, 1.0 - e, e);
            // 開 PV 的途中動了滑鼠：控制列出來，唱片回左邊
            let both = |e: f32| (0.5 + 0.5 * e, e, 1.0 - e);
            let run = |f: &dyn Fn(f32) -> (f32, f32, f32)| -> Vec<crate::ui::Rect> {
                (0..=200).map(|i| f(i as f32 / 200.0)).map(|(m, c, d)| art_seen(&l, fh, Some(big), m, c, d)).collect()
            };
            for (name, path) in [("PV", run(&pv)), ("左欄", run(&fold)), ("一起", run(&both))] {
                for w in path.windows(2) {
                    let d = (w[1].cx() - w[0].cx()).hypot(w[1].cy() - w[0].cy());
                    assert!(d < 25.0 && (w[1].w - w[0].w).abs() < 25.0, "{name} 跳了 {d}");
                }
            }
            assert_eq!((run(&pv)[0], run(&pv)[200]), (corner, big));
            assert_eq!((run(&fold)[0], run(&fold)[200]), (l.art, big));
        }
    }

    #[test]
    fn 唱片經過時歌詞才淡_兩端照舊() {
        use super::pass_dim;
        assert_eq!((pass_dim(0.0), pass_dim(1.0)), (1.0, 1.0));
        assert!((pass_dim(0.4) - 0.3).abs() < 1e-6);
        assert!((0..100).all(|i| (pass_dim(i as f32 / 100.0) - pass_dim((i + 1) as f32 / 100.0)).abs() < 0.06));
    }

    fn w(t: i64, d: i64, s: &str) -> Word {
        Word { t, d, text: s.into() }
    }

    #[test]
    fn 逐字進度照位元組與時間() {
        // 「你好 嗎」：中文一字 3 位元組
        let ws = [w(0, 100, "你"), w(100, 100, "好 "), w(200, 200, "嗎")];
        let line = "你好 嗎";
        assert_eq!(ktv_progress(line, &ws, 0), Some(0.0));
        assert_eq!(ktv_progress(line, &ws, 50), Some(1.5));
        assert_eq!(ktv_progress(line, &ws, 150), Some(5.0)); // 「好 」是 4 位元組
        assert_eq!(ktv_progress(line, &ws, 300), Some(8.5));
        // 唱完了就交回整行畫
        assert_eq!(ktv_progress(line, &ws, 400), None);
    }

    #[test]
    fn 開頭空白不會讓進度歪掉() {
        // `text` 是 trim 過的，字串接起來多一個開頭空白
        let ws = [w(0, 100, " 你"), w(100, 100, "好")];
        assert_eq!(ktv_progress("你好", &ws, 100), Some(3.0));
    }
}
