use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::process::Child;
#[cfg(target_os = "macos")]
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use crate::storage::logger::{LogLevel, log_event};
use crate::storage::paths;
use crate::update::transport::{
    compute_file_sha256, download_file_with_progress, download_text, downloads_dir,
    reveal_file_in_file_manager,
};
use crate::update::{ApplyArgs, CleanupArgs, ReleaseTarget, StagedUpdate, parse_sha256sums};
#[cfg(target_os = "macos")]
use crate::update::is_macos_readonly_or_translocated;

const STALE_STAGING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Результат запуска процесса применения обновления.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyLaunchOutcome {
    TrampolineStarted,
    SavedToDownloads(PathBuf),
    CancelledByUser,
}

/// Скачивает `SHA256SUMS.txt` и артефакт, проверяет SHA-256 и готовит staging.
pub fn download_and_stage<F>(
    target: &ReleaseTarget,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<StagedUpdate, String>
where
    F: FnMut(u64, Option<u64>),
{
    let staging_dir = std::env::temp_dir().join(format!(
        "dictor-update-{}-{}",
        std::process::id(),
        paths::unix_time_ms()
    ));
    fs::create_dir_all(&staging_dir)
        .map_err(|e| format!("Не удалось создать временный каталог обновления: {e}"))?;

    let result = stage_inner(target, &staging_dir, cancel, &mut on_progress);
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    result
}

fn stage_inner<F>(
    target: &ReleaseTarget,
    staging_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut F,
) -> Result<StagedUpdate, String>
where
    F: FnMut(u64, Option<u64>),
{
    let sums_text = download_text(&target.checksums_url, cancel)?;
    let expected_sha256 = parse_sha256sums(&sums_text, &target.asset_name).ok_or_else(|| {
        format!(
            "В файле SHA256SUMS.txt не найдена запись для {}",
            target.asset_name
        )
    })?;

    let part_path = staging_dir.join(format!("{}.part", target.asset_name));
    let artifact_path = staging_dir.join(&target.asset_name);

    download_file_with_progress(&target.asset_url, &part_path, cancel, |rx, total| {
        on_progress(rx, total);
    })?;

    let size = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return Err("Скачанный файл обновления оказался пустым".into());
    }

    fs::rename(&part_path, &artifact_path)
        .map_err(|e| format!("Не удалось подготовить скачанный файл: {e}"))?;

    let actual_sha256 = compute_file_sha256(&artifact_path)?;
    if actual_sha256 != expected_sha256 {
        return Err(format!(
            "Контрольная сумма SHA-256 не совпала (ожидалось {expected_sha256}, получено {actual_sha256})"
        ));
    }

    #[cfg(target_os = "windows")]
    let (staged_app_path, target_path) = {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Не удалось определить путь к текущему exe: {e}"))?;
        (artifact_path.clone(), exe)
    };

    #[cfg(target_os = "macos")]
    let (staged_app_path, target_path) = {
        let extract_dir = staging_dir.join("extracted");
        fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("Не удалось создать каталог распаковки: {e}"))?;
        let unzip = Command::new("/usr/bin/ditto")
            .args(["-xk"])
            .arg(&artifact_path)
            .arg(&extract_dir)
            .output()
            .map_err(|e| format!("Не удалось запустить ditto для распаковки: {e}"))?;
        if !unzip.status.success() {
            return Err("Не удалось распаковать архив Dictor-macos-arm64.zip".into());
        }
        let app_dir = extract_dir.join("Dictor.app");
        if !app_dir.join("Contents/MacOS/dictor").is_file() {
            return Err("В распакованном архиве отсутствует Dictor.app/Contents/MacOS/dictor".into());
        }
        verify_macos_bundle(&app_dir)?;
        let current_bundle =
            current_macos_app_bundle().unwrap_or_else(|| PathBuf::from("/Applications/Dictor.app"));
        (app_dir, current_bundle)
    };

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let (staged_app_path, target_path) = (
        artifact_path.clone(),
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("dictor")),
    );

    Ok(StagedUpdate {
        version: target.version,
        tag: target.tag.clone(),
        staging_dir: staging_dir.to_path_buf(),
        artifact_path,
        staged_app_path,
        target_path,
    })
}

