# Data Model & State Architecture (`004-concurrent-file-import`)

## 1. Разделение команд внутри `src/asr/worker.rs`

Публичный enum `AsrCommand` остаётся совместимым с текущими вызовами (`AppCoordinator`, `tests/asr_smoke.rs`), а внутри `AsrWorkerHandle` маршрутизируется в два независимых канала:

| Входящая команда (`AsrCommand`) | Внутренний канал и поток | Примечание |
|---|---|---|
| `StartSession { .. }` | `DictationCommand::StartSession` → `tinyasr-dictation` | Управляет `active: Option<ActiveSession<'_>>` |
| `FinishSession { .. }` | `DictationCommand::FinishSession` → `tinyasr-dictation` | Дочитывает WAV и выполняет `beam = 4` финализацию |
| `CancelSession { .. }` | `DictationCommand::CancelSession` → `tinyasr-dictation` | Отменяет активную диктовку и чистит `draft.json` |
| `TranscribeFile { .. }` | `ImportCommand::TranscribeFile` → `tinyasr-import` | Защищено атомарным флагом `import_busy: Arc<AtomicBool>` |
| `Shutdown` | Оба канала (`DictationCommand::Shutdown`, `ImportCommand::Shutdown`) | Корректное завершение обоих потоков при закрытии |

## 2. Инвариант занятости импорта (`import_busy`)

```text
AsrWorkerHandle::send(TranscribeFile)
   ├── compare_exchange(false -> true) == Ok
   │      └── send to import_tx -> super::file::transcribe(&models, ...)
   │             └── import_busy.store(false, Release)  // строго ДО emit(FileFinished)!
   │             └── emit(AsrUiEvent::FileFinished(result))
   └── compare_exchange(false -> true) == Err
          └── немедленно emit(AsrUiEvent::FileFinished(Err("Файл уже обрабатывается...")))
```

Сброс `import_busy` строго перед `emit(FileFinished)` гарантирует, что получатель события `FileFinished` может в тот же момент инициировать следующий импорт без гонки.

## 3. Независимые состояния в `AppCoordinator`

- **Пайплайн диктовки:** управляется `self.state: DictationState` (`Idle`, `Capturing`, `Stopping`, `Recognizing`, `Pasting`), `self.paused: bool` и `self.active_audio`.
- **Пайплайн импорта:** управляется `self.import_cancel: Option<Arc<AtomicBool>>` и окном `self.import`.
- Инвариант связи:
  - `self.state` и `self.import_cancel` могут быть активны одновременно;
  - `PlatformKeyboardHook::set_paused` зависит **только** от `self.paused` (пользовательская пауза из трея), но никогда от `self.import_cancel`;
  - `mic_test_audio` и `recover_recording()` конфликтуют только с `self.state != DictationState::Idle` (общий микрофон / общий поток диктовки с оверлеем), но **не** с `self.import_cancel`.
