# Tasks: TinyASR Desktop

**Input**: Design documents from `/specs/001-tinyasr-desktop/`
**Prerequisites**: `plan.md`, `spec.md`, `research.md`, `data-model.md`, `contracts/internal-interfaces.md`, `quickstart.md`

**Tests**: Включены юнит-тесты чистой доменной логики (`hotkey::state`, `asr::formatting`, `audio::resample`, `storage::config`, `storage::history`) и интеграционный smoke-тест встроенной модели `tinyasr` (`tests/asr_smoke.rs`) согласно `plan.md` и Конституции V.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Можно выполнять параллельно (разные файлы, без незавершённых зависимостей)
- **[Story]**: Привязка к пользовательской истории (`[US1]`..`[US5]`)

---

## Phase 1: Setup (Инициализация проекта и ассетов)

**Purpose**: Подготовка структуры Cargo-проекта, вендоринг `tinyasr`, загрузка моделей и настройка манифеста Windows.

- [x] T001 Создать скрипт `scripts/fetch-models.ps1` для загрузки `en-ru-uk.tzf.gz`, `silero_vad.onnx.gz` в `assets/models/` и исходников `dkaraush/tinyasr` в `vendor/tinyasr/` (по зафиксированному коммиту, без лишних моделей)
- [x] T002 Выполнить `scripts/fetch-models.ps1`, добавить файлы `LICENSE` (`GPL-3.0-or-later`), `NOTICE` и `.gitignore` (`target/`, `.specify/` runtime-кэш при необходимости, либо кэшируемые артефакты моделей)
- [x] T003 [P] Создать манифест Windows `assets/app.manifest` (Common Controls v6 + `PerMonitorV2` DPI awareness) и `build.rs` (линковка манифеста + проверка наличия моделей в `assets/models/`)
- [x] T004 Создать корневой `Cargo.toml` (`windows_subsystem` ready, зависимости `tinyasr` по path `vendor/tinyasr`, `windows`, `cpal`, `rubato`, `flate2`, `serde`, `serde_json`, `crossbeam-channel`, release-профиль `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `panic = "abort"`) и каркас модулей в `src/main.rs`; verify: `cargo check`

---

## Phase 2: Foundational (Базовые подсистемы без UI)

**Purpose**: Ядро хранения конфигурации, аудиозахвата, ресемплинга, распознавания `tinyasr` и автомата хоткея — блокирует все User Stories.

**⚠️ CRITICAL**: Ни одна User Story не начинается до готовности этого этапа.

- [x] T005 [P] Реализовать разрешение пути `%APPDATA%\TinyASR Desktop\` в `src/storage/paths.rs` (строго без записи рядом с `.exe`) и структуру `UserConfig` (`version`, `first_run_completed`, `hotkey`, `trigger_mode`, `hold_threshold_ms=300`, `input_device_id`, `language_mode`, `show_live_text`, `sound_cues`, `autostart`) с атомарным сохранением и юнит-тестами в `src/storage/config.rs`
- [x] T006 [P] Реализовать `HistoryStore` (максимум 10 непустых фраз, атомарная запись `history.json`, дедупликация/обрезка) и юнит-тесты в `src/storage/history.rs`
- [x] T007 [P] Реализовать `HotkeyBinding` и `TriggerMode` (`Hybrid`, `PushToTalk`, `Toggle`) с валидацией (запрет `Esc`, дефолт `LCtrl + LWin`) и форматированием строки для UI в `src/hotkey/binding.rs`
- [x] T008 Реализовать чистый детерминированный `HotkeyStateMachine` (обработка `Hybrid` с порогом 300 мс, `PushToTalk`, `Toggle`, `Esc`, флагов `paused`/`capturing`, подавление `Win` только при `Ctrl+Win`, сохранение одиночного `Win`) и полный набор юнит-тестов переходов в `src/hotkey/state.rs`
- [x] T009 [P] Реализовать встраивание `.gz` моделей через `include_bytes!` и распаковку в память (`flate2`) в `src/asr/assets.rs`
- [x] T010 [P] Реализовать сборку текста из `tinyasr::Word` с учётом `join` (без модификации слов, без словарей/фильтров) и юнит-тесты склейки (`Event::Commit` + `Partial { open, tail }`) в `src/asr/formatting.rs`
- [x] T011 Реализовать `AsrEngine::load_embedded` (`Models::load` + `set_threads(min(cores, 4))`) в `src/asr/engine.rs` и выделить `AsrWorker` с `tinyasr::Session` (`push`, `finish`, `cancel`, монотонный clock) в `src/asr/worker.rs`; добавить интеграционный тест `tests/asr_smoke.rs`
- [x] T012 Реализовать ресемплинг и сведение в mono `16_000 Hz f32` + расчёт RMS с юнит-тестами в `src/audio/resample.rs` и WASAPI-захват по требованию (плюс список устройств) в `src/audio/capture.rs`

**Checkpoint**: Базовые подсистемы собираются и проходят `cargo test` (включая `tests/asr_smoke.rs`).

---

## Phase 3: User Story 1 — Глобальная диктовка `Ctrl + Win` и вставка с возвратом буфера (Priority: P1) 🎯 MVP

**Goal**: Нажал/удержал `Ctrl + Win` -> голос распознался в `tinyasr` -> финальный чистый текст вставился в активное окно (независимо от раскладки), меню «Пуск» не открылось, старый буфер обмена восстановился, `Esc` отменяет запись.

**Independent Test**: Прогнать `cargo test` для state machine и выполнить диктовку в RU/EN раскладках в ChatGPT и Telegram с проверкой строки `"KEEP_ME"` в буфере обмена.

- [x] T013 [US1] Реализовать Win32 низкоуровневый перехватчик клавиатуры `SetWindowsHookExW(WH_KEYBOARD_LL)` с фильтрацией `LLKHF_INJECTED`, маскировкой меню «Пуск» при `Ctrl + Win` и передачей команд в `HotkeyStateMachine` в `src/hotkey/win32_hook.rs`
- [x] T014 [US1] Реализовать модуль вставки `src/clipboard/paste.rs`: ретраи `OpenClipboard`, снимок/восстановление `CF_UNICODETEXT` (~200 мс после вставки), ожидание отпускания модификаторов, эмуляция `Ctrl + VK_V` со scan-кодами через `SendInput`, пропуск вставки для пустого текста
- [x] T015 [P] [US1] Реализовать генератор мягких локальных аудио-сигналов старта/стопа (с учётом `sound_cues`) в `src/audio/chime.rs`
- [x] T016 [US1] Реализовать базовый координатор диктовки `src/app/coordinator.rs`, связывающий `win32_hook` -> `audio::capture` -> `asr::worker` -> `clipboard::paste` -> `history` и защиту от гонок в состоянии `Finalizing`

**Checkpoint**: User Story 1 работает как headless MVP: диктовка по `Ctrl + Win`, гибридный режим, `Esc`, вставка и возврат буфера.

---

## Phase 4: User Story 2 — Плавающая мини-панель с живым потоковым текстом без перехвата фокуса (Priority: P1)

**Goal**: Во время диктовки появляется компактная плашка поверх окон без потери фокуса ввода; отображается волна громкости и живой потоковый текст `tinyasr`.

**Independent Test**: Диктовка в Obsidian и Codex: плашка показывает уровень микрофона и живой текст, курсор в редакторе/терминале не теряет фокус до и после вставки.

- [x] T017 [US2] Реализовать нативное окно мини-панели с `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED` и рендером через Direct2D/DirectWrite + `UpdateLayeredWindow` (сглаженная волна уровня звука, живой текст с автопрокруткой последних строк, состояния `Listening`/`Finalizing`/`Error`) в `src/ui/overlay.rs`
- [x] T018 [US2] Подключить поток обновлений `RMS` и `AsrUiEvent::Partial` из `src/app/coordinator.rs` в `src/ui/overlay.rs` с поддержкой флага `show_live_text` и позиционированием на активном мониторе с учётом DPI

**Checkpoint**: User Stories 1 + 2 образуют полноценный визуальный опыт уровня Wispr Flow.

---

## Phase 5: User Story 3 — Единый `.exe`, окно первого запуска и чистая работа в фоне (Priority: P1)

**Goal**: Единственный файл `.exe` (`<= 50 МБ`) запускается без интернета и окружения; при первом старте открывает компактное окно приветствия/проверки микрофона, далее стартует тихо в трей; рядом с `.exe` не создаётся файлов.

**Independent Test**: Скопировать release `.exe` в пустой каталог при отключённом интернете, запустить: проверить окно первого старта, работу микрофона, отсутствие лишних файлов рядом с `.exe` и тихий второй запуск.

- [x] T019 [P] [US3] Реализовать программную генерацию иконки приложения/трея (иконки состояний: ожидание, запись, пауза) в `src/ui/icon.rs`
- [x] T020 [US3] Реализовать базовый каркас окна приветствия и настроек (`ComCtl32 v6`, подсказка первого запуска «Нажми Ctrl + Win», тест микрофона в реальном времени, кнопка «Свернуть в трей» с сохранением `first_run_completed = true`) в `src/ui/settings.rs`
- [x] T021 [US3] Интегрировать сценарий первого vs повторного запуска (тихий старт в трей при `first_run_completed == true`) в `src/main.rs` и `src/app/coordinator.rs`

**Checkpoint**: Единый `.exe` готов для передачи другому пользователю на Windows 10/11 x64.

---

## Phase 6: User Story 4 — Системный трей, история 10 фраз и все настройки (Priority: P2)

**Goal**: Пользователь управляет приложением из трея: копирует последние 10 фраз, меняет хоткей, режим, микрофон, язык, звук и автозапуск Windows.

**Independent Test**: Переключить режим хоткея, микрофон и язык, перезапустить `.exe` (настройки сохранились); скопировать фразу из меню «Последние фразы» в трее; проверить ключ автозапуска в `HKCU\...\Run`.

- [x] T022 [P] [US4] Реализовать добавление/удаление записи автозапуска `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\TinyASRDesktop` в `src/storage/autostart.rs`
- [x] T023 [US4] Реализовать иконку системного трея (`Shell_NotifyIconW`) и динамическое контекстное меню (`Настройки...`, подменю `Последние фразы` до 10 пунктов с копированием по клику, `Пауза перехвата`, `Выход`) в `src/ui/tray.rs`
- [x] T024 [US4] Дополнить окно настроек `src/ui/settings.rs`: интерактивный захват новой комбинации горячей клавиши (с временной блокировкой перехватчика диктовки), выбор `TriggerMode`, выбор микрофона, выбор `LanguageMode` (`Авто RU/EN/UK`, `ru`, `en`, `uk`), переключатели `show_live_text`, `sound_cues`, `autostart`
- [x] T025 [US4] Подключить обновление живого конфига (перезапуск/перенастройка хоткея, смена языка, автозапуск) в `src/app/coordinator.rs`

**Checkpoint**: Все пользовательские настройки и история трея полностью работают.

---

## Phase 7: User Story 5 — Надёжность в фоне, Single Instance и граничные случаи (Priority: P3)

**Goal**: Повторный запуск `.exe` не плодит копии, потеря микрофона и тишина не ломают приложение, раскладки и UIPI обрабатываются аккуратно.

**Independent Test**: Запустить второй экземпляр `.exe` (открывает настройки существующего), продиктовать тишину (буфер не меняется), отключить микрофон (ошибка в мини-панели/fallback без падения).

- [x] T026 [P] [US5] Реализовать Win32 Named Mutex `Local\TinyASRDesktopSingleInstance` и IPC-сообщение открытия окна настроек в работающем экземпляре в `src/app/single_instance.rs` и подключить в `src/main.rs`
- [x] T027 [US5] Добавить обработку сбоев аудиоустройства (fallback на системный микрофон по умолчанию или понятный статус в `src/ui/overlay.rs`), игнорирование пустых/беззвучных записей и корректную блокировку `HotkeyDown` в состоянии `Finalizing` в `src/app/coordinator.rs`

**Checkpoint**: Все 5 пользовательских историй и граничные случаи реализованы.

---

## Phase 8: Polish & Verification (Сборка, аудит и приёмка)

**Purpose**: Финальная проверка качества кода, тестов, размера `.exe` и приёмочного прогона.

- [x] T028 Проверить чистоту кода: выполнить `cargo clippy --all-targets -- -D warnings` и `cargo test`
- [x] T029 Собрать релизный бинарник `cargo build --release`, проверить размер `target\release\tinyasr-desktop.exe` (`<= 50 МБ`) и отсутствие нестандартных DLL-зависимостей (`dumpbin /dependents` или PowerShell PE inspection)
- [ ] T030 Провести и задокументировать проверку по сценариям `specs/001-tinyasr-desktop/quickstart.md` (ChatGPT, Obsidian, Codex, Telegram; RU/EN раскладки; возврат `"KEEP_ME"`; отсутствие файлов рядом с `.exe`)

---

## Phase 9 — Защита длинных диктовок

- [x] T031 Разделить захват, запись WAV и распознавание. Проверить обработку Xrun и переполнения очереди аудио.
- [x] T032 Сохранять аудио и текст в профиле Windows. Добавить восстановление WAV после прерывания и запуск распознавания сохранённой записи из трея.
- [x] T033 Испытать сохранение аудио при отставании распознавания, прогнать эталонную речь с ограничением CPU и проверить релизный файл.

## Dependencies & Execution Order

### Phase Dependencies

- **Phase 1 (Setup)**: Без зависимостей — старт немедленно (`T001` -> `T002` -> `T004`, параллельно `T003`).
- **Phase 2 (Foundational)**: Зависит от Phase 1 — БЛОКИРУЕТ все User Stories (`T005`, `T006`, `T007`, `T009`, `T010` можно делать параллельно; `T008` после `T007`; `T011` после `T009`/`T010`; `T012` параллельно с `T011`).
- **Phase 3 (US1 - P1)**: Зависит от Phase 2 (`T013`, `T014`, `T015` -> `T016`).
- **Phase 4 (US2 - P1)**: Зависит от Phase 3 (`T017` -> `T018`).
- **Phase 5 (US3 - P1)**: Может начинаться параллельно с Phase 4 после Phase 2 (`T019` [P], затем `T020` -> `T021`).
- **Phase 6 (US4 - P2)**: Зависит от Phase 5 (`T022` [P], `T023`, `T024` -> `T025`).
- **Phase 7 (US5 - P3)**: Зависит от Phase 6 (`T026` [P], `T027`).
- **Phase 8 (Polish)**: Зависит от завершения всех предыдущих фаз (`T028` -> `T029` -> `T030`).

### Parallel Example (Phase 2)

```text
Параллельный запуск независимых доменных модулей:
- T005: src/storage/paths.rs + src/storage/config.rs
- T006: src/storage/history.rs
- T007: src/hotkey/binding.rs
- T009: src/asr/assets.rs
- T010: src/asr/formatting.rs
```

### Implementation Strategy

1. **MVP Increment (Phase 1 -> Phase 2 -> Phase 3 -> Phase 4 -> Phase 5)**: Даёт рабочий переносимый единый `.exe` с `Ctrl + Win`, плавающей панелью живого распознавания, вставкой с возвратом буфера и окном первого запуска.
2. **Full v1 (Phase 6 -> Phase 7 -> Phase 8)**: Добавляет историю трея, полные настройки с переназначением клавиши и автозапуском, single-instance и финализирует проверку единого `.exe`.
