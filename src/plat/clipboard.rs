//! Android 版剪貼簿：介面跟 `src/clipboard.rs` 一樣，交給 Java 端的 ClipboardManager。

pub fn get_text() -> Option<String> {
    crate::droid::clip_get()
}

pub fn set_text(s: &str) -> bool {
    crate::droid::clip_set(s)
}
