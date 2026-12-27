//! 設定面板的內容。
//!
//! 只放**點一下就能換的**選項 —— 原生視窗沒有輸入框，client_id 那種
//! 要打字的東西仍然編輯 `config.json`（面板只顯示目前狀態與檔案位置）。
//!
//! 每一列都是「標籤 ＋ 目前的值」，點一下換下一個值，存檔立刻落地。
//! 順序照 Python 版 `settings.js` 的分組：播放、顯示、歌詞、視覺效果、Spotify、其他。

use crate::i18n::{tk, tr, trf};
use crate::config::Config;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    /// 按鈕：打開裝置選單
    Device,
    Sort,
    CoverScale,
    FlowFollow,
    StartFullscreen,
    Screen,
    /// F11 循環要不要經過「這個螢幕全螢幕」
    F11One,
    /// F11 循環要不要經過「跨所有螢幕」
    F11Span,
    LyricsOffset,
    LyricsTraditional,
    Ktv,
    Vinyl,
    VinylRpm,
    /// 迷你視窗開關與鎖定
    MiniEnabled,
    MiniLocked,
    /// 迷你視窗顯示歌詞
    MiniLyrics,
    /// 按鈕：把迷你視窗移回主螢幕右下角。只在設定視窗
    MiniRecall,
    /// 關閉鈕改成縮到系統列
    CloseToTray,
    /// 關掉的話 Tab 只在封面流與歌詞之間切
    VizEnabled,
    VizFps,
    VizCategory,
    VizShaders,
    /// 按鈕：重抓收藏清單
    Refresh,
    /// 登入／登出／重新授權的按鈕
    SpotifyStatus,
    /// 版本，按一下檢查／安裝更新
    Version,
    /// 開程式時問一次 GitHub
    UpdateCheck,
    /// 唯讀：設定檔在哪
    DataDir,
    /// 按鈕：開關於面板（中斷連結在那裡）
    About,
    /// 深色／淺色／跟隨系統。只在設定視窗；舊面板放不下第 27 列
    Appearance,
    /// 強調色跟著正在播的封面。只在設定視窗
    AccentFollow,
    /// 按鈕：打開中文字型清單（設定視窗的子頁）。只在設定視窗
    FontCjk,
    /// 按鈕：打開英文字型清單。只在設定視窗
    FontLatin,
    /// 按鈕：打開文字 PV 的字型清單。只在設定視窗，而且文字 PV 開著才出現
    FontPv,
    /// 字級倍率。只在設定視窗
    FontScale,
    /// 介面倍率（主視窗與設定視窗）。只在設定視窗
    UiScale,
    /// 歌詞頁的文字 PV（實驗中，歌詞頁按 P 也能切）。只在設定視窗
    LyricsPv,
    /// 文字 PV 的第二版做法（實驗中）。只在設定視窗，而且文字 PV 開著才出現
    LyricsPvV2,
    /// v2 的背景幾何圖形（實驗中）。只在設定視窗，而且文字 PV 與 v2 都開著才出現
    LyricsPvGeo,
    /// v2 的歌詞唱到哪個字才出現哪個字（實驗中）。跟背景幾何圖形一樣，文字 PV 與 v2 都開著才出現
    LyricsPvWord,
    /// 以下是「PV」分頁的選項，都只在設定視窗；文字 PV 關著時變淡
    /// 風格：自動（照段落換）或鎖定十種之一
    LyricsPvLook,
    /// 動態強度：鏡頭晃動、鼓點縮放、色差、閃光
    LyricsPvMotion,
    /// 聽節拍
    LyricsPvBeat,
    /// 前奏、間奏的光效
    LyricsPvIdle,
    /// 背景壓暗
    LyricsPvDim,
    LyricsPvGrain,
    LyricsPvVignette,
    /// 光粒、光澤、散景、漏光
    LyricsPvFx,
    /// PV2 的翻譯字幕
    LyricsPvCaption,
    /// PV2 的片頭、片尾曲名卡
    LyricsPvCards,
    /// 播放時聽歌聲自動校正歌詞時間、抓配錯歌的歌詞（`align/`）。只在設定視窗
    LyricsAutoalign,
    /// 聽寫歌聲、比對歌詞的字來判斷配錯（`align/verify.rs`）。只在設定視窗，而且自動對齊開著才出現
    LyricsVerify,
    /// 只有逐句的歌詞，聽寫歌聲補出逐字時間（`align/fill.rs`）。只在設定視窗，而且自動對齊開著才出現
    LyricsWordFill,
    /// 一般歌詞頁也自動收起左側面板。只在設定視窗
    LyricsFold,
    /// 收起來之後唱片放大。只在設定視窗，而且上面那個開著才出現
    LyricsDisc,
    /// 放大的唱片擺左邊還是右邊。只在設定視窗，而且上面兩個都開著才出現
    LyricsDiscSide,
    /// 換歌時演一段換唱片。只在設定視窗，而且要有大唱片（唱片模式）才出現
    LyricsDiscSwap,
    /// 一般歌詞頁的流動背景。只在設定視窗
    LyricsFlow,
    /// 主視窗的畫面更新率上限。只在設定視窗
    FpsLimit,
    /// 工作列按鈕上的播放進度。只在設定視窗
    TaskbarProgress,
    /// 工作列按鈕上的字換成「歌手 - 歌名」。只在設定視窗
    TaskbarTitle,
    /// Discord 個人狀態顯示正在聽。只在設定視窗
    DiscordPresence,
    /// 內建播放（`soloist.rs`）。只在設定視窗
    BuiltinPlayer,
    /// 線上瀏覽（`hub.rs`）。只在設定視窗
    Browse,
    /// 介面語言。只在設定視窗
    Language,
}

/// 字型大小與介面大小的滑桿：一格 5%，80%～150%
const ZOOM_STEPS: usize = 15;

fn zoom_step(v: f32) -> usize {
    ((v * 20.0).round() as i32 - 16).clamp(0, ZOOM_STEPS as i32 - 1) as usize
}

fn zoom_of(i: usize) -> f32 {
    (i.min(ZOOM_STEPS - 1) + 16) as f32 / 20.0
}

