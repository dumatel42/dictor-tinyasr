use std::cell::RefCell;
use std::rc::Rc;

use crossbeam_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use crate::clipboard::paste::copy_text_to_clipboard;
use crate::storage::history::HistoryItem;
use crate::ui::icon::{IconState, create_macos_status_image};

const CMD_OPEN_SETTINGS: isize = 1001;
const CMD_TOGGLE_PAUSE: isize = 1002;
const CMD_EXIT: isize = 1003;
const CMD_OPEN_RECORDINGS: isize = 1004;
const CMD_RECOVER_RECORDING: isize = 1005;
const CMD_IMPORT_AUDIO: isize = 1006;
const CMD_HISTORY_BASE: isize = 2000;

pub enum TrayAction {
    OpenSettings,
    TogglePause,
    CopyHistory(usize),
    OpenRecordings,
    RecoverRecording,
    ImportAudio,
    Exit,
}

struct TrayShared {
    paused: bool,
    history: Vec<HistoryItem>,
    action_tx: Sender<TrayAction>,
    wake: crate::ui::macos::WakeHandle,
}

struct MenuTargetIvars {
    shared: Rc<RefCell<TrayShared>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = MenuTargetIvars]
    struct DictorMenuTarget;

    unsafe impl NSObjectProtocol for DictorMenuTarget {}

    unsafe impl NSMenuDelegate for DictorMenuTarget {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            let mtm = MainThreadMarker::from(self);
            rebuild_menu(menu, self, &self.ivars().shared.borrow(), mtm);
        }
    }

    impl DictorMenuTarget {
        #[unsafe(method(onMenuItem:))]
        fn on_menu_item(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            let shared = self.ivars().shared.borrow();
            let action = match tag {
                CMD_OPEN_SETTINGS => Some(TrayAction::OpenSettings),
                CMD_IMPORT_AUDIO => Some(TrayAction::ImportAudio),
                CMD_OPEN_RECORDINGS => Some(TrayAction::OpenRecordings),
                CMD_RECOVER_RECORDING => Some(TrayAction::RecoverRecording),
                CMD_TOGGLE_PAUSE => Some(TrayAction::TogglePause),
                CMD_EXIT => Some(TrayAction::Exit),
                t if t >= CMD_HISTORY_BASE => {
                    let idx = (t - CMD_HISTORY_BASE) as usize;
                    if let Some(item) = shared.history.get(idx) {
                        let _ = copy_text_to_clipboard(&item.text);
                    }
                    Some(TrayAction::CopyHistory(idx))
                }
                _ => None,
            };
            if let Some(act) = action {
                let _ = shared.action_tx.send(act);
                shared.wake.post();
            }
        }
    }
);

impl DictorMenuTarget {
    fn new(shared: Rc<RefCell<TrayShared>>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuTargetIvars { shared });
        unsafe { msg_send![super(this), init] }
    }
}

fn truncate_preview(s: &str, max_chars: usize) -> String {
    let clean = s.replace(['\r', '\n'], " ");
    let mut chars = clean.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}

