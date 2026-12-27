//! 歌詞頁的黑膠唱盤 —— Python 版 `web/vinyl.js` 的移植。
//!
//! 唱片跟著播放轉，磁頭跟著進度由外圈走到內圈。磁頭角度照真實唱盤的
//! 幾何算，不是拿進度線性插角度：溝紋等距、唱盤等角速度，所以「唱針所在
//! 半徑」隨時間線性下降，再用餘弦定理把半徑換成以支點為軸的轉角。
//!
//! 換歌、跳進度、剛進頁面都不必各寫一套流程 —— 磁頭有最大角速度，
//! 目標一跳遠它就自己「抬起 → 擺過去 → 放下」；暫停就原地抬起，唱片慢慢停。
//!
//! 座標是封面那格的百分比（邊長 100），跟 Python 版 `style.css` 的
//! `#np-disc`、`#np-arm` 是同一組數字。磁頭的長相是這邊自己的（`arm.wgsl`），
//! 只有支點與唱針的位置跟 Python 版一樣。

use std::sync::Arc;

use crate::quad::{Quad, QuadRenderer};

// 唱片中心與半徑、磁頭支點。臂長取支點到軸心的距離，
// 唱針畫在 (90, 10 + L) = (90, 76.47)
const CX: f32 = 43.0;
const CY: f32 = 57.0;
const R: f32 = 43.0;
const PX: f32 = 90.0;
const PY: f32 = 10.0;

const R_OUTER: f32 = 0.95 * R; // 第一條溝
const R_INNER: f32 = 0.66 * R; // 最後一條溝，標籤（62%）外緣再往外一點
const REST: f32 = -2.0; // 休息位：唱針在唱片右側外面

// 大唱片（`Fx::big`）只露左半邊，右上角的支點在畫面外：換一支左右相反的，支點在唱片左上角的空位，
// 唱針落在左邊。縮小一點，不然臂管太粗、支點會碰到歌詞
const BIG_PX: f32 = CX - 34.7;
const BIG_PY: f32 = CY - 36.4;
const BIG_SCALE: f32 = 0.7;

const ARM_SPEED: f32 = 45.0; // 磁頭最大角速度，°/s
const LIFT_EPS: f32 = 0.5; // 離目標超過這麼多度就算在移動，要抬起
const SPIN_UP_S: f32 = 0.6; // 起轉約這麼久到速
const SPIN_DOWN_S: f32 = 1.5; // 停轉比較慢，唱盤有慣性
/// 抬起／放下的過渡。CSS 那邊是 0.28 秒的 transition
const LIFT_S: f32 = 0.28;

fn dist() -> f32 {
    (CX - PX).hypot(CY - PY)
}

/// 唱針落在半徑 `r` 時，磁頭要轉幾度。取往右外側那一支解。
pub fn arm_for(r: f32) -> f32 {
    let d = dist();
    let l = d;
    let c = (d * d + l * l - r * r) / (2.0 * d * l);
    let phi = c.clamp(-1.0, 1.0).acos().to_degrees();
    let base = (CY - PY).atan2(CX - PX).to_degrees(); // 支點指向軸心的方向
    base - phi - 90.0 // 圖上的磁頭朝 90°（正下方）
}

/// 磁頭在 `rot` 度時唱針離軸心多遠（[`arm_for`] 反過來）
fn radius_at(rot: f32) -> f32 {
    let d = dist();
    let phi = (CY - PY).atan2(CX - PX) - (rot + 90.0).to_radians();
    (2.0 * d * d * (1.0 - phi.cos())).max(0.0).sqrt()
}

/// 大唱片那支唱臂要轉幾度，唱針才落在半徑 `r`
fn big_arm_for(r: f32) -> f32 {
    let (dx, dy) = (CX - BIG_PX, CY - BIG_PY);
    let (d, l) = (dx.hypot(dy), dist() * BIG_SCALE);
    let c = (d * d + l * l - r * r) / (2.0 * d * l);
    dy.atan2(dx).to_degrees() + c.clamp(-1.0, 1.0).acos().to_degrees() - 90.0
}

