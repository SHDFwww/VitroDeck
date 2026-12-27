//! Android 版沒有內建播放：介面跟 `src/soloist.rs` 一樣，永遠開不起來。

use std::sync::Arc;
use std::sync::mpsc::Sender;

use crate::config::{Config, Paths};
use crate::player::{Cmd, NowPlaying, Shared};

pub enum Soloist {}

pub fn pid() -> Option<u32> {
    None
}

pub fn start(_: &Config, _: &Paths, _: &Arc<Shared>, _: &Sender<Cmd>) -> Option<Soloist> {
    None
}

pub const KEY_URL: &str = "";

pub fn configured(_: &Config, _: &Paths, _: &Shared) -> bool {
    true
}

pub fn install(_: &Config, _: &Paths, _: &Arc<Shared>, _: &Sender<Cmd>) {}

pub fn valid_key(_: &str) -> Option<String> {
    None
}

pub fn save_key(_: &Config, _: &Paths, _: &Shared, _: &str) -> bool {
    false
}

impl Soloist {
    pub fn active(&self) -> bool {
        match *self {}
    }

    pub fn ready(&self) -> bool {
        match *self {}
    }

    pub fn now(&self) -> Option<NowPlaying> {
        match *self {}
    }

    pub fn last(&self) -> Option<NowPlaying> {
        match *self {}
    }

    pub fn control(&self, _: &Cmd) -> bool {
        match *self {}
    }

    pub fn want_queue(&self, _: bool) {
        match *self {}
    }

    pub fn claim(&self) {
        match *self {}
    }

    pub fn set_volume(&mut self, _: u8) -> bool {
        match *self {}
    }

    pub fn sync_keys(&mut self, _: Option<&NowPlaying>) {
        match *self {}
    }

    pub fn sync_volume(&mut self, _: bool) {
        match *self {}
    }
}
