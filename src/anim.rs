//! 動畫的小工具：CSS 的 `cubic-bezier()`、延遲＋時長換成 0..1 的進度、補間。
//!
//! Python 版的動畫全是 CSS 與 Web Animations，曲線都寫成 `cubic-bezier(a,b,c,d)`。
//! 這裡照同一組數字算，兩邊的手感才對得起來。

use std::time::Instant;

/// CSS 的 `cubic-bezier(x1, y1, x2, y2)`。
#[derive(Clone, Copy, Debug)]
pub struct Ease(pub f32, pub f32, pub f32, pub f32);

/// `ease`
pub const EASE: Ease = Ease(0.25, 0.1, 0.25, 1.0);
/// `ease-in`
pub const EASE_IN: Ease = Ease(0.42, 0.0, 1.0, 1.0);
/// 視圖轉場的替身（app.js 的 `EASE`）
pub const VIEW: Ease = Ease(0.45, 0.02, 0.2, 1.0);
/// 浮上來、長出來（rise-in、disc-grow、swapFlow 進場）
pub const OUT: Ease = Ease(0.16, 0.84, 0.44, 1.0);
/// 歌詞捲動、KTV 換句、幽靈換圖
pub const SOFT: Ease = Ease(0.22, 0.61, 0.36, 1.0);
/// Material 的標準曲線（播放列收下去）
pub const STD: Ease = Ease(0.4, 0.0, 0.2, 1.0);
/// 會超過一點再回來的「液態」回彈（glass-in）
pub const SPRING: Ease = Ease(0.32, 1.18, 0.44, 1.0);
/// 選單從按鈕長出來：起步不衝，看得到長的過程，最後才微微回彈
pub const GROW: Ease = Ease(0.4, 0.3, 0.3, 1.1);

impl Ease {
    /// `t` 是時間進度 0..1，回傳曲線上的值（回彈曲線會短暫超過 1）。
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 || t == 1.0 {
            return t;
        }
        let Ease(x1, y1, x2, y2) = self;
        let bez = |a: f32, b: f32, s: f32| {
            let u = 1.0 - s;
            3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
        };
        // 先用牛頓法從 x 反解參數 s，收不了再二分
        let mut s = t;
        for _ in 0..8 {
            let x = bez(x1, x2, s) - t;
            let u = 1.0 - s;
            let dx = 3.0 * u * u * x1 + 6.0 * u * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2);
            if x.abs() < 1e-5 {
                return bez(y1, y2, s);
            }
            if dx.abs() < 1e-6 {
                break;
            }
            s = (s - x / dx).clamp(0.0, 1.0);
        }
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..30 {
            s = (lo + hi) * 0.5;
            if bez(x1, x2, s) < t {
                lo = s;
            } else {
                hi = s;
            }
        }
        bez(y1, y2, s)
    }
}

/// `animation: X dur ease delay both` 在經過 `t` 秒時的進度（0..1，還沒開始是 0、結束後是 1）。
pub fn phase(t: f32, delay: f32, dur: f32) -> f32 {
    if dur <= 0.0 {
        return if t >= delay { 1.0 } else { 0.0 };
    }
    ((t - delay) / dur).clamp(0.0, 1.0)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 封面流自己滑回去的那一趟：慢慢起步、中段快、超過目標一點點，再慢慢收回來。
///
/// 超過的量以「張」為上限而不是跟距離成比例，隔幾百張也只多滑不到半張，中央那張不會換人。
/// 記的是離目標還有多遠，途中清單增減、目標跟著平移時不會跳
#[derive(Clone, Copy, Debug)]
pub struct Glide {
    /// 出發時離目標多遠（張，帶正負）
    off: f32,
    t: f32,
}

impl Glide {
    /// 最多超過幾張。要小於 0.5，不然中央會短暫變成隔壁那張
    const OVER: f32 = 0.32;
    /// 到了之後花多久收回來
    const SETTLE_S: f32 = 0.6;

    pub fn new(from: f32, to: f32) -> Self {
        Self { off: from - to, t: 0.0 }
    }

    /// 主要那段滑多久：越遠越久，但不會久到像在等它
    fn travel_s(&self) -> f32 {
        (0.8 + 0.13 * self.off.abs().ln_1p()).min(1.4)
    }

    /// 走 `dt` 秒，回傳現在離目標多遠；到了就是 `None`
    pub fn step(&mut self, dt: f32) -> Option<f32> {
        self.t += dt;
        let (travel, d) = (self.travel_s(), self.off.abs());
        let end = travel + Self::SETTLE_S;
        if d == 0.0 || self.t >= end {
            return None;
        }
        // 兩頭都平的曲線，把時間往前擠：加速短、減速長
        let w = 1.0 - (1.0 - phase(self.t, 0.0, travel)).powf(1.6);
        let left = d * (1.0 - w * w * (3.0 - 2.0 * w));
        // 超過的那一下疊在減速段上，才不會先停住再倒退。x²(1-x)³ 的最高點在 0.4，值是 0.03456
        let start = travel * 0.45;
        let x = phase(self.t, start, end - start);
        let over = Self::OVER * (1.0 - (-d / 1.5).exp()) * x * x * (1.0 - x).powi(3) / 0.03456;
        Some(self.off.signum() * (left - over))
    }
}

/// 從目前的值補到新目標，花固定時間、走指定曲線。中途換目標就從**當下的值**重新出發，
/// 跟 CSS transition 被打斷時的行為一樣，不會跳。
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    dur: f32,
    ease: Ease,
}

