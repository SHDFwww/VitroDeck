//! Android 版沒有系統列：介面跟 `src/tray.rs` 一樣，什麼都不做。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Cmd {
    Open,
    Mini,
    MiniLock,
    MiniRecall,
    Quit,
}

pub type Item = Option<(String, Option<bool>, Cmd)>;

pub fn running() -> bool {
    false
}

/// 加不上圖示：呼叫端就不會攔關閉鈕
pub fn start(_on_cmd: impl Fn(Cmd) + Send + 'static, _menu: impl Fn() -> Vec<Item> + Send + 'static) -> bool {
    false
}

pub fn stop() {}

pub fn set_tip(_text: &str) {}
