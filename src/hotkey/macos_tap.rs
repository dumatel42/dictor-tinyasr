use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMachPort, CFRunLoop, CFString, kCFRunLoopCommonModes,
    kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID,
    CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::hotkey::binding::{
    HotkeyBinding, TriggerMode, VK_CAPITAL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, macos_keycode_to_vk, vk_to_macos_keycode,
};
use crate::hotkey::state::{DictationPhase, HotkeyCommand, HotkeyStateMachine, KeyInputEvent};
use crate::storage::logger::{LogLevel, log_event};

/// Тег пользовательских данных для CGEvent, посылаемых модулем вставки, чтобы tap игнорировал их.
pub const DICTOR_INJECTED_TAG: i64 = 0x4449_4354_4F52; // "DICTOR"

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Option<&CFDictionary>) -> bool;
    static kAXTrustedCheckOptionPrompt: &'static CFString;
}

/// Проверяет наличие разрешения «Универсальный доступ» (Accessibility) в macOS.
pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Запрашивает у macOS системный диалог с переходом в «Универсальный доступ».
pub fn prompt_accessibility_permission() -> bool {
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt as *const CFString as *const c_void];
        let true_val = CFBoolean::new(true);
        let vals = [(true_val as *const CFBoolean).cast::<c_void>()];
        let dict = CFDictionary::new(None, keys.as_ptr().cast_mut(), vals.as_ptr().cast_mut(), 1, std::ptr::null(), std::ptr::null());
        AXIsProcessTrustedWithOptions(dict.as_deref())
    }
}

/// Открывает раздел «Универсальный доступ» в Системных настройках macOS.
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

static HOOK_STATE: Mutex<Option<HookShared>> = Mutex::new(None);
static ACTIVE_TAP_PORT: Mutex<Option<usize>> = Mutex::new(None);

struct HookShared {
    sm: HotkeyStateMachine,
    tx: Sender<HotkeyCommand>,
    t0: Instant,
    capture_tx: Option<Sender<(u32, bool)>>,
}

/// Глобальный перехватчик клавиатуры на macOS через `CGEventTap` с авто-подключением после выдачи прав.
pub struct MacosEventTap {
    stop_flag: Arc<AtomicBool>,
    tap_thread: Option<JoinHandle<()>>,
    tick_thread: Option<JoinHandle<()>>,
}

impl MacosEventTap {
    pub fn install(
        binding: HotkeyBinding,
        mode: TriggerMode,
        hold_threshold_ms: u32,
        cmd_tx: Sender<HotkeyCommand>,
    ) -> Result<Self, String> {
        {
            let mut guard = HOOK_STATE.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(HookShared {
                sm: HotkeyStateMachine::new(binding, mode, hold_threshold_ms),
                tx: cmd_tx,
                t0: Instant::now(),
                capture_tx: None,
            });
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let tap_stop = stop_flag.clone();
        let tap_thread = thread::Builder::new()
            .name("macos-event-tap".into())
            .spawn(move || run_event_tap_loop(tap_stop))
            .map_err(|e| format!("Не удалось запустить поток перехвата клавиш: {e}"))?;

        let tick_stop = stop_flag.clone();
        let tick_thread = thread::Builder::new()
            .name("hotkey-tick".into())
            .spawn(move || run_tick_loop(tick_stop))
            .map_err(|e| format!("Не удалось запустить таймер хоткея: {e}"))?;

        Ok(Self {
            stop_flag,
            tap_thread: Some(tap_thread),
            tick_thread: Some(tick_thread),
        })
    }

    pub fn update_config(binding: HotkeyBinding, mode: TriggerMode, hold_threshold_ms: u32) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_config(binding, mode, hold_threshold_ms);
        }
    }

    pub fn set_paused(paused: bool) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_paused(paused);
            if paused {
                shared.sm.reset_pressed_keys();
            }
        }
    }

    pub fn set_capture_channel(tx: Option<Sender<(u32, bool)>>) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_capturing(tx.is_some());
            shared.sm.reset_pressed_keys();
            shared.capture_tx = tx;
        }
    }

    pub fn abort_recording() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.abort_recording();
        }
    }

    pub fn hold_finalization() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.hold_finalization();
        }
    }

    pub fn mark_finalization_done() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.mark_finalization_done();
        }
    }

    pub fn is_hands_free() -> bool {
        HOOK_STATE.lock().ok().is_some_and(|guard| {
            guard
                .as_ref()
                .is_some_and(|s| matches!(s.sm.phase(), DictationPhase::RecordingHandsFree { .. }))
        })
    }
}

