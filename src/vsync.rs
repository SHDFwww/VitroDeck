//! 等視窗所在那台螢幕的垂直同步。
//!
//! 視窗模式的 Vulkan FIFO 等的是桌面合成的節拍，不一定是這台螢幕的：主螢幕 60 Hz、
//! 視窗在 240 Hz 的副螢幕上時，實測只剩 60 幀（2026-12-25）。所以交換鏈支援 Mailbox 時改用它
//! （視窗由桌面合成，不會撕裂），節拍改成這裡直接問那台螢幕。

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// 等不到（螢幕關了、遠端桌面）或等太久（可變更新率的螢幕會等新畫面才掃描）之後，多久再試一次
const RETRY: Duration = Duration::from_secs(10);
/// 連續幾次不對勁才放棄。偶爾一次是系統忙，不算
const STRIKES: u32 = 6;

#[derive(Default)]
pub struct VSync {
    /// 視窗在哪台螢幕、那台的輸出。換螢幕就重找
    out: Option<(HMONITOR, IDXGIOutput)>,
    strikes: u32,
    off_until: Option<Instant>,
}

impl VSync {
    /// 等到這個視窗那台螢幕的下一次垂直同步。`slot` 是那台螢幕一格多長。
    /// 回 `false` 表示沒等（呼叫端要自己用計時器睡）
    pub fn wait(&mut self, window: &Window, slot: Duration) -> bool {
        if self.off_until.is_some_and(|t| Instant::now() < t) {
            return false;
        }
        let t0 = Instant::now();
        let ok = self.output(window).is_some_and(|o| unsafe { o.WaitForVBlank() }.is_ok());
        // 正常最多等一格
        if ok && t0.elapsed() < slot.mul_f32(1.6) {
            self.strikes = 0;
            self.off_until = None;
            return true;
        }
        self.strikes += 1;
        if !ok || self.strikes >= STRIKES {
            self.out = None;
            self.strikes = 0;
            self.off_until = Some(Instant::now() + RETRY);
        }
        ok
    }

    fn output(&mut self, window: &Window) -> Option<&IDXGIOutput> {
        let RawWindowHandle::Win32(h) = window.window_handle().ok()?.as_raw() else { return None };
        let mon = unsafe { MonitorFromWindow(HWND(h.hwnd.get() as *mut _), MONITOR_DEFAULTTONEAREST) };
        if self.out.as_ref().is_none_or(|(m, _)| *m != mon) {
            self.out = find(mon).map(|o| (mon, o));
        }
        self.out.as_ref().map(|(_, o)| o)
    }
}

/// 這台螢幕接在哪張顯示卡的哪個輸出
fn find(mon: HMONITOR) -> Option<IDXGIOutput> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(a) else { break };
            for i in 0.. {
                let Ok(out) = adapter.EnumOutputs(i) else { break };
                if out.GetDesc().is_ok_and(|d| d.Monitor == mon) {
                    return Some(out);
                }
            }
        }
    }
    None
}
