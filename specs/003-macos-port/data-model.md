# Data Model & Storage Layout (`003-macos-port`)

## 1. Пользовательские файлы (`~/Library/Application Support/TinyASR Desktop/`)

Полностью сохраняется формат файлов из `001` и `002`, меняется только корневой каталог по стандарту macOS:

| Файл | Назначение | Инварианты |
|---|---|---|
| `config.json` | Настройки `UserConfig` | Атомарная запись; на macOS дефолтный `hotkey` = `[LAlt, LWin]` (`Option + Command`) |
| `history.json` | Последние 10 распознанных фраз | Сохраняется при `persist_history = true`; восстановление при старте из `draft.json` |
| `draft.json` | Инкрементальный чекпоинт текущей сессии | Обновляется в `asr::worker`; очищается после записи в `history.json` или по `Esc` |
| `Recordings/dictation-*.wav` | 16 kHz mono PCM WAV резервная копия + `.txt` / `.status.txt` | Инкрементальное обновление заголовка каждые ~1с; открывается в Finder |
| `app.log`, `app.log.old` | Приватный технический журнал (лимит 256 КБ) | Никогда не пишет текст речи, аудио и содержимое буфера обмена |
| `dictor.lock`, `dictor.sock` | Single-instance lock (`flock`) и Unix domain socket для активации настроек | Автоочистка/перезапись сокета при старте первого экземпляра |

## 2. Автозапуск macOS (`~/Library/LaunchAgents/com.tinyasr.dictor.plist`)

При включении `autostart = true` генерируется стандартный `LaunchAgent` plist:
- `Label`: `com.tinyasr.dictor`
- `ProgramArguments`: `[ "<path_to_executable>" ]` (внутри `Dictor.app/Contents/MacOS/dictor`)
- `RunAtLoad`: `true`
- `KeepAlive`: `false`

При отключении `autostart = false` файл удаляется (`NotFound` не считается ошибкой).

## 3. Представление клавиш (`HotkeyBinding`)

Существующая сериализация `ModifierKey` (`Ctrl`, `LCtrl`, `RCtrl`, `Win`, `LWin`, `RWin`, `Alt`, `LAlt`, `RAlt`, `Shift`, `LShift`, `RShift`) и виртуальных кодов `u32` (Win32 VK-пространство) сохраняется в `config.json` для полной совместимости с `HotkeyStateMachine`.

На `#[cfg(target_os = "macos")]`:
- `ModifierKey::label_platform()` (и `display_label()`):
  - `Win` / `LWin` / `RWin` → `"Cmd"` / `"LCmd"` / `"RCmd"` (символ `⌘`)
  - `Alt` / `LAlt` / `RAlt` → `"Option"` / `"LOption"` / `"ROption"` (символ `⌥`)
  - `Ctrl` / `LCtrl` / `RCtrl` → `"Ctrl"` / `"LCtrl"` / `"RCtrl"` (символ `⌃`)
  - `Shift` / `LShift` / `RShift` → `"Shift"` / `"LShift"` / `"RShift"` (символ `⇧`)
- Дефолт (`HotkeyBinding::default()`): `modifiers: [LAlt, LWin]`, `key: None` → отображается как `"Option + Command (⌥ + ⌘)"`.

## 4. Снимок буфера обмена (`ClipboardSnapshot` на macOS)

- `Empty` (если `pasteboardItems` пуст до вставки)
- `Items(Vec<SavedPasteboardItem>)`, где каждый `SavedPasteboardItem` содержит `Vec<(String, Vec<u8>)>` (UTI type identifier + сырые байты `NSData`).