pub const ITEMS: &[Item] = &[
    Item::Device,
    Item::Sort,
    Item::CoverScale,
    Item::StartFullscreen,
    Item::Screen,
    Item::F11One,
    Item::F11Span,
    Item::LyricsOffset,
    Item::LyricsTraditional,
    Item::Ktv,
    Item::Vinyl,
    Item::VinylRpm,
    Item::MiniEnabled,
    Item::MiniLocked,
    Item::MiniLyrics,
    Item::CloseToTray,
    Item::VizEnabled,
    Item::VizFps,
    Item::VizCategory,
    Item::VizShaders,
    Item::Refresh,
    Item::SpotifyStatus,
    Item::Version,
    Item::UpdateCheck,
    Item::DataDir,
    Item::About,
];

/// 唱片轉速的刻度。Python 版是 1～45 的整數滑桿（停在 33 存成 33⅓），
/// 這裡沒有滑桿，挑幾個有意義的點。
const RPM_STEPS: [f64; 8] = [1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 100.0 / 3.0, 45.0];

fn on_off(v: bool) -> String {
    if v { tr("開").into() } else { tr("關").into() }
}

/// 33⅓ 照唱盤的寫法，其他四捨五入
pub fn rpm_label(rpm: f64) -> String {
    if (rpm - 100.0 / 3.0).abs() < 0.01 { "33⅓ rpm".into() } else { format!("{} rpm", rpm.round()) }
}

