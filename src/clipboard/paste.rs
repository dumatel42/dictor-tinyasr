use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardOwner, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
    VK_SHIFT, VK_V,
};

use crate::storage::logger::{LogLevel, log_event};

const CF_UNICODETEXT_ID: u32 = 13;
const MAX_FORMAT_BYTES: usize = 16 * 1024 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
const OPEN_TIMEOUT: Duration = Duration::from_millis(100);
const RESTORE_TIMEOUT: Duration = Duration::from_secs(2);
static PASTE_ID: AtomicU64 = AtomicU64::new(0);

const CLIPBOARD_BUSY: &str = "Не удалось открыть буфер обмена";
const SNAPSHOT_FAILED: &str = "Не удалось прочитать форматы буфера обмена";
const SNAPSHOT_TOO_LARGE: &str = "Содержимое буфера обмена превышает лимит копирования";
const SNAPSHOT_UNSUPPORTED: &str = "Буфер обмена содержит неподдерживаемые форматы";
const ALLOCATION_FAILED: &str = "Не удалось выделить память для буфера обмена";
const REPLACE_FAILED: &str = "Не удалось записать данные в буфер обмена";
const RESTORE_FAILED: &str = "Не удалось полностью восстановить буфер обмена";
const CLIPBOARD_CHANGED: &str = "Буфер обмена изменился до вставки";
const INPUT_FAILED: &str = "Windows не приняла команду вставки";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    EmptySkipped,
    PastedRestored,
    PastedClipboardChanged,
    Failed(&'static str),
}

enum ClipboardSnapshot {
    Empty,
    Formats(Vec<(u32, ClipboardMemory)>),
}

struct OpenClipboardGuard;

impl OpenClipboardGuard {
    fn new(owner: HWND, timeout: Duration) -> Result<Self, &'static str> {
        let deadline = Instant::now() + timeout;
        loop {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Ok(Self);
            }
            if Instant::now() >= deadline {
                return Err(CLIPBOARD_BUSY);
            }
            thread::sleep(Duration::from_millis(12));
        }
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct ClipboardMemory(HGLOBAL);

impl ClipboardMemory {
    fn copy_from(bytes: &[u8]) -> Result<Self, &'static str> {
        let memory = Self(
            unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) }
                .map_err(|_| ALLOCATION_FAILED)?,
        );
        let dest = unsafe { GlobalLock(memory.0) }.cast::<u8>();
        if dest.is_null() {
            return Err(ALLOCATION_FAILED);
        }
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), dest, bytes.len());
            let _ = GlobalUnlock(memory.0);
        }
        Ok(memory)
    }

    fn from_text(text: &str) -> Result<Self, &'static str> {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        Self::copy_from(&bytes)
    }

    fn install(mut self, format: u32) -> Result<(), &'static str> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0))) }.map_err(|_| REPLACE_FAILED)?;
        self.0 = HGLOBAL::default(); // Windows owns the handle after a successful SetClipboardData.
        Ok(())
    }
}

impl Drop for ClipboardMemory {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { GlobalFree(Some(self.0)) };
        }
    }
}

fn is_restorable_clipboard_format(format: u32, name: Option<&str>) -> bool {
    match format {
        1 | 4..=8 | 10..=13 | 15..=17 => true,
        0xC000..=0xFFFF => name.is_some_and(|name| {
            ![
                "DataObject",
                "Ole Private Data",
                "Embed Source",
                "Embedded Object",
                "Object Descriptor",
                "Link Source",
                "Link Source Descriptor",
                "OwnerLink",
                "ObjectLink",
                "Native",
                "FileContents",
            ]
            .iter()
            .any(|blocked| name.eq_ignore_ascii_case(blocked))
        }),
        _ => false,
    }
}