/// Проверяет права записи в каталог через создание и удаление временного probe-файла.
pub fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(
        ".dictor-write-probe-{}-{}.tmp",
        std::process::id(),
        paths::unix_time_ms()
    ));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Копирует проверенный артефакт в папку «Загрузки», не перезаписывая существующие файлы.
pub fn copy_to_downloads(src: &Path, desired_name: &str) -> Result<PathBuf, String> {
    let dir = downloads_dir()?;
    fs::create_dir_all(&dir).map_err(|e| format!("Не удалось открыть папку «Загрузки»: {e}"))?;

    let mut dest = dir.join(desired_name);
    if dest.exists() {
        let stem = Path::new(desired_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("dictor-update");
        let ext = Path::new(desired_name)
            .extension()
            .and_then(|s| s.to_str());
        for idx in 1..1000 {
            let candidate_name = match ext {
                Some(e) => format!("{stem}-{idx}.{e}"),
                None => format!("{stem}-{idx}"),
            };
            let candidate = dir.join(candidate_name);
            if !candidate.exists() {
                dest = candidate;
                break;
            }
        }
    }

    fs::copy(src, &dest).map_err(|e| format!("Не удалось сохранить файл в «Загрузки»: {e}"))?;
    let _ = reveal_file_in_file_manager(&dest);
    Ok(dest)
}

/// Переносит/копирует `staged` в `target` с сохранением резервной копии `bak` на том же томе.
pub fn swap_file_with_backup(target: &Path, staged: &Path, bak: &Path) -> Result<(), String> {
    let target_dir = target
        .parent()
        .ok_or_else(|| "Некорректный целевой путь без родительской папки".to_string())?;
    fs::create_dir_all(target_dir)
        .map_err(|e| format!("Не удалось подготовить целевую папку: {e}"))?;

    let tmp_new = target_dir.join(format!(
        ".dictor-new-{}-{}.tmp",
        std::process::id(),
        paths::unix_time_ms()
    ));
    let _ = remove_path_any(&tmp_new);
    let _ = remove_path_any(bak);

    if staged.is_dir() {
        copy_dir_recursive(staged, &tmp_new)?;
    } else {
        fs::copy(staged, &tmp_new)
            .map_err(|e| format!("Не удалось скопировать новую версию в целевую папку: {e}"))?;
    }

    if target.exists()
        && let Err(err) = retry_io(25, Duration::from_millis(200), || fs::rename(target, bak))
    {
        let _ = remove_path_any(&tmp_new);
        return Err(format!("Не удалось создать резервную копию {target:?}: {err}"));
    }

    if let Err(err) = retry_io(25, Duration::from_millis(200), || {
        replace_on_same_volume(&tmp_new, target)
    }) {
        let _ = remove_path_any(&tmp_new);
        let _ = restore_backup(target, bak);
        return Err(format!("Не удалось установить новую версию {target:?}: {err}"));
    }

    Ok(())
}

/// Восстанавливает предыдущую рабочую версию из `bak` на место `target`.
pub fn restore_backup(target: &Path, bak: &Path) -> Result<(), String> {
    if !bak.exists() {
        return Ok(());
    }
    if target.exists() {
        let _ = retry_io(15, Duration::from_millis(150), || remove_path_any(target));
    }
    retry_io(15, Duration::from_millis(150), || fs::rename(bak, target))
        .map_err(|e| format!("Не удалось восстановить резервную копию: {e}"))
}

/// Заменяет файл с помощью `swap_file_with_backup` и откатывает `.bak`, если запуск `launch_fn` не удался.
pub fn apply_and_verify_with_launcher<F>(
    target: &Path,
    staged: &Path,
    bak: &Path,
    launch_fn: F,
) -> Result<(), String>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    swap_file_with_backup(target, staged, bak)?;
    if let Err(err) = launch_fn(target) {
        let rollback_res = restore_backup(target, bak);
        return match rollback_res {
            Ok(()) => Err(format!(
                "{err}. Предыдущая версия автоматически восстановлена из резервной копии."
            )),
            Err(rb_err) => Err(format!("{err}. Ошибка отката: {rb_err}")),
        };
    }
    Ok(())
}

/// Удаляет временную резервную копию и staging-каталог.
pub fn cleanup_artifacts(bak_path: &Path, staging_dir: &Path) {
    if bak_path.exists() {
        let _ = retry_io(15, Duration::from_millis(200), || remove_path_any(bak_path));
    }
    if staging_dir.exists() {
        let _ = retry_io(15, Duration::from_millis(200), || {
            fs::remove_dir_all(staging_dir)
        });
    }
}

