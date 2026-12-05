#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tinyasr_desktop::app::coordinator::run_application;
use tinyasr_desktop::app::single_instance::{InstanceCheck, acquire_or_notify_existing};
use tinyasr_desktop::asr::engine::AsrEngine;

#[cfg(target_os = "windows")]
fn show_error_box(msg: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::PCWSTR;

    let title: Vec<u16> = "Диктор — Ошибка"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let body: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(target_os = "macos")]
fn show_error_box(msg: &str) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertStyle};
    use objc2_foundation::NSString;

    eprintln!("Диктор — Ошибка: {msg}");
    if let Some(mtm) = MainThreadMarker::new() {
        let alert = NSAlert::new(mtm);
        alert.setAlertStyle(NSAlertStyle::Critical);
        alert.setMessageText(&NSString::from_str("Диктор — Ошибка"));
        alert.setInformativeText(&NSString::from_str(msg));
        alert.runModal();
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn show_error_box(msg: &str) {
    eprintln!("Диктор — Ошибка: {msg}");
}

fn main() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let instance_guard = match acquire_or_notify_existing() {
        Ok(InstanceCheck::Primary(guard)) => guard,
        Ok(InstanceCheck::AlreadyRunning) => return,
        Err(error) => {
            show_error_box(&error);
            return;
        }
    };

    let engine = match AsrEngine::load_embedded() {
        Ok(e) => e,
        Err(err) => {
            show_error_box(&err);
            return;
        }
    };

    if let Err(err) = run_application(engine, &instance_guard) {
        show_error_box(&err);
    }
}