impl ClipboardSnapshot {
    fn read(_clipboard: &OpenClipboardGuard) -> Result<Self, &'static str> {
        let mut formats = Vec::new();
        let mut id = 0;
        let mut was_empty = true;
        let mut total_bytes = 0;
        loop {
            id = unsafe { EnumClipboardFormats(id) };
            if id == 0 {
                if unsafe { GetLastError() } != ERROR_SUCCESS {
                    return Err(SNAPSHOT_FAILED);
                }
                break;
            }
            was_empty = false;
            let name = if id >= 0xC000 {
                let mut wide = [0; 256];
                let len = unsafe { GetClipboardFormatNameW(id, &mut wide) };
                (len > 0).then(|| String::from_utf16_lossy(&wide[..len as usize]))
            } else {
                None
            };
            if !is_restorable_clipboard_format(id, name.as_deref()) {
                continue;
            }

            let handle = HGLOBAL(
                unsafe { GetClipboardData(id) }
                    .map_err(|_| SNAPSHOT_FAILED)?
                    .0,
            );
            let size = unsafe { GlobalSize(handle) };
            if size > MAX_FORMAT_BYTES || total_bytes + size > MAX_SNAPSHOT_BYTES {
                return Err(SNAPSHOT_TOO_LARGE);
            }
            if size == 0 {
                // Registered formats can use opaque handles even when their names are unfamiliar.
                if id >= 0xC000 {
                    continue;
                }
                return Err(SNAPSHOT_FAILED);
            }
            let source = unsafe { GlobalLock(handle) }.cast::<u8>();
            if source.is_null() {
                return Err(SNAPSHOT_FAILED);
            }
            let copy =
                ClipboardMemory::copy_from(unsafe { std::slice::from_raw_parts(source, size) });
            let _ = unsafe { GlobalUnlock(handle) };
            formats.push((id, copy?));
            total_bytes += size;
        }
        if was_empty {
            Ok(Self::Empty)
        } else if formats.is_empty() {
            Err(SNAPSHOT_UNSUPPORTED)
        } else {
            Ok(Self::Formats(formats))
        }
    }

    fn restore(self, _clipboard: &OpenClipboardGuard) -> Result<(), &'static str> {
        unsafe { EmptyClipboard() }.map_err(|_| RESTORE_FAILED)?;
        if let Self::Formats(formats) = self {
            let mut failed = false;
            for (id, memory) in formats {
                failed |= memory.install(id).is_err();
            }
            if failed {
                return Err(RESTORE_FAILED);
            }
        }
        Ok(())
    }
}

pub fn copy_text_to_clipboard(owner: HWND, text: &str) -> Result<(), String> {
    let copy = || {
        let memory = ClipboardMemory::from_text(text)?;
        let _clipboard = OpenClipboardGuard::new(owner, OPEN_TIMEOUT)?;
        unsafe { EmptyClipboard() }.map_err(|_| REPLACE_FAILED)?;
        memory.install(CF_UNICODETEXT_ID)
    };
    copy().map_err(|err| {
        log_event(
            LogLevel::Error,
            "clipboard",
            format_args!("CopyFailed {err}"),
        );
        err.to_owned()
    })
}

struct PasteMarker {
    format: u32,
    id: [u8; 8],
}

impl PasteMarker {
    fn new() -> Result<Self, &'static str> {
        let format =
            unsafe { RegisterClipboardFormatW(windows::core::w!("TinyASR Desktop Paste ID")) };
        if format == 0 {
            return Err(REPLACE_FAILED);
        }
        Ok(Self {
            format,
            id: PASTE_ID.fetch_add(1, Ordering::Relaxed).to_le_bytes(),
        })
    }

    fn is_current(&self, owner: HWND, _clipboard: &OpenClipboardGuard) -> bool {
        if unsafe { GetClipboardOwner() }.ok() != Some(owner) {
            return false;
        }
        let Ok(handle) = (unsafe { GetClipboardData(self.format) }) else {
            return false;
        };
        let handle = HGLOBAL(handle.0);
        if unsafe { GlobalSize(handle) } < self.id.len() {
            return false;
        }
        let source = unsafe { GlobalLock(handle) }.cast::<u8>();
        if source.is_null() {
            return false;
        }
        let matches = unsafe { std::slice::from_raw_parts(source, self.id.len()) } == self.id;
        let _ = unsafe { GlobalUnlock(handle) };
        matches
    }
}

fn install_paste_text(
    owner: HWND,
    text: &str,
) -> Result<(ClipboardSnapshot, PasteMarker), &'static str> {
    let memory = ClipboardMemory::from_text(text)?;
    // Windows can advance the sequence number when a target reads a synthesized text format.
    let marker = PasteMarker::new()?;
    let marker_memory = ClipboardMemory::copy_from(&marker.id)?;
    let clipboard = OpenClipboardGuard::new(owner, OPEN_TIMEOUT)?;
    let snapshot = ClipboardSnapshot::read(&clipboard)?;
    unsafe { EmptyClipboard() }.map_err(|_| REPLACE_FAILED)?;
    if let Err(err) = memory
        .install(CF_UNICODETEXT_ID)
        .and_then(|()| marker_memory.install(marker.format))
    {
        snapshot.restore(&clipboard)?;
        return Err(err);
    }
    Ok((snapshot, marker))
}

fn restore_if_unchanged(
    owner: HWND,
    snapshot: ClipboardSnapshot,
    marker: &PasteMarker,
) -> Result<bool, &'static str> {
    let clipboard = OpenClipboardGuard::new(owner, RESTORE_TIMEOUT).map_err(|_| RESTORE_FAILED)?;
    if !marker.is_current(owner, &clipboard) {
        return Ok(false);
    }
    snapshot.restore(&clipboard)?;
    Ok(true)
}