/// Удаляет осиротевшие временные каталоги обновлений `dictor-update-*` старше 24 часов.
pub fn prune_stale_staging_dirs() -> io::Result<usize> {
    prune_stale_staging_dirs_in(
        &std::env::temp_dir(),
        std::time::SystemTime::now(),
        STALE_STAGING_MAX_AGE,
    )
}

/// Удаляет каталоги `dictor-update-*` в `temp_dir` (кроме текущего процесса) старше `max_age`.
pub fn prune_stale_staging_dirs_in(
    temp_dir: &Path,
    now: std::time::SystemTime,
    max_age: Duration,
) -> io::Result<usize> {
    let entries = match fs::read_dir(temp_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    let own_prefix = format!("dictor-update-{}-", std::process::id());
    let mut removed = 0usize;

    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if !name_str.starts_with("dictor-update-") || name_str.starts_with(&own_prefix) {
            continue;
        }
        let Ok(mtime) = entry
            .metadata()
            .and_then(|meta| meta.modified().or_else(|_| meta.created()))
        else {
            continue;
        };
        let Ok(age) = now.duration_since(mtime) else {
            continue;
        };
        if age > max_age && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }

    Ok(removed)
}

fn retry_io<F>(attempts: usize, delay: Duration, mut op: F) -> io::Result<()>
where
    F: FnMut() -> io::Result<()>,
{
    let mut last_err = None;
    for idx in 0..attempts {
        match op() {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if idx + 1 < attempts {
                    thread::sleep(delay);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("unknown io failure")))
}

fn remove_path_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn replace_on_same_volume(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        use windows::core::PCWSTR;

        if src.is_dir() {
            return fs::rename(src, dst);
        }
        let src_w: Vec<u16> = src
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = dst
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
            .map_err(io::Error::other)
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(src, dst)
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/bin/ditto")
            .arg(src)
            .arg(dst)
            .output()
            .map_err(|e| format!("Ошибка запуска ditto: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err("ditto не смог скопировать Dictor.app".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        copy_dir_std(src, dst).map_err(|e| format!("Ошибка копирования каталога: {e}"))
    }
}

#[cfg(not(target_os = "macos"))]
fn copy_dir_std(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_std(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

/// Запускает trampoline-процесс подмены с учётом прав записи и платформы.
pub fn prepare_and_launch_apply(
    staged: &StagedUpdate,
    autostart_enabled: bool,
) -> Result<ApplyLaunchOutcome, String> {
    #[cfg(target_os = "windows")]
    {
        windows_imp::prepare_and_launch_apply(staged, autostart_enabled)
    }
    #[cfg(target_os = "macos")]
    {
        macos_imp::prepare_and_launch_apply(staged, autostart_enabled)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (staged, autostart_enabled);
        Err("Самообновление не поддерживается на этой платформе".into())
    }
}

/// Точка входа служебного режима `--apply-update`.
pub fn run_apply_update_mode(args: &ApplyArgs) -> i32 {
    log_event(
        LogLevel::Info,
        "update",
        format_args!(
            "Applying update (target={}, version={})",
            args.target.display(),
            args.version_tag.as_deref().unwrap_or("unknown")
        ),
    );
    wait_for_pid_exit(args.pid, Duration::from_secs(15));

    let res = {
        #[cfg(target_os = "windows")]
        {
            windows_imp::apply_in_trampoline(args)
        }
        #[cfg(target_os = "macos")]
        {
            macos_imp::apply_in_trampoline(args)
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Err("Платформа не поддерживается".to_string())
        }
    };

    if let Err(err) = res {
        log_event(
            LogLevel::Error,
            "update",
            format_args!("Apply update failed: {err}"),
        );
        show_trampoline_error(&err);
        return 1;
    }
    0
}

/// Точка входа служебного режима `--cleanup-update`.
pub fn run_cleanup_update_mode(args: &CleanupArgs) {
    wait_for_pid_exit(args.helper_pid, Duration::from_secs(6));
    cleanup_artifacts(&args.bak_path, &args.staging_dir);
    if crate::storage::config::UserConfig::load_default_location().autostart {
        let _ = crate::storage::autostart::sync_autostart(true);
    }
    log_event(
        LogLevel::Info,
        "update",
        format_args!(
            "Update completed cleanly (version={})",
            args.updated_version.as_deref().unwrap_or(env!("CARGO_PKG_VERSION"))
        ),
    );
}

fn wait_for_pid_exit(pid: u32, timeout: Duration) {
    if pid == 0 {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let _ = WaitForSingleObject(handle, timeout.as_millis().min(60_000) as u32);
                let _ = CloseHandle(handle);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let alive = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
            if !alive {
                break;
            }
            thread::sleep(Duration::from_millis(80));
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = timeout;
    }
}

#[cfg(target_os = "windows")]
fn check_child_quick_health(child: &mut Child) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(350);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => {
                return Err(format!(
                    "Обновлённый бинарник завершился сразу после запуска (код {:?})",
                    status.code()
                ));
            }
            Ok(Some(_)) => return Ok(()),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("Не удалось проверить запуск новой версии: {e}")),
        }
    }
    Ok(())
}

