use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::hotkey::binding::{HotkeyBinding, TriggerMode};
use crate::hotkey::state::{DictationPhase, HotkeyCommand, HotkeyStateMachine, KeyInputEvent};

static HOOK_STATE: Mutex<Option<HookShared>> = Mutex::new(None);

struct HookShared {
    sm: HotkeyStateMachine,
    tx: Sender<HotkeyCommand>,
    t0: Instant,
    capture_tx: Option<Sender<(u32, bool)>>,
}

/// Запускает глобальный низкоуровневый перехватчик клавиш в текущем Win32-потоке с message loop.
pub struct Win32KeyboardHook {
    hhook: HHOOK,
    _stop_flag: Arc<std::sync::atomic::AtomicBool>,
}

impl Win32KeyboardHook {
    pub fn install(
        binding: HotkeyBinding,
        mode: TriggerMode,
        hold_threshold_ms: u32,
        cmd_tx: Sender<HotkeyCommand>,
    ) -> Result<Self, String> {
        let mut guard = HOOK_STATE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(HookShared {
            sm: HotkeyStateMachine::new(binding, mode, hold_threshold_ms),
            tx: cmd_tx,
            t0: Instant::now(),
            capture_tx: None,
        });
        drop(guard);

        let hhook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0) }
            .map_err(|e| format!("Не удалось установить WH_KEYBOARD_LL: {e}"))?;

        let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_clone = stop_flag.clone();
        // Периодический тик для перевода HoldPending -> PushToTalk ровно на пороге 300 мс.
        thread::Builder::new()
            .name("hotkey-tick".into())
            .spawn(move || {
                while !stop_clone.load(std::sync::atomic::Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(30));
                    if let Ok(mut guard) = HOOK_STATE.try_lock()
                        && let Some(shared) = guard.as_mut()
                    {
                        let now_ms = shared.t0.elapsed().as_millis() as u64;
                        shared.sm.on_tick(now_ms);
                        shared.sm.sync_stale_idle_keys(|vk| unsafe {
                            (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0
                        });
                    }
                }
            })
            .ok();

        Ok(Self {
            hhook,
            _stop_flag: stop_flag,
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
        }
    }

    pub fn begin_finalization() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.begin_finalization();
        }
    }

    pub fn is_hands_free() -> bool {
        HOOK_STATE.lock().is_ok_and(|guard| {
            guard.as_ref().is_some_and(|shared| {
                matches!(shared.sm.phase(), DictationPhase::RecordingHandsFree { .. })
            })
        })
    }

    pub fn mark_finalization_done() {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.mark_finalization_done();
        }
    }

    /// Переключает режим захвата новой комбинации для окна настроек.
    pub fn set_capture_channel(tx: Option<Sender<(u32, bool)>>) {
        if let Ok(mut guard) = HOOK_STATE.lock()
            && let Some(shared) = guard.as_mut()
        {
            shared.sm.set_capturing(tx.is_some());
            shared.capture_tx = tx;
        }
    }
}

impl Drop for Win32KeyboardHook {
    fn drop(&mut self) {
        self._stop_flag
            .store(true, std::sync::atomic::Ordering::Relaxed);
        unsafe {
            let _ = UnhookWindowsHookEx(self.hhook);
        }
        if let Ok(mut guard) = HOOK_STATE.lock() {
            *guard = None;
        }
    }
}

/// Инжектирует безопасный фиктивный код `0xE8` (unassigned VK), который гасит открытие меню «Пуск»,
/// если клавиша `Win` уже успела пройти к Windows на несколько миллисекунд раньше `Ctrl`.
fn inject_start_menu_mask() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xE8),
                    wScan: 0,
                    dwFlags: Default::default(),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xE8),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if is_down || is_up {
            let is_injected = (info.flags.0 & LLKHF_INJECTED.0) != 0;
            let vk = info.vkCode;

            let (suppress, mask_win, cmd) = {
                let mut guard = HOOK_STATE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(shared) = guard.as_mut() {
                    if let Some(cap_tx) = &shared.capture_tx
                        && !is_injected
                    {
                        let _ = cap_tx.send((vk, is_down));
                        // При записи хоткея в настройках подавляем Win, чтобы не открывался Пуск.
                        let sup = matches!(vk, 0x5B | 0x5C);
                        (sup, false, None)
                    } else {
                        let now_ms = shared.t0.elapsed().as_millis() as u64;
                        let outcome = shared.sm.handle(KeyInputEvent {
                            vk,
                            is_down,
                            is_injected,
                            now_ms,
                        });
                        if let Some(cmd) = outcome.command {
                            let _ = shared.tx.send(cmd);
                        }
                        (
                            outcome.suppress_key,
                            outcome.mask_win_start_menu,
                            outcome.command,
                        )
                    }
                } else {
                    (false, false, None)
                }
            };

            let _ = cmd;
            if mask_win {
                inject_start_menu_mask();
            }
            if suppress {
                return LRESULT(1);
            }
        }
    }

    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