fn is_vk_physically_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

fn make_key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYEVENTF_SCANCODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    // Если используем scan=0 при нестандартных VK, fallback на VK без KEYEVENTF_SCANCODE
    if scan == 0 {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if key_up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    } else {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }
}

/// Ждёт отпускания модификаторов, способных превратить Ctrl+V в Win+V / Ctrl+Shift+V / Alt+Ctrl+V,
/// и при необходимости мягко сбрасывает зависшее состояние в очереди ввода.
fn wait_conflicting_modifiers_released() {
    let deadline = std::time::Instant::now() + Duration::from_millis(250);
    let mods = [
        VK_LWIN,
        VK_RWIN,
        VK_SHIFT,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
        VK_CONTROL,
        VK_LCONTROL,
        VK_RCONTROL,
    ];
    while std::time::Instant::now() < deadline {
        if !mods.iter().any(|&vk| is_vk_physically_down(vk)) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Принудительно отпускаем модификаторы в логическом состоянии, если пользователь ещё не отпустил физически (Toggle-переход).
    let mut releases = Vec::new();
    for &vk in &[VK_LWIN, VK_RWIN, VK_LMENU, VK_RMENU, VK_LSHIFT, VK_RSHIFT] {
        if is_vk_physically_down(vk) {
            releases.push(make_key_input(vk, true));
        }
    }
    if !releases.is_empty() {
        unsafe {
            let _ = SendInput(&releases, std::mem::size_of::<INPUT>() as i32);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn send_ctrl_v() -> bool {
    // Важно: для SendInput с VK_CONTROL + VK_V используем виртуальный код (без KEYEVENTF_SCANCODE-only),
    // чтобы работало на русской и английской раскладке одинаково.
    let vsc_ctrl = unsafe { MapVirtualKeyW(VK_CONTROL.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let vsc_v = unsafe { MapVirtualKeyW(VK_V.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    wScan: vsc_ctrl,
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
                    wVk: VK_V,
                    wScan: vsc_v,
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
                    wVk: VK_V,
                    wScan: vsc_v,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    wScan: vsc_ctrl,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    (unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) }) as usize == inputs.len()
}

pub fn paste_text_and_restore(owner: HWND, text: &str) -> PasteOutcome {
    if text.trim().is_empty() {
        return PasteOutcome::EmptySkipped;
    }

    let paste = || {
        let (snapshot, marker) = install_paste_text(owner, text)?;
        thread::sleep(Duration::from_millis(20));
        wait_conflicting_modifiers_released();
        match OpenClipboardGuard::new(owner, OPEN_TIMEOUT) {
            Ok(clipboard) if !marker.is_current(owner, &clipboard) => {
                return Err(CLIPBOARD_CHANGED);
            }
            Err(err) => {
                restore_if_unchanged(owner, snapshot, &marker)?;
                return Err(err);
            }
            Ok(_) => {}
        }
        let sent = send_ctrl_v();
        // Electron/Chromium/Qt read the clipboard asynchronously after Ctrl+V.
        thread::sleep(Duration::from_millis(210));
        let restored = restore_if_unchanged(owner, snapshot, &marker)?;
        if !sent {
            return Err(INPUT_FAILED);
        }
        Ok(if restored {
            PasteOutcome::PastedRestored
        } else {
            PasteOutcome::PastedClipboardChanged
        })
    };
    paste().unwrap_or_else(|err| {
        log_event(
            LogLevel::Error,
            "clipboard",
            format_args!("PasteFailed {err}"),
        );
        PasteOutcome::Failed(err)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_memory_formats_and_excludes_gdi_and_ole_handles() {
        for id in [1, 7, 8, 13, 15, 16, 17] {
            assert!(is_restorable_clipboard_format(id, None));
        }
        for id in [
            0, 2, 3, 9, 14, 0x0080, 0x008E, 0x0200, 0x02FF, 0x0300, 0x03FF,
        ] {
            assert!(!is_restorable_clipboard_format(id, None));
        }
        for name in [
            "HTML Format",
            "Rich Text Format",
            "PNG",
            "Preferred DropEffect",
        ] {
            assert!(is_restorable_clipboard_format(0xC012, Some(name)));
        }
        for name in [
            "DataObject",
            "ole private data",
            "Embed Source",
            "Embedded Object",
            "Object Descriptor",
            "Link Source Descriptor",
            "FileContents",
        ] {
            assert!(!is_restorable_clipboard_format(0xC012, Some(name)));
        }
        assert!(!is_restorable_clipboard_format(0xC012, None));
    }
}
