#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tinyasr_desktop::app::coordinator::run_application;
use tinyasr_desktop::app::single_instance::{InstanceCheck, acquire_or_notify_existing};
use tinyasr_desktop::asr::engine::AsrEngine;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::PCWSTR;

fn show_error_box(msg: &str) {
    let title: Vec<u16> = "TinyASR Desktop — Ошибка"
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

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let _instance_guard = match acquire_or_notify_existing() {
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

    if let Err(err) = run_application(engine) {
        show_error_box(&err);
    }
}
