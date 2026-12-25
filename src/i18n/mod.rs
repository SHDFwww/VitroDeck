//! 介面語言：繁體中文（原文）、簡體中文、英文。
//!
//! 程式裡寫的繁中原文就是索引鍵，另外兩種語言在 [`table`]。要翻的字串包一層：
//! - [`tr`]：固定字串
//! - [`trf`]：有 `{0}`、`{1}` 的字串。數字的格式（小數位、正負號）呼叫端先做好
//! - [`tk`]：`const` 陣列裡的字串，原樣回傳，只是讓測試掃得到；畫的時候再 `tr`
//!
//! 只翻**介面**的字。曲名、歌詞、裝置名稱這些資料，與診斷日誌都不經過這裡。
//! 表裡沒有的鍵照繁中原文回（測試會擋，見下面）。

mod table;

use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lang {
    #[default]
    ZhTw,
    ZhCn,
    En,
}

/// 設定的 `language` 可以存的值，順序就是設定視窗分段控制的順序
pub const KEYS: [&str; 4] = ["auto", "zh-TW", "zh-CN", "en"];

/// 語言名稱用它自己的文字寫，不翻譯（看不懂目前介面語言的人才找得到自己的）
pub const TRADITIONAL_NAME: &str = "繁體中文";
pub const SIMPLIFIED_NAME: &str = "简体中文";
pub const NAMES: [&str; 3] = [TRADITIONAL_NAME, SIMPLIFIED_NAME, "English"];

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn get() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::ZhCn,
        2 => Lang::En,
        _ => Lang::ZhTw,
    }
}

pub fn set(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

/// 設定值換成實際語言。`auto`（與看不懂的值）跟系統
pub fn resolve(setting: &str) -> Lang {
    match setting {
        "zh-TW" => Lang::ZhTw,
        "zh-CN" => Lang::ZhCn,
        "en" => Lang::En,
        _ => system(),
    }
}

/// 語言標籤（`zh-TW`、`zh-Hans-CN`、`en-US`）對到支援的語言。
/// 中文先看字體（Hant／Hans），沒寫才看地區；中文以外一律英文
pub fn from_tag(tag: &str) -> Lang {
    let tag = tag.to_ascii_lowercase();
    let mut parts = tag.split(['-', '_']);
    if parts.next() != Some("zh") {
        return Lang::En;
    }
    let rest: Vec<&str> = parts.collect();
    if rest.contains(&"hant") {
        Lang::ZhTw
    } else if rest.contains(&"hans") {
        Lang::ZhCn
    } else if rest.iter().any(|r| matches!(*r, "tw" | "hk" | "mo")) {
        Lang::ZhTw
    } else {
        Lang::ZhCn
    }
}

/// 系統的顯示語言。問不到就當繁中（原文）
pub fn system() -> Lang {
    system_tag().map_or(Lang::ZhTw, |t| from_tag(&t))
}

/// Windows 的顯示語言（不是「地區格式」）：偏好清單的第一個
#[cfg(windows)]
fn system_tag() -> Option<String> {
    use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    use windows::core::PWSTR;
    let (mut n, mut len) = (0u32, 0u32);
    // SAFETY: 第一次只問長度；第二次的緩衝照那個長度配
    unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut n, None, &mut len).ok()?;
        let mut buf = vec![0u16; len as usize];
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut n, Some(PWSTR(buf.as_mut_ptr())), &mut len).ok()?;
        let first: Vec<u16> = buf.into_iter().take_while(|c| *c != 0).collect();
        (!first.is_empty()).then(|| String::from_utf16_lossy(&first))
    }
}

#[cfg(target_os = "android")]
fn system_tag() -> Option<String> {
    crate::droid::locale_tag()
}

#[cfg(not(any(windows, target_os = "android")))]
fn system_tag() -> Option<String> {
    std::env::var("LANG").ok()
}

static MAP: LazyLock<HashMap<&'static str, (&'static str, &'static str)>> =
    LazyLock::new(|| table::TABLE.iter().map(|(tw, cn, en)| (*tw, (*cn, *en))).collect());

fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    let (cn, en) = MAP.get(key)?;
    match lang {
        Lang::ZhTw => None,
        Lang::ZhCn => Some(cn),
        Lang::En => Some(en),
    }
}

