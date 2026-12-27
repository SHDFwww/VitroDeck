// 唱臂（quad.wgsl 的形狀 7）。跟 quad.wgsl 接成同一份編譯，見 `quad.rs`。
//
// 整支是一個矩形，零件在這裡逐像素疊：每個零件有自己的法線與材質，打同一盞固定在
// 左上方的燈，所以唱臂在擺的時候反光會跟著流動，放多大都不會糊。
//
// 座標：支點是原點、+y 指向唱頭，單位是封面那格的百分比。`vinyl.rs` 的唱針在 (0, 66.47)。
// 唱頭往軸心那側偏 16°：照 `vinyl.rs` 的幾何，唱針在內外圈之間時溝紋的切線跟唱臂差 10～20°，
// 取中間值，唱頭看起來就一直順著溝紋。

const ARM_MID: f32 = 28.7;         // 矩形中心在支點下方多少（`vinyl.rs` 的 ARM_BOX 要一致）
const ARM_TIP: f32 = 66.47;

// 臂管是 S 形：直線 → 往外彎 18° → 短直線 → 往內彎到 −16°，接到唱頭後端
const BEND_D: vec2<f32> = vec2<f32>(0.30902, 0.95106);     // 中段的方向 (sin18, cos18)
const HEAD_D: vec2<f32> = vec2<f32>(-0.27564, 0.96126);    // 唱頭的方向
const HEAD_N: vec2<f32> = vec2<f32>(0.96126, 0.27564);     // 唱頭的外側
const BEND_R1: f32 = 34.0;
const BEND_R2: f32 = 24.0;
const BEND_Y: f32 = 26.453;                                // 開始彎的地方
const BEND_P1: vec2<f32> = vec2<f32>(1.6640, 36.9596);     // 第一段弧的終點
const BEND_P2: vec2<f32> = vec2<f32>(3.0077, 41.0951);     // 第二段弧的起點
const BEND_C2: vec2<f32> = vec2<f32>(-19.8177, 48.5116);   // 第二段弧的圓心
const TUBE_R: f32 = 0.92;

/// 圓角矩形的距離與往外的方向（倒角的法線要用）
fn arm_box(p: vec2<f32>, b: vec2<f32>, r: f32) -> vec3<f32> {
    let w = abs(p) - b + vec2<f32>(r);
    let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    let m = max(w.x, w.y);
    if (m > 0.0) {
        let q = max(w, vec2<f32>(0.0));
        let l = max(length(q), 1e-5);
        return vec3<f32>(l - r, s * q / l);
    }
    return vec3<f32>(m - r, s * select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), w.x > w.y));
}

fn arm_disc(p: vec2<f32>, r: f32) -> vec3<f32> {
    let l = max(length(p), 1e-5);
    return vec3<f32>(l - r, p / l);
}