impl Tween {
    pub fn new(v: f32, dur: f32, ease: Ease) -> Self {
        Self { from: v, to: v, start: Instant::now(), dur, ease }
    }

    pub fn value(&self) -> f32 {
        let t = self.start.elapsed().as_secs_f32();
        lerp(self.from, self.to, self.ease.at(phase(t, 0.0, self.dur)))
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    pub fn set(&mut self, to: f32) {
        if to == self.to {
            return;
        }
        self.from = self.value();
        self.to = to;
        self.start = Instant::now();
    }

    /// 同 `set`，但換目標時順便換時長與曲線（例如打開慢、有回彈，收回去快、沒有回彈）
    pub fn set_eased(&mut self, to: f32, dur: f32, ease: Ease) {
        if to != self.to {
            self.set(to);
            self.dur = dur;
            self.ease = ease;
        }
    }

    /// 直接跳到 `v`，不補間
    pub fn jump(&mut self, v: f32) {
        self.from = v;
        self.to = v;
    }

    #[allow(dead_code)]
    pub fn moving(&self) -> bool {
        self.start.elapsed().as_secs_f32() < self.dur && self.from != self.to
    }
}

/// CSS 的 `glass-in`：0% 透明、縮 0.93 → 62% 不透明、1.018 → 100% 原大，每段各自套回彈曲線。
/// 回傳 (縮放, 透明度)。
pub fn glass_in(t: f32) -> (f32, f32) {
    let p = t / 0.42;
    if p >= 1.0 {
        return (1.0, 1.0);
    }
    if p < 0.62 {
        let k = SPRING.at(p / 0.62);
        (lerp(0.93, 1.018, k), k.clamp(0.0, 1.0))
    } else {
        (lerp(1.018, 1.0, SPRING.at((p - 0.62) / 0.38)), 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 曲線端點與單調() {
        for e in [EASE, EASE_IN, VIEW, OUT, SOFT, STD] {
            assert_eq!(e.at(0.0), 0.0);
            assert_eq!(e.at(1.0), 1.0);
            let mut last = 0.0;
            for i in 1..100 {
                let v = e.at(i as f32 / 100.0);
                assert!(v >= last - 1e-4, "{e:?} 在 {i} 倒退");
                last = v;
            }
        }
    }

    #[test]
    fn 封面流滑回去_慢起步_只超過一點點_再慢慢收回() {
        const DT: f32 = 1.0 / 180.0;
        for (from, to) in [(1.0, 0.0), (0.0, 1.0), (4.0, 9.0), (0.0, 40.0), (400.0, 3.0)] {
            let mut g = Glide::new(from, to);
            let (mut path, mut left) = (vec![(from - to).abs()], Some(0.0));
            while left.is_some() {
                left = g.step(DT);
                // 一律換成「離目標還有多遠」，負的就是超過
                path.push(left.unwrap_or(0.0) * (from - to).signum());
            }
            let secs = path.len() as f32 * DT;
            assert!((1.4..=2.05).contains(&secs), "{from}→{to} 花了 {secs} 秒");
            let step: Vec<f32> = path.windows(2).map(|w| w[0] - w[1]).collect();
            let top = step.iter().copied().fold(0.0, f32::max);
            assert!(step[0] < top * 0.1, "{from}→{to} 一起步就衝");
            let low = path.iter().copied().fold(0.0, f32::min);
            assert!((-0.4..-0.1).contains(&low), "{from}→{to} 超過 {low}");
            // 只掉頭一次，收回來比滑過去慢，最後輕輕停住
            let turns = step.windows(2).filter(|w| w[0] > 0.0 && w[1] < 0.0).count();
            assert_eq!(turns, 1, "{from}→{to}");
            assert!(step.windows(2).all(|w| w[0] >= 0.0 || w[1] <= 1e-4), "{from}→{to} 來回晃");
            assert!(-step.iter().copied().fold(0.0, f32::min) < top * 0.6, "{from}→{to} 收得太急");
            assert!(step.last().unwrap().abs() < 0.001, "{from}→{to} 最後一格是跳過去的");
        }
        assert!(Glide::new(3.0, 3.0).step(DT).is_none());
    }

    #[test]
    fn 對照瀏覽器的數值() {
        // 線性 bezier 就是恆等
        let lin = Ease(0.0, 0.0, 1.0, 1.0);
        assert!((lin.at(0.3) - 0.3).abs() < 1e-3);
        // ease 在 0.5 約 0.8024（Chrome 的實作值）
        assert!((EASE.at(0.5) - 0.8024).abs() < 2e-3, "{}", EASE.at(0.5));
        // 回彈曲線中段要超過 1
        assert!((0..100).any(|i| SPRING.at(i as f32 / 100.0) > 1.0));
    }

    #[test]
    fn 延遲與時長() {
        assert_eq!(phase(0.05, 0.1, 0.2), 0.0);
        assert!((phase(0.2, 0.1, 0.2) - 0.5).abs() < 1e-6);
        assert_eq!(phase(1.0, 0.1, 0.2), 1.0);
    }
}