fn toggle_mode(modes: &mut Vec<String>, key: &str) {
    if let Some(i) = modes.iter().position(|m| m == key) {
        modes.remove(i);
    } else {
        modes.push(key.into());
    }
    // 跟 Python 版一樣固定成 one、span 的順序
    modes.sort_by_key(|m| if m == "one" { 0 } else { 1 });
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Device => tr("播放裝置"),
            Item::Sort => tr("專輯排序"),
            Item::CoverScale => tr("封面大小"),
            Item::FlowFollow => tr("自動回到正在播放的專輯"),
            Item::StartFullscreen => tr("開啟時全螢幕"),
            Item::Screen => tr("開在哪個螢幕"),
            Item::F11One => tr("F11 包含全螢幕"),
            Item::F11Span => tr("F11 包含跨所有螢幕"),
            Item::LyricsOffset => tr("歌詞時間偏移"),
            Item::LyricsTraditional => tr("簡體轉繁體"),
            Item::Ktv => tr("KTV 提詞"),
            Item::Vinyl => tr("唱片模式"),
            Item::VinylRpm => tr("唱片轉速"),
            Item::MiniEnabled => tr("迷你視窗"),
            Item::MiniLocked => tr("鎖定迷你視窗"),
            Item::MiniLyrics => tr("迷你視窗歌詞"),
            Item::MiniRecall => tr("找不到迷你視窗"),
            Item::CloseToTray => tr("關閉時縮到系統列"),
            Item::VizEnabled => tr("視覺效果視圖"),
            Item::VizFps => tr("視覺效果影格上限"),
            Item::VizCategory => tr("視覺效果分類"),
            Item::VizShaders => tr("preset 自帶著色器"),
            Item::Refresh => tr("收藏"),
            Item::SpotifyStatus => "Spotify",
            Item::Version => tr("版本"),
            Item::UpdateCheck => tr("啟動時檢查更新"),
            Item::DataDir => tr("設定檔"),
            Item::About => tr("關於"),
            Item::Appearance => tr("外觀"),
            Item::AccentFollow => tr("強調色隨封面"),
            Item::FontCjk => tr("中文字型"),
            Item::FontLatin => tr("英文字型"),
            Item::FontPv => tr("文字 PV 字型"),
            Item::FontScale => tr("字型大小"),
            Item::UiScale => tr("介面大小"),
            Item::LyricsPv => tr("文字 PV"),
            Item::LyricsPvV2 => tr("版本"),
            Item::LyricsPvGeo => tr("背景幾何圖形"),
            Item::LyricsPvWord => tr("唱到才出現的字"),
            Item::LyricsPvLook => tr("風格"),
            Item::LyricsPvMotion => tr("動態強度"),
            Item::LyricsPvBeat => tr("聽節拍"),
            Item::LyricsPvIdle => tr("前奏間奏光效"),
            Item::LyricsPvDim => tr("背景壓暗"),
            Item::LyricsPvGrain => tr("底片顆粒"),
            Item::LyricsPvVignette => tr("暗角"),
            Item::LyricsPvFx => tr("光粒、光澤、散景"),
            Item::LyricsPvCards => tr("片頭片尾曲名卡"),
            Item::LyricsPvCaption => tr("翻譯字幕"),
            Item::LyricsAutoalign => tr("自動對齊歌詞"),
            Item::LyricsVerify => tr("比對歌詞內容"),
            Item::LyricsWordFill => tr("逐句歌詞補成逐字"),
            Item::LyricsFold => tr("自動收起左側面板"),
            Item::LyricsDisc => tr("收起時放大唱片"),
            Item::LyricsDiscSide => tr("大唱片位置"),
            Item::LyricsDiscSwap => tr("換歌時更換唱片"),
            Item::LyricsFlow => tr("流動背景"),
            Item::FpsLimit => tr("畫面更新率上限"),
            Item::TaskbarProgress => tr("工作列顯示播放進度"),
            Item::TaskbarTitle => tr("工作列顯示歌手與歌名"),
            Item::DiscordPresence => tr("Discord 顯示正在聽"),
            Item::BuiltinPlayer => tr("內建播放"),
            Item::Browse => tr("線上瀏覽"),
            Item::Language => tr("語言"),
        }
    }

    /// 這一列的說明。只有值看不出在做什麼的才寫。
    pub fn hint(self) -> &'static str {
        match self {
            Item::VinylRpm => tr("預設 3 rpm"),
            Item::VizEnabled => tr("關掉時 Tab 只在封面流與歌詞之間切換"),
            Item::VizShaders => tr("關掉只剩網格變形，幾乎整片灰"),
            Item::VizFps => tr("MilkDrop 是按幀推進的，不限的話在高刷新率螢幕上會快好幾倍"),
            Item::UpdateCheck => tr("只問 GitHub 有沒有新版，不會自己裝"),
            Item::SpotifyStatus => tr("還沒有 client_id 的話，按一下開設定精靈"),
            Item::LyricsAutoalign => tr("首次使用需下載約 36MB 模型"),
            Item::LyricsVerify => tr("首次使用需下載約 500MB 模型"),
            Item::LyricsWordFill => tr("第一次播完後在背景算，下次播才有逐字；模型與比對歌詞內容共用"),
            _ => "",
        }
    }

    /// 標籤右邊的小徽章。只有還在試的功能才有
    pub fn badge(self) -> &'static str {
        match self {
            Item::LyricsPv | Item::LyricsPvV2 | Item::LyricsPvGeo | Item::LyricsPvWord | Item::LyricsVerify | Item::LyricsWordFill | Item::BuiltinPlayer | Item::Browse => tr("實驗中"),
            _ => "",
        }
    }

    /// `login_msg` 是登入流程正在說的話（空字串代表沒有在進行中）。
    /// `update` 是更新那列要寫的字（狀態在 `update::Updater`）。
    pub fn value(self, cfg: &Config, logged_in: bool, data_dir: &str, login_msg: &str, update: &str) -> String {
        let has = |k: &str| cfg.f11_modes.iter().any(|m| m == k);
        match self {
            Item::Device => tr("選擇…（D）").into(),
            Item::Sort => match cfg.sort.as_str() {
                "name" => tr("專輯名").into(),
                "artist" => tr("演出者").into(),
                "year" => tr("年份").into(),
                _ => tr("加入時間").into(),
            },
            Item::CoverScale => format!("{:.0}%", cfg.cover_scale * 100.0),
            Item::FlowFollow => on_off(cfg.flow_follow),
            Item::StartFullscreen => on_off(cfg.start_fullscreen),
            Item::Screen => match cfg.screen {
                Some(i) => trf("第 {0} 個", &[&i]),
                None => tr("自動").into(),
            },
            Item::F11One => on_off(has("one")),
            Item::F11Span => on_off(has("span")),
            Item::LyricsOffset => format!("{:+} ms", cfg.lyrics_offset_ms),
            Item::LyricsTraditional => on_off(cfg.lyrics_traditional),
            Item::Ktv => on_off(cfg.ktv),
            Item::LyricsPv => on_off(cfg.lyrics_pv),
            Item::LyricsPvV2 => (if cfg.lyrics_pv_v2 { "PV2" } else { "PV1" }).into(),
            Item::LyricsPvGeo => on_off(cfg.lyrics_pv_geo),
            Item::LyricsPvWord => on_off(cfg.lyrics_pv_word),
            Item::LyricsPvLook => match crate::pv::style::Look::parse(&cfg.lyrics_pv_look) {
                Some(l) => l.name().into(),
                None => tr("自動").into(),
            },
            Item::LyricsPvMotion => format!("{:.0}%", cfg.lyrics_pv_motion * 100.0),
            Item::LyricsPvBeat => on_off(cfg.lyrics_pv_beat),
            Item::LyricsPvIdle => on_off(cfg.lyrics_pv_idle),
            Item::LyricsPvDim => format!("{:.0}%", cfg.lyrics_pv_dim * 100.0),
            Item::LyricsPvGrain => on_off(cfg.lyrics_pv_grain),
            Item::LyricsPvVignette => on_off(cfg.lyrics_pv_vignette),
            Item::LyricsPvFx => on_off(cfg.lyrics_pv_fx),
            Item::LyricsPvCaption => on_off(cfg.lyrics_pv_caption),
            Item::LyricsPvCards => on_off(cfg.lyrics_pv_cards),
            Item::LyricsFold => on_off(cfg.lyrics_fold),
            Item::LyricsDisc => on_off(cfg.lyrics_disc),
            Item::LyricsDiscSide => tr(if cfg.lyrics_disc_left { "左側" } else { "右側" }).into(),
            Item::LyricsDiscSwap => on_off(cfg.lyrics_disc_swap),
            Item::LyricsFlow => on_off(cfg.lyrics_flow),
            Item::LyricsAutoalign => on_off(cfg.lyrics_autoalign),
            Item::LyricsVerify => on_off(cfg.lyrics_verify),
            Item::LyricsWordFill => on_off(cfg.lyrics_wordfill),
            Item::Vinyl => on_off(cfg.vinyl),
            Item::VinylRpm => rpm_label(cfg.vinyl_rpm),
            Item::MiniEnabled => on_off(cfg.mini_enabled),
            Item::MiniLocked => on_off(cfg.mini_locked),
            Item::MiniLyrics => on_off(cfg.mini_lyrics),
            Item::MiniRecall => tr("叫回來").into(),
            Item::CloseToTray => on_off(cfg.close_to_tray),
            Item::VizEnabled => on_off(cfg.viz_enabled),
            Item::VizFps => {
                if cfg.viz_fps == 0 {
                    tr("不限").into()
                } else {
                    format!("{} fps", cfg.viz_fps)
                }
            }
            Item::VizCategory => crate::viz::Category::parse_pub(&cfg.viz_category).label().into(),
            Item::VizShaders => on_off(cfg.viz_preset_shaders),
            Item::Refresh => tr("重新整理（R）").into(),
            Item::SpotifyStatus => {
                if !login_msg.is_empty() {
                    login_msg.to_string()
                } else if !cfg.client_id_looks_valid() {
                    tr("沒設定 client_id").into()
                } else if logged_in {
                    tr("已登入（按一下登出）").into()
                } else {
                    tr("按一下登入").into()
                }
            }
            Item::Version if update.is_empty() => format!("VitroDeck {}", crate::config::VERSION),
            Item::Version => update.to_string(),
            Item::UpdateCheck => on_off(cfg.update_check),
            Item::DataDir => data_dir.to_string(),
            Item::About => tr("關於 / 中斷連結…（I）").into(),
            Item::Appearance => crate::theme::Appearance::parse(&cfg.appearance).label().into(),
            Item::AccentFollow => on_off(cfg.accent_follow),
            Item::FontCjk if cfg.font_cjk.is_empty() => tr("預設").into(),
            Item::FontCjk => cfg.font_cjk.clone(),
            Item::FontLatin if cfg.font_latin.is_empty() => tr("跟中文字型一樣").into(),
            Item::FontLatin => cfg.font_latin.clone(),
            Item::FontPv if cfg.font_pv.is_empty() => tr("跟一般文字一樣").into(),
            Item::FontPv => cfg.font_pv.clone(),
            Item::FontScale => format!("{:.0}%", cfg.font_scale * 100.0),
            Item::UiScale => format!("{:.0}%", cfg.ui_scale * 100.0),
            Item::FpsLimit if cfg.fps_limit == 0 => tr("跟隨螢幕").into(),
            Item::FpsLimit => format!("{} fps", cfg.fps_limit),
            Item::TaskbarProgress => on_off(cfg.taskbar_progress),
            Item::TaskbarTitle => on_off(cfg.taskbar_title),
            Item::DiscordPresence => on_off(cfg.discord_presence),
            Item::BuiltinPlayer => on_off(cfg.builtin_player),
            Item::Browse => on_off(cfg.browse),
            Item::Language => self.choices(0).swap_remove(self.choice(cfg, 0)),
        }
    }

    /// 純顯示、按了沒有反應的列。
    /// Spotify 那列**不是**唯讀 —— 它是登入／登出的按鈕。
    pub fn read_only(self) -> bool {
        matches!(self, Item::DataDir)
    }

    /// 換下一個值。`d` 是方向（滾輪與左右鍵會給 −1）。
    pub fn cycle(self, cfg: &mut Config, d: i32) {
        match self {
            Item::Sort => {
                const ORDER: [&str; 4] = ["added", "name", "artist", "year"];
                let i = ORDER.iter().position(|v| *v == cfg.sort).unwrap_or(0) as i32;
                let n = (i + d).rem_euclid(ORDER.len() as i32) as usize;
                cfg.sort = ORDER[n].to_string();
            }
            // 一格 10%，範圍跟 Python 版一樣 50%～200%；點到底再點一下繞回去
            Item::CoverScale => {
                let steps = ((cfg.cover_scale * 10.0).round() as i32 - 5).clamp(0, 15);
                let n = (steps + d).rem_euclid(16);
                cfg.cover_scale = (n + 5) as f32 / 10.0;
            }
            Item::FlowFollow => cfg.flow_follow = !cfg.flow_follow,
            Item::StartFullscreen => cfg.start_fullscreen = !cfg.start_fullscreen,
            // 螢幕數量在這裡不知道，所以只在 0..3 之間轉；真的移過去時
            // 超出範圍會被當成「自動」。
            Item::Screen => {
                let cur = cfg.screen.map(|i| i as i32 + 1).unwrap_or(0);
                let n = (cur + d).rem_euclid(4);
                cfg.screen = if n == 0 { None } else { Some(n as u32 - 1) };
            }
            Item::F11One => toggle_mode(&mut cfg.f11_modes, "one"),
            Item::F11Span => toggle_mode(&mut cfg.f11_modes, "span"),
            // 偏移一次調 100ms，範圍 ±3 秒。再多就不是「對時」而是壞掉了。
            Item::LyricsOffset => {
                cfg.lyrics_offset_ms = (cfg.lyrics_offset_ms + d as i64 * 100).clamp(-3000, 3000)
            }
            Item::LyricsTraditional => cfg.lyrics_traditional = !cfg.lyrics_traditional,
            Item::Ktv => cfg.ktv = !cfg.ktv,
            Item::LyricsPv => cfg.lyrics_pv = !cfg.lyrics_pv,
            Item::LyricsPvV2 => cfg.lyrics_pv_v2 = !cfg.lyrics_pv_v2,
            Item::LyricsPvGeo => cfg.lyrics_pv_geo = !cfg.lyrics_pv_geo,
            Item::LyricsPvWord => cfg.lyrics_pv_word = !cfg.lyrics_pv_word,
            // 鍵盤與 O 鍵：自動 → 十種 → 自動，繞一圈
            Item::LyricsPvLook => {
                let n = PV_LOOKS.len() as i32 + 1;
                self.set_step(cfg, (self.step(cfg) as i32 + d).rem_euclid(n) as usize);
            }
            Item::LyricsPvMotion | Item::LyricsPvDim => {
                let n = if self == Item::LyricsPvMotion { PV_MOTION_STEPS } else { PV_DIM_STEPS } as i32;
                self.set_step(cfg, (self.step(cfg) as i32 + d).clamp(0, n - 1) as usize);
            }
            Item::LyricsPvBeat => cfg.lyrics_pv_beat = !cfg.lyrics_pv_beat,
            Item::LyricsPvIdle => cfg.lyrics_pv_idle = !cfg.lyrics_pv_idle,
            Item::LyricsPvGrain => cfg.lyrics_pv_grain = !cfg.lyrics_pv_grain,
            Item::LyricsPvVignette => cfg.lyrics_pv_vignette = !cfg.lyrics_pv_vignette,
            Item::LyricsPvFx => cfg.lyrics_pv_fx = !cfg.lyrics_pv_fx,
            Item::LyricsPvCaption => cfg.lyrics_pv_caption = !cfg.lyrics_pv_caption,
            Item::LyricsPvCards => cfg.lyrics_pv_cards = !cfg.lyrics_pv_cards,
            Item::LyricsFold => cfg.lyrics_fold = !cfg.lyrics_fold,
            Item::LyricsDisc => cfg.lyrics_disc = !cfg.lyrics_disc,
            Item::LyricsDiscSide => cfg.lyrics_disc_left = !cfg.lyrics_disc_left,
            Item::LyricsDiscSwap => cfg.lyrics_disc_swap = !cfg.lyrics_disc_swap,
            Item::LyricsFlow => cfg.lyrics_flow = !cfg.lyrics_flow,
            Item::LyricsAutoalign => cfg.lyrics_autoalign = !cfg.lyrics_autoalign,
            Item::LyricsVerify => cfg.lyrics_verify = !cfg.lyrics_verify,
            Item::LyricsWordFill => cfg.lyrics_wordfill = !cfg.lyrics_wordfill,
            Item::Vinyl => cfg.vinyl = !cfg.vinyl,
            Item::VinylRpm => {
                // 不在刻度上的（Python 版滑桿拉出來的 7 rpm 之類）從最近的那格開始
                let i = RPM_STEPS
                    .iter()
                    .enumerate()
                    .min_by(|a, b| (a.1 - cfg.vinyl_rpm).abs().total_cmp(&(b.1 - cfg.vinyl_rpm).abs()))
                    .map(|(i, _)| i as i32)
                    .unwrap_or(2);
                cfg.vinyl_rpm = RPM_STEPS[(i + d).rem_euclid(RPM_STEPS.len() as i32) as usize];
            }
            Item::MiniEnabled => cfg.mini_enabled = !cfg.mini_enabled,
            Item::MiniLocked => cfg.mini_locked = !cfg.mini_locked,
            Item::MiniLyrics => cfg.mini_lyrics = !cfg.mini_lyrics,
            Item::CloseToTray => cfg.close_to_tray = !cfg.close_to_tray,
            Item::TaskbarProgress => cfg.taskbar_progress = !cfg.taskbar_progress,
            Item::TaskbarTitle => cfg.taskbar_title = !cfg.taskbar_title,
            Item::DiscordPresence => cfg.discord_presence = !cfg.discord_presence,
            Item::BuiltinPlayer => cfg.builtin_player = !cfg.builtin_player,
            Item::Browse => cfg.browse = !cfg.browse,
            Item::Language => {
                let n = (self.choice(cfg, 0) as i32 + d).rem_euclid(LANGS.len() as i32) as usize;
                self.set_choice(cfg, n);
            }
            Item::VizEnabled => cfg.viz_enabled = !cfg.viz_enabled,
            Item::VizFps => {
                const STEPS: [u32; 4] = [30, 60, 120, 0];
                let i = STEPS.iter().position(|v| *v == cfg.viz_fps).unwrap_or(1) as i32;
                let n = (i + d).rem_euclid(STEPS.len() as i32) as usize;
                cfg.viz_fps = STEPS[n];
            }
            Item::FpsLimit => {
                let i = LIMITS.iter().position(|v| *v == cfg.fps_limit).unwrap_or(0) as i32;
                cfg.fps_limit = LIMITS[(i + d).rem_euclid(LIMITS.len() as i32) as usize];
            }
            Item::VizCategory => {
                let c = crate::viz::Category::parse_pub(&cfg.viz_category);
                let n = if d >= 0 { c.next() } else { c.prev() };
                cfg.viz_category = n.key().to_string();
            }
            Item::VizShaders => cfg.viz_preset_shaders = !cfg.viz_preset_shaders,
            Item::UpdateCheck => cfg.update_check = !cfg.update_check,
            Item::Appearance => {
                cfg.appearance = crate::theme::Appearance::parse(&cfg.appearance).next(d).key().to_string()
            }
            Item::AccentFollow => cfg.accent_follow = !cfg.accent_follow,
            // 到底就停，跟滑桿一樣
            Item::FontScale => cfg.font_scale = zoom_of((zoom_step(cfg.font_scale) as i32 + d).max(0) as usize),
            Item::UiScale => cfg.ui_scale = zoom_of((zoom_step(cfg.ui_scale) as i32 + d).max(0) as usize),
            Item::FontCjk
            | Item::FontLatin
            | Item::FontPv
            | Item::Device
            | Item::Refresh
            | Item::SpotifyStatus
            | Item::Version
            | Item::DataDir
            | Item::About
            | Item::MiniRecall => {}
        }
    }

    /// 在設定視窗裡用什麼控件
    pub fn control(self) -> Control {
        match self {
            Item::Sort
            | Item::Screen
            | Item::VizFps
            | Item::VizCategory
            | Item::Appearance
            | Item::FpsLimit
            | Item::LyricsPvV2
            | Item::LyricsDiscSide
            | Item::Language => Control::Choice,
            // 自動加十種風格，十一格；值寫風格名
            Item::LyricsPvLook => Control::Slider { steps: PV_LOOKS.len() + 1, ticks: true },
            // 一格 25%，0%～150%
            Item::LyricsPvMotion => Control::Slider { steps: PV_MOTION_STEPS, ticks: true },
            // 一格 5%，0%～80%
            Item::LyricsPvDim => Control::Slider { steps: PV_DIM_STEPS, ticks: false },
            // 一格 10%，50%～200%
            Item::CoverScale => Control::Slider { steps: 16, ticks: false },
            // 一格 100ms，±3 秒
            Item::LyricsOffset => Control::Slider { steps: 61, ticks: false },
            Item::VinylRpm => Control::Slider { steps: RPM_STEPS.len(), ticks: true },
            Item::FontScale | Item::UiScale => Control::Slider { steps: ZOOM_STEPS, ticks: false },
            Item::Device
            | Item::Refresh
            | Item::SpotifyStatus
            | Item::Version
            | Item::DataDir
            | Item::About
            | Item::MiniRecall
            | Item::FontCjk
            | Item::FontLatin
            | Item::FontPv => Control::Button,
            _ => Control::Switch,
        }
    }

    /// 開關現在是不是開著（不是開關的回 false）
    pub fn is_on(self, cfg: &Config) -> bool {
        let has = |k: &str| cfg.f11_modes.iter().any(|m| m == k);
        match self {
            Item::FlowFollow => cfg.flow_follow,
            Item::StartFullscreen => cfg.start_fullscreen,
            Item::F11One => has("one"),
            Item::F11Span => has("span"),
            Item::LyricsTraditional => cfg.lyrics_traditional,
            Item::Ktv => cfg.ktv,
            Item::LyricsPv => cfg.lyrics_pv,
            Item::LyricsPvGeo => cfg.lyrics_pv_geo,
            Item::LyricsPvWord => cfg.lyrics_pv_word,
            Item::LyricsPvBeat => cfg.lyrics_pv_beat,
            Item::LyricsPvIdle => cfg.lyrics_pv_idle,
            Item::LyricsPvGrain => cfg.lyrics_pv_grain,
            Item::LyricsPvVignette => cfg.lyrics_pv_vignette,
            Item::LyricsPvFx => cfg.lyrics_pv_fx,
            Item::LyricsPvCaption => cfg.lyrics_pv_caption,
            Item::LyricsPvCards => cfg.lyrics_pv_cards,
            Item::LyricsFold => cfg.lyrics_fold,
            Item::LyricsDisc => cfg.lyrics_disc,
            Item::LyricsDiscSwap => cfg.lyrics_disc_swap,
            Item::LyricsFlow => cfg.lyrics_flow,
            Item::LyricsAutoalign => cfg.lyrics_autoalign,
            Item::LyricsVerify => cfg.lyrics_verify,
            Item::LyricsWordFill => cfg.lyrics_wordfill,
            Item::Vinyl => cfg.vinyl,
            Item::MiniEnabled => cfg.mini_enabled,
            Item::MiniLocked => cfg.mini_locked,
            Item::MiniLyrics => cfg.mini_lyrics,
            Item::CloseToTray => cfg.close_to_tray,
            Item::TaskbarProgress => cfg.taskbar_progress,
            Item::TaskbarTitle => cfg.taskbar_title,
            Item::DiscordPresence => cfg.discord_presence,
            Item::BuiltinPlayer => cfg.builtin_player,
            Item::Browse => cfg.browse,
            Item::VizEnabled => cfg.viz_enabled,
            Item::VizShaders => cfg.viz_preset_shaders,
            Item::UpdateCheck => cfg.update_check,
            Item::AccentFollow => cfg.accent_follow,
            _ => false,
        }
    }

    /// 分段控制的選項。`screens` 是現在接著幾個螢幕
    pub fn choices(self, screens: usize) -> Vec<String> {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect();
        match self {
            Item::Sort => v(&[tr("加入時間"), tr("專輯名"), tr("演出者"), tr("年份")]),
            Item::Screen => std::iter::once(tr("自動").to_string()).chain((1..=screens.max(1)).map(|i| i.to_string())).collect(),
            Item::VizFps => v(&["30", "60", "120", tr("不限")]),
            Item::VizCategory => VIZ_CATS.iter().map(|c| c.label().to_string()).collect(),
            Item::Appearance => APPEARANCES.iter().map(|a| a.label().to_string()).collect(),
            Item::FpsLimit => v(&[tr("跟隨螢幕"), "120", "60", "30"]),
            Item::LyricsPvV2 => v(&["PV1", "PV2"]),
            Item::LyricsDiscSide => v(&[tr("左側"), tr("右側")]),
            Item::Language => std::iter::once(tr("自動")).chain(crate::i18n::NAMES).map(str::to_string).collect(),
            _ => Vec::new(),
        }
    }

    /// 分段控制選在第幾段。設定檔裡的值不在選項裡（例如螢幕拔掉了）就是第 0 段
    pub fn choice(self, cfg: &Config, screens: usize) -> usize {
        let i = match self {
            Item::Sort => SORTS.iter().position(|v| *v == cfg.sort),
            Item::Screen => Some(cfg.screen.map_or(0, |i| i as usize + 1)),
            Item::VizFps => FPS.iter().position(|v| *v == cfg.viz_fps),
            Item::VizCategory => {
                let c = crate::viz::Category::parse_pub(&cfg.viz_category);
                VIZ_CATS.iter().position(|v| *v == c)
            }
            Item::Appearance => {
                let a = crate::theme::Appearance::parse(&cfg.appearance);
                APPEARANCES.iter().position(|v| *v == a)
            }
            Item::FpsLimit => LIMITS.iter().position(|v| *v == cfg.fps_limit),
            Item::LyricsPvV2 => Some(cfg.lyrics_pv_v2 as usize),
            Item::LyricsDiscSide => Some(!cfg.lyrics_disc_left as usize),
            Item::Language => LANGS.iter().position(|v| *v == cfg.language),
            _ => None,
        };
        i.filter(|i| *i < self.choices(screens).len()).unwrap_or(0)
    }

    pub fn set_choice(self, cfg: &mut Config, i: usize) {
        match self {
            Item::Sort => cfg.sort = SORTS.get(i).unwrap_or(&SORTS[0]).to_string(),
            Item::Screen => cfg.screen = i.checked_sub(1).map(|i| i as u32),
            Item::VizFps => cfg.viz_fps = *FPS.get(i).unwrap_or(&FPS[1]),
            Item::VizCategory => cfg.viz_category = VIZ_CATS.get(i).unwrap_or(&VIZ_CATS[0]).key().to_string(),
            Item::Appearance => cfg.appearance = APPEARANCES.get(i).copied().unwrap_or_default().key().to_string(),
            Item::FpsLimit => cfg.fps_limit = *LIMITS.get(i).unwrap_or(&LIMITS[0]),
            Item::LyricsPvV2 => cfg.lyrics_pv_v2 = i >= 1,
            Item::LyricsDiscSide => cfg.lyrics_disc_left = i == 0,
            Item::Language => cfg.language = LANGS.get(i).unwrap_or(&LANGS[0]).to_string(),
            _ => {}
        }
    }

    /// 滑桿停在第幾格。不在格上的（Python 版拉出來的 7 rpm 之類）取最近的那格
    pub fn step(self, cfg: &Config) -> usize {
        match self {
            Item::CoverScale => ((cfg.cover_scale * 10.0).round() as i32 - 5).clamp(0, 15) as usize,
            Item::LyricsOffset => ((cfg.lyrics_offset_ms.clamp(-3000, 3000) + 3000) as f64 / 100.0).round() as usize,
            Item::VinylRpm => RPM_STEPS
                .iter()
                .enumerate()
                .min_by(|a, b| (a.1 - cfg.vinyl_rpm).abs().total_cmp(&(b.1 - cfg.vinyl_rpm).abs()))
                .map_or(2, |(i, _)| i),
            Item::FontScale => zoom_step(cfg.font_scale),
            Item::UiScale => zoom_step(cfg.ui_scale),
            Item::LyricsPvLook => {
                crate::pv::style::Look::parse(&cfg.lyrics_pv_look).map_or(0, |l| PV_LOOKS.iter().position(|x| *x == l).map_or(0, |i| i + 1))
            }
            Item::LyricsPvMotion => ((cfg.lyrics_pv_motion * 4.0).round() as i32).clamp(0, PV_MOTION_STEPS as i32 - 1) as usize,
            Item::LyricsPvDim => ((cfg.lyrics_pv_dim * 20.0).round() as i32).clamp(0, PV_DIM_STEPS as i32 - 1) as usize,
            _ => 0,
        }
    }

    pub fn set_step(self, cfg: &mut Config, i: usize) {
        match self {
            Item::CoverScale => cfg.cover_scale = (i.min(15) + 5) as f32 / 10.0,
            Item::LyricsOffset => cfg.lyrics_offset_ms = i.min(60) as i64 * 100 - 3000,
            Item::VinylRpm => cfg.vinyl_rpm = RPM_STEPS[i.min(RPM_STEPS.len() - 1)],
            Item::FontScale => cfg.font_scale = zoom_of(i),
            Item::UiScale => cfg.ui_scale = zoom_of(i),
            Item::LyricsPvLook => {
                cfg.lyrics_pv_look = i.checked_sub(1).and_then(|i| PV_LOOKS.get(i)).map_or("auto", |l| l.key()).to_string()
            }
            Item::LyricsPvMotion => cfg.lyrics_pv_motion = i.min(PV_MOTION_STEPS - 1) as f32 / 4.0,
            Item::LyricsPvDim => cfg.lyrics_pv_dim = i.min(PV_DIM_STEPS - 1) as f32 / 20.0,
            _ => {}
        }
    }

    /// 設定視窗裡按鈕上寫的字
    pub fn button_label(self) -> &'static str {
        match self {
            Item::Device => tr("選擇…"),
            Item::Refresh => tr("重新整理"),
            Item::DataDir => tr("打開資料夾"),
            Item::About => tr("打開…"),
            Item::MiniRecall => tr("叫回來"),
            _ => "",
        }
    }

    /// 這一項要不要因為別的設定而停用（變淡、不能按）。
    /// 例如迷你視窗關著時，鎖定與歌詞沒有對象
    pub fn disabled(self, cfg: &Config) -> bool {
        match self {
            Item::MiniLocked | Item::MiniLyrics => !cfg.mini_enabled,
            Item::VinylRpm => !cfg.vinyl,
            Item::VizFps | Item::VizCategory | Item::VizShaders => !cfg.viz_enabled,
            // PV 分頁：文字 PV 關著時，其他選項沒有對象
            Item::LyricsPvV2
            | Item::LyricsPvLook
            | Item::LyricsPvMotion
            | Item::LyricsPvBeat
            | Item::LyricsPvIdle
            | Item::LyricsPvDim
            | Item::LyricsPvGrain
            | Item::LyricsPvVignette
            | Item::LyricsPvFx
            | Item::LyricsPvGeo
            | Item::LyricsPvWord
            | Item::LyricsPvCaption
            | Item::LyricsPvCards => !cfg.lyrics_pv,
            _ => false,
        }
    }

    /// 現在不顯示的列（不是停用：整列不畫、鍵盤也走不到）。只跟著別的開關才有意義的選項
    pub fn hidden(self, cfg: &Config) -> bool {
        // 手機上沒有的東西：視窗、螢幕、工作列、Discord、自動對齊（要 whisper 與錄音）、
        // 開資料夾、換 exe 的更新
        #[cfg(target_os = "android")]
        if matches!(
            self,
            Item::DiscordPresence
                | Item::BuiltinPlayer
                | Item::Browse
                | Item::StartFullscreen
                | Item::Screen
                | Item::F11One
                | Item::F11Span
                | Item::CloseToTray
                | Item::TaskbarProgress
                | Item::TaskbarTitle
                | Item::LyricsAutoalign
                | Item::LyricsVerify
                | Item::LyricsWordFill
                | Item::DataDir
                | Item::UpdateCheck
        ) {
            return true;
        }
        match self {
            // 簡中介面不做簡轉繁（見 `apply_language`），開關沒有對象
            Item::LyricsTraditional => crate::i18n::get() == crate::i18n::Lang::ZhCn,
            // PV2 才有的
            Item::LyricsPvGeo | Item::LyricsPvWord | Item::LyricsPvCaption | Item::LyricsPvCards => !cfg.lyrics_pv_v2,
            Item::LyricsVerify | Item::LyricsWordFill => !cfg.lyrics_autoalign,
            Item::LyricsDisc => !cfg.lyrics_fold,
            Item::LyricsDiscSide => !(cfg.lyrics_fold && cfg.lyrics_disc),
            Item::LyricsDiscSwap => !(cfg.lyrics_fold && cfg.lyrics_disc && cfg.vinyl),
            Item::FontPv => !cfg.lyrics_pv,
            _ => false,
        }
    }

    /// 改一個值。設定視窗與鍵盤都經過這裡
    pub fn apply(self, cfg: &mut Config, e: Edit) {
        match e {
            Edit::Cycle(d) => self.cycle(cfg, d),
            Edit::Choice(i) => self.set_choice(cfg, i),
            Edit::Step(i) => self.set_step(cfg, i),
            Edit::Press => {
                if self.control() == Control::Switch {
                    self.cycle(cfg, 1)
                }
            }
        }
    }
}

