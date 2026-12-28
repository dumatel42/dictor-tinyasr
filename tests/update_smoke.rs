use std::fs;
use std::path::PathBuf;

use tinyasr_desktop::storage::config::UserConfig;
use tinyasr_desktop::storage::paths;
use tinyasr_desktop::update::apply::{
    apply_and_verify_with_launcher, cleanup_artifacts, is_dir_writable,
    prune_stale_staging_dirs_in, swap_file_with_backup,
};
use tinyasr_desktop::update::{
    ReleaseTarget, SemVer, UpdateCliMode, UpdateStatus, build_release_target, is_check_due,
    parse_cli_mode, parse_release_tag_from_url, parse_semver, parse_sha256sums,
};

fn unique_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "dictor_update_smoke_{label}_{}_{}",
        std::process::id(),
        paths::unix_time_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn applies_update_preserving_custom_filename_and_cleans_up() {
    let root = unique_temp_dir("apply_ok");
    let target_dir = root.join("portable");
    let staging_dir = root.join("staging");
    fs::create_dir_all(&target_dir).unwrap();
    fs::create_dir_all(&staging_dir).unwrap();

    let target = target_dir.join("dictor-portable-custom.exe");
    let bak = target_dir.join("dictor-portable-custom.exe.bak");
    let staged = staging_dir.join("dictor.exe");

    fs::write(&target, b"OLD_BINARY_V020").unwrap();
    fs::write(&staged, b"NEW_BINARY_V030").unwrap();

    let mut launched_seen = false;
    apply_and_verify_with_launcher(&target, &staged, &bak, |launched_path| {
        launched_seen = true;
        assert_eq!(launched_path, target.as_path());
        assert_eq!(fs::read(launched_path).unwrap(), b"NEW_BINARY_V030");
        Ok(())
    })
    .expect("apply update should succeed");

    assert!(launched_seen);
    assert_eq!(fs::read(&target).unwrap(), b"NEW_BINARY_V030");
    assert_eq!(fs::read(&bak).unwrap(), b"OLD_BINARY_V020");

    cleanup_artifacts(&bak, &staging_dir);
    assert!(!bak.exists());
    assert!(!staging_dir.exists());
    assert_eq!(fs::read(&target).unwrap(), b"NEW_BINARY_V030");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rolls_back_backup_when_new_binary_fails_to_launch() {
    let root = unique_temp_dir("rollback");
    let target_dir = root.join("app");
    let staging_dir = root.join("staging");
    fs::create_dir_all(&target_dir).unwrap();
    fs::create_dir_all(&staging_dir).unwrap();

    let target = target_dir.join("dictor.exe");
    let bak = target_dir.join("dictor.exe.bak");
    let staged = staging_dir.join("dictor.exe");

    fs::write(&target, b"GOOD_PREVIOUS_V020").unwrap();
    fs::write(&staged, b"BROKEN_NEW_V030").unwrap();

    let err = apply_and_verify_with_launcher(&target, &staged, &bak, |launched_path| {
        assert_eq!(fs::read(launched_path).unwrap(), b"BROKEN_NEW_V030");
        Err("Симуляция сбоя старта".into())
    })
    .expect_err("failed launch must return error and roll back");

    assert!(err.contains("восстановлена"));
    assert_eq!(fs::read(&target).unwrap(), b"GOOD_PREVIOUS_V020");
    assert!(!bak.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn swaps_and_rolls_back_directory_bundle_like_macos_app() {
    let root = unique_temp_dir("bundle");
    let apps_dir = root.join("Applications");
    let staging_dir = root.join("staging");
    let target_bundle = apps_dir.join("Dictor.app");
    let bak_bundle = apps_dir.join(".Dictor.app.bak");
    let staged_bundle = staging_dir.join("Dictor.app");

    fs::create_dir_all(target_bundle.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(staged_bundle.join("Contents/MacOS")).unwrap();
    fs::write(target_bundle.join("Contents/MacOS/dictor"), b"MAC_OLD").unwrap();
    fs::write(staged_bundle.join("Contents/MacOS/dictor"), b"MAC_NEW").unwrap();

    swap_file_with_backup(&target_bundle, &staged_bundle, &bak_bundle).expect("swap bundle");
    assert_eq!(
        fs::read(target_bundle.join("Contents/MacOS/dictor")).unwrap(),
        b"MAC_NEW"
    );
    assert_eq!(
        fs::read(bak_bundle.join("Contents/MacOS/dictor")).unwrap(),
        b"MAC_OLD"
    );

    cleanup_artifacts(&bak_bundle, &staging_dir);
    assert!(!bak_bundle.exists());
    assert!(!staging_dir.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn update_policy_and_ui_status_contracts_hold() {
    let root = unique_temp_dir("policy");
    assert!(is_dir_writable(&root));

    let old_cfg: UserConfig =
        serde_json::from_str(r#"{"first_run_completed":true}"#).expect("old cfg");
    assert!(old_cfg.auto_check_updates);
    assert_eq!(old_cfg.last_update_check_unix_ms, 0);

    assert!(!is_check_due(false, 0, 10_000_000_000));
    assert!(is_check_due(true, 0, 10_000_000_000));

    let (tag, ver) =
        parse_release_tag_from_url("https://github.com/sefga/dictor-tinyasr/releases/tag/v0.3.0")
            .unwrap();
    assert_eq!(tag, "v0.3.0");
    assert_eq!(
        ver,
        SemVer {
            major: 0,
            minor: 3,
            patch: 0
        }
    );
    assert!(parse_semver("v0.3.0-beta.1").is_none());

    let sums = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  dictor.exe\n";
    assert_eq!(
        parse_sha256sums(sums, "dictor.exe").as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert!(parse_sha256sums(sums, "missing.exe").is_none());

    let target: ReleaseTarget = build_release_target(tag, ver);
    let st_avail = UpdateStatus::Available(target.clone());
    assert!(st_avail.has_tray_badge());
    assert_eq!(
        st_avail.tray_menu_label().as_deref(),
        Some("Доступно обновление v0.3.0 — Обновить")
    );

    let st_dl = UpdateStatus::Downloading {
        version: "0.3.0".into(),
        received_bytes: 50,
        total_bytes: Some(100),
    };
    assert_eq!(st_dl.download_percent(), Some(50));
    assert_eq!(
        st_dl.tray_menu_label().as_deref(),
        Some("Загрузка обновления v0.3.0 (50%)…")
    );

    assert_eq!(
        parse_cli_mode(&["dictor".into()]).unwrap(),
        UpdateCliMode::Normal
    );
    assert!(parse_cli_mode(&["dictor".into(), "--apply-update".into()]).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn prunes_only_stale_foreign_update_staging_dirs() {
    use std::time::Duration;

    let root = unique_temp_dir("prune_staging");
    let stale = root.join("dictor-update-999999-1");
    let own = root.join(format!("dictor-update-{}-1", std::process::id()));
    let unrelated = root.join("other-temp-dir");
    fs::create_dir_all(&stale).unwrap();
    fs::create_dir_all(&own).unwrap();
    fs::create_dir_all(&unrelated).unwrap();
    fs::write(stale.join("payload.tmp"), b"abc").unwrap();

    let mtime = fs::metadata(&stale).unwrap().modified().unwrap();
    let one_hour = Duration::from_secs(3600);

    // Пока каталог свежий — ничего не удаляется.
    let removed_fresh =
        prune_stale_staging_dirs_in(&root, mtime + Duration::from_secs(60), one_hour).unwrap();
    assert_eq!(removed_fresh, 0);
    assert!(stale.exists());

    // После истечения срока удаляется только чужой dictor-update-*, свой и посторонний сохраняются.
    let removed_stale =
        prune_stale_staging_dirs_in(&root, mtime + Duration::from_secs(7200), one_hour).unwrap();
    assert_eq!(removed_stale, 1);
    assert!(!stale.exists());
    assert!(own.exists());
    assert!(unrelated.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "требует сетевого доступа к github.com"]
fn live_github_winhttp_check_and_checksums_smoke() {
    use std::sync::atomic::AtomicBool;
    use tinyasr_desktop::update::{REPO_URL, build_release_target, current_asset_name, transport};

    let (tag, ver) =
        transport::resolve_latest_tag(&format!("{REPO_URL}/releases/latest")).expect("resolve tag");
    let target = build_release_target(tag, ver);
    let cancel = AtomicBool::new(false);
    let sums = transport::download_text(&target.checksums_url, &cancel).expect("download sums");
    assert!(
        parse_sha256sums(&sums, current_asset_name()).is_some(),
        "SHA256SUMS.txt must contain current asset"
    );
}
