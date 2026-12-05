use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, unbounded};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSButton, NSColor, NSPopUpButton,
    NSProgressIndicator, NSTextField, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSString};

use crate::audio::capture::{AudioInputDeviceInfo, list_input_devices};
use crate::hotkey::binding::{HotkeyBinding, ModifierKey, TriggerMode, VK_ESCAPE, is_modifier_vk};
use crate::hotkey::macos_tap::{MacosEventTap, open_accessibility_settings};
use crate::storage::config::{LanguageMode, UserConfig};
use crate::ui::macos::widgets::{
    DictorDropView, add_button, add_checkbox, add_label, add_popup, add_progress_bar, is_checked,
    rect, set_checkbox,
};

pub static HOTKEY_CAPTURE_RX: Mutex<Option<crossbeam_channel::Receiver<(u32, bool)>>> =
    Mutex::new(None);

#[derive(Clone, Debug)]
pub enum SettingsAction {
    ConfigUpdated(UserConfig),
    ToggleMicTest(bool),
    MinimizedToTray,
    ExitRequested,
    OpenImport,
    DroppedAudio(Result<PathBuf, String>),
}

struct SettingsState {
    config: UserConfig,
    devices: Vec<AudioInputDeviceInfo>,
    mic_testing: bool,
    capturing_hotkey: bool,
    capture_held_mods: BTreeSet<ModifierKey>,
    capture_peak_mods: BTreeSet<ModifierKey>,
    capture_any_key_down: bool,
    last_ax_trusted: Option<bool>,
    last_ax_open_at: Option<Instant>,
    action_tx: Sender<SettingsAction>,
    wake: crate::ui::macos::WakeHandle,

    lbl_banner: Retained<NSTextField>,
    lbl_ax_status: Retained<NSTextField>,
    btn_ax_open: Retained<NSButton>,
    lbl_hotkey: Retained<NSTextField>,
    btn_hotkey: Retained<NSButton>,
    popup_mode: Retained<NSPopUpButton>,
    popup_mic: Retained<NSPopUpButton>,
    meter_mic: Retained<NSProgressIndicator>,
    btn_mic_test: Retained<NSButton>,
    popup_lang: Retained<NSPopUpButton>,
    chk_live: Retained<NSButton>,
    chk_sound: Retained<NSButton>,
    chk_autostart: Retained<NSButton>,
}

