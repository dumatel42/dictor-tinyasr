use super::*;
use std::cell::RefCell;

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn log_event(_: LogLevel, _: &'static str, message: impl std::fmt::Display) {
    LOG.with_borrow_mut(|lines| lines.push(message.to_string()));
}

#[test]
fn only_known_memory_formats_are_duplicated() {
    for id in [1, 7, 8, 13, 15, 16, 17] {
        assert!(portable_format(id, None));
    }
    for id in [0, 2, 3, 9, 12, 14, 0x80, 0x200, 0x300, 0xc000] {
        assert!(!portable_format(id, None));
    }
    for name in [
        "html format",
        "Rich Text Format",
        "PNG",
        "Preferred DropEffect",
    ] {
        assert!(portable_format(0xc001, Some(name)));
    }
    for name in ["DataObject", "Ole Private Data", "FileContents", "Unknown"] {
        assert!(!portable_format(0xc001, Some(name)));
    }
}

fn check_unicode(inputs: &[INPUT], text: &str) {
    assert_eq!(inputs.len(), text.encode_utf16().count() * 2);
    for (pair, unit) in inputs.as_chunks::<2>().0.iter().zip(text.encode_utf16()) {
        let [down, up] = unsafe { [pair[0].Anonymous.ki, pair[1].Anonymous.ki] };
        assert_eq!((down.wVk.0, up.wVk.0), (0, 0));
        assert_eq!((down.wScan, up.wScan), (unit, unit));
        assert_eq!(down.dwFlags, KEYEVENTF_UNICODE);
        assert_eq!(up.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
    }
}

#[test]
fn unicode_preserves_surrogates_and_never_injects_commands() {
    let text = "Привет, Windows 🦀!";
    let inputs = unicode_inputs(text).unwrap();
    check_unicode(&inputs, text);
    assert_eq!(pending_releases(&inputs, 1).len(), 1);
    assert!(pending_releases(&inputs, 2).is_empty());
    for command in ["a\rb", "a\nb", "a\tb", "a\x1bb"] {
        assert!(unicode_inputs(command).is_err());
    }
    assert_eq!(paste_text_and_restore(" \t", 0), PasteOutcome::EmptySkipped);
}

#[test]
fn null_data_without_last_error_selects_direct_input_not_an_empty_snapshot() {
    unsafe { SetLastError(ERROR_SUCCESS) };
    let error = ClipboardError::win32(
        "GetClipboardData",
        0xc123,
        windows::core::Error::from_win32(),
    );
    assert!(complete_snapshot(Err(error)).is_none());
    LOG.with_borrow(|lines| {
        assert_eq!(
            lines,
            &["snapshot: GetClipboardData format=49443 code=0x00000000"]
        )
    });
}

#[test]
fn identical_sequence_does_not_authorize_a_different_owner() {
    let owner = HWND(std::ptr::dangling_mut());
    let version = ClipboardVersion {
        owner,
        sequence: 42,
    };
    assert!(version.matches(Some(owner), 42));
    assert!(!version.matches(None, 42));
    assert!(!version.matches(Some(HWND::default()), 42));
    assert!(!version.matches(Some(owner), 43));
}

#[test]
fn restoration_does_not_mask_input_failure_or_claim_success() {
    let failure = || ClipboardError {
        operation: "SetClipboardData",
        format: 13,
        code: 0,
    };
    assert_eq!(finish(Err("input"), Err(failure())), Err("input"));
    assert_eq!(
        finish(Ok(()), Err(failure())),
        Ok(PasteOutcome::SentRestoreFailed)
    );
    assert_eq!(
        finish(Ok(()), Ok(PasteOutcome::SentClipboardChanged)),
        Ok(PasteOutcome::SentClipboardChanged)
    );
    assert!(!failure().prepare_failed().contains("0x"));
    LOG.with_borrow(|lines| {
        assert_eq!(
            lines[0],
            "restore: SetClipboardData format=13 code=0x00000000"
        )
    });
}

#[test]
fn partial_ctrl_v_only_releases_pressed_keys() {
    let inputs = ctrl_v_inputs();
    assert!(pending_releases(&inputs, 0).is_empty());
    assert!(pending_releases(&inputs, 4).is_empty());
    for (sent, keys) in [
        (1, vec![VK_CONTROL]),
        (2, vec![VK_V, VK_CONTROL]),
        (3, vec![VK_CONTROL]),
    ] {
        let releases = pending_releases(&inputs, sent);
        assert_eq!(releases.len(), keys.len());
        for (input, key) in releases.iter().zip(keys) {
            let event = unsafe { input.Anonymous.ki };
            assert_eq!(event.wVk, key);
            assert_eq!(event.dwFlags, KEYEVENTF_KEYUP);
        }
    }
}

#[test]
fn native_snapshot_copy_outlives_source_and_obeys_budget() {
    let text = "PRIVATE — Тест 🦀";
    let original = ClipboardData::text(text).unwrap();
    let mut remaining = 0;
    assert!(ClipboardData::duplicate(original.format, original.handle, &mut remaining).is_err());
    remaining = 1024;
    let copy = ClipboardData::duplicate(original.format, original.handle, &mut remaining).unwrap();
    assert!(remaining < 1024);
    drop(original);
    let expected: Vec<_> = text.encode_utf16().chain([0]).collect();
    let memory = HGLOBAL(copy.handle.0);
    unsafe {
        assert!(GlobalSize(memory) >= expected.len() * 2);
        let ptr = GlobalLock(memory).cast::<u16>();
        assert!(!ptr.is_null());
        assert_eq!(std::slice::from_raw_parts(ptr, expected.len()), expected);
        let _ = GlobalUnlock(memory);
    }
    LOG.with_borrow(|lines| assert!(lines.iter().all(|line| !line.contains("PRIVATE"))));
}
