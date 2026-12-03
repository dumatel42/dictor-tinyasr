# Research: Устойчивость и работа на слабых ПК (`002-resilience-and-weak-cpu`)

**Branch**: `002-resilience-and-weak-cpu` | **Date**: 2026-12-03

## 1. Первопричины `buffer underrun/overrun` в текущем коде

Проверка кода `src/audio/capture.rs`, `src/app/coordinator.rs`, `src/asr/worker.rs`, `vendor/tinyasr/src/session.rs` и `cpal-0.18.2/src/host/wasapi/` выявила 4 взаимосвязанные причины:

1. **Нефатальный `ErrorKind::Xrun` обрывает диктовку**:
   - В `cpal-0.18.2/src/host/wasapi/stream.rs` (`process_input`) при появлении флага `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` вызывается `try_emit_error(error_callback, ErrorKind::Xrun.into())`, но сам поток захвата WASAPI **продолжает работу**.
   - То же относится к `ErrorKind::DeviceChanged` (автоматический перемаршрутизированный поток) и `ErrorKind::RealtimeDenied`.
   - Наш `capture.rs` превращал *любую* ошибку `err_callback` в `AudioEvent::Error`, а `coordinator.rs` при этом вызывал `cancel_dictation()`, уничтожая весь накопленный текст.
2. **Тяжёлая работа внутри аудио-коллбэка WASAPI + маленький буфер по умолчанию**:
   - `capture.rs` в `data_callback` выполнял Lanczos-3 ресемплинг и аллокации `Vec`, а при `I16`/`U16` — ещё одну аллокацию `Vec<f32>`.
   - `cpal` был подключён без фичи `realtime` (и `audio_thread_priority` не повышал приоритет аудиопотока Windows), а `StreamConfig` передавался с `BufferSize::Default` (~10–20 мс).
   - Проверка `cpal-0.18.2/src/host/wasapi/device.rs` показала, что в shared mode WASAPI принимает увеличенный `BufferSize::Fixed(frames)` для увеличения кольцевого буфера без смены периода коллбэка.
3. **Избыточный маршрут аудиокадров через главный UI-поток**:
   - Аудиокадры летели по цепочке `WASAPI -> audio-bridge -> PostMessageW(UI) -> coordinator -> AsrWorker`. Подвисание отрисовки или оконных сообщений задерживало передачу кадров.
4. **Перегрузка CPU на слабых ПК (`<= 4` потока)**:
   - Режим `Авто` запускал 3 языка (`ru`, `en`, `uk`) — по документации `tinyasr/src/lib.rs`, каждое передекодирование выполняется отдельно для каждого языка (`3x` нагрузка каждые 0.32 с!).
   - `AsrEngine` занимал до 4 потоков (на 2–4 ядерном ПК это 100% загрузка всех ядер), `low_cpu` стоял `false`, а `AsrWorker` пересобирал строку из всего `committed` на каждом `Partial`.

## 2. Решение по аудиоконвейеру (Lock-light SPSC / Прямой канал в `Preprocess -> AsrWorker`)

- **Decision**:
  - В `Cargo.toml` включить `cpal = { version = "0.18.2", features = ["realtime"] }`.
  - В `capture.rs` запрашивать `BufferSize::Fixed((src_rate as f64 * 0.10) as u32)` (~100 мс) с автоматическим fallback на `BufferSize::Default` при отказе драйвера.
  - В `data_callback` WASAPI **запретить** ресемплинг и `Resampler16k`: только переложить сырой срез (`RawAudioPacket { F32 | I16 | U16 }`) в pre-allocated/bounded канал к выделенному потоку `audio-preprocess` (`bounded(256)` — ~2.5–5 сек запаса без аллокаций в критическом цикле или с `try_send` / fallback).
  - Поток `audio-preprocess` выполняет ресемплинг в `16_000 Hz mono f32` + расчёт RMS: аудио-сэмплы шлёт **напрямую** в `AsrWorker` (минуя UI-поток!), а `RMS` — в `coordinator` с троттлингом не чаще ~30 Гц.
  - Разделить `cpal::ErrorKind` на нефатальные (`Xrun`, `DeviceChanged`, `RealtimeDenied` -> диагностический счётчик + лог, запись продолжается) и фатальные (`DeviceNotAvailable`, `StreamInvalidated`, `PermissionDenied`, и др. -> `FatalDeviceDisconnect`, который запускает `FinishSession`, а не `Cancel`).