fn show_trampoline_error(msg: &str) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::PCWSTR;

        let title: Vec<u16> = "Диктор — Ошибка обновления"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let body: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(body.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        eprintln!("Диктор — Ошибка обновления: {msg}");
    }
}

#[cfg(target_os = "windows")]
mod windows_imp {
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{PCWSTR, w};

    use super::{
        ApplyLaunchOutcome, apply_and_verify_with_launcher, check_child_quick_health,
        copy_to_downloads, is_dir_writable,
    };
    use crate::update::{ApplyArgs, StagedUpdate};

    fn quote_win_arg(arg: &str) -> String {
        if !arg.contains([' ', '\t', '"']) {
            return arg.to_string();
        }
        let mut out = String::from("\"");
        let mut backslashes = 0usize;
        for ch in arg.chars() {
            if ch == '\\' {
                backslashes += 1;
            } else if ch == '"' {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            } else {
                if backslashes > 0 {
                    out.push_str(&"\\".repeat(backslashes));
                    backslashes = 0;
                }
                out.push(ch);
            }
        }
        if backslashes > 0 {
            out.push_str(&"\\".repeat(backslashes * 2));
        }
        out.push('"');
        out
    }

    fn build_apply_arg_list(
        staged: &StagedUpdate,
        autostart_enabled: bool,
        elevated: bool,
    ) -> Vec<String> {
        let mut args = vec![
            "--apply-update".to_string(),
            "--pid".to_string(),
            std::process::id().to_string(),
            "--target".to_string(),
            staged.target_path.to_string_lossy().into_owned(),
            "--staged".to_string(),
            staged.staged_app_path.to_string_lossy().into_owned(),
            "--staging".to_string(),
            staged.staging_dir.to_string_lossy().into_owned(),
            "--version".to_string(),
            staged.tag.clone(),
        ];
        if elevated {
            args.push("--elevated".to_string());
        }
        if autostart_enabled {
            args.push("--autostart".to_string());
        }
        args
    }

