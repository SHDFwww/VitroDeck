//! 大唱片換歌時的換片動作：唱臂抬起收回去 → 轉盤停 → 拿走舊的、放上新的 → 唱臂擺回來放下。
//!
//! 自然播完的話趁尾奏先收唱臂，換歌那一刻轉盤已經停好；手動切歌就從頭做一遍，前半段快一點。
//! 唱片換到誰、這段演到哪都在這裡；長相與唱臂的幾何在 `vinyl.rs`。
//!
//! 每一段都從唱臂**當下**的位置出發，所以途中又切歌、往回拉進度、暫停都接得上，不會跳。

use std::sync::Arc;

use crate::vinyl::{self, Air, Vinyl};

type Art = Arc<wgpu::TextureView>;

/// 收唱臂整段多久。抬起、橫移、放到架子上各在什麼時候
const EJECT_S: f32 = 2.0;
const LIFT_AT: f32 = 0.15;
const SWING: (f32, f32) = (0.55, 1.1); // 開始、多久
const DOWN_AT: f32 = 1.6;
/// 已經換歌了才開始收（手動切歌）的倍速
const EJECT_FAST: f32 = 1.3;

/// 舊的拿走多久、新的什麼時候進來、放上去多久
const OUT_S: f32 = 0.95;
const IN_AT: f32 = 0.7;
const IN_S: f32 = 1.3;
/// 新封面還沒下載好，最多等這麼久
const ART_WAIT_S: f32 = 2.5;

/// 唱臂擺回來：開始擺、擺多久、什麼時候放下、到底
const CUE: (f32, f32) = (0.3, 1.0);
const CUE_DOWN: f32 = 1.35;
const CUE_S: f32 = 1.8;

/// 唱片伸出來、退回去各多久
const EXT_S: f32 = 1.0;

/// 尾奏提早多久開始收（毫秒）：收完還留一點空檔
const LEAD_MS: i64 = 2600;
/// 唱到最後一刻的歌，至少留這麼久
const LEAD_MIN_MS: i64 = 900;
/// 太短的（音效、串場）不提早收
const SHORT_MS: i64 = 20_000;

/// 這首從哪個時間點（毫秒）開始收唱臂：最後 [`LEAD_MS`]，但要等歌詞唱完（`sung_end`）
pub fn outro_at(dur: i64, sung_end: Option<i64>) -> i64 {
    if dur < SHORT_MS {
        return i64::MAX;
    }
    (dur - LEAD_MS).max(sung_end.unwrap_or(0).min(dur - LEAD_MIN_MS))
}

/// 歌詞唱到什麼時候（毫秒，歌詞自己的時間）。只有逐句的話不知道最後一句多長，抓四秒
pub fn sung_end(l: &crate::lyrics::Lyrics) -> Option<i64> {
    let i = l.synced.iter().rposition(|x| !x.text.trim().is_empty())?;
    let last = &l.synced[i];
    let by_word = last.words.as_ref().and_then(|w| w.iter().map(|w| w.t + w.d).max());
    Some(by_word.or_else(|| l.synced.get(i + 1).map(|x| x.t)).unwrap_or(last.t + 4000))
}

/// 換完唱片之後左欄要不要繼續收著。歌詞還在找（`loading`）就先待在大唱片，不要放出左欄、
/// 找到了又收回去；確定沒有歌詞才放出來。`kept` 是上一幀的結果，`same` 是這一幀沒有換歌
pub fn stay(kept: bool, same: bool, changing: bool, loading: bool, has_text: bool) -> bool {
    changing || (kept && same && (loading || has_text))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    /// 平常：唱盤照進度走
    Idle,
    /// 收唱臂、停轉盤
    Eject,
    /// 收好了，等下一首
    Wait,
    /// 換唱片
    Change,
    /// 唱臂擺回來放下、轉盤起轉
    Cue,
    /// 已經在播了，只剩唱片退回原位
    Back,
}

