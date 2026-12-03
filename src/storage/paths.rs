use std::env;
use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const APP_DIR_NAME: &str = "TinyASR Desktop";
static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

/// Возвращает каталог хранения пользовательских данных в `%APPDATA%\TinyASR Desktop\`.
/// Никогда не использует каталог расположения `.exe`.
pub fn app_data_dir() -> io::Result<PathBuf> {
    let base = env::var_os("APPDATA")
        .or_else(|| env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
    Ok(base.join(APP_DIR_NAME))
}

pub fn config_file_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("config.json"))
}

pub fn history_file_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("history.json"))
}

pub fn draft_file_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("draft.json"))
}

pub fn log_file_path() -> io::Result<PathBuf> {
    Ok(app_data_dir()?.join("app.log"))
}

pub fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Атомарная запись файла через временный файл в той же директории.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let id = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{id}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
