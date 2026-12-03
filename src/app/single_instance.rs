use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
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
pub fn acquire_or_notify_existing() -> InstanceCheck {
    let name = wide_null("Local\\TinyASRDesktopSingleInstance");
    unsafe {
        let handle = match CreateMutexW(None, false, PCWSTR(name.as_ptr())) {
            Ok(h) => h,
            Err(_) => return InstanceCheck::AlreadyRunning,
        };

        if GetLastError() == ERROR_ALREADY_EXISTS {
            let class_w = wide_null(CONTROLLER_WINDOW_CLASS);
            if let Ok(hwnd) = FindWindowW(PCWSTR(class_w.as_ptr()), None) {
                let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
            }
            let _ = CloseHandle(handle);
            return InstanceCheck::AlreadyRunning;
        }

        InstanceCheck::Primary(SingleInstanceGuard { handle })
    }
}
