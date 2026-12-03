# Internal Contracts: Устойчивость и защита данных (`002-resilience-and-weak-cpu`)

**Branch**: `002-resilience-and-weak-cpu` | **Date**: 2026-12-03

## 1. Аудиоконвейер (`audio::capture` -> `audio::preprocess` -> `asr::worker`)

1. **WASAPI callback (реальное время, `cpal` feature `realtime`)**:
   - Не вызывает ресемплинг, не блокируется и не взаимодействует с UI-потоком.
   - Упаковывает сырой буфер в `RawAudioChunk` (`F32(Vec<f32>)` / `I16(Vec<i16>)` / `U16(Vec<u16>)`, `channels`, `src_rate`) и отправляет через `bounded(256)` канал в поток `audio-preprocess`.
   - Конфигурация потока сначала запрашивает `BufferSize::Fixed(~100 мс)`, а при ошибке инициализации автоматически повторяет открытие с `BufferSize::Default`.
2. **Классификатор ошибок `classify_cpal_error(kind: cpal::ErrorKind)`**:
   - `NonFatal` (`Xrun`, `DeviceChanged`, `RealtimeDenied`): лог с rate-limit, инкремент счётчика, **без** прерывания записи.
   - `FatalDisconnect` (все остальные): отправка `AudioPipelineEvent::FatalDisconnect(reason)`.
3. **Поток предобработки (`audio-preprocess`)**:
   - Конвертирует в `mono 16_000 Hz f32` через `Resampler16k` и вычисляет `visual_level`.
   - **Напрямую** шлёт `AsrCommand::AudioChunk { session_id, samples_16khz }` в `AsrWorker` (минуя UI-поток!).
   - В главный UI-поток отправляет только лёгкое обновление уровня громкости (не чаще 1 раза в 30 мс) или сигнал `AudioPipelineEvent::FatalDisconnect`.

## 2. `asr::worker` и инкрементальный `draft`

- При `Event::Commit(words)`:
  - Инкрементально добавляет `words` в `committed_prefix: String` за `O(new_words)` (без повторного перебора предыдущей истории).
  - При появлении непустого зафиксированного текста отправляет `AsrUiEvent::CommittedProgress { session_id, committed_text, language }`, по которому `AppCoordinator` обновляет `draft.json`.
- При `FatalDisconnect` со стороны аудио:
  - `AppCoordinator` НЕ вызывает `cancel_dictation()`, а запускает финализацию накопленного аудио (`stop_and_finalize_with_reason(Some("Микрофон отключён — сохраняю распознанное"))`), сохраняет текст в `history.json`, очищает `draft.json` и пробует выполнить вставку.

## 3. Буфер обмена (`clipboard::paste`)

- `snapshot_clipboard() -> ClipboardSnapshot`: перебирает форматы через `EnumClipboardFormats(0)`, сохраняет все безопасные `HGLOBAL`-блоки (`is_restorable_clipboard_format`).
- `restore_clipboard(snapshot: ClipboardSnapshot)`: при `Formats` записывает все форматы обратно; при `Empty` очищает буфер; ошибки отдельных форматов логируются без паники.

## 4. Логгер (`storage::logger`)

- `log_event(level, component, message)`: пишет в `%APPDATA%\TinyASR Desktop\app.log` с ротацией на 256 КБ (`app.log.old`).
- **Инвариант приватности**: запрещено передавать в `log_event` распознанный текст пользователя, содержимое буфера обмена или сэмплы аудио.
