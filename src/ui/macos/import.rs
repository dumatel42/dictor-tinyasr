use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use crossbeam_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBorderType, NSButton, NSFont, NSModalResponseOK,
    NSOpenPanel, NSPopUpButton, NSProgressIndicator, NSSavePanel, NSScrollView, NSTextField,
    NSTextView, NSWindow, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};

use crate::storage::config::LanguageMode;
use crate::ui::macos::widgets::{
    DictorDropView, add_button, add_label, add_popup, add_progress_bar, rect,
};

pub enum ImportAction {
    Choose,
    Drop(Result<PathBuf, String>),
    Cancel,
    Copy,
    Save,
    VisibilityChanged,
}

struct ImportTargetIvars {
    tx: Sender<ImportAction>,
    wake: crate::ui::macos::WakeHandle,
    language_popup: RefCell<Option<Retained<NSPopUpButton>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ImportTargetIvars]
    struct ImportTarget;

    unsafe impl NSObjectProtocol for ImportTarget {}

    unsafe impl NSWindowDelegate for ImportTarget {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, sender: &NSWindow) -> bool {
            sender.orderOut(None);
            let _ = self.ivars().tx.send(ImportAction::VisibilityChanged);
            self.ivars().wake.post();
            false
        }
    }

    impl ImportTarget {
        #[unsafe(method(onChoose:))]
        fn on_choose(&self, _sender: &objc2::runtime::AnyObject) {
            let _ = self.ivars().tx.send(ImportAction::Choose);
            self.ivars().wake.post();
        }

        #[unsafe(method(onCancel:))]
        fn on_cancel(&self, _sender: &objc2::runtime::AnyObject) {
            let _ = self.ivars().tx.send(ImportAction::Cancel);
            self.ivars().wake.post();
        }

        #[unsafe(method(onCopy:))]
        fn on_copy(&self, _sender: &objc2::runtime::AnyObject) {
            let _ = self.ivars().tx.send(ImportAction::Copy);
            self.ivars().wake.post();
        }

        #[unsafe(method(onSave:))]
        fn on_save(&self, _sender: &objc2::runtime::AnyObject) {
            let _ = self.ivars().tx.send(ImportAction::Save);
            self.ivars().wake.post();
        }

        #[unsafe(method(onLanguageChanged:))]
        fn on_language_changed(&self, _sender: &objc2::runtime::AnyObject) {
            // Выбор языка считывается напрямую через ImportWindow::language().
        }
    }
);

