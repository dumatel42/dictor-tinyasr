# Implementation Plan: TinyASR Desktop

**Branch**: `001-tinyasr-desktop` | **Date**: 2026-12-03 | **Spec**: [spec.md](file:///c:/Desk/Проекты/_В%20работе/локальный%20wisper/specs/001-tinyasr-desktop/spec.md)

**Input**: Feature specification from `/specs/001-tinyasr-desktop/spec.md`

## Summary

Реализовать автономное нативное приложение для Windows 10/11 (x64) на языке Rust (**TinyASR Desktop**) в виде единого переносимого `.exe` со встроенной моделью распознавания речи `dkaraush/tinyasr (en-ru-uk)` и `Silero VAD`. Приложение работает на 100% локально без интернета и внешних зависимостей, обеспечивает UX уровня Wispr Flow: гибридный перехват `Ctrl + Win` (с подавлением меню «Пуск»), плавающую мини-панель без перехвата фокуса с живым потоковым текстом и волной микрофона, вставку финального чистого текста (с полным beam-4 передекодированием) через `Ctrl+V` с восстановлением буфера обмена, иконку в трее с историей последних 10 фраз и компактное окно настроек/первого запуска.

## Technical Context

**Language/Version**: Rust (edition `2024`, `rustc >= 1.85`, проверено на `1.97.1` `x86_64-pc-windows-msvc`).

**Primary Dependencies**:
- `tinyasr` (вендорится локально в `vendor/tinyasr/`, zero dependencies, лицензия `GPL-3.0-or-later`)
- `windows` (Win32 API: `WH_KEYBOARD_LL`, `SendInput`, `OpenClipboard`/`SetClipboardData`, `Shell_NotifyIconW`, `CreateWindowExW` с `WS_EX_NOACTIVATE | WS_EX_LAYERED`, Direct2D/DirectWrite, Registry `Run`, Named Mutex)
- `cpal` (захват аудио через Windows WASAPI shared mode)
- `rubato` (или чистый Rust-ресемплер `device_rate -> 16_000 Hz mono f32`)
- `flate2` (`miniz_oxide` backend, чистый Rust, распаковка встроенных `.tzf.gz` и `.onnx.gz` в память)
- `serde`, `serde_json` (сериализация `config.json` и `history.json`)
- `crossbeam-channel` или `std::sync::mpsc` (межпоточная шина без блокировки UI/hook-потока)

**Storage**: JSON-файлы `config.json` и `history.json` в `%APPDATA%\TinyASR Desktop\`; никаких записей рядом с `.exe`.

**Testing**: `cargo test` (юнит-тесты конечного автомата хоткея, сборки слов `Word.join`, сериализации/валидации конфига и истории, ресемплинга + интеграционный тест загрузки встроенной модели `tinyasr` и распознавания тестового PCM), `cargo clippy --all-targets -- -D warnings`, `cargo build --release` + ручной чеклист в ChatGPT, Obsidian, Codex, Telegram.

**Target Platform**: Windows 10 / Windows 11 (`x86_64-pc-windows-msvc`), базовая совместимость инструкций x86-64 (рантайм-детекция `AVX`/`AVX2`/`AVX-512` внутри `tinyasr` без форсирования `target-cpu=native`).

**Project Type**: Native Windows Desktop Application (single `.exe`, `windows_subsystem = "windows"`).

**Performance Goals**:
- Холодный старт до готовности: `<= 2.0 с` на целевом десктопе (i5-14600KF).
- Обновление живого текста в плашке: субсекундное, на рабочих потоках (`min(cores, 4)`).
- Финальное дораспознавание (`session.finish()`) и вставка после остановки: `< 400 мс` для фраз до 15 сек.

**Constraints**:
- Размер единого release `.exe`: `<= 50 МБ` (ориентир ~37–41 МБ при ~35.34 МБ встроенных сжатых моделей).
- Ноль сетевых запросов, ноль телеметрии, ноль сторонних процессов/серверов/DLL.
- Текст модели отдаётся строго «как есть», без LLM, словарей и фильтров.

**Scale/Scope**: Локальный десктопный инструмент для 1 активного пользователя за сеанс на Windows x64, 1 встроенная мультиязычная модель (`en-ru-uk`), 3 экрана/поверхности (плавающая мини-панель, окно настроек/первого запуска, меню трея).

## Constitution Check

*GATE: Проверка до и после Phase 1.*

| Принцип конституции | Статус | Обоснование / Механизм соблюдения |
|---|---|---|
| **I. Единый автономный бинарник** | PASS | Все зависимости статически линкуются в один `.exe`; модели `en-ru-uk.tzf.gz` и `silero_vad.onnx.gz` вшиваются через `include_bytes!`; никаких OpenWhispr/Python/FFmpeg/Electron/HTTP. |
| **II. Локальная приватность и сырой вывод** | PASS | Нет сетевых крейтов (`reqwest`/`ureq` отсутствуют); вывод `tinyasr` склеивается по `Word.join` без модификации текста. |
| **III. Неинтрузивный UX уровня Wispr Flow** | PASS | Плашка с `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED`; `WH_KEYBOARD_LL` для `Ctrl+Win` с подавлением «Пуска»; вставка через `VK_V` scan code с восстановлением буфера. |
| **IV. Переносимость и чистота рабочей папки** | PASS | Таргет `x86_64-pc-windows-msvc` без `target-cpu=native` (рантайм-диспетчер SIMD в `tinyasr`); конфиг и история строго в `%APPDATA%\TinyASR Desktop\`. |
| **V. Дисциплина границ и верификация** | PASS | Чёткое разделение чистой логики и Win32-обвязки; `cargo test`, `cargo clippy`, `cargo build --release` и проверка размера `.exe`. |

**Post-Design Re-check**: Противоречий с конституцией нет; все отклонения от прямого git-подключения `tinyasr` (вендоринг `vendor/tinyasr/` вместо скачивания 400 МБ моделей из git) полностью укладываются в Принципы I и V.

## Трассировка решений (Requirement -> Design -> Files -> Verification)

| Requirement | Design Decision | Files / Modules Affected | Verification Method |
|---|---|---|---|
| FR-001, FR-002 | Статическая линковка + `include_bytes!` для `en-ru-uk.tzf.gz` и `silero_vad.onnx.gz`, распаковка в память через `flate2` | `Cargo.toml`, `build.rs`, `scripts/fetch-models.ps1`, `vendor/tinyasr/`, `src/asr/assets.rs` | `cargo build --release`, проверка размера `.exe <= 50 МБ`, `dumpbin /dependents` (только системные DLL Windows) |
| FR-003, FR-004 | Локальный рабочий поток `AsrWorker` с `tinyasr::Session`, склейка слов с учётом `Word.join` без постобработки | `src/asr/engine.rs`, `src/asr/formatting.rs`, `src/asr/worker.rs` | Юнит-тесты `formatting.rs`, интеграционный тест `asr::engine` на тестовом PCM, отсутствие сетевых зависимостей в `Cargo.lock` |
| FR-005, FR-006, FR-007 | Поток Win32 с `WH_KEYBOARD_LL`, чистый `HotkeyStateMachine` (300 мс порог, `Hybrid`/`PushToTalk`/`Toggle`, `Esc`), подавление `LWin` в `Ctrl+Win` | `src/hotkey/state.rs`, `src/hotkey/win32_hook.rs`, `src/hotkey/binding.rs` | Юнит-тесты `HotkeyStateMachine` (все переходы, тап, холд, `Esc`, одиночный `Win`), ручной тест `Ctrl+Win` без открытия «Пуск» |
| FR-008 | Нативное слоистое окно `WS_EX_NOACTIVATE \| WS_EX_TOPMOST \| WS_EX_LAYERED` + Direct2D/DirectWrite отрисовка волны и живого текста | `src/ui/overlay.rs`, `src/audio/capture.rs`, `src/audio/resample.rs` | Юнит-тест ресемплера (`48k/44.1k -> 16k`), ручная проверка отсутствия потери фокуса в ChatGPT/Obsidian/Codex/Telegram |
| FR-009, FR-010 | Снимок `CF_UNICODETEXT` -> запись текста -> ожидание отпускания модификаторов -> `SendInput(Ctrl + VK_V)` -> восстановление через 200 мс | `src/clipboard/paste.rs` | Ручной тест в ChatGPT, Obsidian, Codex, Telegram в RU и EN раскладках с проверкой `"KEEP_ME"` в буфере |
| FR-011, FR-012, FR-013, FR-015 | Трей-иконка (`Shell_NotifyIconW`) с меню истории до 10 фраз; окно первого запуска/настроек на Win32 ComCtl32 v6 + тест микрофона; `%APPDATA%\TinyASR Desktop\` + реестр `HKCU\...\Run` | `src/ui/tray.rs`, `src/ui/settings.rs`, `src/storage/config.rs`, `src/storage/history.rs`, `src/storage/autostart.rs`, `src/audio/chime.rs` | Юнит-тесты `config.rs` и `history.rs` (обрезка до 10 элементов, миграции/дефолты, путь в AppData), ручной тест первого запуска и повторного старта |
| FR-014 | Именованный Win32 Mutex `Local\TinyASRDesktopSingleInstance` + пересылка `WM_SHOW_SETTINGS` в окно существующего экземпляра | `src/app/single_instance.rs`, `src/main.rs` | Ручной тест повторного запуска `.exe` |

## Project Structure

### Documentation (this feature)

```text
specs/001-tinyasr-desktop/
├── spec.md                              # Спецификация требований
├── plan.md                              # Настоящий план реализации
├── research.md                          # Исследование tinyasr, Win32 API и компромиссов
├── data-model.md                        # Сущности конфигурации, истории и автомата сессии
├── quickstart.md                        # Инструкция сборки и приёмочного тестирования
├── contracts/
│   └── internal-interfaces.md           # Контракты между внутренними модулями
├── checklists/
│   └── requirements.md                  # Чеклист качества спецификации
└── tasks.md                             # Декомпозиция задач (генерируется в /speckit-tasks)
```

### Source Code (repository root)

```text
Cargo.toml                               # Корень проекта (LTO thin, panic=abort, opt-level=3)
.cargo/config.toml                       # Статическая линковка CRT (+crt-static, без VCRUNTIME140.dll)
build.rs                                 # Вшивание Windows-манифеста (DPI PerMonitorV2, ComCtl32 v6) и проверка наличия моделей
LICENSE                                  # GNU GPL v3.0 or later (наследуется от tinyasr)
NOTICE                                   # Указание исходного коммита dkaraush/tinyasr и Silero VAD
scripts/
└── fetch-models.ps1                     # Загрузка en-ru-uk.tzf.gz и silero_vad.onnx.gz (и при необходимости обновление vendor/tinyasr)
assets/
├── app.manifest                         # Win32 Common Controls v6 + PerMonitorV2 DPI
└── models/                              # en-ru-uk.tzf.gz и silero_vad.onnx.gz (в .gitignore или локальный кэш для сборки)
vendor/
└── tinyasr/                             # Исходный код библиотеки dkaraush/tinyasr (Cargo.toml, LICENSE, src/*.rs)
src/
├── main.rs                              # Точка входа (windows_subsystem = "windows"), SingleInstance, запуск координатора и UI-цикла
├── app/
│   ├── mod.rs
│   ├── coordinator.rs                   # Главный оркестратор: связывает hotkey -> audio -> asr -> overlay -> clipboard -> history
│   └── single_instance.rs               # Win32 Mutex + передача сигнала открытия настроек уже запущенному процессу
├── storage/
│   ├── mod.rs
│   ├── paths.rs                         # Разрешение %APPDATA%\TinyASR Desktop\
│   ├── config.rs                        # UserConfig, загрузка/атомарное сохранение config.json
│   ├── history.rs                       # HistoryStore (кольцевой список до 10 фраз)
│   └── autostart.rs                     # Запись/удаление HKCU\...\Run\TinyASRDesktop
├── hotkey/
│   ├── mod.rs
│   ├── binding.rs                       # HotkeyBinding, TriggerMode, сериализация и форматирование для UI
│   ├── state.rs                         # Чистый детерминированный HotkeyStateMachine (Hybrid/PTT/Toggle + Esc + Start suppression)
│   └── win32_hook.rs                    # SetWindowsHookExW(WH_KEYBOARD_LL) + маскировка Win-ключа
├── audio/
│   ├── mod.rs
│   ├── capture.rs                       # cpal WASAPI перечисление микрофонов и захват потока по требованию
│   ├── resample.rs                      # Приведение каналов к mono и частоты к 16_000 Hz f32 + расчёт RMS
│   └── chime.rs                         # Генерация мягкого локального звукового сигнала (без внешних wav-файлов)
├── asr/
│   ├── mod.rs
│   ├── assets.rs                        # include_bytes! для .gz моделей + распаковка в память через flate2
│   ├── formatting.rs                    # Склейка Word с учётом join без модификации содержимого слов
│   ├── engine.rs                        # Обёртка вокруг tinyasr::Models + загрузка
│   └── worker.rs                        # Выделенный рабочий поток tinyasr::Session (push + finish + cancel)
├── clipboard/
│   ├── mod.rs
│   └── paste.rs                         # Снимок CF_UNICODETEXT, запись, SendInput(Ctrl+VK_V), отложенный возврат
└── ui/
    ├── mod.rs
    ├── icon.rs                          # Программная генерация иконки трея/приложения (без лишних файлов ресурсов)
    ├── tray.rs                          # Shell_NotifyIconW + динамическое меню с последними 10 фразами
    ├── overlay.rs                       # Плавающая мини-панель WS_EX_NOACTIVATE + Direct2D/DirectWrite (волна + живой текст)
    └── settings.rs                      # Компактное окно приветствия / настроек (ComCtl32 v6, тест микрофона, запись нового хоткея)
tests/
└── asr_smoke.rs                         # Интеграционный тест инициализации встроенной модели en-ru-uk и прогона PCM через tinyasr
```

**Structure Decision**: Выбран единый Rust crate с модульной декомпозицией (`app`, `storage`, `hotkey`, `audio`, `asr`, `clipboard`, `ui`) и локально вендорированным `vendor/tinyasr/`. Чистая доменная логика (`hotkey::state`, `asr::formatting`, `audio::resample`, `storage::config`, `storage::history`) отделена от Win32 API и тестируется автономно на `cargo test`.

## Complexity Tracking

Отступлений от конституции нет. Единственное нетривиальное решение — вендоринг исходников `vendor/tinyasr/` вместо прямой git-зависимости Cargo — обосновано в `research.md` фактом наличия >350 МБ моделей других языков в upstream git-репозитории.
