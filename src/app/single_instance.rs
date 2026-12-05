#[cfg(target_os = "windows")]
mod imp {
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
    };
    use windows::core::PCWSTR;

    use crate::ui::WM_APP_SHOW_SETTINGS;

    pub const CONTROLLER_WINDOW_CLASS: &str = "TinyASRDesktopControllerWnd";

    pub struct SingleInstanceGuard {
        handle: HANDLE,
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.handle.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub enum InstanceCheck {
        Primary(SingleInstanceGuard),
        AlreadyRunning,
    }

    /// Проверяет, запущен ли уже экземпляр приложения; при наличии — просит его показать окно настроек.
    pub fn acquire_or_notify_existing() -> Result<InstanceCheck, String> {
        let name = wide_null("Local\\TinyASRDesktopSingleInstance");
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()))
                .map_err(|error| format!("Не удалось проверить запуск Диктора. {error}"))?;

            if GetLastError() == ERROR_ALREADY_EXISTS {
                let class_w = wide_null(CONTROLLER_WINDOW_CLASS);
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline {
                    if let Ok(hwnd) = FindWindowW(PCWSTR(class_w.as_ptr()), None) {
                        let mut pid = 0;
                        GetWindowThreadProcessId(hwnd, Some(&mut pid));
                        if pid != 0 {
                            let _ = AllowSetForegroundWindow(pid);
                        }
                        let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
                        break;
                    }
                    thread::sleep(Duration::from_millis(40));
                }
                let _ = CloseHandle(handle);
                return Ok(InstanceCheck::AlreadyRunning);
            }

            Ok(InstanceCheck::Primary(SingleInstanceGuard { handle }))
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use crate::storage::paths;

    static SHOW_SETTINGS_CB: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

    pub struct SingleInstanceGuard {
        _lock_file: File,
        sock_path: PathBuf,
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
    }

    impl SingleInstanceGuard {
        /// Регистрирует обработчик активации настроек от повторного запуска приложения.
        pub fn set_show_settings_handler(&self, handler: Arc<dyn Fn() + Send + Sync>) {
            if let Ok(mut guard) = SHOW_SETTINGS_CB.lock() {
                *guard = Some(handler);
            }
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            let _ = UnixStream::connect(&self.sock_path);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
            let _ = fs::remove_file(&self.sock_path);
            if let Ok(mut guard) = SHOW_SETTINGS_CB.lock() {
                *guard = None;
            }
        }
    }

    pub enum InstanceCheck {
        Primary(SingleInstanceGuard),
        AlreadyRunning,
    }

    /// Проверяет, запущен ли уже экземпляр приложения; при наличии — просит его показать окно настроек.
    pub fn acquire_or_notify_existing() -> Result<InstanceCheck, String> {
        let dir = paths::app_data_dir()
            .map_err(|e| format!("Не удалось определить каталог данных: {e}"))?;
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Не удалось создать каталог данных: {e}"))?;

        let lock_path = dir.join("dictor.lock");
        let sock_path = dir.join("dictor.sock");

        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("Не удалось открыть lock-файл: {e}"))?;

        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                if let Ok(mut stream) = UnixStream::connect(&sock_path) {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
                    let _ = stream.write_all(b"SHOW_SETTINGS\n");
                }
                return Ok(InstanceCheck::AlreadyRunning);
            }
            return Err(format!("Не удалось проверить запуск Диктора: {err}"));
        }

        let _ = fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path)
            .map_err(|e| format!("Не удалось создать IPC-сокет: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();

        let join = thread::Builder::new()
            .name("single-instance-ipc".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if stop_clone.load(Ordering::Acquire) {
                        break;
                    }
                    let mut stream = stream;
                    let mut buf = [0_u8; 32];
                    if let Ok(n) = stream.read(&mut buf)
                        && std::str::from_utf8(&buf[..n]).is_ok_and(|s| s.contains("SHOW_SETTINGS"))
                        && let Ok(guard) = SHOW_SETTINGS_CB.lock()
                        && let Some(cb) = guard.as_ref()
                    {
                        cb();
                    }
                }
            })
            .map_err(|e| format!("Не удалось запустить поток IPC: {e}"))?;

        Ok(InstanceCheck::Primary(SingleInstanceGuard {
            _lock_file: lock_file,
            sock_path,
            stop,
            join: Some(join),
        }))
    }
}

pub use imp::{InstanceCheck, SingleInstanceGuard, acquire_or_notify_existing};
#[cfg(target_os = "windows")]
pub use imp::CONTROLLER_WINDOW_CLASS;