struct SettingsTargetIvars {
    state: RefCell<Option<Rc<RefCell<SettingsState>>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SettingsTargetIvars]
    struct SettingsTarget;

    unsafe impl NSObjectProtocol for SettingsTarget {}

    unsafe impl NSWindowDelegate for SettingsTarget {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref() {
                let st = st_rc.borrow();
                let _ = st.action_tx.send(SettingsAction::MinimizedToTray);
                st.wake.post();
            }
            false
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            let _ = MacosEventTap::refresh_trust();
            if let Some(st_rc) = self.ivars().state.borrow().as_ref()
                && let Ok(mut st) = st_rc.try_borrow_mut()
            {
                sync_ax_status(&mut st);
            }
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref()
                && let Ok(mut st) = st_rc.try_borrow_mut()
                && st.capturing_hotkey
            {
                st.capturing_hotkey = false;
                MacosEventTap::set_capture_channel(None);
                let _ = HOTKEY_CAPTURE_RX.lock().map(|mut g| *g = None);
                reset_hotkey_labels(&st);
            }
        }
    }

    impl SettingsTarget {
        #[unsafe(method(onAxPermission:))]
        fn on_ax_permission(&self, _sender: &AnyObject) {
            let now = Instant::now();
            let mut should_open = true;
            if let Some(st_rc) = self.ivars().state.borrow().as_ref()
                && let Ok(mut st) = st_rc.try_borrow_mut()
            {
                if let Some(prev) = st.last_ax_open_at
                    && now.duration_since(prev) < Duration::from_millis(1500)
                {
                    should_open = false;
                } else {
                    st.last_ax_open_at = Some(now);
                }
            }
            if should_open {
                // Открываем только Системные настройки без параллельного системного алерта,
                // чтобы не создавать конкурирующий двойной запрос доступа.
                open_accessibility_settings();
            }
        }

        #[unsafe(method(onHotkeyChange:))]
        fn on_hotkey_change(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            if !st.capturing_hotkey {
                st.capturing_hotkey = true;
                st.capture_held_mods.clear();
                st.capture_peak_mods.clear();
                st.capture_any_key_down = false;
                let (tx, rx) = unbounded();
                MacosEventTap::set_capture_channel(Some(tx));
                let _ = HOTKEY_CAPTURE_RX.lock().map(|mut g| *g = Some(rx));
                st.btn_hotkey.setTitle(&NSString::from_str("Отмена (Esc)"));
                st.lbl_hotkey
                    .setStringValue(&NSString::from_str("Нажмите клавиши…"));
            } else {
                st.capturing_hotkey = false;
                MacosEventTap::set_capture_channel(None);
                let _ = HOTKEY_CAPTURE_RX.lock().map(|mut g| *g = None);
                reset_hotkey_labels(&st);
            }
        }

        #[unsafe(method(onModeChanged:))]
        fn on_mode_changed(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            let idx = st.popup_mode.indexOfSelectedItem();
            if let Some(&mode) = TriggerMode::all().get(idx.max(0) as usize) {
                st.config.trigger_mode = mode;
                emit_config_update(&st);
            }
        }

        #[unsafe(method(onMicChanged:))]
        fn on_mic_changed(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            let idx = st.popup_mic.indexOfSelectedItem();
            st.config.input_device_id = if idx <= 0 {
                None
            } else {
                st.devices.get((idx - 1) as usize).map(|d| d.id.clone())
            };
            emit_config_update(&st);
        }

        #[unsafe(method(onMicTest:))]
        fn on_mic_test(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            st.mic_testing = !st.mic_testing;
            st.btn_mic_test.setTitle(&NSString::from_str(if st.mic_testing {
                "Стоп"
            } else {
                "Проверить"
            }));
            if !st.mic_testing {
                st.meter_mic.setDoubleValue(0.0);
            }
            let _ = st.action_tx.send(SettingsAction::ToggleMicTest(st.mic_testing));
            st.wake.post();
        }

        #[unsafe(method(onLangChanged:))]
        fn on_lang_changed(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            let idx = st.popup_lang.indexOfSelectedItem();
            if let Some(&lang) = LanguageMode::all().get(idx.max(0) as usize) {
                st.config.language_mode = lang;
                emit_config_update(&st);
            }
        }

        #[unsafe(method(onToggleLive:))]
        fn on_toggle_live(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            st.config.show_live_text = is_checked(&st.chk_live);
            emit_config_update(&st);
        }

        #[unsafe(method(onToggleSound:))]
        fn on_toggle_sound(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            st.config.sound_cues = is_checked(&st.chk_sound);
            emit_config_update(&st);
        }

        #[unsafe(method(onToggleAutostart:))]
        fn on_toggle_autostart(&self, _sender: &AnyObject) {
            let Some(st_rc) = self.ivars().state.borrow().as_ref().cloned() else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            st.config.autostart = is_checked(&st.chk_autostart);
            emit_config_update(&st);
        }

        #[unsafe(method(onOpenImport:))]
        fn on_open_import(&self, _sender: &AnyObject) {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref() {
                let st = st_rc.borrow();
                let _ = st.action_tx.send(SettingsAction::OpenImport);
                st.wake.post();
            }
        }

        #[unsafe(method(onMinimize:))]
        fn on_minimize(&self, _sender: &AnyObject) {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref() {
                let st = st_rc.borrow();
                let _ = st.action_tx.send(SettingsAction::MinimizedToTray);
                st.wake.post();
            }
        }

        #[unsafe(method(onExit:))]
        fn on_exit(&self, _sender: &AnyObject) {
            if let Some(st_rc) = self.ivars().state.borrow().as_ref() {
                let st = st_rc.borrow();
                let _ = st.action_tx.send(SettingsAction::ExitRequested);
                st.wake.post();
            }
        }
    }
);

