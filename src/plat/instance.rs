//! Android 版的單一實例由 manifest 的 `launchMode="singleTask"` 負責：介面跟 `src/instance.rs` 一樣，什麼都不做。

pub fn claim(_port: u16) -> bool {
    true
}

pub fn listen(_on_activate: impl Fn() + Send + 'static) {}