pub struct Vinyl {
    /// 唱片轉角（°）與角速度（°/s）
    pub angle: f32,
    omega: f32,
    /// 磁頭轉角，0 = 圖上筆直朝下的姿勢
    pub arm: f32,
    /// 進頁面後唱針放下過沒；放下之前唱片不轉
    engaged: bool,
    lifted: bool,
    /// 抬起的程度 0..1，畫的時候用（`lifted` 是開關，這個是過渡）
    pub lift: f32,
}

impl Default for Vinyl {
    fn default() -> Self {
        Self { angle: 0.0, omega: 0.0, arm: REST, engaged: false, lifted: false, lift: 0.0 }
    }
}

impl Vinyl {
    /// 進歌詞頁：磁頭從休息位出發、唱片從靜止開始。唱片轉角留著，
    /// 跟 Python 版一樣（它只重設磁頭與速度）。
    pub fn enter(&mut self) {
        let angle = self.angle;
        *self = Self { angle, ..Default::default() };
    }

    /// 推進一幀。`frac` 是播放進度 0..1；`has` = 有歌（暫停也算）。
    pub fn step(&mut self, dt: f32, has: bool, playing: bool, frac: f32, rpm: f32) {
        // 視窗被蓋住回來那一幀的 dt 很大；夾住免得磁頭瞬移
        let dt = dt.clamp(0.0, 0.1);
        let playing = has && playing;
        let want = if has { arm_for(R_OUTER + (R_INNER - R_OUTER) * frac.clamp(0.0, 1.0)) } else { REST };

        let step = ARM_SPEED * dt;
        self.arm += (want - self.arm).clamp(-step, step);
        let moving = (want - self.arm).abs() > LIFT_EPS;
        let at_rest = !has && !moving;
        self.lifted = !at_rest && (!playing || moving);
        if !has {
            self.engaged = false;
        } else if playing && !self.lifted {
            self.engaged = true;
        }

        let w = if playing && self.engaged { rpm.clamp(1.0, 45.0) * 6.0 } else { 0.0 };
        let tau = (if w > self.omega { SPIN_UP_S } else { SPIN_DOWN_S }) / 3.0;
        self.omega += (w - self.omega) * (1.0 - (-dt / tau).exp());
        if self.omega.abs() < 0.01 && w == 0.0 {
            self.omega = 0.0;
        }
        self.angle = (self.angle + self.omega * dt) % 360.0;

        let goal = if self.lifted { 1.0 } else { 0.0 };
        self.lift += (goal - self.lift) * (1.0 - (-dt / (LIFT_S / 3.0)).exp());
    }

    /// 還在動嗎（唱片在轉、磁頭在擺、抬放還沒做完）。不動的話畫面可以不重畫。
    #[allow(dead_code)]
    pub fn busy(&self) -> bool {
        self.omega != 0.0 || self.lifted != (self.lift > 0.5) || (self.lift - self.lift.round()).abs() > 0.01
    }
}

fn rgb(hex: u32, a: f32) -> [f32; 4] {
    let c = |s: u32| ((hex >> s) & 0xff) as f32 / 255.0;
    [c(16), c(8), c(0), a]
}

/// 把封面那格的百分比座標換成像素，順便把磁頭的旋轉與抬起放大套上去。
struct Frame {
    x: f32,
    y: f32,
    /// 一個百分比單位是幾像素
    u: f32,
    /// 繞支點轉幾度（CSS 的 rotate：正值順時針，畫面 y 朝下）
    rot: f32,
    scale: f32,
    /// 支點在那格的哪裡（百分比）
    pivot: [f32; 2],
    /// 左右相反（−1）還是原樣（1）
    flip: f32,
}

impl Frame {
    fn map(&self, p: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.rot.to_radians().sin_cos();
        let (dx, dy) = ((p[0] - PX) * self.scale * self.flip, (p[1] - PY) * self.scale);
        let (rx, ry) = (dx * c - dy * s, dx * s + dy * c);
        [
            self.x + (self.pivot[0] + rx) * self.u,
            self.y + (self.pivot[1] + ry) * self.u,
        ]
    }