impl SettingsTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(SettingsTargetIvars {
            state: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct SettingsWindow {
    window: Retained<NSWindow>,
    _target: Retained<SettingsTarget>,
    state: Rc<RefCell<SettingsState>>,
    mtm: MainThreadMarker,
}

impl SettingsWindow {
    pub fn create(
        initial_config: UserConfig,
        action_tx: Sender<SettingsAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Result<Self, String> {
        let style =
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, 520.0, 535.0),
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setTitle(&NSString::from_str("Диктор — Настройки"));
        unsafe { window.setReleasedWhenClosed(false) };
        window.center();

        let target = SettingsTarget::new(mtm);
        window.setDelegate(Some(ProtocolObject::from_ref(&*target)));

        let drop_tx = action_tx.clone();
        let drop_wake = wake;
        let content = DictorDropView::new(
            rect(0.0, 0.0, 520.0, 535.0),
            Some(Box::new(move |res| {
                let _ = drop_tx.send(SettingsAction::DroppedAudio(res));
                drop_wake.post();
            })),
            mtm,
        );
        window.setContentView(Some(&content));

        let lbl_banner = add_label(&content, "", rect(18.0, 14.0, 484.0, 44.0), true, mtm);

        let lbl_ax_status = add_label(&content, "", rect(18.0, 62.0, 326.0, 38.0), true, mtm);
        let btn_ax_open = unsafe {
            add_button(
                &content,
                "Настроить доступ…",
                rect(352.0, 64.0, 150.0, 30.0),
                &target,
                sel!(onAxPermission:),
                mtm,
            )
        };

        add_label(&content, "Горячая клавиша:", rect(18.0, 114.0, 155.0, 22.0), false, mtm);
        let lbl_hotkey = add_label(
            &content,
            &initial_config.hotkey.display_label(),
            rect(180.0, 114.0, 190.0, 22.0),
            false,
            mtm,
        );
        let btn_hotkey = unsafe {
            add_button(
                &content,
                "Изменить...",
                rect(380.0, 110.0, 122.0, 28.0),
                &target,
                sel!(onHotkeyChange:),
                mtm,
            )
        };

        add_label(&content, "Режим активации:", rect(18.0, 154.0, 155.0, 22.0), false, mtm);
        let mode_labels: Vec<&str> = TriggerMode::all().iter().map(|m| m.label_ru()).collect();
        let popup_mode = unsafe {
            add_popup(
                &content,
                &mode_labels,
                rect(180.0, 150.0, 322.0, 26.0),
                &target,
                sel!(onModeChanged:),
                mtm,
            )
        };

        add_label(&content, "Микрофон:", rect(18.0, 194.0, 155.0, 22.0), false, mtm);
        let popup_mic = unsafe {
            add_popup(
                &content,
                &["Системный по умолчанию"],
                rect(180.0, 190.0, 322.0, 26.0),
                &target,
                sel!(onMicChanged:),
                mtm,
            )
        };

        add_label(&content, "Проверка звука:", rect(18.0, 234.0, 155.0, 22.0), false, mtm);
        let meter_mic = add_progress_bar(&content, rect(180.0, 237.0, 200.0, 14.0), mtm);
        let btn_mic_test = unsafe {
            add_button(
                &content,
                "Проверить",
                rect(390.0, 230.0, 112.0, 28.0),
                &target,
                sel!(onMicTest:),
                mtm,
            )
        };

        add_label(
            &content,
            "Язык распознавания:",
            rect(18.0, 274.0, 155.0, 22.0),
            false,
            mtm,
        );
        let lang_labels: Vec<&str> = LanguageMode::all().iter().map(|l| l.label_ru()).collect();
        let popup_lang = unsafe {
            add_popup(
                &content,
                &lang_labels,
                rect(180.0, 270.0, 322.0, 26.0),
                &target,
                sel!(onLangChanged:),
                mtm,
            )
        };

        let chk_live = unsafe {
            add_checkbox(
                &content,
                "Показывать живой текст на плавающей панели",
                rect(18.0, 318.0, 480.0, 22.0),
                &target,
                sel!(onToggleLive:),
                mtm,
            )
        };
        let chk_sound = unsafe {
            add_checkbox(
                &content,
                "Воспроизводить звуковой сигнал начала и конца записи",
                rect(18.0, 348.0, 480.0, 22.0),
                &target,
                sel!(onToggleSound:),
                mtm,
            )
        };
        let chk_autostart = unsafe {
            add_checkbox(
                &content,
                "Запускать при входе в систему (LaunchAgent)",
                rect(18.0, 378.0, 480.0, 22.0),
                &target,
                sel!(onToggleAutostart:),
                mtm,
            )
        };

        unsafe {
            add_button(
                &content,
                "Распознать аудио…",
                rect(18.0, 476.0, 160.0, 32.0),
                &target,
                sel!(onOpenImport:),
                mtm,
            );
            let min_btn = add_button(
                &content,
                "Скрыть в строку меню",
                rect(186.0, 476.0, 168.0, 32.0),
                &target,
                sel!(onMinimize:),
                mtm,
            );
            min_btn.setKeyEquivalent(&NSString::from_str("\r"));
            add_button(
                &content,
                "Выход из программы",
                rect(362.0, 476.0, 140.0, 32.0),
                &target,
                sel!(onExit:),
                mtm,
            );
        }

        let state = Rc::new(RefCell::new(SettingsState {
            config: initial_config,
            devices: list_input_devices(),
            mic_testing: false,
            capturing_hotkey: false,
            capture_held_mods: BTreeSet::new(),
            capture_peak_mods: BTreeSet::new(),
            capture_any_key_down: false,
            last_ax_trusted: None,
            last_ax_open_at: None,
            action_tx,
            wake,
            lbl_banner,
            lbl_ax_status,
            btn_ax_open,
            lbl_hotkey,
            btn_hotkey,
            popup_mode,
            popup_mic,
            meter_mic,
            btn_mic_test,
            popup_lang,
            chk_live,
            chk_sound,
            chk_autostart,
        }));
        *target.ivars().state.borrow_mut() = Some(state.clone());
        {
            let mut st = state.borrow_mut();
            sync_controls_from_state(&mut st);
        }

        Ok(Self {
            window,
            _target: target,
            state,
            mtm,
        })
    }

    pub fn is_visible(&self) -> bool {
        self.window.isVisible()
    }

    pub fn show(&self, config: &UserConfig) {
        let _ = MacosEventTap::refresh_trust();
        {
            let mut st = self.state.borrow_mut();
            st.config = config.clone();
            st.devices = list_input_devices();
            sync_controls_from_state(&mut st);
        }
        crate::ui::macos::sync_dock_visibility(true, self.mtm);
        self.window.makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(self.mtm).activate();
    }

    pub fn hide(&self) {
        self.stop_capture_and_test();
        self.window.orderOut(None);
    }

    pub fn refresh_accessibility_status(&self) {
        if let Ok(mut st) = self.state.try_borrow_mut() {
            sync_ax_status(&mut st);
        }
    }

    pub fn set_mic_level(&self, level: f32) {
        let st = self.state.borrow();
        if st.mic_testing {
            st.meter_mic
                .setDoubleValue((level.clamp(0.0, 1.0) * 100.0) as f64);
        }
    }

    pub fn set_mic_test_stopped(&self) {
        let mut st = self.state.borrow_mut();
        st.mic_testing = false;
        st.btn_mic_test.setTitle(&NSString::from_str("Проверить"));
        st.meter_mic.setDoubleValue(0.0);
    }

    fn stop_capture_and_test(&self) {
        let mut st = self.state.borrow_mut();
        if st.capturing_hotkey {
            st.capturing_hotkey = false;
            MacosEventTap::set_capture_channel(None);
            let _ = HOTKEY_CAPTURE_RX.lock().map(|mut g| *g = None);
            reset_hotkey_labels(&st);
        }
        if st.mic_testing {
            st.mic_testing = false;
            let _ = st.action_tx.send(SettingsAction::ToggleMicTest(false));
            st.btn_mic_test.setTitle(&NSString::from_str("Проверить"));
            st.meter_mic.setDoubleValue(0.0);
        }
    }

    pub fn poll_hotkey_capture(&self, rx: &mut Option<crossbeam_channel::Receiver<(u32, bool)>>) {
        let Some(receiver) = rx.as_ref() else {
            return;
        };
        let mut finished = false;
        while let Ok((vk, is_down)) = receiver.try_recv() {
            let mut st = self.state.borrow_mut();
            if !st.capturing_hotkey {
                finished = true;
                break;
            }
            if is_down && vk == VK_ESCAPE {
                st.capturing_hotkey = false;
                reset_hotkey_labels(&st);
                finished = true;
                break;
            }
            if let Some(m) = ModifierKey::from_vk(vk) {
                if is_down {
                    st.capture_held_mods.insert(m);
                    st.capture_peak_mods.insert(m);
                    st.capture_any_key_down = true;
                } else {
                    st.capture_held_mods.remove(&m);
                    if st.capture_held_mods.is_empty() && st.capture_any_key_down {
                        let new_binding = HotkeyBinding {
                            modifiers: st.capture_peak_mods.iter().copied().collect(),
                            key: None,
                        }
                        .normalized();
                        if new_binding.is_valid() {
                            st.config.hotkey = new_binding;
                            emit_config_update(&st);
                        }
                        st.capturing_hotkey = false;
                        reset_hotkey_labels(&st);
                        finished = true;
                        break;
                    }
                }
            } else if is_down && !is_modifier_vk(vk) {
                let new_binding = HotkeyBinding {
                    modifiers: st.capture_held_mods.iter().copied().collect(),
                    key: Some(vk),
                }
                .normalized();
                if new_binding.is_valid() {
                    st.config.hotkey = new_binding;
                    emit_config_update(&st);
                }
                st.capturing_hotkey = false;
                reset_hotkey_labels(&st);
                finished = true;
                break;
            }
        }
        if finished {
            MacosEventTap::set_capture_channel(None);
            *rx = None;
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        self.window.orderOut(None);
    }
}

fn emit_config_update(st: &SettingsState) {
    let _ = st
        .action_tx
        .send(SettingsAction::ConfigUpdated(st.config.clone()));
    st.wake.post();
}

fn reset_hotkey_labels(st: &SettingsState) {
    st.btn_hotkey.setTitle(&NSString::from_str("Изменить..."));
    st.lbl_hotkey
        .setStringValue(&NSString::from_str(&st.config.hotkey.display_label()));
}

fn sync_ax_status(st: &mut SettingsState) {
    let trusted = MacosEventTap::is_trusted_cached();
    if st.last_ax_trusted == Some(trusted) {
        return;
    }
    st.last_ax_trusted = Some(trusted);
    if trusted {
        st.lbl_ax_status.setStringValue(&NSString::from_str(
            "Права «Универсальный доступ» выданы — глобальная диктовка активна.",
        ));
        st.lbl_ax_status
            .setTextColor(Some(&NSColor::systemGreenColor()));
        st.btn_ax_open.setHidden(true);
    } else {
        st.lbl_ax_status.setStringValue(&NSString::from_str(
            "Нужен «Универсальный доступ». Если Диктор уже включён в списке — выкл./вкл. его там.",
        ));
        st.lbl_ax_status
            .setTextColor(Some(&NSColor::systemOrangeColor()));
        st.btn_ax_open.setHidden(false);
    }
}

fn sync_controls_from_state(st: &mut SettingsState) {
    let banner_text = if st.config.first_run_completed {
        format!(
            "Диктор — автономная диктовка на русском и английском.\nНажмите {} в любом поле ввода.",
            st.config.hotkey.display_label()
        )
    } else {
        format!(
            "Добро пожаловать в Диктор!\nДля диктовки зажмите {} (или коротко нажмите для режима «свободные руки»).",
            st.config.hotkey.display_label()
        )
    };
    st.lbl_banner
        .setStringValue(&NSString::from_str(&banner_text));
    st.lbl_hotkey
        .setStringValue(&NSString::from_str(&st.config.hotkey.display_label()));

    sync_ax_status(st);

    let mode_idx = TriggerMode::all()
        .iter()
        .position(|&m| m == st.config.trigger_mode)
        .unwrap_or(0);
    st.popup_mode.selectItemAtIndex(mode_idx as isize);

    st.popup_mic.removeAllItems();
    st.popup_mic
        .addItemWithTitle(&NSString::from_str("Системный по умолчанию"));
    let mut selected_mic_idx = 0usize;
    for (i, dev) in st.devices.iter().enumerate() {
        st.popup_mic.addItemWithTitle(&NSString::from_str(&dev.name));
        if st.config.input_device_id.as_deref() == Some(dev.id.as_str()) {
            selected_mic_idx = i + 1;
        }
    }
    st.popup_mic.selectItemAtIndex(selected_mic_idx as isize);

    let lang_idx = LanguageMode::all()
        .iter()
        .position(|&l| l == st.config.language_mode)
        .unwrap_or(0);
    st.popup_lang.selectItemAtIndex(lang_idx as isize);

    set_checkbox(&st.chk_live, st.config.show_live_text);
    set_checkbox(&st.chk_sound, st.config.sound_cues);
    set_checkbox(&st.chk_autostart, st.config.autostart);
}