/// 這一幀的狀況
pub struct Input<'a> {
    pub dt: f32,
    /// 正在播哪首，空的是不知道（換歌之間偶爾會有一瞬間）
    pub id: &'a str,
    pub art: &'a Art,
    /// 封面到了沒
    pub art_ready: bool,
    pub playing: bool,
    pub pos: i64,
    /// 尾奏從哪裡開始收（[`outro_at`]）
    pub outro: i64,
    /// 播到幾成
    pub frac: f32,
    pub rpm: f32,
    /// 現在可不可以開始換片：設定開著、停在歌詞頁、大唱片已經就位
    pub ok: bool,
}

pub struct Changer {
    stage: Stage,
    /// 這一段過了幾秒
    t: f32,
    /// 新唱片進來過了幾秒
    t_in: f32,
    /// 等封面等了多久
    waited: f32,
    /// 這一段開始時唱臂在哪
    arm0: f32,
    /// 轉盤上（或正要放上去）的是哪首、哪張封面
    on: Option<(String, Art)>,
    /// 正要拿走的那張，與它的角度
    old: Option<(Art, f32)>,
    /// 這一趟途中換過歌了
    fresh: bool,
    /// 這首的尾奏已經收過一次，不要重來
    done: bool,
    /// 唱片伸出來多少，0..1，等速；畫的時候套曲線
    ext: f32,
}

impl Default for Changer {
    fn default() -> Self {
        Self {
            stage: Stage::Idle, t: 0.0, t_in: 0.0, waited: 0.0, arm0: 0.0, on: None, old: None,
            fresh: false, done: false, ext: 0.0,
        }
    }
}

/// 兩頭都很平的曲線：起步與停下都沒有頓點
fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn seg(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0.0, 1.0)
}

/// 舊唱片拿走到 `p`（0..1）時的姿勢：先從外側提起來，離開軸心了才往外拿
fn out_pose(p: f32) -> Air {
    let m = seg(p, 0.2, 1.0).powf(2.1);
    let lean = smooth(seg(p, 0.0, 0.45));
    Air {
        away: m,
        dy: -15.0 * m,
        up: smooth(seg(p, 0.0, 0.5)),
        tilt: [-0.40 * lean, 0.13 * lean],
        rot: -26.0 * m,
    }
}

/// 新唱片放上來到 `p`（0..1）時的姿勢：滑到軸心正上方、放平、對準了才輕輕放下
fn in_pose(p: f32) -> Air {
    let a = (1.0 - seg(p, 0.0, 0.74)).powi(3);
    let lean = 1.0 - smooth(seg(p, 0.25, 0.80));
    let hover = 1.0 - 0.62 * smooth(seg(p, 0.15, 0.74));
    let drop = seg(p, 0.76, 1.0);
    Air {
        away: a,
        dy: 13.0 * a,
        up: hover * (1.0 - drop * drop * (3.0 - 2.0 * drop)),
        tilt: [-0.36 * lean, -0.12 * lean],
        rot: 30.0 * a,
    }
}

impl Changer {
    /// 正在換（含唱片退回原位的那一段）
    pub fn active(&self) -> bool {
        self.stage != Stage::Idle
    }

    /// 轉盤上那張不是 `id` 這首
    pub fn on_other(&self, id: &str) -> bool {
        self.on.as_ref().is_some_and(|(on, _)| on != id)
    }

    /// 新歌已經開始播了，唱片還沒換好：左欄沒出來，曲名要另外寫。
    /// 唱片退回去的途中就先收，整段結束時才剛好淡完
    pub fn announcing(&self) -> bool {
        self.active() && self.fresh && !(self.stage == Stage::Back && self.ext < 0.65)
    }

    /// 唱片伸出來多少（0..1）
    pub fn ext(&self) -> f32 {
        smooth(self.ext)
    }

    /// 轉盤上那張的封面。沒在換就是 `None`，照平常畫現在播的那張
    pub fn label(&self) -> Option<&Art> {
        self.on.as_ref().filter(|_| self.active()).map(|(_, a)| a)
    }