    /// 整支唱臂一個矩形，零件都在著色器裡（`arm.wgsl`）。影子跟本體同一份外形，畫在同一個矩形底下。
    fn quad(&self, off: [f32; 2], blur: f32, shade: f32) -> Quad {
        let k = self.u * self.scale;
        let [cx, cy] = self.map([PX, PY + ARM_BOX[2]]);
        let (w, h) = (ARM_BOX[0] * 2.0 * k, ARM_BOX[1] * 2.0 * k);
        Quad::new(cx - w * 0.5, cy - h * 0.5, w, h)
            .arm(k, self.flip, crate::theme::pick([0.0; 4], [1.0; 4])[0])
            .rotate(self.rot.to_radians())
            .shadow(off[0], off[1], blur, 0.0, [0.0, 0.0, 0.0, shade])
    }
}

/// 唱臂那個矩形：半寬、半高、中心在支點下方多少（單位是封面那格的百分比）。
/// 最後一個跟 `arm.wgsl` 的 ARM_MID 是同一個數字。
const ARM_BOX: [f32; 3] = [7.2, 39.6, 28.7];

/// 進場動畫（Python 版 `#now.v-in` 的 disc-grow 與磁頭淡入；離場的淡出）。
#[derive(Clone, Copy, Debug)]
pub struct Fx {
    /// 溝紋、軸心、反光：從 0.62 倍長到原大
    pub disc_scale: f32,
    pub disc_alpha: f32,
    pub arm_alpha: f32,
    /// 標籤（中央那張封面）。轉場的替身還在飛的時候不畫，落地才接手
    pub label: bool,
    /// 整張（含標籤與磁頭）的濃度
    pub alpha: f32,
    /// 只露左半邊的大唱片（`ui::art_big`）用左邊那支磁頭：0 是右上那支、1 是左邊那支。
    /// 中間（唱片正在兩個位置之間飛）前一支先淡掉、後一支才出來
    pub big: f32,
}

impl Default for Fx {
    fn default() -> Self {
        Self { disc_scale: 1.0, disc_alpha: 1.0, arm_alpha: 1.0, label: true, alpha: 1.0, big: 0.0 }
    }
}

