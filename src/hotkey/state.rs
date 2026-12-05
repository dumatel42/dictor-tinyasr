use std::collections::BTreeSet;

use crate::hotkey::binding::{HotkeyBinding, TriggerMode, VK_ESCAPE, VK_LWIN, VK_RWIN};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DictationPhase {
    Idle,
    RecordingHoldPending { started_at_ms: u64 },
    RecordingPushToTalk,
    RecordingHandsFree { waiting_all_released: bool },
    Finalizing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyCommand {
    StartRecording,
    StopAndFinalize,
    CancelRecording,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookOutcome {
    pub suppress_key: bool,
    pub mask_win_start_menu: bool,
    pub command: Option<HotkeyCommand>,
}

impl HookOutcome {
    fn pass() -> Self {
        Self {
            suppress_key: false,
            mask_win_start_menu: false,
            command: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct KeyInputEvent {
    pub vk: u32,
    pub is_down: bool,
    pub is_injected: bool,
    pub now_ms: u64,
}

/// Чистый детерминированный автомат обработки горячей клавиши (без Win32 зависимостей).
pub struct HotkeyStateMachine {
    binding: HotkeyBinding,
    mode: TriggerMode,
    hold_threshold_ms: u64,
    paused: bool,
    capturing: bool,
    phase: DictationPhase,
    pressed_vks: BTreeSet<u32>,
    suppressed_vks: BTreeSet<u32>,
    wait_release_after_cancel: bool,
}

impl HotkeyStateMachine {
    pub fn new(binding: HotkeyBinding, mode: TriggerMode, hold_threshold_ms: u32) -> Self {
        Self {
            binding: binding.normalized(),
            mode,
            hold_threshold_ms: hold_threshold_ms.clamp(150, 1000) as u64,
            paused: false,
            capturing: false,
            phase: DictationPhase::Idle,
            pressed_vks: BTreeSet::new(),
            suppressed_vks: BTreeSet::new(),
            wait_release_after_cancel: false,
        }
    }

    pub fn phase(&self) -> DictationPhase {
        self.phase
    }

    pub fn set_config(
        &mut self,
        binding: HotkeyBinding,
        mode: TriggerMode,
        hold_threshold_ms: u32,
    ) {
        self.binding = binding.normalized();
        self.mode = mode;
        self.hold_threshold_ms = hold_threshold_ms.clamp(150, 1000) as u64;
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn set_capturing(&mut self, capturing: bool) {
        self.capturing = capturing;
    }

    pub fn mark_finalization_done(&mut self) {
        if self.phase == DictationPhase::Finalizing {
            self.phase = DictationPhase::Idle;
        }
    }

    pub fn hold_finalization(&mut self) {
        self.phase = DictationPhase::Finalizing;
    }

    pub fn abort_recording(&mut self) {
        self.phase = DictationPhase::Idle;
        self.wait_release_after_cancel = self.any_binding_key_pressed();
    }

    /// Периодический тик таймера: переводит `RecordingHoldPending` -> `RecordingPushToTalk`
    /// по достижении порога удержания (300 мс), даже если пользователь ещё не отпустил клавишу.
    pub fn on_tick(&mut self, now_ms: u64) {
        if let DictationPhase::RecordingHoldPending { started_at_ms } = self.phase
            && now_ms.saturating_sub(started_at_ms) >= self.hold_threshold_ms
        {
            self.phase = DictationPhase::RecordingPushToTalk;
        }
    }

    pub fn reset_pressed_keys(&mut self) {
        self.pressed_vks.clear();
        self.suppressed_vks.clear();
        self.wait_release_after_cancel = false;
    }

    pub fn sync_stale_idle_keys(&mut self, is_down: impl Fn(u32) -> bool) {
        if self.phase != DictationPhase::Idle {
            return;
        }
        self.pressed_vks
            .retain(|vk| self.suppressed_vks.contains(vk) || is_down(*vk));
        if self.wait_release_after_cancel && !self.any_binding_key_pressed() {
            self.wait_release_after_cancel = false;
        }
    }

    pub fn on_key(&mut self, ev: KeyInputEvent) -> HookOutcome {
        if ev.is_injected {
            return HookOutcome::pass();
        }

        let was_active = self.is_combo_active();
        if ev.is_down {
            if !self.pressed_vks.insert(ev.vk) {
                return HookOutcome {
                    suppress_key: self.suppressed_vks.contains(&ev.vk),
                    ..HookOutcome::pass()
                };
            }
        } else {
            self.pressed_vks.remove(&ev.vk);
        }

        if self.wait_release_after_cancel && !self.any_binding_key_pressed() {
            self.wait_release_after_cancel = false;
        }
        if !ev.is_down {
            return HookOutcome {
                suppress_key: self.suppressed_vks.remove(&ev.vk),
                mask_win_start_menu: false,
                command: self.handle_release_state_transitions(),
            };
        }

        if self.capturing {
            self.suppressed_vks.insert(ev.vk);
            return HookOutcome {
                suppress_key: true,
                ..HookOutcome::pass()
            };
        }

        // Esc отменяет активную диктовку в любом состоянии записи.
        if ev.vk == VK_ESCAPE
            && matches!(
                self.phase,
                DictationPhase::RecordingHoldPending { .. }
                    | DictationPhase::RecordingPushToTalk
                    | DictationPhase::RecordingHandsFree { .. }
                    | DictationPhase::Finalizing
            )
        {
            if self.phase != DictationPhase::Finalizing {
                self.abort_recording();
            }
            self.suppressed_vks.insert(VK_ESCAPE);
            return HookOutcome {
                suppress_key: true,
                mask_win_start_menu: false,
                command: Some(HotkeyCommand::CancelRecording),
            };
        }

        // Нажатие клавиши: проверяем совпадение с целевой комбинацией.
        if self.paused || self.wait_release_after_cancel {
            return HookOutcome::pass();
        }

        if was_active || !self.is_combo_active() {
            return HookOutcome::pass();
        }

        // Повтор автоповтора клавиши, когда мы уже в состоянии записи, просто глотается при необходимости.
        match self.phase {
            DictationPhase::Idle => {
                self.phase = match self.mode {
                    TriggerMode::Hybrid => DictationPhase::RecordingHoldPending {
                        started_at_ms: ev.now_ms,
                    },
                    TriggerMode::PushToTalk => DictationPhase::RecordingPushToTalk,
                    TriggerMode::Toggle => DictationPhase::RecordingHandsFree {
                        waiting_all_released: true,
                    },
                };

                let (suppress, mask_win) = self.decide_win_suppression(ev.vk);
                HookOutcome {
                    suppress_key: suppress,
                    mask_win_start_menu: mask_win,
                    command: Some(HotkeyCommand::StartRecording),
                }
            }
            DictationPhase::RecordingHandsFree {
                waiting_all_released: false,
            } => {
                self.phase = DictationPhase::Finalizing;
                let (suppress, mask_win) = self.decide_win_suppression(ev.vk);
                HookOutcome {
                    suppress_key: suppress,
                    mask_win_start_menu: mask_win,
                    command: Some(HotkeyCommand::StopAndFinalize),
                }
            }
            DictationPhase::RecordingHoldPending { .. }
            | DictationPhase::RecordingPushToTalk
            | DictationPhase::RecordingHandsFree {
                waiting_all_released: true,
            }
            | DictationPhase::Finalizing => {
                let (suppress_key, mask_win_start_menu) = self.decide_win_suppression(ev.vk);
                HookOutcome {
                    suppress_key,
                    mask_win_start_menu,
                    command: None,
                }
            }
        }
    }

    fn handle_release_state_transitions(&mut self) -> Option<HotkeyCommand> {
        match self.phase {
            DictationPhase::RecordingHoldPending { .. } => {
                if !self.is_combo_active() {
                    let all_released = !self.any_binding_key_pressed();
                    self.phase = DictationPhase::RecordingHandsFree {
                        waiting_all_released: !all_released,
                    };
                }
                None
            }
            DictationPhase::RecordingPushToTalk => {
                if !self.is_combo_active() {
                    self.phase = DictationPhase::Finalizing;
                    Some(HotkeyCommand::StopAndFinalize)
                } else {
                    None
                }
            }
            DictationPhase::RecordingHandsFree {
                waiting_all_released: true,
            } => {
                if !self.any_binding_key_pressed() {
                    self.phase = DictationPhase::RecordingHandsFree {
                        waiting_all_released: false,
                    };
                }
                None
            }
            _ => None,
        }
    }

    /// Проверяет, удовлетворена ли сейчас вся комбинация хоткея нажатыми клавишами.
    fn is_combo_active(&self) -> bool {
        if !self.binding.is_valid() {
            return false;
        }
        let mods_ok = self
            .binding
            .modifiers
            .iter()
            .all(|req| self.pressed_vks.iter().any(|&vk| req.matches_vk(vk)));
        let key_ok = match self.binding.key {
            Some(k) => self.pressed_vks.contains(&k),
            None => true,
        };
        mods_ok && key_ok
    }

    fn any_binding_key_pressed(&self) -> bool {
        let any_mod = self
            .pressed_vks
            .iter()
            .any(|&vk| self.binding.modifiers.iter().any(|key| key.matches_vk(vk)));
        let key = self
            .binding
            .key
            .is_some_and(|k| self.pressed_vks.contains(&k));
        any_mod || key
    }

    /// Логика подавления меню «Пуск» и нежелательного ввода основной клавиши.
    fn decide_win_suppression(&mut self, trigger_vk: u32) -> (bool, bool) {
        let is_win_vk = matches!(trigger_vk, VK_LWIN | VK_RWIN);

        if is_win_vk {
            self.suppressed_vks.insert(trigger_vk);
            return (true, false);
        }

        // Если триггером стала не-Win клавиша (например, Ctrl при уже зажатом Win),
        // Win_Down уже ушёл системе — нужен маскирующий сигнал от открытия «Пуска».
        let win_already_down = [VK_LWIN, VK_RWIN].into_iter().any(|vk| {
            self.pressed_vks.contains(&vk)
                && self.binding.modifiers.iter().any(|key| key.matches_vk(vk))
        });

        // Если назначена основная (не-модификаторная) клавиша, например Space или F9, подавляем её ввод в окно.
        if self.binding.key == Some(trigger_vk) {
            self.suppressed_vks.insert(trigger_vk);
            return (true, win_already_down);
        }

        (false, win_already_down)
    }
}

/// Удобная обёртка вызова `on_tick(ev.now_ms)` перед обработкой отпускания в `on_key`.
impl HotkeyStateMachine {
    pub fn handle(&mut self, ev: KeyInputEvent) -> HookOutcome {
        if !ev.is_injected && !ev.is_down {
            self.on_tick(ev.now_ms);
        }
        self.on_key(ev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::binding::{ModifierKey, VK_LCONTROL, VK_LMENU, VK_RCONTROL, VK_RMENU, VK_SPACE};

    fn key(vk: u32, is_down: bool, now_ms: u64) -> KeyInputEvent {
        KeyInputEvent {
            vk,
            is_down,
            is_injected: false,
            now_ms,
        }
    }

    fn ctrl_win_binding() -> HotkeyBinding {
        HotkeyBinding {
            modifiers: vec![ModifierKey::LCtrl, ModifierKey::LWin],
            key: None,
        }
    }

    #[test]
    fn hybrid_hold_becomes_push_to_talk_and_suppresses_start_menu() {
        let mut sm = HotkeyStateMachine::new(ctrl_win_binding(), TriggerMode::Hybrid, 300);

        let o1 = sm.handle(key(VK_LCONTROL, true, 100));
        assert!(!o1.suppress_key);
        assert_eq!(o1.command, None);

        let o2 = sm.handle(key(VK_LWIN, true, 120));
        assert!(o2.suppress_key);
        assert!(!o2.mask_win_start_menu);
        assert_eq!(o2.command, Some(HotkeyCommand::StartRecording));

        // Удержание >= 300 мс -> отпускание Win завершает запись
        let o3 = sm.handle(key(VK_LWIN, false, 500));
        assert!(o3.suppress_key);
        assert_eq!(o3.command, Some(HotkeyCommand::StopAndFinalize));
        assert_eq!(sm.phase(), DictationPhase::Finalizing);

        let o4 = sm.handle(key(VK_LCONTROL, false, 520));
        assert!(!o4.suppress_key);
        sm.mark_finalization_done();
        assert_eq!(sm.phase(), DictationPhase::Idle);
    }

    #[test]
    fn hybrid_short_tap_enters_hands_free_and_stops_on_second_tap() {
        let mut sm = HotkeyStateMachine::new(ctrl_win_binding(), TriggerMode::Hybrid, 300);

        sm.handle(key(VK_LCONTROL, true, 100));
        let start = sm.handle(key(VK_LWIN, true, 110));
        assert_eq!(start.command, Some(HotkeyCommand::StartRecording));

        // Отпустили через 90 мс -> переход в Hands-Free
        let up_win = sm.handle(key(VK_LWIN, false, 200));
        assert!(up_win.suppress_key);
        assert_eq!(up_win.command, None);

        let up_ctrl = sm.handle(key(VK_LCONTROL, false, 220));
        assert_eq!(up_ctrl.command, None);
        assert_eq!(
            sm.phase(),
            DictationPhase::RecordingHandsFree {
                waiting_all_released: false
            }
        );

        // Второе нажатие -> остановка
        sm.handle(key(VK_LCONTROL, true, 1000));
        let stop = sm.handle(key(VK_LWIN, true, 1010));
        assert!(stop.suppress_key);
        assert_eq!(stop.command, Some(HotkeyCommand::StopAndFinalize));
    }

    #[test]
    fn win_first_masks_start_menu_and_single_win_passes_through() {
        let mut sm = HotkeyStateMachine::new(ctrl_win_binding(), TriggerMode::Hybrid, 300);

        // Одиночный Win должен свободно проходить к Windows
        let solo_down = sm.handle(key(VK_LWIN, true, 10));
        let solo_up = sm.handle(key(VK_LWIN, false, 60));
        assert!(!solo_down.suppress_key);
        assert!(!solo_up.suppress_key);
        assert_eq!(solo_down.command, None);

        // Win нажат раньше Ctrl на 15 мс -> включаем mask_win_start_menu
        let win_down = sm.handle(key(VK_LWIN, true, 100));
        assert!(!win_down.suppress_key);
        let ctrl_down = sm.handle(key(VK_LCONTROL, true, 115));
        assert!(ctrl_down.mask_win_start_menu);
        assert_eq!(ctrl_down.command, Some(HotkeyCommand::StartRecording));
    }

    #[test]
    fn default_hotkey_only_uses_left_modifiers() {
        let mut sm = HotkeyStateMachine::new(ctrl_win_binding(), TriggerMode::Hybrid, 300);
        sm.handle(key(VK_RCONTROL, true, 10));
        assert_eq!(sm.handle(key(VK_LWIN, true, 20)), HookOutcome::pass());
        sm.handle(key(VK_LWIN, false, 30));
        sm.handle(key(VK_RCONTROL, false, 40));
        sm.handle(key(VK_LCONTROL, true, 50));
        assert_eq!(sm.handle(key(VK_RWIN, true, 60)), HookOutcome::pass());
    }

    #[test]
    fn macos_option_command_hybrid_and_left_only() {
        let binding = HotkeyBinding {
            modifiers: vec![ModifierKey::LAlt, ModifierKey::LWin],
            key: None,
        }
        .normalized();
        let mut sm = HotkeyStateMachine::new(binding, TriggerMode::Hybrid, 300);

        // Правый Option не активирует левый Option + Command
        sm.handle(key(VK_RMENU, true, 10));
        assert_eq!(sm.handle(key(VK_LWIN, true, 20)), HookOutcome::pass());
        sm.handle(key(VK_LWIN, false, 30));
        sm.handle(key(VK_RMENU, false, 40));

        // Левый Option + Левый Command запускают запись и завершаются по удержанию >= 300 мс
        assert_eq!(sm.handle(key(VK_LMENU, true, 100)).command, None);
        assert_eq!(
            sm.handle(key(VK_LWIN, true, 120)).command,
            Some(HotkeyCommand::StartRecording)
        );
        assert_eq!(
            sm.handle(key(VK_LWIN, false, 500)).command,
            Some(HotkeyCommand::StopAndFinalize)
        );
    }

    #[test]
    fn esc_cancels_recording_and_suppresses_esc() {
        let mut sm = HotkeyStateMachine::new(ctrl_win_binding(), TriggerMode::Toggle, 300);

        sm.handle(key(VK_LCONTROL, true, 10));
        sm.handle(key(VK_LWIN, true, 20));
        sm.handle(key(VK_LWIN, false, 50));
        sm.handle(key(VK_LCONTROL, false, 60));

        let esc = sm.handle(key(VK_ESCAPE, true, 200));
        assert!(esc.suppress_key);
        assert_eq!(esc.command, Some(HotkeyCommand::CancelRecording));
        assert_eq!(sm.phase(), DictationPhase::Idle);
    }

    #[test]
    fn space_combo_suppresses_space_and_ignores_injected() {
        let binding = HotkeyBinding {
            modifiers: vec![ModifierKey::Ctrl],
            key: Some(VK_SPACE),
        };
        let mut sm = HotkeyStateMachine::new(binding, TriggerMode::PushToTalk, 300);

        let inj = sm.handle(KeyInputEvent {
            vk: VK_SPACE,
            is_down: true,
            is_injected: true,
            now_ms: 10,
        });
        assert!(!inj.suppress_key);
        assert_eq!(inj.command, None);

        sm.handle(key(VK_LCONTROL, true, 20));
        let sp = sm.handle(key(VK_SPACE, true, 30));
        assert!(sp.suppress_key);
        assert_eq!(sp.command, Some(HotkeyCommand::StartRecording));
    }
}