/// 目前語言的字串
pub fn tr(key: &str) -> &str {
    lookup(get(), key).unwrap_or(key)
}

/// 同 [`tr`]，再把 `{0}`、`{1}` 換成 `args`
pub fn trf(key: &str, args: &[&dyn Display]) -> String {
    fill(tr(key), args)
}

/// `const` 裡的翻譯鍵：原樣回傳
pub const fn tk(key: &'static str) -> &'static str {
    key
}

/// 一次掃完：代進去的字裡剛好有 `{1}`（曲名之類）不會被再換一次
fn fill(s: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let slot = after.find('}').and_then(|j| Some((after[..j].parse::<usize>().ok()?, j)));
        match slot {
            Some((n, j)) if n < args.len() => {
                let _ = write!(out, "{}", args[n]);
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn 語言標籤() {
        for t in ["zh-TW", "zh-HK", "zh-MO", "zh-Hant-CN", "zh_TW"] {
            assert_eq!(from_tag(t), Lang::ZhTw, "{t}");
        }
        for t in ["zh-CN", "zh-SG", "zh", "zh-Hans-HK"] {
            assert_eq!(from_tag(t), Lang::ZhCn, "{t}");
        }
        for t in ["en-US", "ja-JP", "ko-KR", ""] {
            assert_eq!(from_tag(t), Lang::En, "{t}");
        }
        assert_eq!(resolve("en"), Lang::En);
    }

    #[test]
    fn 代入參數() {
        assert_eq!(fill("{1} of {0}", &[&3, &"a"]), "a of 3");
        assert_eq!(fill("{0}／{1}", &[&"{1}", &"x"]), "{1}／x");
        assert_eq!(fill("{x} {", &[&1]), "{x} {");
    }

    /// 掃 `src/` 裡所有 `tr("…")`、`trf("…"`、`tk("…")` 的字面值
    fn used_keys() -> HashSet<String> {
        fn walk(dir: &std::path::Path, out: &mut HashSet<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().is_some_and(|n| n != "i18n") {
                        walk(&p, out);
                    }
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let s = std::fs::read_to_string(&p).unwrap();
                    // 只看有引用這個模組的檔：別處剛好叫 `tr` 的東西不算
                    if !s.contains("i18n::") {
                        continue;
                    }
                    let re = regex::Regex::new(r#"\b(?:tr|trf|tk)\(\s*"((?:\\.|[^"\\])*)""#).unwrap();
                    for c in re.captures_iter(&s) {
                        out.insert(c[1].replace(r"\\", "\\").replace("\\\"", "\""));
                    }
                }
            }
        }
        let mut out = HashSet::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    #[test]
    fn 用到的字串表裡都有() {
        let used = used_keys();
        assert!(used.len() > 200, "掃到的太少（{}），掃描規則壞了", used.len());
        let mut missing: Vec<&String> = used.iter().filter(|k| !MAP.contains_key(k.as_str())).collect();
        missing.sort();
        assert!(missing.is_empty(), "表裡缺：{missing:#?}");
    }

    #[test]
    fn 表裡沒有重複的鍵() {
        let mut seen = HashSet::new();
        for (k, _, _) in table::TABLE {
            assert!(seen.insert(k), "重複：{k}");
        }
    }

    fn slots(s: &str) -> Vec<&str> {
        let mut v: Vec<&str> = s.match_indices('{').filter_map(|(i, _)| s[i..].find('}').map(|j| &s[i..=i + j])).collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn 佔位符三種語言一致() {
        for (tw, cn, en) in table::TABLE {
            assert_eq!(slots(tw), slots(cn), "{tw}");
            assert_eq!(slots(tw), slots(en), "{tw}");
            assert!(!cn.is_empty() && !en.is_empty(), "{tw}");
        }
    }

    #[test]
    fn 簡中沒有漏掉的繁體字() {
        for (tw, cn, _) in table::TABLE {
            // tw2s 把簡中本來就對的「么」當成「幺」的異體
            assert_eq!(&crate::zh::tw2s(cn).replace('幺', "么"), cn, "{tw}");
        }
    }
}
