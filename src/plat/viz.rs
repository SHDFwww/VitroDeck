//! Android 版不移植 MilkDrop：介面跟 `src/viz.rs` 一樣的空殼，永遠是「沒有 preset」。
//! 設定檔讀進來時 `viz_enabled` 會被關掉（`config.rs`），所以視覺效果頁進不去。

#![allow(dead_code)]

use crate::audio;
use crate::config::Config;
use crate::gfx::{Gpu, Offscreen};

pub use crate::viz_cat::Category;

pub struct Viz {
    pub cat: Category,
    pub favourites: Vec<String>,
    pub locked: bool,
    pub message: String,
    pub entered: std::time::Instant,
}

impl Viz {
    pub fn new(cfg: &Config) -> Self {
        Self {
            cat: Category::parse(&cfg.viz_category),
            favourites: cfg.viz_favourites.clone(),
            locked: false,
            message: String::new(),
            entered: std::time::Instant::now(),
        }
    }
    pub fn ready(&self) -> bool {
        false
    }
    pub fn current_name(&self) -> &str {
        ""
    }
    pub fn count(&self) -> usize {
        0
    }
    pub fn position(&self) -> usize {
        0
    }
    pub fn take_load(&mut self) {}
    pub fn reshuffle(&mut self) {}
    pub fn enter(&mut self) {
        self.entered = std::time::Instant::now();
    }
    pub fn set_category(&mut self, c: Category) {
        self.cat = c;
    }
    pub fn current_item(&self) -> Option<usize> {
        None
    }
    pub fn item_name(&self, _i: usize) -> &str {
        ""
    }
    pub fn pool(&self) -> Vec<usize> {
        Vec::new()
    }
    pub fn show(&mut self, _item: usize, _blend: bool) {}
    pub fn toggle_favourite(&mut self) -> bool {
        false
    }
    pub fn toggle_favourite_of(&mut self, _name: &str) -> bool {
        false
    }
    pub fn is_favourite(&self) -> bool {
        false
    }
    pub fn is_favourite_name(&self, _n: &str) -> bool {
        false
    }
    pub fn set_shaders(&mut self, _on: bool) {}
    pub fn set_cap(&mut self, _fps: u32) {}
    pub fn step(&mut self, _d: i32) {}
    pub fn render(&mut self, _gpu: &Gpu, _enc: &mut wgpu::CommandEncoder, _out: &Offscreen, _spec: &audio::Shared, _dt: f64) -> bool {
        false
    }
}
