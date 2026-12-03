use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use crossbeam_channel::Sender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_BTNFACE, DeleteObject, HBRUSH, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{PBM_SETPOS, PROGRESS_CLASSW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CW_USEDEFAULT,
    CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY,
    GWLP_USERDATA, GetWindowLongPtrW, RegisterClassExW, SW_HIDE, SW_SHOW, SWP_NOMOVE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WM_CLOSE, WM_COMMAND, WM_DROPFILES, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_EX_CONTROLPARENT,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::settings::{ChildFactory, create_ui_font};
use crate::storage::config::LanguageMode;

const CHOOSE: usize = 1;
const CANCEL: usize = 2;
const COPY: usize = 3;
const SAVE: usize = 4;
const TITLE: PCWSTR = w!("Диктор — Распознавание файла");

pub enum ImportAction {
    Choose,
    Drop(Result<PathBuf, String>),
    Cancel,
    Copy,
    Save,
}

pub struct ImportWindow {
    hwnd: HWND,
    font: HFONT,
    _actions: Box<Sender<ImportAction>>,
    language: HWND,
    status: HWND,
    progress: HWND,
    edit: HWND,
    choose: HWND,
    cancel: HWND,
    copy: HWND,
    save: HWND,
    text: String,
    busy: bool,
}

impl ImportWindow {
    pub fn create(actions: Sender<ImportAction>) -> Result<Self, String> {
        unsafe {
            let instance = GetModuleHandleW(None)
                .map_err(|error| error.to_string())?
                .into();
            let class = w!("DictorFileImport");
            let icon = super::icon::app_icon(instance);
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                hIcon: icon,
                hIconSm: icon,
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as *mut _),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                class,
                TITLE,
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                620,
                480,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(|error| format!("Не удалось открыть окно распознавания файла: {error}"))?;
            let actions = Box::new(actions);
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&*actions as *const Sender<ImportAction>) as isize,
            );
            DragAcceptFiles(hwnd, true);

            let dpi = GetDpiForWindow(hwnd).max(96);
            let scale = |px| (px * dpi as i32) / 96;
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                scale(620),
                scale(480),
                SWP_NOMOVE | SWP_NOZORDER,
            );
            let font = create_ui_font(dpi);
            let controls = ChildFactory {
                parent: hwnd,
                hinst: instance,
                font,
                dpi: dpi as i32,
            };
            controls.label(
                "Перетащите аудиофайл сюда или выберите его.",
                [18, 19, 375, 22],
            );
            let button = |label, rect, id| {
                controls.make(
                    "BUTTON",
                    label,
                    BS_PUSHBUTTON as u32 | WS_TABSTOP.0,
                    rect,
                    id as isize,
                )
            };
            let choose = button("Выбрать файл…", [435, 14, 150, 32], CHOOSE);
            controls.label("Язык распознавания", [18, 65, 140, 22]);
            let language = controls.make(
                "COMBOBOX",
                "",
                CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0,
                [161, 60, 240, 150],
                10,
            );
            for mode in LanguageMode::all() {
                let name = wide(mode.label_ru());
                SendMessageW(
                    language,
                    CB_ADDSTRING,
                    None,
                    Some(LPARAM(name.as_ptr() as isize)),
                );
            }
            let cancel = button("Отменить", [435, 58, 150, 30], CANCEL);
            let progress_class = String::from_utf16_lossy(PROGRESS_CLASSW.as_wide());
            let progress = controls.make(&progress_class, "", 0, [18, 101, 567, 8], 11);
            let status = controls.label("Ожидает аудиофайл", [18, 118, 567, 38]);
            controls.label("Распознанный текст", [18, 165, 567, 20]);
            let edit = controls.make(
                "EDIT",
                "",
                ES_MULTILINE as u32
                    | ES_READONLY as u32
                    | ES_AUTOVSCROLL as u32
                    | WS_BORDER.0
                    | WS_VSCROLL.0
                    | WS_TABSTOP.0,
                [18, 190, 567, 183],
                12,
            );
            let copy = button("Копировать", [282, 388, 138, 32], COPY);
            let save = button("Сохранить TXT…", [435, 388, 150, 32], SAVE);
            let mut view = Self {
                hwnd,
                font,
                _actions: actions,
                language,
                status,
                progress,
                edit,
                choose,
                cancel,
                copy,
                save,
                text: String::new(),
                busy: false,
            };
            view.set_busy(false);
            Ok(view)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn show(&self, language: LanguageMode) {
        unsafe {
            if !self.busy {
                let index = LanguageMode::all()
                    .iter()
                    .position(|&mode| mode == language)
                    .unwrap_or(0);
                SendMessageW(self.language, CB_SETCURSEL, Some(WPARAM(index)), None);
            }
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn language(&self) -> LanguageMode {
        let index = unsafe { SendMessageW(self.language, CB_GETCURSEL, None, None) }.0 as usize;
        LanguageMode::all()
            .get(index)
            .copied()
            .unwrap_or(LanguageMode::Auto)
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        unsafe {
            let _ = EnableWindow(self.choose, !busy);
            let _ = EnableWindow(self.language, !busy);
            let _ = EnableWindow(self.cancel, busy);
            let _ = EnableWindow(self.copy, !self.text.is_empty());
            let _ = EnableWindow(self.save, !self.text.is_empty());
        }
    }

    pub fn report(&self, text: &str) {
        let text = wide(text);
        let _ = unsafe { SetWindowTextW(self.status, PCWSTR(text.as_ptr())) };
    }

    pub fn progress(&self, percent: u32) {
        let _ = unsafe {
            SendMessageW(
                self.progress,
                PBM_SETPOS,
                Some(WPARAM(percent as usize)),
                None,
            )
        };
    }

    pub fn finish(&mut self, result: Result<Option<String>, String>) {
        match result {
            Ok(Some(text)) if !text.trim().is_empty() => {
                self.text = text;
                let lines = wide(&self.text.replace('\n', "\r\n"));
                let _ = unsafe { SetWindowTextW(self.edit, PCWSTR(lines.as_ptr())) };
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
        file_dialog(self.hwnd, false)
    }

    pub fn copy(&self) -> Result<(), String> {
        if self.text.is_empty() {
            return Ok(());
        }
        crate::clipboard::paste::copy_text_to_clipboard(&self.text)
    }

    pub fn save(&self) -> Result<bool, String> {
        if self.text.is_empty() {
            return Ok(false);
        }
        let Some(path) = file_dialog(self.hwnd, true)? else {
            return Ok(false);
        };
        save_transcript(&path, &self.text)?;
        Ok(true)
    }
}

impl Drop for ImportWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(self.font.into());
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn file_dialog(hwnd: HWND, save: bool) -> Result<Option<PathBuf>, String> {
    let mut buffer = vec![0u16; 32768];
    let filter = if save {
        w!("Текст (*.txt)\0*.txt\0")
    } else {
        w!(
            "Аудиофайлы\0*.wav;*.wave;*.mp3;*.m4a;*.mp4;*.aac;*.adts;*.opus;*.ogg;*.oga;*.flac;*.aif;*.aiff;*.aifc;*.caf;*.webm;*.mkv\0Все файлы\0*.*\0"
        )
    };
    if save {
        let initial = wide("Расшифровка.txt");
        buffer[..initial.len()].copy_from_slice(&initial);
    }
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: filter,
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrDefExt: if save { w!("txt") } else { PCWSTR::null() },
        Flags: OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                Default::default()
            } else {
                OFN_FILEMUSTEXIST | OFN_HIDEREADONLY
            },
        ..Default::default()
    };
    let selected = unsafe {
        if save {
            GetSaveFileNameW(&mut dialog)
        } else {
            GetOpenFileNameW(&mut dialog)
        }
    };
    if selected.as_bool() {
        let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        return Ok(Some(PathBuf::from(OsString::from_wide(&buffer[..len]))));
    }
    let error = unsafe { CommDlgExtendedError() };
    if error.0 == 0 {
        Ok(None)
    } else {
        Err(format!(
            "Диалог выбора файла завершился с ошибкой {}.",
            error.0
        ))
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

pub(super) fn dropped_file(wparam: WPARAM) -> Result<PathBuf, String> {
    let drop = HDROP(wparam.0 as *mut _);
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        let path = if count == 1 {
            let length = DragQueryFileW(drop, 0, None);
            let mut data = vec![0; length as usize + 1];
            let read = DragQueryFileW(drop, 0, Some(&mut data));
            (read > 0).then(|| PathBuf::from(OsString::from_wide(&data[..read as usize])))
        } else {
            None
        };
        DragFinish(drop);
        path.ok_or_else(|| "Перетащите один аудиофайл.".into())
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let action = match message {
        WM_CLOSE => {
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            return LRESULT(0);
        }
        WM_DROPFILES => Some(ImportAction::Drop(dropped_file(wparam))),
        WM_COMMAND if (wparam.0 >> 16) == 0 => match wparam.0 & 0xFFFF {
            CHOOSE => Some(ImportAction::Choose),
            CANCEL => Some(ImportAction::Cancel),
            COPY => Some(ImportAction::Copy),
            SAVE => Some(ImportAction::Save),
            _ => None,
        },
        _ => None,
    };
    if let Some(action) = action {
        let sender =
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Sender<ImportAction>;
        if let Some(sender) = unsafe { sender.as_ref() } {
            let _ = sender.send(action);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::UI::Shell::DROPFILES;

    fn shell_drop(paths: &[&str]) -> WPARAM {
        let list: Vec<u16> = paths
            .iter()
            .flat_map(|path| wide(path))
            .chain([0])
            .collect();
        let offset = std::mem::size_of::<DROPFILES>();
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, offset + list.len() * 2).unwrap();
            let ptr = GlobalLock(handle).cast::<u8>();
            assert!(!ptr.is_null());
            ptr.cast::<DROPFILES>().write(DROPFILES {
                pFiles: offset as u32,
                fWide: true.into(),
                ..Default::default()
            });
            ptr.add(offset)
                .cast::<u16>()
                .copy_from_nonoverlapping(list.as_ptr(), list.len());
            let _ = GlobalUnlock(handle);
            WPARAM(handle.0 as usize)
        }
    }

    #[test]
    fn drop_extracts_unicode_path_and_rejects_multiple_files() {
        let file = r"C:\Записи\Моя речь.wav";
        assert_eq!(
            dropped_file(shell_drop(&[file])).unwrap(),
            PathBuf::from(file)
        );
        assert!(dropped_file(shell_drop(&[file, file])).is_err());
    }

    #[test]
    fn import_window_routes_a_windows_file_drop_to_the_import_queue() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let window = ImportWindow::create(tx).unwrap();
        let file = r"C:\Записи\Моя речь.opus";
        unsafe {
            SendMessageW(window.hwnd(), WM_DROPFILES, Some(shell_drop(&[file])), None);
        }
        assert!(
            matches!(rx.try_recv().unwrap(), ImportAction::Drop(Ok(path)) if path == Path::new(file))
        );
    }

    #[test]
    fn save_txt_preserves_an_existing_file() {
        let path = std::env::temp_dir().join(format!("dictor-utf8-{}.txt", std::process::id()));
        save_transcript(&path, "Привет, мир!").unwrap();
        assert!(save_transcript(&path, "replacement").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Привет, мир!");
        std::fs::remove_file(path).unwrap();
    }
}
