use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Mutex;

use crossbeam_channel::{Sender, unbounded};
use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, DeleteObject, HBRUSH, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    ICC_PROGRESS_CLASS, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    PBM_SETPOS, PBM_SETRANGE32, PROGRESS_CLASSW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::DragAcceptFiles;
use windows::Win32::UI::WindowsAndMessaging::{
    BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBS_DROPDOWNLIST, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetWindowLongPtrW, HMENU, RegisterClassExW, SW_HIDE, SW_SHOW, SWP_NOMOVE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WA_INACTIVE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_DROPFILES, WM_NCDESTROY, WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_CONTROLPARENT, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use crate::audio::capture::{AudioInputDeviceInfo, list_input_devices};
use crate::hotkey::binding::{HotkeyBinding, ModifierKey, TriggerMode, VK_ESCAPE, is_modifier_vk};
use crate::hotkey::win32_hook::Win32KeyboardHook;
use crate::storage::config::{LanguageMode, UserConfig};

const SETTINGS_CLASS: &str = "TinyASRDesktopSettingsWnd";

const IDC_HOTKEY_DISPLAY: isize = 101;
const IDC_HOTKEY_CHANGE: isize = 102;
const IDC_TRIGGER_MODE: isize = 103;
const IDC_MIC_COMBO: isize = 104;
const IDC_MIC_TEST_BTN: isize = 105;
const IDC_MIC_METER: isize = 106;
const IDC_LANG_COMBO: isize = 107;
const IDC_CHK_LIVE_TEXT: isize = 108;
const IDC_CHK_SOUND: isize = 109;
const IDC_CHK_AUTOSTART: isize = 110;
const IDC_BTN_MINIMIZE: isize = 111;
const IDC_BTN_EXIT: isize = 112;
const IDC_BTN_IMPORT: isize = 113;

const BN_CLICKED: u32 = 0;
const CBN_SELCHANGE: u32 = 1;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const BST_UNCHECKED: usize = 0;

pub static HOTKEY_CAPTURE_RX: Mutex<Option<crossbeam_channel::Receiver<(u32, bool)>>> =
    Mutex::new(None);

#[derive(Clone, Debug)]
pub enum SettingsAction {
    ConfigUpdated(UserConfig),
    ToggleMicTest(bool),
    MinimizedToTray,
    ExitRequested,
    OpenImport,
    DroppedAudio(Result<std::path::PathBuf, String>),
}

pub struct SettingsWindow {
    hwnd: HWND,
    state: Rc<RefCell<SettingsState>>,
}

struct SettingsState {
    config: UserConfig,
    devices: Vec<AudioInputDeviceInfo>,
    mic_testing: bool,
    capturing_hotkey: bool,
    capture_held_mods: BTreeSet<ModifierKey>,
    capture_peak_mods: BTreeSet<ModifierKey>,
    capture_any_key_down: bool,
    action_tx: Sender<SettingsAction>,

    hwnd_banner: HWND,
    hwnd_hotkey_label: HWND,
    hwnd_hotkey_btn: HWND,
    hwnd_mode_combo: HWND,
    hwnd_mic_combo: HWND,
    hwnd_mic_btn: HWND,
    hwnd_mic_meter: HWND,
    hwnd_lang_combo: HWND,
    hwnd_chk_live: HWND,
    hwnd_chk_sound: HWND,
    hwnd_chk_autostart: HWND,
    font: HFONT,
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn create_ui_font(dpi: u32) -> HFONT {
    use windows::Win32::Graphics::Gdi::{
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
        FF_DONTCARE, FW_NORMAL, OUT_DEFAULT_PRECIS,
    };
    let height = -((9 * dpi as i32) / 72).max(12);
    let face = wide_null("Segoe UI");
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

pub(super) struct ChildFactory {
    pub parent: HWND,
    pub hinst: HINSTANCE,
    pub font: HFONT,
    pub dpi: i32,
}

impl ChildFactory {
    fn sc(&self, v: i32) -> i32 {
        (v * self.dpi) / 96
    }

    pub(super) unsafe fn make(
        &self,
        class: &str,
        text: &str,
        style: u32,
        rect: [i32; 4],
        id: isize,
    ) -> HWND {
        let cls_w = wide_null(class);
        let txt_w = wide_null(text);
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(cls_w.as_ptr()),
                PCWSTR(txt_w.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style),
                self.sc(rect[0]),
                self.sc(rect[1]),
                self.sc(rect[2]),
                self.sc(rect[3]),
                Some(self.parent),
                Some(HMENU(id as *mut _)),
                Some(self.hinst),
                None,
            )
            .unwrap_or_default();
            if !hwnd.0.is_null() {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETFONT,
                    Some(WPARAM(self.font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            hwnd
        }
    }

    pub(super) unsafe fn label(&self, text: &str, rect: [i32; 4]) -> HWND {
        unsafe { self.make("STATIC", text, 0, rect, 0) }
    }
}

impl SettingsWindow {
    pub fn create(
        initial_config: UserConfig,
        action_tx: Sender<SettingsAction>,
    ) -> Result<Self, String> {
        unsafe {
            let icc = INITCOMMONCONTROLSEX {
                dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS,
            };
            let _ = InitCommonControlsEx(&icc);

            let hinst: HMODULE =
                GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let class_w = wide_null(SETTINGS_CLASS);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: hinst.into(),
                hIcon: super::icon::app_icon(hinst.into()),
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as *mut _),
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let title = wide_null("Диктор — Настройки");
            let state = Rc::new(RefCell::new(SettingsState {
                config: initial_config,
                devices: list_input_devices(),
                mic_testing: false,
                capturing_hotkey: false,
                capture_held_mods: BTreeSet::new(),
                capture_peak_mods: BTreeSet::new(),
                capture_any_key_down: false,
                action_tx,
                hwnd_banner: HWND::default(),
                hwnd_hotkey_label: HWND::default(),
                hwnd_hotkey_btn: HWND::default(),
                hwnd_mode_combo: HWND::default(),
                hwnd_mic_combo: HWND::default(),
                hwnd_mic_btn: HWND::default(),
                hwnd_mic_meter: HWND::default(),
                hwnd_lang_combo: HWND::default(),
                hwnd_chk_live: HWND::default(),
                hwnd_chk_sound: HWND::default(),
                hwnd_chk_autostart: HWND::default(),
                font: HFONT::default(),
            }));

            let raw_ptr = Rc::into_raw(state.clone());
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                PCWSTR(class_w.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                220,
                160,
                500,
                500,
                None,
                None,
                Some(hinst.into()),
                Some(raw_ptr as *const _),
            )
            .map_err(|e| {
                let _ = Rc::from_raw(raw_ptr);
                format!("CreateWindowExW settings failed: {e}")
            })?;

            Ok(Self { hwnd, state })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn show(&self, config: &UserConfig) {
        {
            let mut st = self.state.borrow_mut();
            st.config = config.clone();
            st.devices = list_input_devices();
            sync_controls_from_state(&st);
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn hide(&self) {
        self.stop_capture_and_test();
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn set_mic_level(&self, level: f32) {
        let st = self.state.borrow();
        if st.mic_testing && !st.hwnd_mic_meter.0.is_null() {
            let pos = (level.clamp(0.0, 1.0) * 100.0).round() as usize;
            unsafe {
                let _ = SendMessageW(st.hwnd_mic_meter, PBM_SETPOS, Some(WPARAM(pos)), None);
            }
        }
    }

    pub fn set_mic_test_stopped(&self) {
        let mut st = self.state.borrow_mut();
        st.mic_testing = false;
        unsafe {
            let txt = wide_null("Проверить");
            let _ = SetWindowTextW(st.hwnd_mic_btn, PCWSTR(txt.as_ptr()));
            let _ = SendMessageW(st.hwnd_mic_meter, PBM_SETPOS, Some(WPARAM(0)), None);
        }
    }

    fn stop_capture_and_test(&self) {
        let mut st = self.state.borrow_mut();
        if st.capturing_hotkey {
            st.capturing_hotkey = false;
            Win32KeyboardHook::set_capture_channel(None);
            reset_hotkey_labels(&st);
        }
        if st.mic_testing {
            st.mic_testing = false;
            let _ = st.action_tx.send(SettingsAction::ToggleMicTest(false));
            unsafe {
                let txt = wide_null("Проверить");
                let _ = SetWindowTextW(st.hwnd_mic_btn, PCWSTR(txt.as_ptr()));
                let _ = SendMessageW(st.hwnd_mic_meter, PBM_SETPOS, Some(WPARAM(0)), None);
            }
        }
    }

    /// Проверяет очередь захвата новой горячей клавиши (вызывается по тику таймера в UI-потоке).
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
                            let _ = st
                                .action_tx
                                .send(SettingsAction::ConfigUpdated(st.config.clone()));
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
                    let _ = st
                        .action_tx
                        .send(SettingsAction::ConfigUpdated(st.config.clone()));
                }
                st.capturing_hotkey = false;
                reset_hotkey_labels(&st);
                finished = true;
                break;
            }
        }
        if finished {
            Win32KeyboardHook::set_capture_channel(None);
            *rx = None;
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn reset_hotkey_labels(st: &SettingsState) {
    let btn_w = wide_null("Изменить...");
    let lbl_w = wide_null(&st.config.hotkey.display_label());
    unsafe {
        let _ = SetWindowTextW(st.hwnd_hotkey_btn, PCWSTR(btn_w.as_ptr()));
        let _ = SetWindowTextW(st.hwnd_hotkey_label, PCWSTR(lbl_w.as_ptr()));
    }
}

fn sync_controls_from_state(st: &SettingsState) {
    unsafe {
        let banner_text = if st.config.first_run_completed {
            format!(
                "Диктор — автономная диктовка на русском и английском.\r\nНажмите {} в поле ввода.",
                st.config.hotkey.display_label()
            )
        } else {
            format!(
                "Добро пожаловать в Диктор!\r\nДля диктовки зажмите {} (или коротко нажмите для режима «свободные руки»).",
                st.config.hotkey.display_label()
            )
        };
        let banner_w = wide_null(&banner_text);
        let _ = SetWindowTextW(st.hwnd_banner, PCWSTR(banner_w.as_ptr()));

        let hk_w = wide_null(&st.config.hotkey.display_label());
        let _ = SetWindowTextW(st.hwnd_hotkey_label, PCWSTR(hk_w.as_ptr()));

        let mode_idx = TriggerMode::all()
            .iter()
            .position(|&m| m == st.config.trigger_mode)
            .unwrap_or(0);
        let _ = SendMessageW(
            st.hwnd_mode_combo,
            CB_SETCURSEL,
            Some(WPARAM(mode_idx)),
            None,
        );

        const CB_RESETCONTENT: u32 = 0x014B;
        let _ = SendMessageW(st.hwnd_mic_combo, CB_RESETCONTENT, None, None);
        let def_w = wide_null("Системный по умолчанию");
        let _ = SendMessageW(
            st.hwnd_mic_combo,
            CB_ADDSTRING,
            None,
            Some(LPARAM(def_w.as_ptr() as isize)),
        );
        let mut selected_mic_idx = 0usize;
        for (i, dev) in st.devices.iter().enumerate() {
            let name_w = wide_null(&dev.name);
            let _ = SendMessageW(
                st.hwnd_mic_combo,
                CB_ADDSTRING,
                None,
                Some(LPARAM(name_w.as_ptr() as isize)),
            );
            if st.config.input_device_id.as_deref() == Some(dev.id.as_str()) {
                selected_mic_idx = i + 1;
            }
        }
        let _ = SendMessageW(
            st.hwnd_mic_combo,
            CB_SETCURSEL,
            Some(WPARAM(selected_mic_idx)),
            None,
        );

        let lang_idx = LanguageMode::all()
            .iter()
            .position(|&l| l == st.config.language_mode)
            .unwrap_or(0);
        let _ = SendMessageW(
            st.hwnd_lang_combo,
            CB_SETCURSEL,
            Some(WPARAM(lang_idx)),
            None,
        );

        let set_chk = |hwnd: HWND, checked: bool| {
            let v = if checked { BST_CHECKED } else { BST_UNCHECKED };
            let _ = SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(v)), None);
        };
        set_chk(st.hwnd_chk_live, st.config.show_live_text);
        set_chk(st.hwnd_chk_sound, st.config.sound_cues);
        set_chk(st.hwnd_chk_autostart, st.config.autostart);
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let cs = &*(lparam.0 as *const CREATESTRUCTW);
                let state_ptr = cs.lpCreateParams as *const RefCell<SettingsState>;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

                let dpi = GetDpiForWindow(hwnd).max(96);
                let font = create_ui_font(dpi);
                let cf = ChildFactory {
                    parent: hwnd,
                    hinst: cs.hInstance,
                    font,
                    dpi: dpi as i32,
                };

                let state_rc = Rc::from_raw(state_ptr);
                let state_clone = state_rc.clone();
                let _ = Rc::into_raw(state_rc);

                {
                    let mut st = state_clone.borrow_mut();
                    st.font = font;

                    st.hwnd_banner = cf.label("", [18, 14, 450, 42]);

                    cf.label("Горячая клавиша:", [18, 72, 150, 22]);
                    st.hwnd_hotkey_label = cf.make(
                        "STATIC",
                        "Ctrl + Win",
                        0x00001000,
                        [175, 70, 165, 24],
                        IDC_HOTKEY_DISPLAY,
                    );
                    st.hwnd_hotkey_btn = cf.make(
                        "BUTTON",
                        "Изменить...",
                        (BS_PUSHBUTTON as u32) | WS_TABSTOP.0,
                        [350, 68, 120, 28],
                        IDC_HOTKEY_CHANGE,
                    );

                    cf.label("Режим активации:", [18, 112, 150, 22]);
                    st.hwnd_mode_combo = cf.make(
                        "COMBOBOX",
                        "",
                        (CBS_DROPDOWNLIST as u32) | WS_TABSTOP.0,
                        [175, 108, 295, 140],
                        IDC_TRIGGER_MODE,
                    );
                    for mode in TriggerMode::all() {
                        let w = wide_null(mode.label_ru());
                        let _ = SendMessageW(
                            st.hwnd_mode_combo,
                            CB_ADDSTRING,
                            None,
                            Some(LPARAM(w.as_ptr() as isize)),
                        );
                    }

                    cf.label("Микрофон:", [18, 152, 150, 22]);
                    st.hwnd_mic_combo = cf.make(
                        "COMBOBOX",
                        "",
                        (CBS_DROPDOWNLIST as u32) | WS_TABSTOP.0,
                        [175, 148, 295, 180],
                        IDC_MIC_COMBO,
                    );

                    cf.label("Проверка звука:", [18, 192, 150, 22]);
                    let prog_cls = String::from_utf16_lossy(PROGRESS_CLASSW.as_wide());
                    st.hwnd_mic_meter = cf.make(
                        &prog_cls,
                        "",
                        WS_BORDER.0,
                        [175, 190, 185, 22],
                        IDC_MIC_METER,
                    );
                    let _ = SendMessageW(
                        st.hwnd_mic_meter,
                        PBM_SETRANGE32,
                        Some(WPARAM(0)),
                        Some(LPARAM(100)),
                    );
                    st.hwnd_mic_btn = cf.make(
                        "BUTTON",
                        "Проверить",
                        (BS_PUSHBUTTON as u32) | WS_TABSTOP.0,
                        [368, 187, 102, 28],
                        IDC_MIC_TEST_BTN,
                    );

                    cf.label("Язык распознавания:", [18, 232, 150, 22]);
                    st.hwnd_lang_combo = cf.make(
                        "COMBOBOX",
                        "",
                        (CBS_DROPDOWNLIST as u32) | WS_TABSTOP.0,
                        [175, 228, 295, 160],
                        IDC_LANG_COMBO,
                    );
                    for lang in LanguageMode::all() {
                        let w = wide_null(lang.label_ru());
                        let _ = SendMessageW(
                            st.hwnd_lang_combo,
                            CB_ADDSTRING,
                            None,
                            Some(LPARAM(w.as_ptr() as isize)),
                        );
                    }

                    st.hwnd_chk_live = cf.make(
                        "BUTTON",
                        "Показывать живой текст на плавающей панели",
                        (BS_AUTOCHECKBOX as u32) | WS_TABSTOP.0,
                        [18, 274, 450, 24],
                        IDC_CHK_LIVE_TEXT,
                    );
                    st.hwnd_chk_sound = cf.make(
                        "BUTTON",
                        "Воспроизводить звуковой сигнал начала и конца записи",
                        (BS_AUTOCHECKBOX as u32) | WS_TABSTOP.0,
                        [18, 306, 450, 24],
                        IDC_CHK_SOUND,
                    );
                    st.hwnd_chk_autostart = cf.make(
                        "BUTTON",
                        "Запускать вместе с Windows",
                        (BS_AUTOCHECKBOX as u32) | WS_TABSTOP.0,
                        [18, 338, 450, 24],
                        IDC_CHK_AUTOSTART,
                    );

                    cf.make(
                        "BUTTON",
                        "Распознать аудио…",
                        (BS_PUSHBUTTON as u32) | WS_TABSTOP.0,
                        [18, 396, 152, 32],
                        IDC_BTN_IMPORT,
                    );
                    cf.make(
                        "BUTTON",
                        "Свернуть в трей",
                        (BS_DEFPUSHBUTTON as u32) | WS_TABSTOP.0,
                        [175, 396, 150, 32],
                        IDC_BTN_MINIMIZE,
                    );
                    cf.make(
                        "BUTTON",
                        "Выход из программы",
                        (BS_PUSHBUTTON as u32) | WS_TABSTOP.0,
                        [335, 396, 135, 32],
                        IDC_BTN_EXIT,
                    );

                    sync_controls_from_state(&st);
                    DragAcceptFiles(hwnd, true);
                }

                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    cf.sc(500),
                    cf.sc(482),
                    SWP_NOMOVE | SWP_NOZORDER,
                );
                LRESULT(0)
            }
            WM_DROPFILES => {
                let path = super::import::dropped_file(wparam);
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsState>;
                if let Some(state) = ptr.as_ref() {
                    let _ = state
                        .borrow()
                        .action_tx
                        .send(SettingsAction::DroppedAudio(path));
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsState>;
                if ptr.is_null() {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let id = (wparam.0 & 0xFFFF) as isize;
                let notif = ((wparam.0 >> 16) & 0xFFFF) as u32;

                let mut st = (&*ptr).borrow_mut();
                let is_checked =
                    |h: HWND| SendMessageW(h, BM_GETCHECK, None, None).0 == BST_CHECKED as isize;
                match (id, notif) {
                    (IDC_HOTKEY_CHANGE, BN_CLICKED) => {
                        if !st.capturing_hotkey {
                            st.capturing_hotkey = true;
                            st.capture_held_mods.clear();
                            st.capture_peak_mods.clear();
                            st.capture_any_key_down = false;
                            let (tx, rx) = unbounded();
                            Win32KeyboardHook::set_capture_channel(Some(tx));
                            let _ = HOTKEY_CAPTURE_RX.lock().map(|mut g| *g = Some(rx));
                            let btn_w = wide_null("Отмена (Esc)");
                            let lbl_w = wide_null("Нажмите клавиши...");
                            let _ = SetWindowTextW(st.hwnd_hotkey_btn, PCWSTR(btn_w.as_ptr()));
                            let _ = SetWindowTextW(st.hwnd_hotkey_label, PCWSTR(lbl_w.as_ptr()));
                        } else {
                            st.capturing_hotkey = false;
                            Win32KeyboardHook::set_capture_channel(None);
                            let _ = HOTKEY_CAPTURE_RX.lock().map(|mut g| *g = None);
                            reset_hotkey_labels(&st);
                        }
                    }
                    (IDC_TRIGGER_MODE, CBN_SELCHANGE) => {
                        let idx = SendMessageW(st.hwnd_mode_combo, CB_GETCURSEL, None, None).0;
                        if let Some(&mode) = TriggerMode::all().get(idx as usize) {
                            st.config.trigger_mode = mode;
                            let _ = st
                                .action_tx
                                .send(SettingsAction::ConfigUpdated(st.config.clone()));
                        }
                    }
                    (IDC_MIC_COMBO, CBN_SELCHANGE) => {
                        let idx = SendMessageW(st.hwnd_mic_combo, CB_GETCURSEL, None, None).0;
                        st.config.input_device_id = if idx <= 0 {
                            None
                        } else {
                            st.devices.get((idx - 1) as usize).map(|d| d.id.clone())
                        };
                        let _ = st
                            .action_tx
                            .send(SettingsAction::ConfigUpdated(st.config.clone()));
                    }
                    (IDC_MIC_TEST_BTN, BN_CLICKED) => {
                        st.mic_testing = !st.mic_testing;
                        let txt = wide_null(if st.mic_testing {
                            "Стоп"
                        } else {
                            "Проверить"
                        });
                        let _ = SetWindowTextW(st.hwnd_mic_btn, PCWSTR(txt.as_ptr()));
                        if !st.mic_testing {
                            let _ =
                                SendMessageW(st.hwnd_mic_meter, PBM_SETPOS, Some(WPARAM(0)), None);
                        }
                        let _ = st
                            .action_tx
                            .send(SettingsAction::ToggleMicTest(st.mic_testing));
                    }
                    (IDC_LANG_COMBO, CBN_SELCHANGE) => {
                        let idx = SendMessageW(st.hwnd_lang_combo, CB_GETCURSEL, None, None).0;
                        if let Some(&lang) = LanguageMode::all().get(idx as usize) {
                            st.config.language_mode = lang;
                            let _ = st
                                .action_tx
                                .send(SettingsAction::ConfigUpdated(st.config.clone()));
                        }
                    }
                    (IDC_CHK_LIVE_TEXT, BN_CLICKED) => {
                        st.config.show_live_text = is_checked(st.hwnd_chk_live);
                        let _ = st
                            .action_tx
                            .send(SettingsAction::ConfigUpdated(st.config.clone()));
                    }
                    (IDC_CHK_SOUND, BN_CLICKED) => {
                        st.config.sound_cues = is_checked(st.hwnd_chk_sound);
                        let _ = st
                            .action_tx
                            .send(SettingsAction::ConfigUpdated(st.config.clone()));
                    }
                    (IDC_CHK_AUTOSTART, BN_CLICKED) => {
                        st.config.autostart = is_checked(st.hwnd_chk_autostart);
                        let _ = st
                            .action_tx
                            .send(SettingsAction::ConfigUpdated(st.config.clone()));
                    }
                    (IDC_BTN_MINIMIZE, BN_CLICKED) => {
                        let _ = st.action_tx.send(SettingsAction::MinimizedToTray);
                    }
                    (IDC_BTN_EXIT, BN_CLICKED) => {
                        let _ = st.action_tx.send(SettingsAction::ExitRequested);
                    }
                    (IDC_BTN_IMPORT, BN_CLICKED) => {
                        let _ = st.action_tx.send(SettingsAction::OpenImport);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_ACTIVATE if (wparam.0 & 0xFFFF) == WA_INACTIVE as usize => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsState>;
                if let Some(state) = ptr.as_ref()
                    && let Ok(mut state) = state.try_borrow_mut()
                    && state.capturing_hotkey
                {
                    state.capturing_hotkey = false;
                    Win32KeyboardHook::set_capture_channel(None);
                    let _ = HOTKEY_CAPTURE_RX
                        .lock()
                        .map(|mut receiver| *receiver = None);
                    reset_hotkey_labels(&state);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsState>;
                if !ptr.is_null() {
                    let st = (&*ptr).borrow();
                    let _ = st.action_tx.send(SettingsAction::MinimizedToTray);
                }
                LRESULT(0)
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsState>;
                if !ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let rc = Rc::from_raw(ptr);
                    let font = rc.borrow().font;
                    if !font.0.is_null() {
                        let _ = DeleteObject(font.into());
                    }
                    drop(rc);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