- **Alternatives considered**:
  - *Оставить ресемплинг в `audio-bridge` через UI-поток*: отклонено, так как UI-поток обрабатывает GDI/Direct2D/меню трея и не должен стоять на пути реального аудиопотока.

## 3. Решение по нагрузке `tinyasr` и языковому режиму

- **Decision**:
  - `LanguageMode::Auto` переводится на `["ru", "en"]` (`Авто (RU + EN)` — в 1.5× быстрее), а вариант 3 языков выносится в явный `LanguageMode::AutoAll` (`Авто (RU + EN + UK)`).
  - Потоки `tinyasr`: `available_parallelism().saturating_sub(1).clamp(1, 4)` (всегда оставляет 1 логическое ядро для WASAPI и ОС).
  - `low_cpu`: автоматически `true`, если `available_parallelism <= 4`, иначе `false` (при этом `Session::finish()` в `tinyasr` всегда выполняет последний проход с `beam = 4`).
  - В `AsrWorker`: хранить предсобранный `committed_prefix: String` и при `Event::Commit(words)` лишь дописывать новые слова через инкрементальный helper `append_words(&mut committed_prefix, &mut committed_has_any, &words)`, не перебирая заново все прошлые предложения длинной сессии.
- **Rationale**: Проверено в `vendor/tinyasr/src/session.rs:344`: в `low_cpu` только промежуточные live-обновления идут на `beam = 1` и реже в 2–3 раза, а финальный `redecode(true)` в `finish()` использует `opt.beam` (`4`), сохраняя максимальную точность!

## 4. Решение по черновику (`draft.json`), таймауту 15 мин, буферу обмена и логу

- **Decision**:
  - **Черновик (`draft.json`)**: при получении `AsrUiEvent::CommittedSegment` (или по ходу диктовки при обновлении `committed_text`) атомарно обновлять `%AppData%\TinyASR Desktop\draft.json`; удалять файл при завершении сессии после сохранения в `history.json` (или при явной отмене `Esc` / пустой записи). При запуске приложения проверять `draft.json` — если непустой, переносить в `history.json` и удалять `draft.json`.
  - **Лимит «свободных руки»**: хранить `recording_started_at: Instant` в `AppCoordinator`; по достижении `900` секунд (15 мин) в `TIMER_UI_TICK_ID` автоматически вызывать `stop_and_finalize_dictation()`.
  - **Полное восстановление буфера обмена**: в `paste.rs` использовать `EnumClipboardFormats(0)` и `GlobalSize`/`GlobalLock` для сохранения всех переносимых `HGLOBAL`-форматов (`CF_UNICODETEXT`, `CF_TEXT`, `CF_OEMTEXT`, `CF_DIB`, `CF_DIBV5`, `CF_HDROP`, `CF_LOCALE` и безопасные зарегистрированные форматы вроде `HTML Format`, `Rich Text Format`, `PNG`, `Preferred DropEffect`), пропуская GDI-дескрипторы (`CF_BITMAP=2`, `CF_PALETTE=9`, `CF_METAFILEPICT=3`, `CF_ENHMETAFILE=14`, `0x0080..=0x008E`, `0x0200..=0x03FF`) и небезопасные OLE-внутренности (`DataObject`, `Ole Private Data`, `Embed Source`, `Object Descriptor`).
  - **Технический лог (`app.log`)**: ротируемый текстовый файл в `%AppData%\TinyASR Desktop\app.log` (порог 256 КБ -> переименование в `app.log.old` / перезапись), строго запрещающий запись текста речи или аудиосэмплов.
