//! 內建播放向 Windows 登記成媒體播放程式：鍵盤的媒體鍵、耳機上的按鍵、音量面板旁的播放控制才找得到它。
//!
//! Soloist 自己不登記，以前靠 Spotify 登記的那份。只在內建播放開著時用（`soloist.rs` 拿著它），
//! 播放的是 Spotify 本機或別的裝置時收起來，免得搶走 Spotify 的媒體鍵。
//!
//! 登記要綁一個視窗。主視窗會縮小、藏起來，所以另外開一個看不見的，跟它的訊息迴圈一起待在自己的執行緒。

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus as Status, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs as SeekArgs,
    SystemMediaTransportControls as Controls, SystemMediaTransportControlsButton as Button,
    SystemMediaTransportControlsButtonPressedEventArgs as ButtonArgs, SystemMediaTransportControlsTimelineProperties as Timeline,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, WINDOW_EX_STYLE, WM_APP, WM_QUIT, WS_OVERLAPPED,
};
use windows::core::{HSTRING, factory, w};

use crate::player::Cmd;

/// 播放中多久更新一次位置。官方建議 5 秒，中間由 Windows 自己推
const EVERY: Duration = Duration::from_secs(5);
/// 位置跟推算的差多少算是跳轉過
const JUMP_MS: i64 = 1500;

/// 要給 Windows 看的
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Show {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 封面的公開網址
    pub art: String,
    pub playing: bool,
    pub pos_ms: i64,
    pub len_ms: i64,
}

impl Show {
    /// 除了位置以外都一樣
    fn same(&self, o: &Show) -> bool {
        Show { pos_ms: 0, ..self.clone() } == Show { pos_ms: 0, ..o.clone() }
    }
}

/// 該不該送：內容變了、跳轉過、或播放中隔了夠久
fn due(sent: Option<&(Option<Show>, Instant)>, new: Option<&Show>, now: Instant) -> bool {
    let Some((old, at)) = sent else { return new.is_some() };
    match (old, new) {
        (None, None) => false,
        (Some(a), Some(b)) if a.same(b) => {
            let gone = now - *at;
            let expect = a.pos_ms + if a.playing { gone.as_millis() as i64 } else { 0 };
            (b.pos_ms - expect).abs() > JUMP_MS || (b.playing && gone >= EVERY)
        }
        _ => true,
    }
}

pub struct MediaKeys {
    tx: Sender<Option<Show>>,
    thread: u32,
    worker: Option<JoinHandle<()>>,
    sent: Option<(Option<Show>, Instant)>,
}

