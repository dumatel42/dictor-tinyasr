use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBezelStyle, NSButton, NSControlStateValueOff, NSControlStateValueOn, NSDragOperation,
    NSDraggingDestination, NSDraggingInfo, NSFont, NSPasteboard, NSPasteboardTypeFileURL,
    NSPopUpButton, NSProgressIndicator, NSProgressIndicatorStyle, NSTextField, NSURLNSPasteboardSupport,
    NSView,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSObjectProtocol, NSRect, NSString, NSURL};

pub type DropCallback = Box<dyn Fn(Result<PathBuf, String>)>;

pub struct DropViewIvars {
    on_drop: Option<DropCallback>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DropViewIvars]
    pub struct DictorDropView;

    unsafe impl NSObjectProtocol for DictorDropView {}

    unsafe impl NSDraggingDestination for DictorDropView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(
            &self,
            sender: &ProtocolObject<dyn NSDraggingInfo>,
        ) -> NSDragOperation {
            let pb = sender.draggingPasteboard();
            if extract_dropped_paths(&pb).is_empty() {
                NSDragOperation::None
            } else {
                NSDragOperation::Copy
            }
        }

        #[unsafe(method(prepareForDragOperation:))]
        fn prepare_for_drag_operation(
            &self,
            _sender: &ProtocolObject<dyn NSDraggingInfo>,
        ) -> bool {
            true
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_for_drag_operation(
            &self,
            sender: &ProtocolObject<dyn NSDraggingInfo>,
        ) -> bool {
            if let Some(cb) = &self.ivars().on_drop {
                let pb = sender.draggingPasteboard();
                let paths = extract_dropped_paths(&pb);
                if paths.len() == 1 {
                    cb(Ok(paths.into_iter().next().unwrap()));
                    true
                } else {
                    cb(Err("Перетащите один аудиофайл.".into()));
                    false
                }
            } else {
                false
            }
        }
    }

    impl DictorDropView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl DictorDropView {
    pub fn new(
        frame: CGRect,
        on_drop: Option<DropCallback>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DropViewIvars { on_drop });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let types = NSArray::from_slice(&[unsafe { NSPasteboardTypeFileURL }]);
        view.registerForDraggedTypes(&types);
        view
    }
}

fn extract_dropped_paths(pb: &NSPasteboard) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(items) = pb.pasteboardItems() {
        for item in items {
            if let Some(url_str) = item.stringForType(unsafe { NSPasteboardTypeFileURL })
                && let Some(url) = NSURL::URLWithString(&url_str)
                && let Some(path) = url.path()
            {
                out.push(PathBuf::from(path.to_string()));
            }
        }
    }
    if out.is_empty()
        && let Some(url) = NSURL::URLFromPasteboard(pb)
        && let Some(path) = url.path()
    {
        out.push(PathBuf::from(path.to_string()));
    }
    out
}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

pub fn add_label(
    parent: &NSView,
    text: &str,
    frame: NSRect,
    wrapping: bool,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let ns = NSString::from_str(text);
    let field = if wrapping {
        NSTextField::wrappingLabelWithString(&ns, mtm)
    } else {
        NSTextField::labelWithString(&ns, mtm)
    };
    field.setFrame(frame);
    field.setFont(Some(&NSFont::systemFontOfSize(13.0)));
    parent.addSubview(&field);
    field
}

/// Создаёт нативную кнопку AppKit и добавляет её в родительское представление.
///
/// # Safety
///
/// `target` должен корректно отвечать на селектор `action`.
pub unsafe fn add_button(
    parent: &NSView,
    title: &str,
    frame: NSRect,
    target: &AnyObject,
    action: objc2::runtime::Sel,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    let ns = NSString::from_str(title);
    let btn = unsafe { NSButton::buttonWithTitle_target_action(&ns, Some(target), Some(action), mtm) };
    btn.setBezelStyle(NSBezelStyle::Push);
    btn.setFrame(frame);
    parent.addSubview(&btn);
    btn
}

/// Создаёт чекбокс AppKit и добавляет его в родительское представление.
///
/// # Safety
///
/// `target` должен корректно отвечать на селектор `action`.
pub unsafe fn add_checkbox(
    parent: &NSView,
    title: &str,
    frame: NSRect,
    target: &AnyObject,
    action: objc2::runtime::Sel,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    let ns = NSString::from_str(title);
    let chk = unsafe {
        NSButton::checkboxWithTitle_target_action(&ns, Some(target), Some(action), mtm)
    };
    chk.setFrame(frame);
    parent.addSubview(&chk);
    chk
}

/// Создаёт выпадающий список `NSPopUpButton` и добавляет его в родительское представление.
///
/// # Safety
///
/// `target` должен корректно отвечать на селектор `action`.
pub unsafe fn add_popup(
    parent: &NSView,
    items: &[&str],
    frame: NSRect,
    target: &AnyObject,
    action: objc2::runtime::Sel,
    mtm: MainThreadMarker,
) -> Retained<NSPopUpButton> {
    let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), frame, false);
    for label in items {
        popup.addItemWithTitle(&NSString::from_str(label));
    }
    unsafe {
        popup.setTarget(Some(target));
        popup.setAction(Some(action));
    }
    parent.addSubview(&popup);
    popup
}

pub fn add_progress_bar(parent: &NSView, frame: NSRect, mtm: MainThreadMarker) -> Retained<NSProgressIndicator> {
    let bar = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm), frame);
    bar.setIndeterminate(false);
    bar.setStyle(NSProgressIndicatorStyle::Bar);
    bar.setMinValue(0.0);
    bar.setMaxValue(100.0);
    bar.setDoubleValue(0.0);
    parent.addSubview(&bar);
    bar
}

pub fn set_checkbox(btn: &NSButton, checked: bool) {
    btn.setState(if checked {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

pub fn is_checked(btn: &NSButton) -> bool {
    btn.state() == NSControlStateValueOn
}
