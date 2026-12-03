# Implementation Plan: Устойчивость аудиопотока, слабые ПК и защита данных (`002-resilience-and-weak-cpu`)

**Branch**: `002-resilience-and-weak-cpu` | **Date**: 2026-12-03 | **Spec**: [spec.md](file:///c:/Desk/Проекты/_В%20работе/локальный%20wisper/specs/002-resilience-and-weak-cpu/spec.md)

## Summary

Устранить `buffer underrun/overrun` и риск потери данных на слабых ПК и при длинной речи: перевести `cpal` на приоритет `realtime` и увеличенный буфер WASAPI (~100 мс с fallback), убрать ресемплинг и аллокации из аудио-коллбэка с прямой передачей аудио в `AsrWorker` (минуя UI-поток), сделать `ErrorKind::Xrun`/`DeviceChanged` нефатальными, при обрыве устройства дораспознавать накопленную речь, переключить дефолт на `Авто (RU + EN)` с адаптивным `low_cpu` и резервированием 1 ядра ОС, добавить инкрементальное форматирование и автосохранение черновика `draft.json`, 15-минутный авто-стоп в режиме «свободные руки», многоформатное восстановление буфера обмена (включая картинки и файлы) и приватный ротируемый лог `app.log`.

## Technical Context

**Language/Version**: Rust `edition = "2024"`, `rustc 1.97.1` (`x86_64-pc-windows-msvc`, `+crt-static`).
**Primary Dependencies**: Существующие зависимости (`tinyasr`, `windows`, `cpal = { version = "0.18.2", features = ["realtime"] }`, `flate2`, `serde`, `serde_json`, `crossbeam-channel`). Новые сторонние крейты кроме встроенной фичи `realtime` в `cpal` (`audio_thread_priority`) не требуются.
**Storage**: `%APPDATA%\TinyASR Desktop\` — `config.json`, `history.json`, `draft.json`, `app.log` (и `app.log.old`).
**Testing**: `cargo clippy --no-deps --all-targets -- -D warnings`, `cargo test`, `cargo test --release`, `cargo build --release` + `dumpbin /dependents`.
**Target Platform**: Windows 10/11 x64 (оптимизировано в т.ч. для слабых 2–4 поточных CPU).
**Constraints**: Сохранение единого `.exe <= 50 МБ` без `VCRUNTIME140.dll`, нулевая потеря данных пользователя, строгая приватность лога.

## Constitution Check

| Принцип | Статус | Обоснование |
|---|---|---|
| I. Единый автономный бинарник | PASS | Добавляется только фича `realtime` в уже используемом `cpal` (статическая линковка сохраняется). |
| II. Приватность и сырой вывод | PASS | Вывод `tinyasr` по-прежнему без словарей/LLM; `app.log` не пишет текст речи и аудио. |
| III. Неинтрузивный UX | PASS | Плавающая панель без фокуса, ноль ложных отмен на `Xrun`, сохранение картинок/файлов в буфере. |
| IV. Переносимость и чистота папки | PASS | Все новые файлы (`draft.json`, `app.log`) строго в `%APPDATA%\TinyASR Desktop\`. |
| V. Дисциплина и тесты | PASS | Все новые алгоритмы покрываются юнит-тестами. |

## Трассировка решений

| Requirement | Design Decision | Files Affected | Verification |
|---|---|---|---|
| FR-016, FR-017, FR-018 | `cpal` `realtime` + `BufferSize::Fixed(100ms)` с fallback на `Default`; вынос ресемплинга в отдельный поток `audio-preprocess` с прямой подачей в `AsrWorker`; нефатальная классификация `Xrun`/`DeviceChanged`/`RealtimeDenied` | `Cargo.toml`, `src/audio/capture.rs`, `src/app/coordinator.rs` | Юнит-тесты классификатора ошибок и сборки буфера, `cargo clippy` |
| FR-019, FR-024 | При `FatalDisconnect` или достижении 15 мин в Hands-Free вызов `stop_and_finalize_dictation` вместо `cancel` | `src/app/coordinator.rs`, `src/audio/capture.rs` | Проверка логики в координаторе + `quickstart.md` |
| FR-020, FR-021 | `LanguageMode::Auto -> ["ru", "en"]`, добавление `AutoAll -> ["ru", "en", "uk"]`; `AsrCpuProfile` (`threads = (cores - 1).clamp(1, 4)`, `low_cpu = cores <= 4`) | `src/storage/config.rs`, `src/asr/engine.rs`, `src/asr/worker.rs`, `src/ui/settings.rs` | Юнит-тесты `AsrCpuProfile` и `LanguageMode` |
| FR-022 | Инкрементальная склейка `append_words` в `formatting.rs` и `committed_prefix` в `worker.rs` | `src/asr/formatting.rs`, `src/asr/worker.rs` | Юнит-тесты эквивалентности `append_words` и `format_transcript` |
| FR-023 | `DraftStore` в `src/storage/draft.rs` (сохранение по `CommittedProgress`, восстановление при старте в `HistoryStore`, очистка после сохранения) | `src/storage/mod.rs`, `src/storage/paths.rs`, `src/storage/draft.rs`, `src/asr/worker.rs`, `src/app/coordinator.rs` | Юнит-тесты `DraftStore` и восстановления при старте |
| FR-025 | `EnumClipboardFormats` + `GlobalSize`/`GlobalLock` снимок и восстановление всех безопасных `HGLOBAL` форматов | `src/clipboard/paste.rs` | Юнит-тест `is_restorable_clipboard_format` + ручной тест со скриншотом/файлом |
| FR-026 | Ротируемый приватный логгер `app.log` (лимит 256 КБ) | `src/storage/logger.rs`, `src/storage/mod.rs`, `src/storage/paths.rs`, `src/app/coordinator.rs`, `src/audio/capture.rs`, `src/clipboard/paste.rs` | Юнит-тест ротации лог-файла |

## Project Structure (изменяемые и новые файлы)

```text
Cargo.toml                          # + features = ["realtime"] для cpal
src/
├── storage/
│   ├── mod.rs                      # + draft, logger
│   ├── paths.rs                    # + draft_file_path(), log_file_path()
│   ├── config.rs                   # LanguageMode::Auto (RU+EN) + AutoAll (RU+EN+UK)
│   ├── draft.rs                    # [NEW] DraftStore + восстановление в HistoryStore
│   └── logger.rs                   # [NEW] Ротируемый приватный диагностический лог (256 КБ)
├── audio/
│   └── capture.rs                  # WASAPI Fixed(100ms) fallback, без ресемплинга в callback, classify_cpal_error, поток preprocess
├── asr/
│   ├── engine.rs                   # AsrCpuProfile: (cores - 1).clamp(1, 4), low_cpu при <=4 ядрах
│   ├── formatting.rs               # Инкрементальное append_words
│   └── worker.rs                   # committed_prefix, CommittedProgress, поддержка low_cpu
├── clipboard/
│   └── paste.rs                    # Многоформатный снимок/восстановление HGLOBAL (текст, картинки, файлы, HTML/RTF)
├── ui/
│   └── settings.rs                 # Автоматически подхватывает обновлённые LanguageMode
└── app/
    └── coordinator.rs              # Прямой маршрут audio -> asr, нефатальный Xrun, финализация при обрыве, 15m cap, draft recovery
```

## Complexity Tracking

Отступлений от конституции нет. Использование `cpal` `realtime` добавляет минимальный системный вызов MMCSS (`AvSetMmThreadCharacteristicsW`) без сторонних runtime-зависимостей.