fn add_item(
    menu: &NSMenu,
    title: &str,
    tag: isize,
    target: &DictorMenuTarget,
    enabled: bool,
    checked: bool,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    let ns_title = NSString::from_str(title);
    let empty = NSString::from_str("");
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns_title,
            Some(sel!(onMenuItem:)),
            &empty,
        )
    };
    unsafe { item.setTarget(Some(target)) };
    item.setTag(tag);
    item.setEnabled(enabled);
    item.setState(if checked {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    menu.addItem(&item);
    item
}

fn rebuild_menu(
    menu: &NSMenu,
    target: &DictorMenuTarget,
    shared: &TrayShared,
    mtm: MainThreadMarker,
) {
    menu.removeAllItems();

    add_item(
        menu,
        "Настройки…",
        CMD_OPEN_SETTINGS,
        target,
        true,
        false,
        mtm,
    );
    add_item(
        menu,
        "Распознать аудиофайл…",
        CMD_IMPORT_AUDIO,
        target,
        true,
        false,
        mtm,
    );

    let sub_title = NSString::from_str("Последние фразы (копировать)");
    let empty = NSString::from_str("");
    let history_root = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &sub_title,
            None,
            &empty,
        )
    };
    let sub_menu = NSMenu::new(mtm);
    sub_menu.setAutoenablesItems(false);
    if shared.history.is_empty() {
        let placeholder_title = NSString::from_str("(Пока пусто)");
        let placeholder = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &placeholder_title,
                None,
                &empty,
            )
        };
        placeholder.setEnabled(false);
        sub_menu.addItem(&placeholder);
    } else {
        for (idx, entry) in shared.history.iter().enumerate().take(10) {
            let preview = truncate_preview(&entry.text, 52);
            add_item(
                &sub_menu,
                &preview,
                CMD_HISTORY_BASE + idx as isize,
                target,
                true,
                false,
                mtm,
            );
        }
    }
    history_root.setSubmenu(Some(&sub_menu));
    menu.addItem(&history_root);

    add_item(
        menu,
        "Открыть папку записей",
        CMD_OPEN_RECORDINGS,
        target,
        true,
        false,
        mtm,
    );
    add_item(
        menu,
        "Распознать последнюю незавершённую запись",
        CMD_RECOVER_RECORDING,
        target,
        true,
        false,
        mtm,
    );
    add_item(
        menu,
        "Пауза перехвата",
        CMD_TOGGLE_PAUSE,
        target,
        true,
        shared.paused,
        mtm,
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    add_item(menu, "Выход", CMD_EXIT, target, true, false, mtm);
}

pub struct TrayController {
    status_item: Retained<NSStatusItem>,
    _menu: Retained<NSMenu>,
    _target: Retained<DictorMenuTarget>,
    shared: Rc<RefCell<TrayShared>>,
    icon_idle: Retained<NSImage>,
    icon_listening: Retained<NSImage>,
    icon_paused: Retained<NSImage>,
    mtm: MainThreadMarker,
}

impl TrayController {
    pub fn install(
        action_tx: Sender<TrayAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Result<Self, String> {
        let icon_idle = create_macos_status_image(IconState::Idle)?;
        let icon_listening = create_macos_status_image(IconState::Listening)?;
        let icon_paused = create_macos_status_image(IconState::Paused)?;

        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = status_item.button(mtm) {
            button.setImage(Some(&icon_idle));
            let tip = NSString::from_str("Диктор — Готов к диктовке");
            button.setToolTip(Some(&tip));
        }

        let shared = Rc::new(RefCell::new(TrayShared {
            paused: false,
            history: Vec::new(),
            action_tx,
            wake,
        }));
        let target = DictorMenuTarget::new(shared.clone(), mtm);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        rebuild_menu(&menu, &target, &shared.borrow(), mtm);
        status_item.setMenu(Some(&menu));

        Ok(Self {
            status_item,
            _menu: menu,
            _target: target,
            shared,
            icon_idle,
            icon_listening,
            icon_paused,
            mtm,
        })
    }

    pub fn set_state(&mut self, state: IconState, hotkey_label: &str) {
        let paused = state == IconState::Paused;
        self.shared.borrow_mut().paused = paused;
        let (image, tip) = match state {
            IconState::Idle => (&self.icon_idle, format!("Диктор — Нажмите {hotkey_label}")),
            IconState::Listening => (&self.icon_listening, "Диктор — Идёт запись...".to_string()),
            IconState::Paused => (&self.icon_paused, "Диктор — Перехват на паузе".to_string()),
        };
        if let Some(button) = self.status_item.button(self.mtm) {
            button.setImage(Some(image));
            let tip_ns = NSString::from_str(&tip);
            button.setToolTip(Some(&tip_ns));
        }
    }

    pub fn set_history(&mut self, items: &[HistoryItem]) {
        self.shared.borrow_mut().history = items.to_vec();
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.status_item);
    }
}
