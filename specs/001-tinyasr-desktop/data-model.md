# Data Model: TinyASR Desktop

**Branch**: `001-tinyasr-desktop` | **Date**: 2026-12-03

## 1. Персистентные сущности (хранятся в `%AppData%\TinyASR Desktop\`)

### 1.1 `UserConfig` (`%AppData%\TinyASR Desktop\config.json`)

| Поле | Тип | Значение по умолчанию | Ограничения / Валидация |
|---|---|---|---|
| `version` | `u32` | `1` | Версия схемы конфига для безопасных миграций |
| `first_run_completed` | `bool` | `false` | После первого закрытия/сворачивания приветственного окна ставится `true` |
| `hotkey` | `HotkeyBinding` | `LCtrl + LWin` | Минимум 1 клавиша (допустимы чисто-модификаторные пары вроде `Ctrl+Win`, одиночная функциональная/правая клавиша вроде `F9`/`RAlt`, или модификаторы + основная клавиша; запрещён `Esc`) |
| `trigger_mode` | `TriggerMode` | `Hybrid` | `Hybrid` \| `PushToTalk` \| `Toggle` |
| `hold_threshold_ms` | `u32` | `300` | Допустимый диапазон `150..=1000` мс |
| `input_device_id` | `Option<String>` | `None` | `None` означает системное устройство ввода по умолчанию; при отсутствии сохранённого имени — graceful fallback на `None` |
| `language_mode` | `LanguageMode` | `Auto` | `Auto` (`en`, `ru`, `uk` с `start_lang = "ru"`) \| `Ru` \| `En` \| `Uk` |
| `show_live_text` | `bool` | `true` | Показывать живой потоковый текст в мини-панели |
| `sound_cues` | `bool` | `true` | Воспроизводить мягкий системный/встроенный сигнал старта/остановки записи |
| `autostart` | `bool` | `false` | Синхронизируется с `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\TinyASRDesktop` |

### 1.2 `HotkeyBinding`

| Поле | Тип | Описание |
|---|---|---|
| `modifiers` | `Vec<ModifierKey>` | Непустой или пустой список: `LCtrl`, `RCtrl`, `LWin`, `RWin`, `LAlt`, `RAlt`, `LShift`, `RShift` |
| `key` | `Option<u32>` | Виртуальный код клавиши Windows (`VK_*`), если комбинация включает немодификаторную клавишу (например, `Space` для `Ctrl+Alt+Space`, `VK_F9` для `F9`) |

**Правило валидации**: либо `modifiers.len() >= 1` (в т.ч. `LCtrl + LWin` или `RAlt`), либо `key.is_some()`; `key != Some(VK_ESCAPE)`.

### 1.3 `HistoryStore` (`%AppData%\TinyASR Desktop\history.json`)

Список из не более чем `10` последних элементов `HistoryItem` (отсортированных от новых к старым).

| Поле | Тип | Описание / Ограничения |
|---|---|---|
| `id` | `u64` | Монотонный счётчик или Unix timestamp (мс) |
| `text` | `String` | Непустой финальный распознанный текст (`!text.trim().is_empty()`) |
| `created_at_unix_ms` | `u64` | Время завершения диктовки |
| `language` | `Option<String>` | Последний активный код языка (`ru`, `en`, `uk`) |

**Инвариант**: при добавлении нового элемента длина массива усекается до `<= 10`; запись выполняется атомарно (временный файл + replace), чтобы сбой питания не портил JSON.

---

## 2. Runtime-сущности и конечные автоматы (в памяти)

### 2.1 `DictationState` (конечный автомат сессии диктовки)

```text
Idle
  ├──[HotkeyDown (Hybrid)]──────► RecordingHoldPending { started_at }
  │                                  ├──[Elapsed >= 300ms (held)]──► RecordingPushToTalk
  │                                  ├──[HotkeyUp (< 300ms)]───────► RecordingHandsFree
  │                                  └──[EscDown]──────────────────► Idle (Cancel)
  ├──[HotkeyDown (PushToTalk)]──► RecordingPushToTalk
  ├──[HotkeyDown (Toggle)]──────► RecordingHandsFree
  │
RecordingPushToTalk
  ├──[HotkeyUp]─────────────────► Finalizing
  └──[EscDown]──────────────────► Idle (Cancel)
  │
RecordingHandsFree
  ├──[HotkeyDown (next press)]──► Finalizing
  └──[EscDown]──────────────────► Idle (Cancel)
  │
Finalizing
  └──[AsrFinished + PasteDone]──► Idle
```

**Инварианты**:
- Пока `paused_by_user == true` (пауза из меню трея) или `capturing_new_hotkey == true` (окно настроек записывает новый хоткей), `HotkeyDown` игнорируется перехватчиком диктовки.
- В состоянии `Finalizing` повторные `HotkeyDown` не запускают вторую аудио-сессию до возврата в `Idle`.
- Переход `-> Idle (Cancel)` по `Esc` немедленно останавливает захват аудио, отбрасывает незавершённую сессию `tinyasr`, скрывает мини-панель и не трогает буфер обмена.

### 2.2 `OverlayViewModel` (состояние плавающей мини-панели)

| Поле | Тип | Описание |
|---|---|---|
| `visible` | `bool` | Видимость плашки |
| `phase` | `OverlayPhase` | `Listening` \| `Finalizing` \| `Error(String)` |
| `level_rms` | `f32` | Сглаженный уровень громкости микрофона `0.0..=1.0` для анимации волны |
| `committed_text` | `String` | Зафиксированные предложения из `Event::Commit` |
| `partial_text` | `String` | Текущая открытая часть (`Event::Partial { open, tail }`) |

### 2.3 `ClipboardSnapshot` (снимок буфера обмена до вставки)

| Вариант | Описание |
|---|---|
| `UnicodeText(String)` | Предыдущий текст буфера (`CF_UNICODETEXT`), подлежащий восстановлению |
| `Empty` | Буфер был пуст или не содержал текста (если не текстовый — см. правила ниже) |
| `NonTextPreservedSkip` | Опционально: если до вставки в буфере лежали нетекстовые данные (например, картинка/файл), отметить в контракте — восстанавливается текст при `UnicodeText`, при не-тексте либо предупреждение/сохранение базовых форматов (в v1 — полная поддержка сохранения/восстановления `CF_UNICODETEXT`, а при не-текстовом буфере сохранение стандартного `CF_UNICODETEXT` или пропуск затирания если текст пуст). |