/// 設定視窗裡一項用的控件
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Switch,
    /// 分段控制
    Choice,
    /// `steps` 格（含兩端）；`ticks` 要不要畫刻度
    Slider { steps: usize, ticks: bool },
    Button,
}

/// 對一項做的事
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edit {
    /// 換下一個值（鍵盤左右、舊面板）
    Cycle(i32),
    /// 分段控制選第幾段
    Choice(usize),
    /// 滑桿拉到第幾格
    Step(usize),
    /// 按一下：開關切換、按鈕觸發
    Press,
}

const PV_LOOKS: [crate::pv::style::Look; 10] = crate::pv::style::LOOKS;
const LANGS: [&str; 4] = crate::i18n::KEYS;
const PV_MOTION_STEPS: usize = 7;
const PV_DIM_STEPS: usize = 17;
const SORTS: [&str; 4] = ["added", "name", "artist", "year"];
const FPS: [u32; 4] = [30, 60, 120, 0];
/// 畫面更新率上限的選項，0 = 跟隨螢幕
const LIMITS: [u32; 4] = [0, 120, 60, 30];
/// 順序照 `Category::next`（web 版 viz.js 的 CATS）
const VIZ_CATS: [crate::viz::Category; 5] = {
    use crate::viz::Category as C;
    [C::All, C::Fav, C::Retro, C::Mid, C::Flashy]
};
const APPEARANCES: [crate::theme::Appearance; 3] = {
    use crate::theme::Appearance as A;
    [A::Dark, A::Light, A::Auto]
};

