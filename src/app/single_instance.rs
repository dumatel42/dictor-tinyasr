use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
};
use windows::core::PCWSTR;

use crate::ui::WM_APP_SHOW_SETTINGS;

pub const CONTROLLER_WINDOW_CLASS: &str = "TinyASRDesktopControllerWnd";

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub enum InstanceCheck {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

/// Проверяет, запущен ли уже экземпляр приложения; при наличии — просит его показать окно настроек.
pub fn acquire_or_notify_existing() -> Result<InstanceCheck, String> {
    let name = wide_null("Local\\TinyASRDesktopSingleInstance");
    unsafe {
        let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))
            .map_err(|error| format!("Не удалось проверить запуск Диктора. {error}"))?;

        if GetLastError() == ERROR_ALREADY_EXISTS {
            let class_w = wide_null(CONTROLLER_WINDOW_CLASS);
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if let Ok(hwnd) = FindWindowW(PCWSTR(class_w.as_ptr()), None) {
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid != 0 {
                        let _ = AllowSetForegroundWindow(pid);
                    }
                    let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
                    break;
                }
                thread::sleep(Duration::from_millis(40));
            }
            let _ = CloseHandle(handle);
            return Ok(InstanceCheck::AlreadyRunning);
        }

        Ok(InstanceCheck::Primary(SingleInstanceGuard { handle }))
    }
}
use std::thread;
use std::time::{Duration, Instant};
