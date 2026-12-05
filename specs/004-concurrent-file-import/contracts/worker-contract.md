# Worker & Coordinator Contracts (`004-concurrent-file-import`)

## 1. Контракт `AsrWorkerHandle` (`src/asr/worker.rs`)

1. `AsrWorkerHandle::spawn(engine: AsrEngine, event_callback: Box<dyn Fn(AsrUiEvent) + Send + Sync>) -> Self`
   - Порождает поток `"tinyasr-dictation"` с интерактивным QoS (`QOS_CLASS_USER_INITIATED` на macOS) и поток `"tinyasr-import"` с фоновым приоритетом (`QOS_CLASS_UTILITY` на macOS, `THREAD_PRIORITY_BELOW_NORMAL` на Windows).
   - Оба потока держат `Arc<Models>` из `engine.models().clone()` и общий `Arc<dyn Fn(AsrUiEvent) + Send + Sync>`.
2. `AsrWorkerHandle::send(&self, cmd: AsrCommand)`
   - Команды диктовки не могут быть задержаны обработкой аудиофайла в `tinyasr-import`.
   - Повторный `TranscribeFile` при уже активном импорте (`import_busy == true`) не ставится в скрытую очередь и не блокирует отправителя, а сразу отдаёт `AsrUiEvent::FileFinished(Err(...))`.
3. `Drop for AsrWorkerHandle`
   - Отправляет команду завершения в оба канала и синхронно дожидается (`join`) завершения обоих потоков.

## 2. Контракт `AppCoordinator` (`src/app/coordinator.rs`)

| Метод / обработчик | Прежнее ограничение | Новый контракт |
|---|---|---|
| `toggle_pause` | `self.paused \|\| self.import_cancel.is_some()` | `PlatformKeyboardHook::set_paused(self.paused)` |
| `on_hotkey_command(StartRecording)` | Требовал `self.import_cancel.is_none()` | Достаточно `!self.paused && self.state == DictationState::Idle` |
| `recover_recording` | Требовал `self.import_cancel.is_none()` | Достаточно `self.state == DictationState::Idle` |
| `on_asr_event(FileFinished)` | Вызывал `PlatformKeyboardHook::set_paused(self.paused)` | Только сбрасывает `self.import_cancel = None` и вызывает `self.import.finish(result)` |
| `start_file_import` | Отклонял при `state != Idle`, стопал mic test, ставил hook на паузу и вызывал `abort_recording()` | Отклоняет только при `self.import_cancel.is_some()`, запускает импорт напрямую без остановки диктовки или mic test |
| `start_mic_test` | Требовал `self.import_cancel.is_none()` | Достаточно `self.state == DictationState::Idle` |