/// 畫在封面那一格（`x`, `y`, 邊長 `s`）裡。
pub fn draw(quads: &mut QuadRenderer, v: &Vinyl, x: f32, y: f32, s: f32, art: &Arc<wgpu::TextureView>, fx: Fx) {
    let u = s / 100.0;
    let at = |cx: f32, cy: f32, d: f32| Quad::new(x + (cx - d * 0.5) * u, y + (cy - d * 0.5) * u, d * u, d * u)
        .radius(d * 0.5 * u);
    let ds = fx.disc_scale;

    // 唱片：溝紋與固定方向的反光都在著色器裡（kind 4）。溝紋是旋轉對稱的，
    // 所以這層不必轉 —— 看得出在轉的是中央那張封面
    // 陰影照 CSS 的 0 34px 90px（那邊的封面大約 400px 寬，所以 ×u/4）；
    // 這裡的 blur 是 smoothstep 的半寬，取 CSS 模糊半徑的一半
    quads.set_fx(fx.disc_alpha * fx.alpha, 0.0);
    quads.push(at(CX, CY, 2.0 * R * ds).vinyl().shadow(0.0, 8.5 * u, 11.0 * u, -u, [0.0, 0.0, 0.0, 0.75]));
    quads.set_fx(fx.alpha, 0.0);
    // 標籤 = 封面，唱片直徑的 62%
    if fx.label {
        quads.push_tex(
            at(CX, CY, 2.0 * R * 0.62).cover(1.0, 1.0).rotate(v.angle.to_radians())
                .border(0.6 * u / 4.0 + 1.0, [0.0, 0.0, 0.0, 0.5]),
            art,
        );
    }
    // 軸心（跟溝紋一起長出來）
    let sp = 2.0 * R * 0.032 * ds;
    quads.set_fx(fx.disc_alpha * fx.alpha, 0.0);
    quads.push(at(CX, CY, sp).color(rgb(0x7a7d85, 1.0)));
    quads.push(at(CX, CY, sp * 0.5).color(rgb(0x0b0b0e, 1.0)));

    // 磁頭。抬起時影子拉遠、變淡、變糊，本體微微放大
    let l = v.lift.clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| a + (b - a) * l;
    // 兩支的唱針在同一個半徑上，進度、換歌時擺動、暫停抬起都跟左欄那支一樣
    let side = (1.0 - fx.big * 2.5, v.arm, [PX, PY], 1.0, 1.0);
    let left = (1.0 - (1.0 - fx.big) * 2.5, big_arm_for(radius_at(v.arm)), [BIG_PX, BIG_PY], -1.0, BIG_SCALE);
    for (a, rot, pivot, flip, size) in [side, left] {
        if a <= 0.0 {
            continue;
        }
        quads.set_fx(fx.arm_alpha * fx.alpha * a, 0.0);
        let f = Frame { x, y, u, rot, scale: mix(1.0, 1.018) * size, pivot, flip };
        let su = u * size;
        quads.push(f.quad([mix(0.7, 2.2) * su, mix(1.1, 3.4) * su], mix(0.8, 1.5) * su, mix(0.6, 0.38)));
    }
    quads.set_fx(1.0, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 外圈到內圈是往唱片中心擺() {
        let a = arm_for(R_OUTER);
        let b = arm_for(R_INNER);
        // 磁頭在唱片右上方，往內圈走是往順時針（正值）轉
        assert!(b > a, "外圈 {a} 內圈 {b}");
        // 休息位在外圈的外面
        assert!(REST < a);
    }

    #[test]
    fn 唱針真的落在算出來的半徑上() {
        for r in [R_OUTER, R_INNER] {
            let f = Frame { x: 0.0, y: 0.0, u: 1.0, rot: arm_for(r), scale: 1.0, pivot: [PX, PY], flip: 1.0 };
            let tip = f.map([PX, PY + dist()]);
            let got = (tip[0] - CX).hypot(tip[1] - CY);
            assert!((got - r).abs() < 0.01, "要 {r} 得到 {got}");
        }
    }

    #[test]
    fn 大唱片的唱針跟左欄那支在同一個半徑而且落在露出來的左半邊() {
        let mut last = f32::MAX;
        for i in 0..=20 {
            let r = R_OUTER + (R_INNER - R_OUTER) * i as f32 / 20.0;
            assert!((radius_at(arm_for(r)) - r).abs() < 0.01);
            let f = Frame { x: 0.0, y: 0.0, u: 1.0, rot: big_arm_for(r), scale: BIG_SCALE, pivot: [BIG_PX, BIG_PY], flip: -1.0 };
            let tip = f.map([PX, PY + dist()]);
            assert!(((tip[0] - CX).hypot(tip[1] - CY) - r).abs() < 0.01, "半徑 {r} 對不上");
            assert!(tip[0] < CX && tip[0] > CX - R, "唱針要在看得到的左半邊");
            // 臂管不壓到中央的專輯
            let (a, b) = (f.map([PX, PY]), tip);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t = (((CX - a[0]) * dx + (CY - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            assert!((a[0] + dx * t - CX).hypot(a[1] + dy * t - CY) > R * 0.62, "臂管壓到專輯");
            assert!(r < last);
            last = r;
        }
        // 支點與配重整個在唱片外面
        assert!((BIG_PX - CX).hypot(BIG_PY - CY) > R + 6.0 * BIG_SCALE);
    }

    #[test]
    fn 暫停時唱片慢慢停而且磁頭抬起() {
        let mut v = Vinyl::default();
        // 播放 10 秒：磁頭到位、唱片到速
        for _ in 0..600 {
            v.step(1.0 / 60.0, true, true, 0.0, 3.0);
        }
        assert!(v.engaged && !v.lifted);
        assert!((v.omega - 18.0).abs() < 0.1, "{}", v.omega);
        v.step(1.0 / 60.0, true, false, 0.0, 3.0);
        assert!(v.lifted);
        assert!(v.omega > 10.0, "停轉要有慣性，不是一下就停");
        for _ in 0..600 {
            v.step(1.0 / 60.0, true, false, 0.0, 3.0);
        }
        assert_eq!(v.omega, 0.0);
    }
}
