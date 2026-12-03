# Data Model: Устойчивость и защита данных (`002-resilience-and-weak-cpu`)

**Branch**: `002-resilience-and-weak-cpu` | **Date**: 2026-12-03

## 1. Обновлённый `LanguageMode` (`config.json`)

| Вариант | Подпись в UI | Языки `tinyasr` | `start_lang` | Примечание |
|---|---|---|---|---|
| `Auto` (дефолт) | `Авто (RU + EN)` | `&["ru", "en"]` | `"ru"` | Обратно совместим со старым `"Auto"`, в 1.5× быстрее прежнего |
| `Ru` | `Русский (RU)` | `&["ru"]` | `"ru"` | Максимальная скорость (1x) |
| `En` | `English (EN)` | `&["en"]` | `"en"` | Максимальная скорость (1x) |
| `Uk` | `Українська (UK)` | `&["uk"]` | `"uk"` | Для ручного выбора |
| `AutoAll` | `Авто (RU + EN + UK)` | `&["ru", "en", "uk"]` | `"ru"` | Полный 3-язычный режим при необходимости |

## 2. Новая персистентная сущность `DraftSession` (`%AppData%\TinyASR Desktop\draft.json`)

| Поле | Тип | Описание / Валидация |
|---|---|---|
| `session_id` | `u64` | Идентификатор активной сессии диктовки |
| `committed_text` | `String` | Непустой накопленный зафиксированный текст (`Event::Commit`) |
| `language` | `Option<String>` | Последний распознанный код языка |
| `updated_at_unix_ms` | `u64` | Метка времени последнего обновления |

**Жизненный цикл `draft.json`**:
- Создаётся/обновляется атомарно только при непустом `committed_text`.
- Удаляется сразу после переноса итогового текста в `history.json` (при нормальной финализации или обрыве микрофона), либо при отмене пользователем по `Esc`.
- Если при запуске приложения `draft.json` существует и содержит непустой `committed_text`, запись добавляется в `HistoryStore` (`history.json`) с пометкой времени, после чего `draft.json` удаляется.

## 3. `ClipboardSnapshot` (расширенный снимок буфера обмена)

```rust
pub enum ClipboardSnapshot {
    Empty,
    Formats(Vec<ClipboardFormatData>),
}

pub struct ClipboardFormatData {
    pub format_id: u32,
    pub bytes: Vec<u8>,
}
```

**Инварианты фильтрации форматов**:
- Исключаются GDI/owner-display форматы (`2`, `3`, `9`, `14`, `0x0080..=0x008E`, `0x0200..=0x03FF`).
- Исключаются OLE pointer-dependent форматы (`DataObject`, `Ole Private Data`, `Embed Source`, `Embedded Object`, `Object Descriptor`, `Link Source Descriptor`).
- Ограничение размера на 1 формат: `<= 16 МБ` (суммарно `<= 32 МБ`), чтобы копирование гигантских объектов не подвешивало память.
- Если в `Formats` присутствует только `CF_UNICODETEXT` или несколько форматов (например `CF_DIB` + `CF_DIBV5` или `CF_HDROP`), при восстановлении каждый формат записывается обратно в рамках одного `OpenClipboard` + `EmptyClipboard`.

## 4. `AudioHealthCounters` и `AsrCpuProfile` (в памяти)

| Поле | Тип | Описание |
|---|---|---|
| `xrun_count` | `u64` | Счётчик нефатальных `ErrorKind::Xrun` за сессию |
| `buffer_mode` | `WasapiBufferMode` | `FixedMs(100)` или `DefaultFallback` |
| `asr_threads` | `usize` | `(available_cores - 1).clamp(1, 4)` |
| `low_cpu_active` | `bool` | `available_cores <= 4` |
| `hands_free_limit_secs` | `u64` | `900` (15 минут) |
