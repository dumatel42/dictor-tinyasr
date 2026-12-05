# Implementation Plan: Разделение потоков распознавания речи и импорта аудиофайлов (`004-concurrent-file-import`)

**Branch**: `004-concurrent-file-import` | **Date**: 2026-12-05 | **Spec**: [spec.md](spec.md)

## Summary

Разделить монолитный `AsrWorkerHandle` (`tinyasr-worker`) на два независимых потока с общей read-only моделью `Arc<Models>`: интерактивный поток живой диктовки (`tinyasr-dictation`) и фоновый поток офлайн-импорта аудиофайлов (`tinyasr-import` с пониженным системным приоритетом CPU на macOS и Windows). Убрать взаимные блокировки между диктовкой, импортом файлов, тестом микрофона и восстановлением незавершённой записи в `AppCoordinator`, сохранив защиту от одновременного запуска двух аудиофайлов и оставив ветку PR #1 (`003-macos-port`) без изменений.

## Technical Context

**Language/Version**: Rust (edition 2024, `rustc 1.100.1` on `aarch64-apple-darwin`, cross-check `x86_64-pc-windows-msvc`)
**Primary Dependencies**: Существующие зависимости (`tinyasr`, `crossbeam-channel`, `libc` на macOS, `windows` на Windows) — **0 новых крейтов**
**Storage**: Без изменений (`Recordings/`, `draft.json`, `history.json`, `config.json` только в пайплайне диктовки; выбранный `.txt` только по явному действию пользователя)
**Testing**: `cargo check --target x86_64-pc-windows-msvc`, `cargo clippy -- -D warnings`, `cargo test --release --locked`, интеграционный тест параллельной работы в `tests/asr_smoke.rs`
**Target Platform**: Кросс-платформенно — macOS Apple Silicon (`aarch64-apple-darwin`) и Windows 10/11 (`x86_64-pc-windows-msvc`)
**Project Type**: Native Desktop Application (`tinyasr-desktop`)
**Performance Goals**: Живая диктовка и вставка текста не задерживаются и не роняют аудиозахват во время расшифровки длинного аудиофайла на фоне; 0 МБ дополнительного расхода памяти под веса модели
**Constraints**: Не модифицировать `vendor/tinyasr/`; не изменять ветку `003-macos-port` (PR #1); после верификации обновить только локальный `/Applications/Dictor.app`

## Constitution Check

*GATE: Проверка соответствия конституции v1.1.0 до этапа кодирования.*

- **I. Автономный нативный бандл/бинарник без внешних зависимостей:** PASS — используются только стандартная библиотека Rust и уже подключённые системные API (`libc` QoS на macOS, `Win32_System_Threading` на Windows).
- **II. 100% локальная приватность и точность исходного вывода:** PASS — локальный инференс, без сети и постобработки.
- **III. Неинтрузивный UX:** PASS — оверлей остаётся неактивным, горячая клавиша больше не отключается во время импорта файлов.
- **IV. Переносимость и чистота рабочей папки:** PASS — общие пути профилей ОС не меняются.
- **V. Строгая дисциплина границ и верификация:** PASS — изменения строго в 3 файлах кода (`src/asr/worker.rs`, `src/app/coordinator.rs`, `tests/asr_smoke.rs`), с новым тестом параллельности, Windows `cargo check`, macOS `clippy` и сборкой `Dictor.app`.

## Project Structure

### Documentation (this feature)

```text
specs/004-concurrent-file-import/
├── spec.md
├── research.md
├── data-model.md
├── quickstart.md
├── plan.md
├── tasks.md
├── checklists/
│   └── requirements.md
└── contracts/
    └── worker-contract.md
```

### Source Code Scope Lock (разрешённые к изменению файлы кода)

```text
src/
├── asr/
│   └── worker.rs        # Два рабочих потока (dictation + import), общий Arc<Models>, QoS/priority, import_busy
└── app/
    └── coordinator.rs   # Снятие взаимных блокировок между диктовкой, импортом, mic_test и recover_recording
tests/
└── asr_smoke.rs         # Автотест параллельной диктовки во время импорта файла + отказ 2-го файла
```

## Risk Assessment

- **Конкуренция за CPU на слабых машинах:** решается пониженным системным приоритетом потока `tinyasr-import` (`QOS_CLASS_UTILITY` на macOS, `THREAD_PRIORITY_BELOW_NORMAL` на Windows) и неблокирующим `try_lock` внутри `tinyasr::par::Pool`.
- **Ложные гонки на этапе `import_busy`:** исключаются сбросом `import_busy.store(false, Ordering::Release)` строго **до** отправки `AsrUiEvent::FileFinished`.
- **Детерминизм интеграционного теста:** тест проверяет корректное одновременное выполнение длинного `TranscribeFile` и сессии диктовки без ожидания, а также немедленный отказ второго `TranscribeFile` на активном импорте без хрупких жёстких таймеров миллисекунд.