    /// 唱片離開轉盤了：舊的、新的各在哪
    pub fn change(&self, travel: f32) -> Option<vinyl::Change<'_>> {
        if self.stage != Stage::Change {
            return None;
        }
        Some(vinyl::Change {
            old: self.old.as_ref().filter(|_| self.t < OUT_S).map(|(a, rot)| {
                let p = out_pose(self.t / OUT_S);
                // 標籤本來就轉到某個角度，手再多轉一點（`rot` 會照往哪邊拿換方向，先抵銷掉）
                (a, Air { rot: p.rot + rot * travel.signum(), ..p })
            }),
            new: (self.t_in > 0.0).then(|| in_pose(self.t_in / IN_S)),
            travel,
        })
    }

    fn go(&mut self, s: Stage, v: &Vinyl) {
        (self.stage, self.t, self.arm0) = (s, 0.0, v.arm);
    }

    /// 開始拿掉現在這張、換成正在播的那首
    fn begin_change(&mut self, i: &Input, v: &mut Vinyl) {
        self.old = self.on.take().map(|(_, a)| (a, v.angle));
        self.on = Some((i.id.to_string(), i.art.clone()));
        // 新的那張擺正了放上去
        v.angle = 0.0;
        (self.t_in, self.waited, self.done) = (0.0, 0.0, false);
        self.go(Stage::Change, v);
    }

    /// 推進一幀，唱盤也在這裡推進
    pub fn step(&mut self, v: &mut Vinyl, i: &Input) {
        let dt = i.dt.clamp(0.0, 0.1);
        let has = !i.id.is_empty();
        let same = self.on.as_ref().is_some_and(|(id, _)| id == i.id);
        let changed = has && self.on.is_some() && !same;
        // 封面可能晚一點才到、或換成比較大張的
        if let Some((_, a)) = self.on.as_mut().filter(|_| same) {
            a.clone_from(i.art);
        }
        let rewound = same && i.playing && i.pos < i.outro.saturating_sub(800);
        if rewound {
            self.done = false;
        }
        let out = matches!(self.stage, Stage::Eject | Stage::Wait | Stage::Change) || (self.stage == Stage::Cue && self.t < CUE_DOWN);
        self.ext = (self.ext + if out { dt } else { -dt } / EXT_S).clamp(0.0, 1.0);
        self.t += dt;
        self.fresh |= changed && self.active();

        match self.stage {
            Stage::Idle | Stage::Back => {
                let outro = same && i.playing && !self.done && i.pos >= i.outro;
                if i.ok && (changed || outro) {
                    self.done = true;
                    self.fresh = changed;
                    self.go(Stage::Eject, v);
                    return;
                }
                if has && !same {
                    self.on = Some((i.id.to_string(), i.art.clone()));
                    self.done = false;
                }
                v.step(dt, has, i.playing, i.frac, i.rpm);
                if self.stage == Stage::Back && self.ext <= 0.0 {
                    self.stage = Stage::Idle;
                    self.fresh = false;
                }
            }
            Stage::Eject => {
                if changed {
                    self.t += dt * (EJECT_FAST - 1.0);
                } else if rewound {
                    return self.go(Stage::Cue, v);
                }
                let p = smooth(seg(self.t, SWING.0, SWING.0 + SWING.1));
                let arm = self.arm0 + (vinyl::arm_park() - self.arm0) * p;
                let w = if self.t < SWING.0 && i.playing { vinyl::deg_per_s(i.rpm) } else { 0.0 };
                v.guide(dt, arm, self.t > LIFT_AT && self.t < DOWN_AT, w);
                if self.t >= EJECT_S {
                    self.go(Stage::Wait, v);
                }
            }
            Stage::Wait => {
                v.guide(dt, vinyl::arm_park(), false, 0.0);
                if changed {
                    self.begin_change(i, v);
                } else if rewound || (i.playing && self.t > 5.0) {
                    // 單曲重複、往回拉，或歌比標的長度長：同一張再放一次
                    self.go(Stage::Cue, v);
                } else if !i.playing && self.t > 1.5 {
                    // 清單播完了
                    self.go(Stage::Back, v);
                }
            }
            Stage::Change => {
                v.guide(dt, vinyl::arm_park(), false, 0.0);
                if self.t >= IN_AT {
                    if changed && self.t_in <= 0.0 {
                        // 新的還沒拿進來就又切歌了：直接拿那一張
                        self.on = Some((i.id.to_string(), i.art.clone()));
                        self.waited = 0.0;
                    }
                    self.waited += dt;
                    if self.t_in > 0.0 || i.art_ready || self.waited > ART_WAIT_S {
                        self.t_in += dt;
                    }
                }
                if self.t_in >= IN_S && self.t >= OUT_S {
                    if changed {
                        self.begin_change(i, v);
                    } else {
                        self.old = None;
                        self.go(Stage::Cue, v);
                    }
                }
            }
            Stage::Cue => {
                if changed {
                    return self.go(Stage::Eject, v);
                }
                let p = smooth(seg(self.t, CUE.0, CUE.0 + CUE.1));
                let arm = self.arm0 + (vinyl::arm_at(i.frac) - self.arm0) * p;
                let w = if i.playing { vinyl::deg_per_s(i.rpm) } else { 0.0 };
                v.guide(dt, arm, self.t < CUE_DOWN || !i.playing, w);
                // 暫停著就停在溝紋上方，跟平常暫停一樣
                if self.t >= if i.playing { CUE_S } else { CUE_DOWN } {
                    if i.playing {
                        v.engage();
                    }
                    self.go(Stage::Back, v);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 換完唱片時歌詞還沒到：待在大唱片等；到了接著收，確定沒有才放左欄出來
    #[test]
    fn stays_big_while_lyrics_are_loading() {
        let kept = stay(false, false, true, true, false);
        assert!(kept, "正在換");
        let kept = stay(kept, true, false, true, false);
        assert!(kept, "換完了，還在找歌詞");
        assert!(stay(kept, true, false, false, true), "歌詞到了");
        assert!(!stay(kept, true, false, false, false), "確定沒有歌詞");
        assert!(!stay(kept, false, false, true, false), "又換歌而且沒有換唱片：照舊放出來看是哪首");
        assert!(!stay(false, true, false, true, false), "左欄本來就在外面的不要收");
    }

    const DT: f32 = 1.0 / 60.0;
    const DUR: i64 = 200_000;

    /// 不必真的有顯示卡：狀態機只搬 `Arc`，材質隨便一張就好
    fn arts() -> Option<[Art; 3]> {
        let gpu = crate::gfx::Gpu::headless().ok()?;
        Some([0u8, 1, 2].map(|c| crate::gfx::upload_rgba(&gpu, 1, 1, &[c, c, c, 255], "t")))
    }

    struct Rig {
        c: Changer,
        v: Vinyl,
        art: [Art; 3],
        song: usize,
        pos: f32,
        playing: bool,
        ready: bool,
        /// 每一幀唱臂動了幾度、伸出多少變了多少，最大值
        jump: (f32, f32),
    }

    impl Rig {
        fn new() -> Option<Self> {
            let mut r = Self {
                c: Changer::default(), v: Vinyl::default(), art: arts()?, song: 0, pos: 60_000.0,
                playing: true, ready: true, jump: (0.0, 0.0),
            };
            r.run(6.0);
            r.jump = (0.0, 0.0);
            Some(r)
        }
        fn run(&mut self, secs: f32) {
            for _ in 0..(secs / DT) as i32 {
                if self.playing {
                    self.pos = (self.pos + DT * 1000.0).min(DUR as f32);
                }
                let id = ["a", "b", "c"][self.song];
                let (arm, ext) = (self.v.arm, self.c.ext());
                self.c.step(&mut self.v, &Input {
                    dt: DT, id, art: &self.art[self.song], art_ready: self.ready, playing: self.playing, pos: self.pos as i64,
                    outro: outro_at(DUR, None), frac: self.pos / DUR as f32, rpm: 3.0, ok: true,
                });
                self.jump.0 = self.jump.0.max((self.v.arm - arm).abs());
                self.jump.1 = self.jump.1.max((self.c.ext() - ext).abs());
            }
        }
        fn play(&mut self, song: usize) {
            (self.song, self.pos) = (song, 0.0);
        }
        fn settled(&self) -> bool {
            !self.c.active() && self.c.ext() == 0.0 && self.c.on.as_ref().unwrap().0 == ["a", "b", "c"][self.song]
                && self.v.lift < 0.05 && (self.v.arm - vinyl::arm_at(self.pos / DUR as f32)).abs() < 0.1
        }
    }

    #[test]
    fn 自然播完先收唱臂_換歌後放上新的那張() {
        let Some(mut r) = Rig::new() else { return };
        r.pos = (DUR - LEAD_MS - 100) as f32;
        r.run(0.05);
        assert!(!r.c.active(), "還沒到尾奏");
        r.run(2.5);
        assert_eq!(r.c.stage, Stage::Wait);
        assert!((r.v.arm - vinyl::arm_park()).abs() < 0.01 && r.v.lift < 0.1, "唱臂要在架子上");
        assert_eq!(r.c.ext(), 1.0);
        assert!(!r.c.announcing(), "還沒換歌，不寫下一首的曲名");
        r.play(1);
        r.run(0.1);
        assert!(r.c.announcing() && r.c.change(-1.0).is_some());
        // 換歌後不到四秒就開始播，只切到一點前奏
        r.run(3.8);
        assert!(r.v.lift < 0.1 && r.c.stage == Stage::Back, "{:?}", r.c.stage);
        r.run(1.5);
        assert!(r.settled());
        assert!(r.jump.0 < 1.5 && r.jump.1 < 0.05, "動作不能跳：{:?}", r.jump);
    }

    #[test]
    fn 手動切歌與途中再切都接得上() {
        for gap in [0.3f32, 1.0, 1.8, 2.2, 2.6, 3.2, 3.9, 4.6, 5.4, 6.2] {
            let Some(mut r) = Rig::new() else { return };
            r.play(1);
            r.run(gap);
            r.play(2);
            r.run(12.0);
            assert!(r.settled(), "隔 {gap} 秒再切：{:?}", r.c.stage);
            assert!(r.jump.0 < 1.5 && r.jump.1 < 0.05, "隔 {gap} 秒：{:?}", r.jump);
        }
    }

    #[test]
    fn 單曲重複放回同一張_清單播完就退回去() {
        let Some(mut r) = Rig::new() else { return };
        r.pos = (DUR - LEAD_MS) as f32;
        r.run(2.7);
        r.pos = 0.0;
        r.run(0.1);
        assert_eq!(r.c.stage, Stage::Cue);
        r.run(4.0);
        assert!(r.settled());

        r.pos = (DUR - LEAD_MS) as f32;
        r.run(2.6);
        r.playing = false;
        r.run(5.0);
        assert!(!r.c.active() && r.c.ext() == 0.0);
        // 停著不要一直重來
        r.run(5.0);
        assert!(!r.c.active());
    }

    #[test]
    fn 封面沒到就等一下_等太久照樣放() {
        let Some(mut r) = Rig::new() else { return };
        r.ready = false;
        r.play(1);
        r.run(3.5);
        assert!(r.c.stage == Stage::Change && r.c.t_in == 0.0, "還在等封面");
        r.run(7.0);
        assert!(r.settled());
    }

    #[test]
    fn 尾奏等唱完才收() {
        assert_eq!(outro_at(DUR, None), DUR - LEAD_MS);
        assert_eq!(outro_at(DUR, Some(100_000)), DUR - LEAD_MS);
        assert_eq!(outro_at(DUR, Some(DUR - 1500)), DUR - 1500);
        assert_eq!(outro_at(DUR, Some(DUR + 5000)), DUR - LEAD_MIN_MS);
        assert_eq!(outro_at(5000, None), i64::MAX);
    }

    #[test]
    fn 唱片的姿勢兩端接得上而且放下前已經對準軸心() {
        assert_eq!(out_pose(0.0), Air { rot: 0.0, dy: 0.0, ..Default::default() });
        assert!(out_pose(1.0).away == 1.0 && in_pose(0.0).away == 1.0);
        let end = in_pose(1.0);
        assert!(end.away == 0.0 && end.up == 0.0 && end.tilt[0].abs() < 1e-5 && end.rot == 0.0);
        for k in 0..=100 {
            let a = in_pose(k as f32 / 100.0);
            if a.up < 0.35 {
                assert!(a.away == 0.0 && a.tilt[0].abs() < 0.01, "還沒對準就放下");
            }
            let o = out_pose(k as f32 / 100.0);
            assert!(o.away < 0.01 || o.up > 0.3, "還卡著軸心就往外拿");
        }
    }
}
