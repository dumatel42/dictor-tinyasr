use std::mem::size_of;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError,
};
use windows::Win32::Graphics::Gdi::{DeleteEnhMetaFile, DeleteObject, HENHMETAFILE, HGDIOBJ};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_UNICODETEXT, CLIPBOARD_FORMAT, OleDuplicateData};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
    MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetForegroundWindow, HWND_MESSAGE, WS_POPUP,
};
use windows::core::w;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    EmptySkipped,
    PastedRestored,
    ClipboardLocked(String),
}

// EmptyClipboard needs a real owner before SetClipboardData accepts new data.
struct ClipboardOwner(HWND);

impl ClipboardOwner {
    fn new() -> Result<Self, String> {
        unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .map(Self)
        .map_err(|error| error.to_string())
    }

    fn open(&self) -> Result<OpenClipboardGuard, String> {
        self.open_for(Duration::from_millis(95))
    }

    fn open_for(&self, timeout: Duration) -> Result<OpenClipboardGuard, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if unsafe { OpenClipboard(Some(self.0)) }.is_ok() {
                return Ok(OpenClipboardGuard);
            }
            if Instant::now() >= deadline {
                return Err("Буфер обмена занят другим приложением".into());
            }
            thread::sleep(Duration::from_millis(12));
        }
    }
}

impl Drop for ClipboardOwner {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct OpenClipboardGuard;

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct ClipboardData {
    format: u32,
    handle: HANDLE,
}

impl ClipboardData {
    fn bytes(format: u32, bytes: &[u8]) -> Result<Self, String> {
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
            .map_err(|error| error.to_string())?;
        let data = Self {
            format,
            handle: HANDLE(memory.0),
        };
        let destination = unsafe { GlobalLock(memory) }.cast::<u8>();
        if destination.is_null() {
            return Err("Не удалось выделить память для буфера обмена".into());
        }
        unsafe {
            destination.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            let _ = GlobalUnlock(memory);
        }
        Ok(data)
    }

    fn text(text: &str) -> Result<Self, String> {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        Self::bytes(u32::from(CF_UNICODETEXT.0), &bytes)
    }

    fn publish(mut self) -> Result<(), String> {
        unsafe { SetClipboardData(self.format, Some(self.handle)) }
            .map_err(|error| error.to_string())?;
        self.handle = HANDLE::default();
        Ok(())
    }
}

impl Drop for ClipboardData {
    fn drop(&mut self) {
        if self.handle.is_invalid() {
            return;
        }
        unsafe {
            match self.format {
                2 | 9 => {
                    let _ = DeleteObject(HGDIOBJ(self.handle.0));
                }
                14 => {
                    let _ = DeleteEnhMetaFile(Some(HENHMETAFILE(self.handle.0)));
                }
                _ => {
                    let _ = GlobalFree(Some(HGLOBAL(self.handle.0)));
                }
            }
        }
    }
}

impl OpenClipboardGuard {
    fn snapshot(&self) -> Result<Vec<ClipboardData>, String> {
        let mut contents = Vec::new();
        let mut format = 0;
        loop {
            format = unsafe {
                SetLastError(ERROR_SUCCESS);
                EnumClipboardFormats(format)
            };
            if format == 0 {
                return if unsafe { GetLastError() } == ERROR_SUCCESS {
                    Ok(contents)
                } else {
                    Err("Не удалось прочитать форматы буфера обмена".into())
                };
            }

            // Preserve standard portable formats plus registered HGLOBAL formats (RTF, HTML, etc).
            if !matches!(format, 1..=2 | 4..=17 | 0xC000..=0xFFFF) {
                return Err("Формат буфера обмена нельзя сохранить. Фраза доступна в трее.".into());
            }
            let source = unsafe { GetClipboardData(format) }.map_err(|error| error.to_string())?;
            let handle =
                unsafe { OleDuplicateData(source, CLIPBOARD_FORMAT(format as u16), GMEM_MOVEABLE) };
            if handle.is_invalid() {
                return Err("Не удалось сохранить содержимое буфера обмена".into());
            }
            contents.push(ClipboardData { format, handle });
        }
    }

    fn replace(&self, contents: Vec<ClipboardData>) -> Result<(), String> {
        unsafe { EmptyClipboard() }.map_err(|error| error.to_string())?;
        let mut result = Ok(());
        for data in contents {
            if let Err(error) = data.publish() {
                result = Err(error);
            }
        }
        result
    }
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    let owner = ClipboardOwner::new()?;
    let data = ClipboardData::text(text)?;
    owner.open()?.replace(vec![data])
}

fn wait_for_modifiers() -> Result<(), String> {
    let modifiers = [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN];
    let deadline = Instant::now() + Duration::from_millis(750);
    while modifiers
        .iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
    {
        if Instant::now() >= deadline {
            return Err("Клавиши не отпущены. Фраза доступна в трее.".into());
        }
        thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

fn make_key_input(key: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        },
    }
}

fn send_ctrl_v(target: HWND) -> Result<(), String> {
    if unsafe { GetForegroundWindow() } != target {
        return Err("Активное окно сменилось. Фраза доступна в трее.".into());
    }
    let inputs = [
        make_key_input(VK_CONTROL, false),
        make_key_input(VK_V, false),
        make_key_input(VK_V, true),
        make_key_input(VK_CONTROL, true),
    ];
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) } as usize;
    if sent == inputs.len() {
        return Ok(());
    }
    if sent > 0 {
        let _ = unsafe { SendInput(&inputs[sent.max(2)..], size_of::<INPUT>() as i32) };
    }
    Err("Windows не приняла команду вставки. Фраза доступна в трее.".into())
}

fn paste(text: &str, target: HWND) -> Result<(), String> {
    if target.is_invalid() {
        return Err("Нет активного окна. Фраза доступна в трее.".into());
    }
    wait_for_modifiers()?;
    if unsafe { GetForegroundWindow() } != target {
        return Err("Активное окно сменилось. Фраза доступна в трее.".into());
    }
    let owner = ClipboardOwner::new()?;
    let data = ClipboardData::text(text)?;

    // Keep the temporary dictation text out of Windows clipboard history and sync.
    let exclude =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    if exclude == 0 {
        return Err("Не удалось подготовить буфер обмена".into());
    }
    let marker = ClipboardData::bytes(exclude, &[0])?;

    let clipboard = owner.open()?;
    let previous = clipboard.snapshot()?;
    if let Err(error) = clipboard.replace(vec![marker, data]) {
        let _ = clipboard.replace(previous);
        return Err(error);
    }
    let sequence = unsafe { GetClipboardSequenceNumber() };
    drop(clipboard);

    let result = send_ctrl_v(target);
    if result.is_ok() {
        thread::sleep(Duration::from_millis(200));
    }

    if unsafe { GetClipboardSequenceNumber() } != sequence {
        return result;
    }
    let clipboard = owner.open_for(Duration::from_secs(2))?;
    if unsafe { GetClipboardSequenceNumber() } == sequence {
        clipboard.replace(previous)?;
    }
    result
}

pub fn paste_text_and_restore(text: &str, target: HWND) -> PasteOutcome {
    if text.trim().is_empty() {
        return PasteOutcome::EmptySkipped;
    }

    match paste(text, target) {
        Ok(()) => PasteOutcome::PastedRestored,
        Err(error) => PasteOutcome::ClipboardLocked(error),
    }
}