impl MediaKeys {
    /// 按鍵照平常的控制指令送回 poller。登記不了回 `None`，播放不受影響
    pub fn start(cmds: Sender<Cmd>) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        let (up, ready) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("mediakeys".into())
            .spawn(move || {
                crate::smtc::init_apartment();
                if let Err(e) = run(&rx, cmds, &up) {
                    crate::warn!("媒體鍵登記不了：{e}");
                }
            })
            .ok()?;
        // 登記失敗時那頭直接結束，這裡收到的是斷線
        let thread = ready.recv().ok()?;
        Some(Self { tx, thread, worker: Some(worker), sent: None })
    }

    /// 每輪都可以叫，沒變就什麼都不做。`None` = 收起來
    pub fn update(&mut self, show: Option<Show>) {
        let now = Instant::now();
        if due(self.sent.as_ref(), show.as_ref(), now) {
            let _ = self.tx.send(show.clone());
            self.post(WM_APP);
            self.sent = Some((show, now));
        }
    }

    fn post(&self, msg: u32) {
        // SAFETY: 只送一個訊息編號；執行緒已經結束的話會失敗，不用管
        unsafe {
            let _ = PostThreadMessageW(self.thread, msg, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        self.post(WM_QUIT);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn run(rx: &Receiver<Option<Show>>, cmds: Sender<Cmd>, up: &Sender<u32>) -> windows::core::Result<()> {
    // SAFETY: 視窗只在這條執行緒上建立、收訊息、拆掉
    unsafe {
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("VitroDeck"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, None, None)?;
        let made = factory::<Controls, ISystemMediaTransportControlsInterop>()
            .and_then(|f| f.GetForWindow::<Controls>(hwnd))
            .and_then(|c| listen(&c, cmds).map(|()| c));
        let c = match made {
            Ok(c) => c,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                return Err(e);
            }
        };
        let _ = up.send(GetCurrentThreadId());
        let mut msg = MSG::default();
        let mut art = String::new();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message != WM_APP || !msg.hwnd.is_invalid() {
                DispatchMessageW(&msg);
                continue;
            }
            // 積了好幾份就只看最新的
            if let Some(show) = rx.try_iter().last()
                && let Err(e) = put(&c, show.as_ref(), &mut art)
            {
                crate::warn!("媒體控制更新不了：{e}");
            }
        }
        let _ = put(&c, None, &mut art);
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

/// 接按鍵。回呼在系統的執行緒上跑，只把指令送出去
fn listen(c: &Controls, cmds: Sender<Cmd>) -> windows::core::Result<()> {
    c.SetIsEnabled(false)?;
    c.SetIsPlayEnabled(true)?;
    c.SetIsPauseEnabled(true)?;
    c.SetIsStopEnabled(true)?;
    c.SetIsNextEnabled(true)?;
    c.SetIsPreviousEnabled(true)?;
    let tx = cmds.clone();
    c.ButtonPressed(&TypedEventHandler::<Controls, ButtonArgs>::new(move |_, a| {
        if let Some(cmd) = a.as_ref().and_then(|a| a.Button().ok()).and_then(cmd_of) {
            let _ = tx.send(cmd);
        }
        Ok(())
    }))?;
    c.PlaybackPositionChangeRequested(&TypedEventHandler::<Controls, SeekArgs>::new(move |_, a| {
        if let Some(t) = a.as_ref().and_then(|a| a.RequestedPlaybackPosition().ok()) {
            let _ = cmds.send(Cmd::Seek(t.Duration / 10_000));
        }
        Ok(())
    }))?;
    Ok(())
}

fn cmd_of(b: Button) -> Option<Cmd> {
    Some(match b {
        Button::Play => Cmd::Play,
        Button::Pause | Button::Stop => Cmd::Pause,
        Button::Next => Cmd::Next,
        Button::Previous => Cmd::Prev,
        _ => return None,
    })
}

/// `art` 是上次給過的封面網址，沒換就不重給（給了 Windows 會重抓一次）
fn put(c: &Controls, show: Option<&Show>, art: &mut String) -> windows::core::Result<()> {
    let Some(s) = show else {
        c.SetPlaybackStatus(Status::Closed)?;
        c.DisplayUpdater()?.ClearAll()?;
        art.clear();
        return c.SetIsEnabled(false);
    };
    c.SetIsEnabled(true)?;
    c.SetPlaybackStatus(if s.playing { Status::Playing } else { Status::Paused })?;
    let d = c.DisplayUpdater()?;
    d.SetType(MediaPlaybackType::Music)?;
    let m = d.MusicProperties()?;
    m.SetTitle(&HSTRING::from(&s.title))?;
    m.SetArtist(&HSTRING::from(&s.artist))?;
    m.SetAlbumTitle(&HSTRING::from(&s.album))?;
    if *art != s.art {
        art.clone_from(&s.art);
        let pic = Uri::CreateUri(&HSTRING::from(&s.art)).and_then(|u| RandomAccessStreamReference::CreateFromUri(&u));
        d.SetThumbnail(pic.ok().as_ref())?;
    }
    d.Update()?;
    let t = Timeline::new()?;
    let at = |ms: i64| TimeSpan { Duration: ms.max(0) * 10_000 };
    t.SetStartTime(at(0))?;
    t.SetMinSeekTime(at(0))?;
    t.SetEndTime(at(s.len_ms))?;
    t.SetMaxSeekTime(at(s.len_ms))?;
    t.SetPosition(at(s.pos_ms.min(s.len_ms)))?;
    c.UpdateTimelineProperties(&t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 內容變了或跳轉才送_播放中五秒補一次() {
        let t = Instant::now();
        let s = |title: &str, playing, pos_ms| Some(Show { title: title.into(), playing, pos_ms, len_ms: 200_000, ..Default::default() });
        let due = |old: Option<Show>, new: Option<Show>, ms: u64| super::due(Some(&(old, t)), new.as_ref(), t + Duration::from_millis(ms));
        assert!(!super::due(None, None, t), "一開始沒東西就不用送");
        assert!(super::due(None, s("a", false, 0).as_ref(), t));
        assert!(!due(s("a", true, 0), s("a", true, 900), 900), "照時間走的不送");
        assert!(due(s("a", true, 0), s("a", true, 60_000), 900), "跳轉");
        assert!(due(s("a", true, 0), s("a", true, 5000), 5000));
        assert!(!due(s("a", false, 3000), s("a", false, 3000), 60_000), "暫停時不用補");
        assert!(due(s("a", true, 0), s("a", false, 900), 900) && due(s("a", true, 0), s("b", true, 0), 900));
        assert!(due(s("a", true, 0), None, 900) && !due(None, None, 60_000));
    }

    #[test]
    fn 按鍵對到控制指令() {
        assert!(matches!(cmd_of(Button::Play), Some(Cmd::Play)));
        assert!(matches!(cmd_of(Button::Stop), Some(Cmd::Pause)));
        assert!(matches!(cmd_of(Button::Next), Some(Cmd::Next)));
        assert!(cmd_of(Button::Record).is_none());
    }
}