impl ImportTarget {
    fn new(
        tx: Sender<ImportAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ImportTargetIvars {
            tx,
            wake,
            language_popup: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub struct ImportWindow {
    window: Retained<NSWindow>,
    _target: Retained<ImportTarget>,
    language_popup: Retained<NSPopUpButton>,
    status_label: Retained<NSTextField>,
    progress_bar: Retained<NSProgressIndicator>,
    text_view: Retained<NSTextView>,
    choose_btn: Retained<NSButton>,
    cancel_btn: Retained<NSButton>,
    copy_btn: Retained<NSButton>,
    save_btn: Retained<NSButton>,
    text: RefCell<String>,
    busy: RefCell<bool>,
    mtm: MainThreadMarker,
}

impl ImportWindow {
    pub fn create(
        actions: Sender<ImportAction>,
        wake: crate::ui::macos::WakeHandle,
        mtm: MainThreadMarker,
    ) -> Result<Self, String> {
        let style =
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, 620.0, 480.0),
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setTitle(&NSString::from_str("Диктор — Распознавание файла"));
        unsafe { window.setReleasedWhenClosed(false) };
        window.center();

        let target = ImportTarget::new(actions.clone(), wake, mtm);
        window.setDelegate(Some(ProtocolObject::from_ref(&*target)));

        let drop_tx = actions.clone();
        let drop_wake = wake;
        let content = DictorDropView::new(
            rect(0.0, 0.0, 620.0, 480.0),
            Some(Box::new(move |res| {
                let _ = drop_tx.send(ImportAction::Drop(res));
                drop_wake.post();
            })),
            mtm,
        );
        window.setContentView(Some(&content));

        add_label(
            &content,
            "Перетащите аудиофайл сюда или выберите его.",
            rect(18.0, 19.0, 395.0, 22.0),
            false,
            mtm,
        );
        let choose_btn = unsafe {
            add_button(
                &content,
                "Выбрать файл…",
                rect(445.0, 14.0, 155.0, 30.0),
                &target,
                sel!(onChoose:),
                mtm,
            )
        };

        add_label(
            &content,
            "Язык распознавания:",
            rect(18.0, 62.0, 150.0, 22.0),
            false,
            mtm,
        );
        let lang_labels: Vec<&str> = LanguageMode::all().iter().map(|m| m.label_ru()).collect();
        let language_popup = unsafe {
            add_popup(
                &content,
                &lang_labels,
                rect(170.0, 58.0, 250.0, 26.0),
                &target,
                sel!(onLanguageChanged:),
                mtm,
            )
        };
        *target.ivars().language_popup.borrow_mut() = Some(language_popup.clone());

        let cancel_btn = unsafe {
            add_button(
                &content,
                "Отменить",
                rect(445.0, 56.0, 155.0, 30.0),
                &target,
                sel!(onCancel:),
                mtm,
            )
        };

        let progress_bar = add_progress_bar(&content, rect(18.0, 98.0, 582.0, 14.0), mtm);
        let status_label = add_label(
            &content,
            "Ожидает аудиофайл",
            rect(18.0, 120.0, 582.0, 36.0),
            true,
            mtm,
        );
        add_label(
            &content,
            "Распознанный текст",
            rect(18.0, 164.0, 582.0, 20.0),
            false,
            mtm,
        );

        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            rect(18.0, 190.0, 582.0, 225.0),
        );
        scroll.setHasVerticalScroller(true);
        scroll.setBorderType(NSBorderType::BezelBorder);

        let tv_frame = CGRect::new(CGPoint::ZERO, CGSize::new(564.0, 225.0));
        let text_view = NSTextView::initWithFrame(NSTextView::alloc(mtm), tv_frame);
        text_view.setEditable(false);
        text_view.setSelectable(true);
        text_view.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        scroll.setDocumentView(Some(&text_view));
        content.addSubview(&scroll);

        let copy_btn = unsafe {
            add_button(
                &content,
                "Копировать",
                rect(288.0, 430.0, 145.0, 32.0),
                &target,
                sel!(onCopy:),
                mtm,
            )
        };
        let save_btn = unsafe {
            add_button(
                &content,
                "Сохранить TXT…",
                rect(445.0, 430.0, 155.0, 32.0),
                &target,
                sel!(onSave:),
                mtm,
            )
        };

        let mut view = Self {
            window,
            _target: target,
            language_popup,
            status_label,
            progress_bar,
            text_view,
            choose_btn,
            cancel_btn,
            copy_btn,
            save_btn,
            text: RefCell::new(String::new()),
            busy: RefCell::new(false),
            mtm,
        };
        view.set_busy(false);
        Ok(view)
    }

    pub fn is_visible(&self) -> bool {
        self.window.isVisible()
    }

    pub fn show(&self, language: LanguageMode) {
        if !*self.busy.borrow() {
            let index = LanguageMode::all()
                .iter()
                .position(|&mode| mode == language)
                .unwrap_or(0);
            self.language_popup.selectItemAtIndex(index as isize);
        }
        crate::ui::macos::sync_dock_visibility(true, self.mtm);
        self.window.makeKeyAndOrderFront(None);
        NSApplication::sharedApplication(self.mtm).activate();
    }

    pub fn language(&self) -> LanguageMode {
        let index = self.language_popup.indexOfSelectedItem();
        LanguageMode::all()
            .get(index.max(0) as usize)
            .copied()
            .unwrap_or(LanguageMode::Auto)
    }

    pub fn set_busy(&mut self, busy: bool) {
        *self.busy.borrow_mut() = busy;
        let has_text = !self.text.borrow().is_empty();
        self.choose_btn.setEnabled(!busy);
        self.language_popup.setEnabled(!busy);
        self.cancel_btn.setEnabled(busy);
        self.copy_btn.setEnabled(has_text);
        self.save_btn.setEnabled(has_text);
    }

    pub fn report(&self, text: &str) {
        self.status_label.setStringValue(&NSString::from_str(text));
    }

    pub fn progress(&self, percent: u32) {
        self.progress_bar.setDoubleValue(percent.min(100) as f64);
    }

    pub fn finish(&mut self, result: Result<Option<String>, String>) {
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                *self.text.borrow_mut() = text.clone();
                self.text_view.setString(&NSString::from_str(&text));
                self.progress(100);
                self.report("Готово. Текст можно скопировать или сохранить.");
            }
            Ok(Some(_)) => {
                self.progress(100);
                self.report("Речь в файле не найдена.");
            }
            Ok(None) => {
                self.progress(0);
                self.report("Распознавание отменено.");
            }
            Err(error) => {
                self.progress(0);
                self.report(&error);
            }
        }
        self.set_busy(false);
    }

    pub fn choose(&self) -> Result<Option<PathBuf>, String> {
        let panel = NSOpenPanel::openPanel(self.mtm);
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(false);
        panel.setAllowsMultipleSelection(false);
        panel.setTitle(Some(&NSString::from_str("Выберите аудиофайл")));
        let resp = panel.runModal();
        if resp == NSModalResponseOK {
            let urls = panel.URLs();
            if let Some(url) = urls.firstObject()
                && let Some(path) = url.path()
            {
                return Ok(Some(PathBuf::from(path.to_string())));
            }
        }
        Ok(None)
    }

    pub fn copy(&self) -> Result<(), String> {
        let text = self.text.borrow();
        if text.is_empty() {
            return Ok(());
        }
        crate::clipboard::paste::copy_text_to_clipboard(&text)
    }

    pub fn save(&self) -> Result<bool, String> {
        let text = self.text.borrow().clone();
        if text.is_empty() {
            return Ok(false);
        }
        let panel = NSSavePanel::savePanel(self.mtm);
        panel.setNameFieldStringValue(&NSString::from_str("Расшифровка.txt"));
        panel.setCanCreateDirectories(true);
        let resp = panel.runModal();
        if resp != NSModalResponseOK {
            return Ok(false);
        }
        let Some(url) = panel.URL() else {
            return Ok(false);
        };
        let Some(path) = url.path() else {
            return Ok(false);
        };
        save_transcript(Path::new(&path.to_string()), &text)?;
        Ok(true)
    }
}

impl Drop for ImportWindow {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        self.window.orderOut(None);
    }
}

fn save_transcript(path: &Path, text: &str) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    {
        return Err("Для результата выберите имя с расширением .txt.".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                "Файл уже существует. Выберите другое имя для TXT.".into()
            } else {
                format!("Не удалось создать TXT: {error}")
            }
        })?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("Не удалось записать TXT: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_txt_preserves_an_existing_file() {
        let path = std::env::temp_dir().join(format!("dictor-macos-utf8-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        save_transcript(&path, "Привет, мир!").unwrap();
        assert!(save_transcript(&path, "replacement").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Привет, мир!");
        std::fs::remove_file(path).unwrap();
    }
}
