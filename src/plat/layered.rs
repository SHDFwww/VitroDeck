//! Android 沒有分層視窗：介面跟 `src/layered.rs` 一樣，給迷你視窗編得過用（Android 不開迷你視窗）。

#![allow(dead_code)]

pub struct Layered;

impl Layered {
    pub fn new(_hwnd: isize) -> Self {
        Layered
    }

    pub fn set_locked(&self, _locked: bool) {}

    pub fn present(&mut self, _rgba: &[u8], _w: u32, _h: u32, _pos: Option<(i32, i32)>) -> anyhow::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Dwm,
    Layered,
}

pub fn pick_backend() -> Backend {
    Backend::Dwm
}