impl Drop for MacosEventTap {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Ok(mut guard) = HOOK_STATE.lock() {
            *guard = None;
        }
        if let Some(j) = self.tick_thread.take() {
            let _ = j.join();
        }
        if let Some(j) = self.tap_thread.take() {
            let _ = j.join();
        }
    }
}

fn run_tick_loop(stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(30));
        if let Ok(mut guard) = HOOK_STATE.try_lock()
            && let Some(shared) = guard.as_mut()
        {
            let now_ms = shared.t0.elapsed().as_millis() as u64;
            shared.sm.on_tick(now_ms);
            shared.sm.sync_stale_idle_keys(|vk| {
                vk_to_macos_keycode(vk).is_some_and(|kc| {
                    CGEventSource::key_state(CGEventSourceStateID::CombinedSessionState, kc)
                })
            });
        }
    }
}

fn run_event_tap_loop(stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Acquire) {
        if !is_accessibility_trusted() {
            thread::sleep(Duration::from_millis(500));
            continue;
        }

        let mask: CGEventMask = (1_u64 << CGEventType::KeyDown.0)
            | (1_u64 << CGEventType::KeyUp.0)
            | (1_u64 << CGEventType::FlagsChanged.0);

        let port = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(cg_event_tap_callback),
                std::ptr::null_mut(),
            )
        };

        let Some(port) = port else {
            log_event(
                LogLevel::Warn,
                "hotkey",
                "CGEventTapCreate returned null despite Accessibility trust",
            );
            thread::sleep(Duration::from_millis(500));
            continue;
        };

        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&port), 0) else {
            log_event(LogLevel::Error, "hotkey", "CFMachPortCreateRunLoopSource failed");
            thread::sleep(Duration::from_millis(500));
            continue;
        };
        let Some(rl) = CFRunLoop::current() else {
            thread::sleep(Duration::from_millis(500));
            continue;
        };

        if let Ok(mut slot) = ACTIVE_TAP_PORT.lock() {
            *slot = Some((&*port as *const CFMachPort) as usize);
        }

        rl.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        CGEvent::tap_enable(&port, true);

        while !stop.load(Ordering::Acquire) {
            if !is_accessibility_trusted() {
                break;
            }
            CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.25, false);
        }

        CGEvent::tap_enable(&port, false);
        rl.remove_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        if let Ok(mut slot) = ACTIVE_TAP_PORT.lock() {
            *slot = None;
        }
    }
}

/// Определяет нажатие/отпускание модификатора на macOS по device-dependent и общим битам `CGEventFlags`.
pub fn modifier_is_down_from_flags(vk: u32, raw_flags: u64) -> Option<bool> {
    // Биты IOKit NX_DEVICEL*KEYMASK / NX_DEVICER*KEYMASK в младших 16 битах CGEventFlags.
    let (dev_bit, other_bit, generic_bit) = match vk {
        VK_LCONTROL => (0x0000_0001_u64, 0x0000_2000_u64, CGEventFlags::MaskControl.0),
        VK_RCONTROL => (0x0000_2000_u64, 0x0000_0001_u64, CGEventFlags::MaskControl.0),
        VK_LSHIFT => (0x0000_0002_u64, 0x0000_0004_u64, CGEventFlags::MaskShift.0),
        VK_RSHIFT => (0x0000_0004_u64, 0x0000_0002_u64, CGEventFlags::MaskShift.0),
        VK_LWIN => (0x0000_0008_u64, 0x0000_0010_u64, CGEventFlags::MaskCommand.0),
        VK_RWIN => (0x0000_0010_u64, 0x0000_0008_u64, CGEventFlags::MaskCommand.0),
        VK_LMENU => (0x0000_0020_u64, 0x0000_0040_u64, CGEventFlags::MaskAlternate.0),
        VK_RMENU => (0x0000_0040_u64, 0x0000_0020_u64, CGEventFlags::MaskAlternate.0),
        VK_CAPITAL => {
            return Some((raw_flags & CGEventFlags::MaskAlphaShift.0) != 0);
        }
        _ => return None,
    };

    if (raw_flags & dev_bit) != 0 {
        Some(true)
    } else if (raw_flags & generic_bit) != 0 && (raw_flags & other_bit) == 0 {
        // Запасная ветка для виртуальных клавиатур без device-dependent флагов.
        Some(true)
    } else {
        Some(false)
    }
}

