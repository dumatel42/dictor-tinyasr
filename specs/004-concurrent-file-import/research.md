# Technical Research (`004-concurrent-file-import`)

## 1. Потокобезопасность `tinyasr::Models` и пул потоков

- В `vendor/tinyasr/src/lib.rs:119-125` структура `Models` описана как read-only (`/// The loaded models; read-only, so one instance can serve several sessions`) и уже оборачивается в `Arc<Models>` внутри `AsrEngine` (`src/asr/engine.rs:51-55`).
- В `vendor/tinyasr/src/par.rs:284-289` пул рабочих потоков `Pool::run` защищён неблокирующим `self.busy.try_lock()`: если второй поток обращается во время занятости пула, он **не ждёт мьютекс**, а сразу исполняет шаг в вызывающем потоке. Следовательно:
  - взаимные дедлоки между двумя сессиями исключены;
  - дублирование весов `Models` в RAM (~40–60 МБ после распаковки) не требуется;
  - патчить `vendor/tinyasr/` не нужно.

## 2. Изоляция приоритетов CPU без новых зависимостей

- **macOS (`aarch64-apple-darwin`)**: уже подключён крейт `libc = "0.2"` (версия `0.2.191` в `Cargo.lock`). В `libc` экспортированы `pthread_set_qos_class_self_np(class: qos_class_t, priority: c_int)` и `qos_class_t::{QOS_CLASS_USER_INITIATED, QOS_CLASS_UTILITY}`. На Apple Silicon `QOS_CLASS_UTILITY` направляет фоновую расшифровку аудиофайла и ресемплинг преимущественно на E-ядра, оставляя P-ядра для `QOS_CLASS_USER_INITIATED` (поток диктовки) и CoreAudio.
- **Windows (`x86_64-pc-windows-msvc`)**: в `Cargo.toml` уже включена фича `"Win32_System_Threading"` для крейта `windows = "0.61"`. Доступны `GetCurrentThread()`, `SetThreadPriority(...)` и `THREAD_PRIORITY_BELOW_NORMAL`.

## 3. Разделение состояния на диске и UI-событий

- Поток диктовки работает только с `Recording` (`Recordings/<timestamp>.wav`), `DraftSession` (`draft.json`) и `HistoryStore` (после `AsrUiEvent::Completed` в главном потоке координатора).
- Поток импорта (`super::file::transcribe`) открывает выбранный файл строго только на чтение (`File::open(path)`) и не прикасается к `Recordings/`, `draft.json` или `HistoryStore`. Запись в `.txt` происходит только по явному действию пользователя `ImportAction::Save` в UI-потоке.
- События `AsrUiEvent::FileProgress` / `FileFinished` обрабатываются только окном `self.import`, а `Partial` / `Completed` / `Cancelled` / `Failed` — только `overlay` и `paste_worker` текущей сессии диктовки. Общих изменяемых полей состояния между двумя пайплайнами нет.