/// 設定視窗的分頁
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    Account,
    Display,
    Lyrics,
    Pv,
    Vinyl,
    Mini,
    Viz,
    About,
}

#[cfg(not(target_os = "android"))]
pub const PAGES: [Page; 8] = [Page::Account, Page::Display, Page::Lyrics, Page::Pv, Page::Vinyl, Page::Mini, Page::Viz, Page::About];
/// 手機沒有迷你視窗與 MilkDrop
#[cfg(target_os = "android")]
pub const PAGES: [Page; 6] = [Page::Account, Page::Display, Page::Lyrics, Page::Pv, Page::Vinyl, Page::About];

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Page::Account => tr("帳號與播放"),
            Page::Display => tr("顯示"),
            Page::Lyrics => tr("歌詞"),
            Page::Pv => "PV",
            Page::Vinyl => tr("唱片"),
            Page::Mini => tr("迷你視窗"),
            Page::Viz => tr("視覺效果"),
            Page::About => tr("關於與更新"),
        }
    }

    /// 頁裡的分組：（標題, 項目）。標題空字串就不畫
    pub fn groups(self) -> &'static [(&'static str, &'static [Item])] {
        use Item as I;
        match self {
            Page::Account => const { &[(tk("帳號"), &[I::SpotifyStatus]), (tk("播放"), &[I::Device, I::BuiltinPlayer, I::Browse, I::Refresh]), ("Discord", &[I::DiscordPresence])] },
            Page::Display => const {
                &[
                ("", &[I::Language]),
                (tk("封面流"), &[I::Sort, I::CoverScale, I::FlowFollow]),
                (tk("視窗"), &[I::StartFullscreen, I::Screen, I::F11One, I::F11Span, I::CloseToTray, I::TaskbarProgress, I::TaskbarTitle]),
                (tk("文字與大小"), &[I::FontCjk, I::FontLatin, I::FontPv, I::FontScale, I::UiScale]),
                (tk("顏色"), &[I::Appearance, I::AccentFollow]),
                (tk("進階"), &[I::FpsLimit]),
                ]
            },
            Page::Lyrics => const { &[("", &[I::LyricsOffset, I::LyricsAutoalign, I::LyricsVerify, I::LyricsWordFill, I::LyricsTraditional, I::Ktv, I::LyricsFold, I::LyricsDisc, I::LyricsDiscSide, I::LyricsDiscSwap, I::LyricsFlow])] },
            Page::Pv => const {
                &[
                ("", &[I::LyricsPv, I::LyricsPvV2, I::LyricsPvLook]),
                (tk("動態"), &[I::LyricsPvMotion, I::LyricsPvBeat, I::LyricsPvIdle]),
                (tk("畫面"), &[I::LyricsPvDim, I::LyricsPvGrain, I::LyricsPvVignette, I::LyricsPvFx]),
                ("PV2", &[I::LyricsPvGeo, I::LyricsPvWord, I::LyricsPvCaption, I::LyricsPvCards]),
                ]
            },
            Page::Vinyl => const { &[("", &[I::Vinyl, I::VinylRpm])] },
            Page::Mini => const { &[("", &[I::MiniEnabled, I::MiniLocked, I::MiniLyrics, I::MiniRecall])] },
            Page::Viz => const { &[("", &[I::VizEnabled]), ("MilkDrop", &[I::VizFps, I::VizCategory, I::VizShaders])] },
            Page::About => const { &[(tk("更新"), &[I::Version, I::UpdateCheck]), ("", &[I::DataDir, I::About])] },
        }
    }

    /// 頁裡所有項目，由上往下
    pub fn items(self) -> Vec<Item> {
        self.groups().iter().flat_map(|(_, it)| it.iter().copied()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f11_開關維持固定順序() {
        let mut cfg = Config::default();
        Item::F11One.cycle(&mut cfg, 1);
        assert_eq!(cfg.f11_modes, vec!["span".to_string()]);
        Item::F11One.cycle(&mut cfg, 1);
        assert_eq!(cfg.f11_modes, vec!["one".to_string(), "span".to_string()]);
    }

    #[test]
    fn 轉速從最近的刻度開始而且_33_顯示成分數() {
        let mut cfg = Config { vinyl_rpm: 7.0, ..Default::default() };
        Item::VinylRpm.cycle(&mut cfg, 1);
        assert_eq!(cfg.vinyl_rpm, 10.0);
        cfg.vinyl_rpm = 20.0;
        Item::VinylRpm.cycle(&mut cfg, 1);
        assert_eq!(rpm_label(cfg.vinyl_rpm), "33⅓ rpm");
    }

    #[test]
    fn 舊面板每一項在設定視窗都找得到而且只出現一次() {
        let all: Vec<Item> = PAGES.iter().flat_map(|p| p.items()).collect();
        for it in ITEMS {
            assert_eq!(all.iter().filter(|x| *x == it).count(), 1, "{it:?}");
        }
        assert_eq!(all.len(), ITEMS.len() + 38, "多出來的只有封面流自動回位、收起左側面板、放大唱片、大唱片位置、換歌時更換唱片、流動背景、語言、外觀、強調色、叫回迷你視窗、三個字型、字型大小、介面大小、文字 PV 與 PV 分頁共十四列、自動對齊、比對歌詞、逐句補逐字、更新率上限、工作列的進度、曲名、Discord、內建播放與線上瀏覽");
    }

    #[test]
    fn 分段與滑桿的值來回一致() {
        let mut cfg = Config::default();
        for p in PAGES {
            for it in p.items() {
                match it.control() {
                    Control::Choice => {
                        for i in 0..it.choices(3).len() {
                            it.set_choice(&mut cfg, i);
                            assert_eq!(it.choice(&cfg, 3), i, "{it:?} 第 {i} 段");
                        }
                    }
                    Control::Slider { steps, .. } => {
                        for i in 0..steps {
                            it.set_step(&mut cfg, i);
                            assert_eq!(it.step(&cfg), i, "{it:?} 第 {i} 格");
                        }
                    }
                    _ => {}
                }
            }
        }
        // 設定檔指到不存在的螢幕：當成「自動」
        cfg.screen = Some(5);
        assert_eq!(Item::Screen.choice(&cfg, 2), 0);
        // 開關按一下就是切換
        let on = Item::Ktv.is_on(&cfg);
        Item::Ktv.apply(&mut cfg, Edit::Press);
        assert_eq!(Item::Ktv.is_on(&cfg), !on);
    }

    #[test]
    fn 字型與介面大小一格_5_百分比而且到底就停() {
        let mut cfg = Config::default();
        assert_eq!(Item::FontScale.step(&cfg), 4, "100% 是第 5 格");
        Item::FontScale.set_step(&mut cfg, 0);
        assert_eq!(cfg.font_scale, 0.8);
        Item::FontScale.cycle(&mut cfg, -1);
        assert_eq!(cfg.font_scale, 0.8);
        Item::UiScale.set_step(&mut cfg, ZOOM_STEPS - 1);
        assert_eq!(cfg.ui_scale, 1.5);
        Item::UiScale.cycle(&mut cfg, 1);
        assert_eq!(cfg.ui_scale, 1.5);
        assert_eq!(Item::UiScale.value(&cfg, false, "", "", ""), "150%");
    }

    #[test]
    fn 封面流自動回位_舊設定檔沒有這項也是開的() {
        let mut cfg: Config = serde_json::from_str(r#"{"sort":"name"}"#).unwrap();
        assert!(Item::FlowFollow.is_on(&cfg));
        Item::FlowFollow.apply(&mut cfg, Edit::Press);
        assert!(!cfg.flow_follow);
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!back.flow_follow, "關掉要存得住");
    }

    #[test]
    fn 封面大小到頂繞回最小() {
        let mut cfg = Config { cover_scale: 2.0, ..Default::default() };
        Item::CoverScale.cycle(&mut cfg, 1);
        assert_eq!(cfg.cover_scale, 0.5);
        Item::CoverScale.cycle(&mut cfg, -1);
        assert_eq!(cfg.cover_scale, 2.0);
    }
}
