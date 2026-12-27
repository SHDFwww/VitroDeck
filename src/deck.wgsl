// 換唱片時才看得到的東西（quad.wgsl 的形狀 8、9）：唱片拿走之後露出來的轉盤，與拿在手上的唱片。
// 跟 quad.wgsl 接成同一份編譯，見 `quad.rs`。
//
// 唱片放在轉盤上的時候照舊用形狀 4 畫，拿起來那一刻才換成形狀 9。兩者平放時長得一樣，
// 所以 `record` 平放（tilt = 0）的樣子不能自己改，要跟 `vinyl` 一起動。

/// 眼睛離唱片多遠（單位是唱片半徑），越小透視越誇張
const EYE: f32 = 4.6;
/// 唱片多厚（同上）
const THICK: f32 = 0.013;

/// 畫面上的一點（唱片半徑為 1、唱片中心為原點）落在唱片平面的哪裡。`off` 是平面往背面退多少
fn on_plane(s: vec2<f32>, u: vec3<f32>, v: vec3<f32>, n: vec3<f32>, off: f32) -> vec2<f32> {
    let d = vec3<f32>(s, -EYE);
    let t = (-off - n.z * EYE) / (dot(n.xy, s) - n.z * EYE);
    let p = vec3<f32>(0.0, 0.0, EYE) + d * t + n * off;
    return vec2<f32>(dot(p, u), dot(p, v));
}

/// 拿在手上的唱片：可以傾斜的圓盤，中央貼封面、正中有孔。
/// `tilt` 是盤面朝哪邊歪、`rot` 標籤轉幾弧度、`ring` 標籤外框幾像素
fn record(local: vec2<f32>, r: f32, tilt: vec2<f32>, rot: f32, ring: f32, dpx: f32, labelled: bool, alpha: f32, shadow: vec4<f32>, shade: vec4<f32>) -> vec4<f32> {
    let n = normalize(vec3<f32>(tilt, 1.0));
    let u = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), n));
    let v = cross(n, u);
    let s = local / r;
    let e = dpx / r;
    let q = on_plane(s, u, v, n, 0.0);
    let f = length(q);
    // 傾斜後兩個方向的像素密度不一樣，直接往旁邊一個像素量
    let g = max(abs(length(on_plane(s + vec2<f32>(e, 0.0), u, v, n, 0.0)) - f)
              + abs(length(on_plane(s + vec2<f32>(0.0, e), u, v, n, 0.0)) - f), 1e-5);
    let body = 1.0 - smoothstep(-g, g, f - 1.0);

    // 盤面：歪的時候溝紋的反光會掃過去，也亮一點
    let lean = length(tilt);
    let sweep = (tilt.x * 0.9 - tilt.y * 0.6) * 0.30;
    var c = vinyl_lit(q * r, r, sweep, 1.0 + lean * 2.4);
    c = c + vec3<f32>(0.05) * max(dot(tilt, vec2<f32>(-0.6, -0.8)), 0.0);

    // 標籤
    let ld = (f - 0.62) * r;
    let cr = cos(rot);
    let sr = sin(rot);
    let lq = vec2<f32>(q.x * cr + q.y * sr, -q.x * sr + q.y * cr) / 0.62;
    if (labelled) {
        let k = vec2<f32>(e / 0.62 * 0.5, 0.0);
        let t = textureSampleGrad(tex, samp, lq * 0.5 + vec2<f32>(0.5), k.xy, k.yx).rgb * (1.0 + 0.25 * dot(tilt, vec2<f32>(-0.6, -0.8)));
        let a = max(g * r, 1e-4);
        let in_label = 1.0 - smoothstep(-a, a, ld);
        let edge = in_label - (1.0 - smoothstep(-a, a, ld + ring));
        c = mix(c, mix(t, vec3<f32>(0.0), edge * 0.5), in_label);
    }

    // 中心孔：跟軸心一樣大，放回去時剛好露出底下的軸心
    let hole = smoothstep(-g, g, f - 0.032);
    let hole_rim = band(f, 0.030, 0.036, 0.048) * min(lean * 6.0, 1.0);
    c = c + vec3<f32>(0.35) * hole_rim;

    var a = vec4<f32>(c, 1.0) * body * hole;

    // 側面：背面那個圓露在外面的部分
    if (lean > 0.0005) {
        let b = on_plane(s, u, v, n, THICK);
        let bf = length(b);
        let side = 1.0 - smoothstep(-g, g, bf - 1.0);
        let lit = max(dot(b / max(bf, 1e-4), vec2<f32>(-0.55, -0.83)), 0.0);
        let sc = vec3<f32>(0.035) + vec3<f32>(0.30) * lit * lit;
        a = a + vec4<f32>(sc, 1.0) * side * (1.0 - body) * (1.0 - a.a);
    }

    // 影子落在轉盤與桌面上，離得越遠越淡越糊（由呼叫端給）
    let sh = length(on_plane(s - shadow.xy / r, u, v, n, 0.0)) - 1.0;
    let b = max(shadow.z / r, 0.001);
    let sa = (1.0 - smoothstep(-b, b, sh)) * shade.a;
    a = a * alpha;
    return a + vec4<f32>(shade.rgb * sa, sa) * (1.0 - a.a);
}

