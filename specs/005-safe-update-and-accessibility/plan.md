# Implementation Plan (`005-safe-update-and-accessibility`)

**Branch**: `005-safe-update-and-accessibility` | **Date**: 2026-12-05 | **Spec**: [spec.md](spec.md)

## Technical Approach

1. `src/hotkey/macos_tap.rs`:
   - `AX_TRUSTED: AtomicBool`, `TAP_NEEDS_RESET: AtomicBool`, `TIMEOUT_STREAK: AtomicU32`.
   - `MacosEventTap::is_trusted_cached()` и `MacosEventTap::refresh_trust()`.
   - Безопасный `prompt_accessibility_permission()` через `CFDictionary::from_slices` (используется только если нужен явный вызов, а в Настройках открывается один экран настроек без дубля), либо отказ от двойного запроса в UI.
   - `cg_event_tap_callback`: `try_lock()`, разделение `TapDisabledByTimeout` (ограниченный re-enable) и `TapDisabledByUserInput` (остановка tap + сброс).
   - `run_event_tap_loop`: без `is_accessibility_trusted()` в активном цикле `CFRunLoop`; корректный cleanup (`ACTIVE_TAP_PORT = None`, `tap_enable(false)`, `CFMachPort::invalidate(&port)`, `remove_source`).
2. `src/ui/macos/settings.rs` & `src/app/coordinator.rs`:
   - Чтение `is_trusted_cached()` на старте и по таймеру; явный `refresh_trust()` в `windowDidBecomeKey:`.
   - В `onAxPermission` — только `open_accessibility_settings()` с 1.5с debounce + понятный текст о переключении тумблера, если запись осталась от прежней подписи.
3. `scripts/build-macos-app.sh`:
   - Автовыбор `"Dictor Local Signing"` (`security find-identity -v -p codesigning`) с fallback на `--sign -`.
   - В `--install`: graceful quit (`/Applications/Dictor.app` через AppleScript + SIGTERM fallback + ожидание выхода), атомарная замена через staging-каталог; сброс устаревшего TCC только при `ad-hoc` смене `CDHash`.
4. Локальный сертификат в Keychain (`Dictor Local Signing`):
   - При наличии доверенного локального сертификата Code Signing в `login.keychain-db` (`Dictor Local Signing` или `CODESIGN_IDENTITY`) подпись привязывается к сертификату вместо меняющегося `ad-hoc` `CDHash`.

## Scope Lock

- `src/hotkey/macos_tap.rs`
- `src/ui/macos/settings.rs`
- `src/app/coordinator.rs`
- `scripts/build-macos-app.sh`
- `specs/005-safe-update-and-accessibility/**`
- `.specify/state.json`
