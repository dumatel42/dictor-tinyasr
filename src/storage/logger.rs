use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use crate::storage::paths;

pub const MAX_LOG_BYTES: u64 = 256 * 1024;

static LOG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

/// Принимает только технические события. Данные речи, буфера обмена и строки драйверов сюда не передаются.
pub fn log_event(level: LogLevel, component: &'static str, message: impl Display) {
    let Ok(path) = paths::log_file_path() else {
        return;
    };
    let _guard = LOG_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let _ = write_log_line(&path, level, component, message, MAX_LOG_BYTES);
}

fn write_log_line(
    path: &Path,
    level: LogLevel,
    component: &str,
    message: impl Display,
    max_bytes: u64,
) -> io::Result<()> {
    let now_ms = paths::unix_time_ms();
    let message = message.to_string().replace(['\r', '\n'], " ");
    let line = format!("[{now_ms}] [{}] [{component}] {message}\n", level.as_str());
    let line_bytes = line.len() as u64;
    if line_bytes > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "log entry is too large",
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    match fs::metadata(path) {
        Ok(meta) if meta.len().saturating_add(line_bytes) > max_bytes => {
            fs::rename(path, path.with_extension("log.old"))?;
        }
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }

    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn rotates_log_when_exceeding_limit() {
        let dir = std::env::temp_dir().join(format!(
            "tinyasr_log_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let log_path = dir.join("app.log");
        let old_path = dir.join("app.log.old");

        for i in 0..12 {
            write_log_line(
                &log_path,
                LogLevel::Warn,
                "audio",
                format_args!("Xrun count={i}"),
                128,
            )
            .expect("write log");
        }

        assert!(
            fs::read_to_string(&log_path)
                .unwrap()
                .contains("Xrun count=11")
        );
        assert!(
            fs::read_to_string(&old_path)
                .unwrap()
                .contains("Xrun count=9")
        );
        assert!(fs::metadata(log_path).unwrap().len() <= 128);
        assert!(fs::metadata(old_path).unwrap().len() <= 128);

        let _ = fs::remove_dir_all(dir);
    }
}