/// 轉盤：外圈鋁框（一格一格的頻閃點）、橡膠墊、中央的軸心。`rot` 轉了幾弧度，看得出它停下來。
/// `rec` 是唱片的半徑（軸心與影子照它算，才跟唱片放著的時候接得上）
fn platter(local: vec2<f32>, r: f32, rot: f32, rec: f32, dpx: f32, alpha: f32, shadow: vec4<f32>, shade: vec4<f32>) -> vec4<f32> {
    let d = length(local);
    let f = d / r;
    let px = dpx / r;
    let dir = local / max(d, 1e-4);
    // 跟著轉的角度（圈）
    let turn = (atan2(local.y, local.x) - rot) / 6.2831853;
    let lamp = vec2<f32>(-0.55, -0.83);
    let facing = dot(dir, lamp);
    // 車床紋的反光：兩道對稱的亮帶，固定在燈的方向
    let spun = pow(abs(dot(dir, vec2<f32>(0.46, 0.89))), 8.0) + 0.55 * pow(abs(dot(dir, vec2<f32>(-0.95, 0.31))), 14.0);

    // 橡膠墊：一圈圈的凸紋，向光那面亮、背光那面暗；每隔幾條留一圈平的
    let ph = f * 46.0;
    let zone = smoothstep(0.345, 0.36, f) * (1.0 - smoothstep(0.915, 0.93, f));
    let flat = smoothstep(0.86, 0.90, fract(ph / 8.0)) + (1.0 - smoothstep(0.0, 0.04, fract(ph / 8.0)));
    let ridge = zone * (1.0 - clamp(flat, 0.0, 1.0)) * clamp(0.012 / px, 0.0, 1.0);
    let slope = cos(ph * 6.2831853);
    var c = vec3<f32>(0.060, 0.061, 0.068) + vec3<f32>(0.018) * spun;
    c = c + vec3<f32>(0.030) * ridge * slope * facing + vec3<f32>(0.012) * ridge * sin(ph * 6.2831853);
    // 放射狀的溝，轉的時候看得出來
    let spoke = abs(fract(turn * 12.0 + 0.5) - 0.5) / 12.0 * 6.2831853 * f;
    c = c * (1.0 - 0.55 * zone * (1.0 - smoothstep(0.004, 0.004 + 1.5 * px, spoke)));
    // 中央放標籤的凹處
    c = mix(c, vec3<f32>(0.040, 0.041, 0.047) + vec3<f32>(0.030) * spun, 1.0 - smoothstep(0.335, 0.335 + 2.0 * px, f));
    c = c + vec3<f32>(0.09) * band(f, 0.330, 0.337, 0.346) * (0.35 - 0.65 * facing);
    // 軸心四周的金屬圈
    let hub = 1.0 - smoothstep(0.088, 0.088 + 2.0 * px, f);
    c = mix(c, vec3<f32>(0.23, 0.235, 0.25) * (0.55 + 1.1 * spun), hub);
    c = c + vec3<f32>(0.22) * band(f, 0.080, 0.086, 0.091) * (0.5 + 0.5 * facing);

    // 鋁框
    let rim = smoothstep(0.945, 0.945 + 2.0 * px, f);
    var m = vec3<f32>(0.36, 0.37, 0.39) * (0.50 + 1.15 * spun) + vec3<f32>(0.08) * facing;
    // 頻閃點：凸起的小方塊，上緣亮、下緣暗
    let cell = fract(turn * 150.0) - 0.5;
    let half_arc = 3.14159265 * f / 150.0;
    let bx = abs(cell) * 2.0 * half_arc - half_arc * 0.56;
    let by = abs(f - 0.9735) - 0.0085;
    let dot_d = max(bx, by);
    let dots = 1.0 - smoothstep(-px, px, dot_d);
    m = mix(m * 0.52, m * 1.35 + vec3<f32>(0.10), dots);
    m = m + vec3<f32>(0.20) * band(f, 0.988, 0.994, 1.0) * (0.6 + 0.4 * facing);
    c = mix(c, m, rim);
    c = c * (1.0 - 0.75 * band(f, 0.938, 0.945, 0.953));

    // 軸心：大小、顏色跟唱片放著的時候畫的一樣，多一點立體
    let sp = d / rec;
    let sa = max(dpx / rec, 1e-5);
    let pin = 1.0 - smoothstep(-sa, sa, sp - 0.032);
    let core = 1.0 - smoothstep(-sa, sa, sp - 0.016);
    c = mix(c, vec3<f32>(0.478, 0.490, 0.522), pin);
    c = mix(c, vec3<f32>(0.043, 0.043, 0.055), core);

    let body = 1.0 - smoothstep(-px, px, f - 1.0);
    let a = vec4<f32>(c, 1.0) * body * alpha;
    let sd = length(local - shadow.xy) - (rec + shadow.w);
    let sh = (1.0 - smoothstep(-shadow.z, shadow.z, sd)) * shade.a;
    return a + vec4<f32>(shade.rgb * sh, sh) * (1.0 - a.a);
}