unsafe extern "C-unwind" fn cg_event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    let ev_ref = unsafe { event.as_ref() };

    if event_type == CGEventType::TapDisabledByTimeout
        || event_type == CGEventType::TapDisabledByUserInput
    {
        if let Ok(slot) = ACTIVE_TAP_PORT.lock()
            && let Some(addr) = *slot
        {
            let port = unsafe { &*(addr as *const CFMachPort) };
            CGEvent::tap_enable(port, true);
        }
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.reset_pressed_keys();
        }
        return event.as_ptr();
    }

    let user_data = CGEvent::integer_value_field(Some(ev_ref), CGEventField::EventSourceUserData);
    let is_injected = user_data == DICTOR_INJECTED_TAG;
    if is_injected {
        return event.as_ptr();
    }

    let keycode =
        CGEvent::integer_value_field(Some(ev_ref), CGEventField::KeyboardEventKeycode) as u16;
    let Some(vk) = macos_keycode_to_vk(keycode) else {
        return event.as_ptr();
    };

    let is_flags_changed = event_type == CGEventType::FlagsChanged;
    let is_down = match event_type {
        CGEventType::KeyDown => true,
        CGEventType::KeyUp => false,
        CGEventType::FlagsChanged => {
            let flags = CGEvent::flags(Some(ev_ref)).0;
            let Some(down) = modifier_is_down_from_flags(vk, flags) else {
                return event.as_ptr();
            };
            down
        }
        _ => return event.as_ptr(),
    };

    let mut suppress = false;
    if let Ok(mut guard) = HOOK_STATE.lock()
        && let Some(shared) = guard.as_mut()
    {
        if let Some(cap_tx) = &shared.capture_tx {
            let _ = cap_tx.send((vk, is_down));
            if !is_flags_changed {
                suppress = true;
            }
        } else {
            let now_ms = shared.t0.elapsed().as_millis() as u64;
            let outcome = shared.sm.handle(KeyInputEvent {
                vk,
                is_down,
                is_injected: false,
                now_ms,
            });
            if let Some(cmd) = outcome.command {
                let _ = shared.tx.send(cmd);
            }
            // На macOS подавляем только обычные клавиши (Esc при отмене, Space/F-клавиши и т.д.);
            // события FlagsChanged всегда пропускаем дальше, чтобы не нарушить состояние модификаторов ОС.
            if !is_flags_changed {
                suppress = outcome.suppress_key;
            }
        }
    }

    if suppress {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_left_and_right_modifiers_from_device_flags() {
        assert_eq!(
            modifier_is_down_from_flags(VK_LMENU, CGEventFlags::MaskAlternate.0 | 0x20),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(VK_RMENU, CGEventFlags::MaskAlternate.0 | 0x20),
            Some(false)
        );
        assert_eq!(
            modifier_is_down_from_flags(VK_LWIN, CGEventFlags::MaskCommand.0 | 0x08),
            Some(true)
        );
        assert_eq!(
            modifier_is_down_from_flags(VK_LWIN, 0),
            Some(false)
        );
    }
}
