//! Android 沒有這條：交換鏈自己等垂直同步。介面跟 `src/vsync.rs` 一樣

use std::time::Duration;

#[derive(Default)]
pub struct VSync;

impl VSync {
    pub fn wait(&mut self, _window: &winit::window::Window, _slot: Duration) -> bool {
        false
    }
}