    fn launch_elevated_uac(exe: &Path, args: &[String]) -> Result<(), String> {
        let file_w: Vec<u16> = exe
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let params_str = args
            .iter()
            .map(|a| quote_win_arg(a))
            .collect::<Vec<_>>()
            .join(" ");
        let params_w: Vec<u16> = params_str
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file_w.as_ptr()),
            lpParameters: PCWSTR(params_w.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut sei) }
            .map_err(|e| format!("Отмена или ошибка повышения прав UAC: {e}"))
    }

    pub fn prepare_and_launch_apply(
        staged: &StagedUpdate,
        autostart_enabled: bool,
    ) -> Result<ApplyLaunchOutcome, String> {
        let target_dir = staged
            .target_path
            .parent()
            .ok_or("Не удалось определить папку приложения")?;

        if is_dir_writable(target_dir) {
            let args = build_apply_arg_list(staged, autostart_enabled, false);
            Command::new(&staged.staged_app_path)
                .args(&args)
                .creation_flags(CREATE_NO_WINDOW.0)
                .spawn()
                .map_err(|e| format!("Не удалось запустить помощник обновления: {e}"))?;
            return Ok(ApplyLaunchOutcome::TrampolineStarted);
        }

        let args = build_apply_arg_list(staged, autostart_enabled, true);
        if launch_elevated_uac(&staged.staged_app_path, &args).is_ok() {
            return Ok(ApplyLaunchOutcome::TrampolineStarted);
        }

        let download_name = format!("dictor-{}.exe", staged.tag);
        let saved = copy_to_downloads(&staged.artifact_path, &download_name)?;
        let _ = std::fs::remove_dir_all(&staged.staging_dir);
        Ok(ApplyLaunchOutcome::SavedToDownloads(saved))
    }

    pub fn apply_in_trampoline(args: &ApplyArgs) -> Result<(), String> {
        let target_dir = args
            .target
            .parent()
            .ok_or("Отсутствует родительский каталог целевого exe")?;
        let file_name = args
            .target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("dictor.exe");
        let bak_path = target_dir.join(format!("{file_name}.bak"));

        apply_and_verify_with_launcher(&args.target, &args.staged, &bak_path, |new_exe| {
            let mut cleanup_args = vec![
                "--cleanup-update".to_string(),
                "--helper-pid".to_string(),
                std::process::id().to_string(),
                "--bak".to_string(),
                bak_path.to_string_lossy().into_owned(),
                "--staging".to_string(),
                args.staging_dir.to_string_lossy().into_owned(),
            ];
            if let Some(tag) = &args.version_tag {
                cleanup_args.push("--updated-version".to_string());
                cleanup_args.push(tag.clone());
            }

            let mut child = Command::new(new_exe)
                .args(&cleanup_args)
                .spawn()
                .map_err(|e| format!("Не удалось запустить обновлённый файл: {e}"))?;
            check_child_quick_health(&mut child)
        })
    }
}

