# Tasks: Устойчивость аудиопотока, слабые ПК и защита данных (`002-resilience-and-weak-cpu`)

**Input**: Design documents from `/specs/002-resilience-and-weak-cpu/`
**Prerequisites**: `plan.md`, `spec.md`, `research.md`, `data-model.md`, `contracts/internal-interfaces.md`, `quickstart.md`

## Format: `[ID] [P?] [Story] Description`

---

## Phase 1: Setup & Infrastructure (Зависимости, пути и приватный логгер)

- [X] T001 Назначать потоку WASAPI приоритет MMCSS `Audio` через `AvSetMmThreadCharacteristicsW` и проверить сборку с `cargo check`
- [X] T002 [P] Добавить `draft_file_path()` и `log_file_path()` в `src/storage/paths.rs` и экспортировать модули в `src/storage/mod.rs`
- [X] T003 [P] Реализовать приватный ротируемый логгер `src/storage/logger.rs` (порог 256 КБ -> `app.log.old`, потокобезопасный, без текста речи/аудио) и юнит-тест ротации

---

## Phase 2: Foundational (Ядро данных, форматов и CPU-профиля)

- [X] T004 [P] Обновить `LanguageMode` в `src/storage/config.rs` (`Auto` -> `Авто (RU + EN)` `["ru", "en"]`, оставить `Русский` и `English`, мигрировать старые `AutoAll` и `Uk` в `Auto` с сохранением остальных полей JSON) и обновить юнит-тесты
- [X] T005 [P] Реализовать `DraftStore` в `src/storage/draft.rs` (`DraftSession`, атомарная запись, загрузка, удаление и `recover_into_history`) + юнит-тесты восстановления при старте
- [X] T006 [P] Добавить `AsrCpuProfile` в `src/asr/engine.rs` (`threads = (cores - 1).clamp(1, 4)`, `low_cpu = cores <= 4`) и юнит-тесты расчёта профиля
- [X] T007 [P] Добавить инкрементальный helper `append_words` в `src/asr/formatting.rs` с юнит-тестом эквивалентности `format_transcript`

---

## Phase 3: User Story 1 — Непрерывная диктовка на слабых ПК без сброса буфера (Priority: P1)

- [X] T008 [US1] Переработать `src/audio/capture.rs`: запрашивать `BufferSize::Fixed(125 мс)` с fallback на `BufferSize::Default`, вынести ресемплинг и расчёт RMS из `data_callback` в выделенный поток `audio-preprocess` с `bounded(512)` каналом, добавить `classify_cpal_error` (`Xrun`/`DeviceChanged`/`RealtimeDenied` -> `NonFatal`, прочее -> `FatalDisconnect`) и юнит-тесты классификатора + сглаживание троттлинга RMS
- [X] T009 [US1] Обновить `src/asr/worker.rs`: читать PCM из растущего файла WAV без UI-потока, использовать `AsrCpuProfile.low_cpu`, перевести накопление фиксаций на инкрементальный `committed_prefix` и сохранять черновик на потоке распознавания
- [X] T010 [US1] Обновить `src/app/coordinator.rs` для `US1`: не прерывать диктовку при `NonFatal` (`Xrun`), маршрутизировать `audio-preprocess -> AsrWorker` через растущий WAV без прогона аудиокадров через UI-поток

---

## Phase 4: User Story 2 — Защита текста при обрыве микрофона, черновик и лимит 15 минут (Priority: P1)

- [X] T011 [US2] Реализовать в `src/app/coordinator.rs` финализацию уже записанного аудио при `FatalDisconnect` микрофона (вместо `cancel_dictation`) с сохранением в `history.json` и попыткой вставки
- [X] T012 [US2] Подключить сохранение `draft.json` на потоке распознавания, очистку `draft.json` после переноса в `history.json` (или по `Esc`), восстановление незакрытого черновика при запуске приложения и авто-финализацию при достижении 15 минут (900 сек) непрерывной записи в Hands-Free

---

## Phase 5: User Story 3 — Полное восстановление буфера обмена (Priority: P1)

- [X] T013 [US3] Расширить `src/clipboard/paste.rs` для снимка и восстановления всех безопасных переносимых `HGLOBAL`-форматов через `EnumClipboardFormats`, `GlobalSize`, `GlobalLock` (сохраняя картинки `CF_DIB`/`CF_DIBV5`, файлы `CF_HDROP`, HTML/RTF и очищая буфер только если он был пуст), с фильтрацией GDI/OLE-небезопасных форматов и юнит-тестами фильтра

---

## Phase 6: User Story 4 & Verification (Диагностика, аудит и релизная проверка)

- [X] T014 [P] [US4] Подключить запись технических событий в `src/storage/logger.rs` из `capture.rs`, `paste.rs` и `coordinator.rs` (события `Xrun` с rate-limit, fallback буфера, обрыв устройства, восстановление черновика, ошибки буфера — строго без персонального текста)
- [X] T015 Прогнать `cargo clippy --no-deps --all-targets -- -D warnings`, `cargo test` и `cargo test --release`
- [X] T016 Собрать `cargo build --release`, проверить размер `target\release\tinyasr-desktop.exe` (`<= 50 МБ`), проверить `dumpbin /dependents` (отсутствие `VCRUNTIME140.dll`) и обновить статус приёмки по `specs/002-resilience-and-weak-cpu/quickstart.md` *(релиз проверен, статус ручной приёмки указан в quickstart.md)*

---

## Dependencies & Execution Order

- **Phase 1 (`T001`–`T003`)**: Старт немедленно (`T002`, `T003` параллельно с `T001`).
- **Phase 2 (`T004`–`T007`)**: Параллельно сразу после `T002`.
- **Phase 3 (`T008`–`T010`)**: `T008` зависит от `T001`, `T003`; `T009` от `T006`, `T007`; `T010` от `T008`, `T009`.
- **Phase 4 (`T011`–`T012`)**: После `T005`, `T010`.
- **Phase 5 (`T013`)**: Независима от Phase 3–4, может идти параллельно после Phase 1 (`T003`).
- **Phase 6 (`T014`–`T016`)**: `T014` параллельно с Phase 3–5; `T015` -> `T016` в финале.

Актуальные результаты — в [приёмке объединённой версии](consolidated.md).