fn arm_seg(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> vec3<f32> {
    let e = b - a;
    let v = p - a - e * clamp(dot(p - a, e) / dot(e, e), 0.0, 1.0);
    let l = max(length(v), 1e-5);
    return vec3<f32>(l, v / l);
}

/// 臂管中線：x 是往外側偏多少（有正負），yz 是外側的方向
fn arm_tube(p: vec2<f32>) -> vec3<f32> {
    if (p.y < BEND_Y) {
        return vec3<f32>(p.x, 1.0, 0.0);
    }
    if (dot(p - BEND_P1, BEND_D) < 0.0) {
        let v = vec2<f32>(BEND_R1, BEND_Y) - p;
        let l = length(v);
        return vec3<f32>(BEND_R1 - l, v / l);
    }
    if (dot(p - BEND_P2, BEND_D) < 0.0) {
        let n = vec2<f32>(BEND_D.y, -BEND_D.x);
        return vec3<f32>(dot(p - BEND_P2, n), n);
    }
    let v = p - BEND_C2;
    let l = length(v);
    return vec3<f32>(l - BEND_R2, v / l);
}

/// 距離 → 覆蓋率，邊緣剛好一個實體像素
fn arm_cov(d: f32, px: f32) -> f32 {
    return clamp(0.5 - d / px, 0.0, 1.0);
}

fn arm_over(a: vec4<f32>, rgb: vec3<f32>, c: f32) -> vec4<f32> {
    return vec4<f32>(rgb * c, c) + a * (1.0 - c);
}

/// 上面的零件壓在下面零件上的暗邊（只壓暗已經畫好的，不會長到外面）
fn arm_occ(a: vec4<f32>, d: f32, w: f32, k: f32) -> vec4<f32> {
    return vec4<f32>(a.rgb * (1.0 - k * (1.0 - smoothstep(-w, w, d))), a.a);
}

struct ArmLight {
    flip: f32,
    cs: f32,
    sn: f32,
    bright: f32,    // 金屬調亮多少（0..1）：淺色模式的背景亮，照深色那樣畫會顯得沉
};

/// 唱臂座標的方向 → 畫面上的方向（燈是固定在畫面上的）
fn arm_dir(l: ArmLight, v: vec2<f32>) -> vec2<f32> {
    let x = v.x * l.flip;
    return vec2<f32>(x * l.cs - v.y * l.sn, x * l.sn + v.y * l.cs);
}

/// 倒角：離邊 `w` 以內往外傾，裡面是平的
fn arm_bevel(s: vec3<f32>, w: f32, tilt: f32) -> vec3<f32> {
    let t = 1.0 - clamp(-s.x / w, 0.0, 1.0);
    return normalize(vec3<f32>(s.yz * t * tilt, 1.0));
}

/// 圓柱：`t` 是離中線多少（−1..1），`n` 是外側的方向
fn arm_round(t: f32, n: vec2<f32>) -> vec3<f32> {
    let x = clamp(t, -0.995, 0.995);
    return vec3<f32>(n * x, sqrt(1.0 - x * x));
}

/// 鍍鉻與拋光鋁：反射一個假想的攝影棚（左上一片柔光箱、右下一條補光、地平線是暗的）
fn arm_metal(l: ArmLight, n: vec3<f32>, tint: vec3<f32>) -> vec3<f32> {
    let w = vec3<f32>(arm_dir(l, n.xy), n.z);
    let r = 2.0 * w.z * w - vec3<f32>(0.0, 0.0, 1.0);
    let key = dot(r, normalize(vec3<f32>(-0.55, -0.50, 0.67)));
    let fill = dot(r, normalize(vec3<f32>(0.80, 0.45, 0.10)));
    let v = 0.13
        + 0.42 * smoothstep(0.05, 0.75, key)
        + 0.62 * smoothstep(0.80, 0.97, key)
        + 0.30 * smoothstep(0.72, 0.95, fill);
    // 暗部提得多、亮部幾乎不動，圓柱的立體感還在
    return tint * mix(v, pow(v, 0.62) * 1.06, l.bright);
}

/// 消光的漆面與塑膠：漫射加一點寬的亮光
fn arm_matte(l: ArmLight, n: vec3<f32>, base: vec3<f32>, gloss: f32) -> vec3<f32> {
    let w = vec3<f32>(arm_dir(l, n.xy), n.z);
    let ld = normalize(vec3<f32>(-0.50, -0.55, 0.67));
    let hv = normalize(ld + vec3<f32>(0.0, 0.0, 1.0));
    let dif = 0.35 + 0.95 * max(dot(w, ld), 0.0);
    return base * dif + vec3<f32>(gloss * pow(max(dot(w, hv), 0.0), 18.0));
}

/// 支點那一端：底座、配重、軸承座
fn arm_pivot(p: vec2<f32>, l: ArmLight, px: f32, under: vec4<f32>) -> vec4<f32> {
    var a = vec4<f32>(0.0);
    let steel = vec3<f32>(0.90, 0.92, 0.96);
    let gun = vec3<f32>(0.40, 0.41, 0.45);

    // 底座固定在唱盤上，不跟唱臂轉：刻度與髮絲紋用畫面的方向算
    let bp = arm_dir(l, p);
    let base = arm_disc(p, 6.4);
    let rad = length(bp);
    let bd = bp / max(rad, 1e-4);
    let spun = pow(abs(dot(bd, vec2<f32>(0.53, 0.85))), 10.0) + 0.6 * pow(abs(dot(bd, vec2<f32>(-0.92, 0.39))), 16.0);
    var c = vec3<f32>(0.085, 0.087, 0.098) + vec3<f32>(0.115, 0.118, 0.128) * spun;
    // 刻度：上半圈一格一格，每五格一條長的
    let deg = atan2(bp.x, -bp.y) * 57.29578;
    let step5 = abs(fract(deg / 45.0 + 0.5) - 0.5) * 45.0;
    let step1 = abs(fract(deg / 9.0 + 0.5) - 0.5) * 9.0;
    let td = min(max(step1 * 0.01745 * rad - 0.05, abs(rad - 5.45) - 0.22), max(step5 * 0.01745 * rad - 0.07, abs(rad - 5.3) - 0.38));
    c = mix(c, vec3<f32>(0.62, 0.64, 0.68), 0.75 * arm_cov(td, max(px, 0.1)) * clamp(0.28 / px, 0.0, 1.0));
    c = mix(c, arm_metal(l, arm_bevel(base, 0.34, 1.3), gun * 1.25), smoothstep(-0.42, -0.30, base.x));
    a = arm_over(a, c, arm_cov(base.x, px));

    // 尾端的螺桿
    let rod = arm_box(p - vec2<f32>(0.0, -5.0), vec2<f32>(0.75, 5.1), 0.25);
    a = arm_over(a, arm_metal(l, arm_round(p.x / 0.75, vec2<f32>(1.0, 0.0)), steel), arm_cov(rod.x, px));

    // 配重：橫躺的圓柱，後段滾花、前端一圈有刻度的銀環
    let wp = p - vec2<f32>(0.0, -6.85);
    let wt = arm_box(wp, vec2<f32>(3.45, 2.55), 0.55);
    a = arm_occ(a, arm_box(wp - vec2<f32>(0.0, 0.5), vec2<f32>(3.45, 2.55), 0.55).x, 0.9, 0.6);
    let phi = asin(clamp(wp.x / 3.5, -0.99, 0.99));
    var wn = arm_round(wp.x / 3.5, vec2<f32>(1.0, 0.0));
    // 兩端收圓
    let cap = smoothstep(1.95, 2.55, abs(wp.y)) * sign(wp.y);
    wn = normalize(wn + vec3<f32>(0.0, cap * 0.35, 0.0));
    let fine = clamp(0.20 / px, 0.0, 1.0);
    let knurl = sin(phi * 34.0) * step(wp.y, 0.55) * step(-2.0, wp.y);
    c = arm_metal(l, normalize(wn + vec3<f32>(knurl * 0.30 * fine, 0.0, 0.0)), vec3<f32>(0.34, 0.35, 0.385));
    c = c * (1.0 - 0.22 * fine * (0.5 - 0.5 * knurl) * abs(knurl));
    let ring = arm_cov(abs(wp.y - 1.62) - 0.62, px);
    var rc = arm_metal(l, arm_round(wp.x / 3.5, vec2<f32>(1.0, 0.0)), steel * 0.92);
    let tick = abs(fract(phi * 4.0 + 0.5) - 0.5) / 4.0 * 3.5;
    rc = mix(rc, vec3<f32>(0.08), 0.85 * arm_cov(max(tick - 0.055, 1.45 - wp.y), max(px, 0.08)) * clamp(0.22 / px, 0.0, 1.0));
    c = mix(c, rc, ring);
    // 段與段之間的溝
    let gap = min(abs(wp.y - 0.78), abs(wp.y + 1.98)) - 0.09;
    c = c * (1.0 - 0.7 * arm_cov(gap, px));
    a = arm_over(a, c, arm_cov(wt.x, px));

    // 臂管（外面先算好的）從軸承座底下出來
    a = under + a * (1.0 - under.a);

    // 臂管根部的套筒
    let sp = p - vec2<f32>(0.0, 4.6);
    let sl = arm_box(sp, vec2<f32>(1.5, 2.6), 0.3);
    a = arm_occ(a, sl.x, 0.55, 0.5);
    c = arm_metal(l, arm_round(p.x / 1.55, vec2<f32>(1.0, 0.0)), gun * 1.15);
    c = mix(c, arm_metal(l, arm_round(p.x / 1.55, vec2<f32>(1.0, 0.0)), steel), arm_cov(abs(sp.y - 2.05) - 0.32, px));
    c = c * (1.0 - 0.65 * arm_cov(abs(sp.y - 1.6) - 0.08, px));
    a = arm_over(a, c, arm_cov(sl.x, px));

    // 軸承座：左右各一顆調整螺絲
    let yo = arm_box(p, vec2<f32>(4.15, 2.55), 1.0);
    a = arm_occ(a, arm_box(p - vec2<f32>(0.0, 0.25), vec2<f32>(4.15, 2.55), 1.0).x, 0.8, 0.65);
    c = arm_matte(l, arm_bevel(yo, 0.55, 1.1), vec3<f32>(0.205, 0.21, 0.232), 0.16);
    a = arm_over(a, c, arm_cov(yo.x, px));
    let sx = vec2<f32>(abs(p.x) - 3.1, p.y);
    let sc = arm_disc(sx, 0.62);
    a = arm_occ(a, sc.x, 0.25, 0.6);
    c = arm_metal(l, arm_bevel(vec3<f32>(sc.x, sc.y * sign(p.x), sc.z), 0.3, 0.9), steel * 0.85);
    // 一字槽，兩顆轉的角度不一樣
    let slot = select(abs(sx.x * 0.8 + sx.y * 0.6), abs(sx.x * 0.3 - sx.y * 0.954), p.x > 0.0) - 0.10;
    c = mix(c, vec3<f32>(0.05), 0.85 * arm_cov(slot, px));
    a = arm_over(a, c, arm_cov(sc.x, px));

    // 中央的軸蓋：車床紋，中間凹一顆
    let cp = arm_disc(p, 2.0);
    a = arm_occ(a, cp.x - 0.1, 0.5, 0.6);
    let cs = 0.40 + 0.42 * pow(abs(dot(bd, vec2<f32>(0.62, 0.78))), 5.0) + 0.20 * pow(abs(dot(bd, vec2<f32>(-0.78, 0.62))), 9.0);
    c = steel * (cs + 0.035 * sin(rad * 26.0) * clamp(0.12 / px, 0.0, 1.0));
    c = mix(c, arm_metal(l, arm_bevel(cp, 0.34, 1.2), steel), smoothstep(-0.40, -0.30, cp.x));
    let pit = arm_disc(p, 0.72);
    let inner = arm_bevel(vec3<f32>(pit.x, -pit.yz), 0.4, 1.4);
    c = mix(c, arm_metal(l, inner, gun), arm_cov(pit.x, px));
    return arm_over(a, c, arm_cov(cp.x, px));
}

/// 唱頭那一端：唱針、唱頭、頭殼、指撥、鎖環
fn arm_head(p: vec2<f32>, l: ArmLight, px: f32, under: vec4<f32>) -> vec4<f32> {
    // 唱頭自己的座標：唱針是原點，+y 往前、+x 往外側
    let v = p - vec2<f32>(0.0, ARM_TIP);
    let q = vec2<f32>(dot(v, HEAD_N), dot(v, HEAD_D));
    // 法線從唱頭座標轉回唱臂座標
    let hx = HEAD_N;
    let hy = HEAD_D;
    let steel = vec3<f32>(0.90, 0.92, 0.96);
    var a = under;
    var c: vec3<f32>;

    // 針桿與針尖
    let can = arm_seg(q, vec2<f32>(0.0, -1.2), vec2<f32>(0.0, 0.05));
    a = arm_over(a, arm_metal(l, arm_round(can.x / 0.2, hx * can.y + hy * can.z), steel), arm_cov(can.x - 0.17, px));

    // 針座：紅色，正中一條白線標出唱針的位置
    let gp = q - vec2<f32>(0.0, -1.55);
    let gw = 1.0 - 0.16 * clamp((gp.y + 1.0) * 0.5, 0.0, 1.0);
    var gs = arm_box(vec2<f32>(gp.x / gw, gp.y), vec2<f32>(1.38, 1.05), 0.32);
    var bn = arm_bevel(gs, 0.42, 1.0);
    c = arm_matte(l, vec3<f32>(hx * bn.x + hy * bn.y, bn.z), vec3<f32>(0.74, 0.115, 0.135), 0.22);
    c = mix(c, vec3<f32>(0.93), 0.9 * arm_cov(abs(q.x) - 0.11, px) * step(-0.05, gp.y) * clamp(0.3 / px, 0.0, 1.0));
    a = arm_over(a, c, arm_cov(gs.x, px));

    // 唱頭本體，從頭殼底下露出前緣與兩側
    let kb = arm_box(q - vec2<f32>(0.0, -5.1), vec2<f32>(2.0, 2.95), 0.3);
    a = arm_occ(a, kb.x, 0.5, 0.55);
    bn = arm_bevel(kb, 0.35, 1.0);
    c = arm_matte(l, vec3<f32>(hx * bn.x + hy * bn.y, bn.z), vec3<f32>(0.255, 0.26, 0.285), 0.20);
    a = arm_over(a, c, arm_cov(kb.x, px));

    // 指撥：從頭殼外側伸出去，末端往前彎
    var fl = arm_seg(q, vec2<f32>(1.7, -8.35), vec2<f32>(3.1, -8.2));
    var f0 = vec2<f32>(3.1, -8.2);
    for (var i = 1; i <= 6; i++) {
        // 二次曲線切成六段，轉角才是圓的
        let u = f32(i) / 6.0;
        let f1 = mix(mix(vec2<f32>(3.1, -8.2), vec2<f32>(4.5, -8.05), u), mix(vec2<f32>(4.5, -8.05), vec2<f32>(5.0, -6.5), u), u);
        let f2 = arm_seg(q, f0, f1);
        if (f2.x < fl.x) { fl = f2; }
        f0 = f1;
    }
    a = arm_over(a, arm_metal(l, arm_round(fl.x / 0.40, hx * fl.y + hy * fl.z), steel), arm_cov(fl.x - 0.38, px));

    // 頭殼：往前收窄的一片
    let sp = q - vec2<f32>(0.0, -7.0);
    let taper = 1.0 - 0.17 * clamp((sp.y + 4.0) / 8.0, 0.0, 1.0);
    let sq = vec2<f32>(sp.x / taper, sp.y);
    let sh = arm_box(sq, vec2<f32>(2.35, 4.0), 0.62);
    a = arm_occ(a, sh.x, 0.6, 0.6);
    bn = arm_bevel(sh, 0.40, 1.25);
    c = arm_matte(l, vec3<f32>(hx * bn.x + hy * bn.y, bn.z), vec3<f32>(0.118, 0.121, 0.135), 0.20);
    // 前後一點明暗，看得出是一片微凸的金屬
    c = c * (1.12 - 0.05 * (sp.y + 1.0));
    // 後段的窗，看得到四條線
    let wi = arm_box(sp - vec2<f32>(0.0, -2.15), vec2<f32>(1.30, 0.62), 0.25);
    var wc = vec3<f32>(0.022, 0.022, 0.027);
    let wi_x = sp.x / 0.62 + 2.0;
    let lane = i32(clamp(floor(wi_x), 0.0, 3.0));
    var wire = vec3<f32>(0.66, 0.66, 0.64);
    if (lane == 1) { wire = vec3<f32>(0.20, 0.31, 0.52); }
    if (lane == 2) { wire = vec3<f32>(0.19, 0.43, 0.29); }
    if (lane == 3) { wire = vec3<f32>(0.60, 0.17, 0.17); }
    let wx = (fract(wi_x) - 0.5) * 0.62;
    let wr = arm_cov(abs(wx) - 0.17, px);
    wc = mix(wc, wire * (0.45 + 0.55 * sqrt(max(1.0 - wx * wx / 0.03, 0.0))), wr * 0.9);
    wc = wc * smoothstep(-0.05, 0.35, -wi.x);
    c = mix(c, wc, arm_cov(wi.x, px));
    // 窗的下緣受光
    c = c + vec3<f32>(0.10) * arm_cov(abs(wi.x - 0.07) - 0.05, px) * smoothstep(0.2, 0.9, dot(arm_dir(l, hx * wi.y + hy * wi.z), vec2<f32>(0.67, 0.74)));
    // 兩道固定槽
    let kx = vec2<f32>(abs(sp.x) - 1.02, sp.y - 1.35);
    let ks = arm_seg(kx, vec2<f32>(0.0, -1.25), vec2<f32>(0.0, 1.25));
    c = mix(c, vec3<f32>(0.030, 0.030, 0.036), arm_cov(ks.x - 0.34, px));
    c = c + vec3<f32>(0.09) * arm_cov(abs(ks.x - 0.40) - 0.05, px) * smoothstep(0.2, 0.9, dot(arm_dir(l, hx * ks.y * sign(sp.x) + hy * ks.z), vec2<f32>(0.67, 0.74)));
    a = arm_over(a, c, arm_cov(sh.x, px));
    // 槽裡的內六角螺絲
    let bo = arm_disc(kx - vec2<f32>(0.0, 0.15), 0.64);
    a = arm_occ(a, bo.x, 0.22, 0.55);
    bn = arm_bevel(vec3<f32>(bo.x, bo.y * sign(sp.x), bo.z), 0.28, 1.0);
    c = arm_metal(l, vec3<f32>(hx * bn.x + hy * bn.y, bn.z), steel);
    let ha = abs(kx - vec2<f32>(0.0, 0.15));
    c = mix(c, vec3<f32>(0.05), 0.9 * arm_cov(max(ha.x, ha.x * 0.5 + ha.y * 0.866) - 0.27, px));
    a = arm_over(a, c, arm_cov(bo.x, px));

    // 鎖環：滾花的銀圈，兩端各一道細邊
    let np = q - vec2<f32>(0.0, -11.75);
    let nb = arm_box(np, vec2<f32>(1.42, 1.20), 0.22);
    a = arm_occ(a, nb.x, 0.5, 0.6);
    let nphi = asin(clamp(np.x / 1.45, -0.99, 0.99));
    let mid = step(abs(np.y), 0.72);
    let kn = sin(nphi * 22.0) * mid * clamp(0.16 / px, 0.0, 1.0);
    let nx = arm_round(np.x / 1.45, hx);
    c = arm_metal(l, normalize(nx + vec3<f32>(hx * kn * 0.38, 0.0)), steel * mix(1.0, 0.80, mid));
    c = c * (1.0 - 0.6 * arm_cov(abs(abs(np.y) - 0.76) - 0.06, px));
    return arm_over(a, c, arm_cov(nb.x, px));
}

/// 整支的外形（影子用，細節不算）
fn arm_shape(p: vec2<f32>) -> f32 {
    let v = p - vec2<f32>(0.0, ARM_TIP);
    let q = vec2<f32>(dot(v, HEAD_N), dot(v, HEAD_D));
    var d = max(abs(arm_tube(p).x) - TUBE_R, max(-p.y, q.y + 11.0));
    d = min(d, length(p) - 6.4);
    d = min(d, arm_box(p - vec2<f32>(0.0, -6.85), vec2<f32>(3.45, 2.55), 0.55).x);
    d = min(d, arm_box(q - vec2<f32>(0.0, -7.0), vec2<f32>(2.2, 4.0), 0.6).x);
    d = min(d, arm_box(q - vec2<f32>(0.0, -1.8), vec2<f32>(1.3, 1.3), 0.3).x);
    d = min(d, arm_box(q - vec2<f32>(0.0, -11.75), vec2<f32>(1.42, 1.2), 0.2).x);
    d = min(d, arm_seg(q, vec2<f32>(1.7, -8.3), vec2<f32>(4.9, -7.0)).x - 0.38);
    return d;
}

/// 本體（不含影子），預乘過
fn arm_body(p: vec2<f32>, l: ArmLight, px: f32) -> vec4<f32> {
    var a = vec4<f32>(0.0);
    let t = arm_tube(p);
    let joint = dot(p - vec2<f32>(0.0, ARM_TIP), HEAD_D) + 11.6;
    let td = max(abs(t.x) - TUBE_R, max(-p.y, joint));
    if (td < px) {
        // 最亮的那條比臂管窄很多，細的時候沿截面平均，不然會一節一節的
        var c = vec3<f32>(0.0);
        for (var i = 0; i < 4; i++) {
            let o = (f32(i) - 1.5) * 0.35 * px;
            c = c + arm_metal(l, arm_round((t.x + o) / TUBE_R, t.yz), vec3<f32>(0.92, 0.94, 0.98)) * 0.25;
        }
        a = arm_over(a, c, arm_cov(td, px));
    }
    if (p.y < 8.0) {
        return arm_pivot(p, l, px, a);
    }
    if (p.y > 48.0) {
        return arm_head(p, l, px, a);
    }
    return a;
}

/// `local`、`shadow` 是像素；`k` 一個單位幾像素、`flip` 左右相反是 −1、`bright` 金屬調亮多少、`rot` 轉了幾弧度、`dpx` 一個實體像素多大
fn arm(local: vec2<f32>, k: f32, flip: f32, bright: f32, rot: f32, dpx: f32, alpha: f32, shadow: vec4<f32>, shade: vec4<f32>) -> vec4<f32> {
    let l = ArmLight(flip, cos(rot), sin(rot), bright);
    let px = dpx / k;
    let p = vec2<f32>(local.x * flip, local.y) / k + vec2<f32>(0.0, ARM_MID);

    // 反光比一個像素還細的時候會有鋸齒：畫得小就一個像素多取幾點平均（小的面積也小，不貴）
    let n = select(select(1, 2, px > 0.1), 3, px > 0.25);
    var a = vec4<f32>(0.0);
    for (var i = 0; i < n * n; i++) {
        let g = (vec2<f32>(f32(i % n), f32(i / n)) + 0.5) / f32(n) - 0.5;
        a = a + arm_body(p + g * px, l, px);
    }
    a = a / f32(n * n);
    a = a * alpha;

    // 影子的位移是畫面上的方向，轉回唱臂的座標
    let o = vec2<f32>(shadow.x * l.cs + shadow.y * l.sn, -shadow.x * l.sn + shadow.y * l.cs);
    let sp = p - vec2<f32>(o.x * flip, o.y) / k;
    let b = max(shadow.z / k, 0.01);
    let s = (1.0 - smoothstep(-b, b, arm_shape(sp))) * shade.a;
    return a + vec4<f32>(shade.rgb * s, s) * (1.0 - a.a);
}