#[cfg(target_os = "macos")]
mod macos_imp {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAlert, NSAlertStyle};
    use objc2_foundation::NSString;

    use super::{
        ApplyLaunchOutcome, apply_and_verify_with_launcher, copy_to_downloads, is_dir_writable,
        is_macos_readonly_or_translocated,
    };
    use crate::update::{ApplyArgs, StagedUpdate};

    pub fn current_macos_app_bundle() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let macos_dir = exe.parent()?;
        let contents_dir = macos_dir.parent()?;
        let app_dir = contents_dir.parent()?;
        if app_dir.extension().and_then(|s| s.to_str()) == Some("app") {
            Some(app_dir.to_path_buf())
        } else {
            None
        }
    }

    pub fn verify_macos_bundle(app_dir: &Path) -> Result<(), String> {
        let out = Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(app_dir)
            .output()
            .map_err(|e| format!("Не удалось запустить codesign: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err("Проверка подписи codesign для нового Dictor.app не пройдена".into())
        }
    }

    fn read_codesign_identity(app_dir: &Path) -> (bool, Option<String>) {
        let Ok(out) = Command::new("/usr/bin/codesign")
            .args(["-dvvv"])
            .arg(app_dir)
            .output()
        else {
            return (true, None);
        };
        let stderr = String::from_utf8_lossy(&out.stderr);
        let mut is_adhoc = true;
        let mut cdhash = None;
        for line in stderr.lines() {
            if let Some(auth) = line.strip_prefix("Authority=")
                && !auth.trim().is_empty()
            {
                is_adhoc = false;
            }
            if let Some(hash) = line.strip_prefix("CDHash=") {
                cdhash = Some(hash.trim().to_string());
            }
        }
        (is_adhoc, cdhash)
    }

    enum ReadonlyChoice {
        InstallApplications,
        SaveDownloads,
        Cancel,
    }

    fn prompt_macos_dmg_install(tag: &str) -> ReadonlyChoice {
        let Some(mtm) = MainThreadMarker::new() else {
            return ReadonlyChoice::SaveDownloads;
        };
        let alert = NSAlert::new(mtm);
        alert.setAlertStyle(NSAlertStyle::Informational);
        alert.setMessageText(&NSString::from_str(&format!(
            "Установить обновление Диктора {tag} в «Программы»?"
        )));
        alert.setInformativeText(&NSString::from_str(
            "Приложение запущено из образа диска (.dmg) или временной папки. \
             Установить новую версию в /Applications/Dictor.app или сохранить архив в Загрузки?",
        ));
        alert.addButtonWithTitle(&NSString::from_str("Установить в Программы"));
        alert.addButtonWithTitle(&NSString::from_str("Сохранить в Загрузки"));
        alert.addButtonWithTitle(&NSString::from_str("Отмена"));
        match alert.runModal() {
            1000 => ReadonlyChoice::InstallApplications,
            1001 => ReadonlyChoice::SaveDownloads,
            _ => ReadonlyChoice::Cancel,
        }
    }

    pub fn prepare_and_launch_apply(
        staged: &StagedUpdate,
        autostart_enabled: bool,
    ) -> Result<ApplyLaunchOutcome, String> {
        let mut effective_target = staged.target_path.clone();

        if is_macos_readonly_or_translocated(&effective_target) {
            match prompt_macos_dmg_install(&staged.tag) {
                ReadonlyChoice::InstallApplications => {
                    effective_target = PathBuf::from("/Applications/Dictor.app");
                }
                ReadonlyChoice::SaveDownloads => {
                    let name = format!("Dictor-macos-arm64-{}.zip", staged.tag);
                    let saved = copy_to_downloads(&staged.artifact_path, &name)?;
                    let _ = std::fs::remove_dir_all(&staged.staging_dir);
                    return Ok(ApplyLaunchOutcome::SavedToDownloads(saved));
                }
                ReadonlyChoice::Cancel => {
                    let _ = std::fs::remove_dir_all(&staged.staging_dir);
                    return Ok(ApplyLaunchOutcome::CancelledByUser);
                }
            }
        }

        let target_parent = effective_target
            .parent()
            .ok_or("Не удалось определить каталог установки Dictor.app")?;
        if !is_dir_writable(target_parent) {
            let name = format!("Dictor-macos-arm64-{}.zip", staged.tag);
            let saved = copy_to_downloads(&staged.artifact_path, &name)?;
            let _ = std::fs::remove_dir_all(&staged.staging_dir);
            return Ok(ApplyLaunchOutcome::SavedToDownloads(saved));
        }

        let helper_bin = staged.staged_app_path.join("Contents/MacOS/dictor");
        let pid_str = std::process::id().to_string();
        let mut cmd = Command::new(&helper_bin);
        cmd.arg("--apply-update")
            .arg("--pid")
            .arg(&pid_str)
            .arg("--target")
            .arg(&effective_target)
            .arg("--staged")
            .arg(&staged.staged_app_path)
            .arg("--staging")
            .arg(&staged.staging_dir)
            .arg("--version")
            .arg(&staged.tag);
        if autostart_enabled {
            cmd.arg("--autostart");
        }
        cmd.spawn()
            .map_err(|e| format!("Не удалось запустить помощник обновления: {e}"))?;
        Ok(ApplyLaunchOutcome::TrampolineStarted)
    }

    pub fn apply_in_trampoline(args: &ApplyArgs) -> Result<(), String> {
        let target_parent = args
            .target
            .parent()
            .ok_or("Отсутствует родительский каталог для Dictor.app")?;
        let bak_path = target_parent.join(format!(".Dictor.app.bak.{}", std::process::id()));

        let (old_adhoc, old_cdhash) = if args.target.exists() {
            read_codesign_identity(&args.target)
        } else {
            (true, None)
        };
        let (_, new_cdhash) = read_codesign_identity(&args.staged);

        apply_and_verify_with_launcher(&args.target, &args.staged, &bak_path, |new_app| {
            verify_macos_bundle(new_app)?;

            if old_adhoc && old_cdhash.is_some() && old_cdhash != new_cdhash {
                let _ = Command::new("/usr/bin/tccutil")
                    .args(["reset", "Accessibility", "com.tinyasr.dictor"])
                    .output();
            }

            let helper_pid_str = std::process::id().to_string();
            let mut open_cmd = Command::new("/usr/bin/open");
            open_cmd
                .args(["-n", "-a"])
                .arg(new_app)
                .args(["--args", "--cleanup-update", "--helper-pid"])
                .arg(&helper_pid_str)
                .arg("--bak")
                .arg(&bak_path)
                .arg("--staging")
                .arg(&args.staging_dir);
            if let Some(tag) = &args.version_tag {
                open_cmd.args(["--updated-version", tag]);
            }
            let out = open_cmd
                .output()
                .map_err(|e| format!("Не удалось запустить обновлённый Dictor.app: {e}"))?;
            if !out.status.success() {
                return Err("macOS open вернул ошибку при запуске обновлённого Dictor.app".into());
            }
            Ok(())
        })
    }
}

#[cfg(target_os = "macos")]
use macos_imp::{current_macos_app_bundle, verify_macos_bundle};
