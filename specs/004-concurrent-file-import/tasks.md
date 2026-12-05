# Tasks: Разделение потоков распознавания речи и импорта аудиофайлов (`004-concurrent-file-import`)

**Input**: Design documents from `specs/004-concurrent-file-import/`
**Prerequisites**: `spec.md`, `plan.md`, `research.md`, `data-model.md`, `contracts/worker-contract.md`

## Format: `[ID] [P?] [Story] Description`

---

## Phase 1: Dual-Thread ASR Worker (`src/asr/worker.rs`)

- [x] T001 [US1/US2] Разделить `AsrWorkerHandle` в `src/asr/worker.rs` на два выделенных потока (`tinyasr-dictation` и `tinyasr-import`) поверх общего `Arc<Models>`, добавив внутренние команды `DictationCommand` / `ImportCommand`, атомарную защиту `import_busy` от параллельного второго файла и корректное завершение обоих потоков в `Shutdown` и `Drop`
- [x] T002 [P] [US1] Добавить компактный платформенный хелпер `mod thread_priority` в `src/asr/worker.rs`: `QOS_CLASS_USER_INITIATED` для `tinyasr-dictation` и `QOS_CLASS_UTILITY` для `tinyasr-import` на macOS, `THREAD_PRIORITY_BELOW_NORMAL` для `tinyasr-import` на Windows

---

## Phase 2: Coordinator Decoupling (`src/app/coordinator.rs`)

- [x] T003 [US1/US2] Обновить `src/app/coordinator.rs`: убрать связку паузы горячих клавиш с `self.import_cancel` в `toggle_pause`, `on_hotkey_command(StartRecording)` и `AsrUiEvent::FileFinished`
- [x] T004 [US2] Обновить `AppCoordinator::start_file_import` в `src/app/coordinator.rs`: разрешить запуск импорта файла во время диктовки и удалить `stop_mic_test()`, `PlatformKeyboardHook::set_paused(true)` и `PlatformKeyboardHook::abort_recording()`
- [x] T005 [P] [US3] Разблокировать `recover_recording` и `start_mic_test` в `src/app/coordinator.rs` от проверки `self.import_cancel.is_some()` (сохраняя блокировку только при `self.state != DictationState::Idle`)

---

## Phase 3: Verification, Concurrent Smoke Test & Local App Bundle (`tests/asr_smoke.rs`)

- [x] T006 [US1/US2/US3] Добавить в `tests/asr_smoke.rs` интеграционный тест одновременной работы: параллельное выполнение `TranscribeFile` (длинный WAV) и сессии диктовки (`StartSession` + `FinishSession`), плюс проверку немедленного отказа второго одновременного `TranscribeFile` без блокировки
- [x] T007 Проверить `cargo check --target x86_64-pc-windows-msvc --all-targets --locked --offline`, `cargo clippy --no-deps --all-targets --locked --offline -- -D warnings`, `cargo test --locked`, `cargo test --release --locked`, собрать и установить обновлённый локальный `/Applications/Dictor.app` через `bash scripts/build-macos-app.sh --install` (с проверкой `codesign` и `otool -L`), не затрагивая ветку `003-macos-port` / PR #1
