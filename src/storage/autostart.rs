use std::env;
use std::io;

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegSetValueExW,
};
use windows::core::PCWSTR;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "TinyASRDesktop";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Синхронизирует запись автозапуска текущего пользователя Windows (`HKCU\...\Run\TinyASRDesktop`).
pub fn sync_autostart(enabled: bool) -> io::Result<()> {
    let subkey_w = to_wide_null(RUN_SUBKEY);
    let val_name_w = to_wide_null(VALUE_NAME);

    unsafe {
        let mut hkey = Default::default();
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_WRITE | KEY_READ,
            &mut hkey,
        );
        if status.is_err() {
            return Err(io::Error::other(format!(
                "Не удалось открыть ключ реестра автозапуска: {status:?}"
            )));
        }

        let res = if enabled {
            let exe = env::current_exe()?;
            let quoted = format!("\"{}\"", exe.display());
            let data_w = to_wide_null(&quoted);
            let bytes = std::slice::from_raw_parts(
                data_w.as_ptr() as *const u8,
                data_w.len() * std::mem::size_of::<u16>(),
            );
            let set_st = RegSetValueExW(
                hkey,
                PCWSTR(val_name_w.as_ptr()),
                Some(0),
                REG_SZ,
                Some(bytes),
            );
            if set_st.is_err() {
                Err(io::Error::other(format!(
                    "Ошибка записи значения автозапуска: {set_st:?}"
                )))
            } else {
                Ok(())
            }
        } else {
            let del_st = RegDeleteValueW(hkey, PCWSTR(val_name_w.as_ptr()));
            // ERROR_FILE_NOT_FOUND (2) при отключении уже отсутствующего ключа — норма.
            if del_st.is_ok() || del_st.0 == 2 {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "Ошибка удаления значения автозапуска: {del_st:?}"
                )))
            }
        };

        let _ = RegCloseKey(hkey);
        res
    }
}
