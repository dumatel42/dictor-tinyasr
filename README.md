# Диктор (Dictor) — локальная офлайн-диктовка и расшифровка аудио на Rust (`tinyasr`)

[![Rust](https://img.shields.io/badge/Made%20with-Rust-orange.svg)](#)
[![Engine: tinyasr](https://img.shields.io/badge/Model-tinyasr%20(Zipformer2%20en--ru--uk)-blue.svg)](#нейросеть-и-стек)
[![VAD: Silero VAD](https://img.shields.io/badge/VAD-Silero%20VAD-green.svg)](#нейросеть-и-стек)
[![Platform: Windows x64 | macOS](https://img.shields.io/badge/Platform-Windows%20x64%20%7C%20macOS%20Apple%20Silicon-0078D6.svg)](#скачать-и-запустить)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-brightgreen.svg)](LICENSE)

**Диктор (Dictor)** — десктоп-приложение для **Windows 10/11 x64** и **macOS (Apple Silicon)** на чистом **Rust**, которое превращает речь с микрофона в текст в любом окне (ChatGPT, Obsidian, Codex, Telegram, редакторы, терминалы) по горячей клавише и расшифровывает аудиофайлы **полностью офлайн**, без Python, Electron, FFmpeg, локальных серверов и видеокарты (**0 ГБ VRAM**).

Внутри одного бинарного файла (~37 МиБ: портативный [dictor.exe](dist/dictor.exe) на Windows или нативный бандл `Dictor.app` на macOS) уже встроены веса нейросети **[tinyasr](https://github.com/dkaraush/tinyasr) (`en-ru-uk`, Zipformer2)** со встроенной пунктуацией и заглавными буквами, а также **Silero VAD**.

---

## English Summary (for search & global users)

**Dictor** is a **Rust-based** (`100% native Rust + Win32/Direct2D/WASAPI` on Windows and `AppKit/CGEvent/CoreAudio` on macOS), single-binary offline speech-to-text & audio transcription app for **Windows 10/11 x64** and **macOS (Apple Silicon)**, powered by **[tinyasr](https://github.com/dkaraush/tinyasr)** (**Zipformer2 `en-ru-uk`**, 63M params, `int4`) and **Silero VAD**.

- **Zero dependencies**: single portable ~37 MiB `dictor.exe` on Windows (static CRT `+crt-static`, no `VCRUNTIME140.dll`) and self-contained `Dictor.app` on macOS (system frameworks only; no Python, no Electron, no GPU/CUDA required).
- **Built for weak / low-end CPUs**: reserves at least 1 CPU core for OS/audio (`threads = (cores - 1).clamp(1, 4)`), automatically enables `low_cpu` mode on `<= 4` logical cores while preserving full `beam = 4` finalization, defaults to `Auto (RU + EN)` for lower decoder load, and uses high-priority audio capture (`MMCSS "Audio"` on Windows, lock-free packet pooling across platforms) to survive `Xrun` bursts without losing speech.
- **Data-safe & offline**: incremental WAV checkpointing + crash recovery, 15-minute hands-free cap, multi-format clipboard snapshot/restore (preserves screenshots/files/HTML/RTF), and pure-Rust offline file transcription via `Symphonia` (`MP3`, `Opus`, `M4A`, `WAV`, `FLAC`, `AAC`, `OGG`, `AIFF`, `CAF`, `MP4`, `WebM`, `MKV`).
- **License**: **GNU GPL v3.0 or later** (`GPL-3.0-or-later`).

---

## Скачать и запустить

- **Windows — готовый `.exe` в релизах:** [GitHub Releases — скачать `dictor.exe`](https://github.com/sefga/dictor-tinyasr/releases/latest) *(приложены `dictor.exe`, `SHA256SUMS.txt`, `LICENSE`, `NOTICE` и исходный код)*
- **Windows — готовый `.exe` прямо в репозитории:** [`dist/dictor.exe`](dist/dictor.exe)
- **macOS (Apple Silicon):** собирается в нативный бандл `Dictor.app` одной командой из исходников (см. [Локальная сборка из исходников](#локальная-сборка-из-исходников)).

На Windows установка не требуется: скачайте `dictor.exe` и запустите. Настроек и баз рядом с бинарником не создаётся. Все пользовательские настройки, история последних 10 фраз, резервные WAV-записи и технический лог (без текста речи) хранятся в:
- **Windows:** `%APPDATA%\TinyASR Desktop`
- **macOS:** `~/Library/Application Support/TinyASR Desktop`

---

## Нейросеть и стек

| Компонент | Технология / Модель | Детали |
| :--- | :--- | :--- |
| **Язык и UI** | **Rust** + Win32 / Direct2D (Windows) · AppKit via `objc2` (macOS) | Чистый нативный код, без Electron, Node.js, Python и сторонних динамических библиотек |
| **ASR-движок** | **[`tinyasr`](https://github.com/dkaraush/tinyasr)** (`vendor/tinyasr/`, commit `074a3276`) | Чистый Rust, zero dependencies, SIMD-ускорение на CPU, streaming + 2-pass `beam = 4` |
| **Акустическая модель** | **`en-ru-uk`** (`Zipformer2`, 63M параметров, `int4`) | ~31.9 MiB gzip; встроенная пунктуация и заглавные буквы; обучение на YODAS v3 (`CC BY 3.0`) |
| **Детектор речи (VAD)** | **Silero VAD** (`silero_vad.onnx.gz`) | Автоматическое отсечение тишины и определение границ фраз |
| **Аудиозахват** | **WASAPI** (`cpal`) + **MMCSS `"Audio"`** (Windows) · **CoreAudio** (`cpal`) (macOS) | Выделенный поток предобработки 16 кГц и неблокирующий коллбэк |
| **Декодеры файлов** | **Symphonia** + **`symphonia-opus`** | Чистый Rust без внешней установки FFmpeg |

---

## Оптимизация под слабое железо (Weak / Low-End CPU)

1. **Авто-профиль CPU (`AsrCpuProfile`):** потоки декодера рассчитываются как `(logical_cores - 1).clamp(1, 4)` — как минимум одно ядро всегда остаётся свободным для ОС и захвата звука. На процессорах с `<= 4` логическими ядрами автоматически активируется `low_cpu = true` (более редкие пересчёты во время диктовки, но итоговый текст всё равно проходит через полный `beam = 4`).
2. **Без нагрузки на WASAPI-коллбэк:** аудио-коллбэк работает под MMCSS-приоритетом `"Audio"` без аллокаций и ресемплинга, сбрасывая сырые пакеты в фиксированный пул из 512 буферов (`PACKETS = 512`).
3. **Устойчивость к `buffer underrun/overrun` (`Xrun`):** события `ErrorKind::Xrun` не отменяют диктовку и учитываются в диагностике без потери уже сказанных фраз.
4. **Облегчённый режим `Авто (RU + EN)`:** по умолчанию используется 2-язычный профиль (`ru`, `en`) вместо 3-язычного, что снижает нагрузку на декодер.

---

## Возможности и защита данных

- **Гибридная горячая клавиша (`Ctrl + Win` на Windows, `Option + Command` (`⌥ + ⌘`) на macOS по умолчанию):**
  - **Удержание** — Push-to-Talk;
  - **Короткое нажатие** — режим «свободные руки» (с авто-финализацией при достижении 15 минут);
  - **`Esc`** — отмена диктовки;
  - Подавление случайного открытия меню «Пуск» на Windows и перехват глобального сочетания через `CGEventTap` на macOS.
- **Плавающая мини-панель без перехвата фокуса (`WS_EX_NOACTIVATE` / `NSWindowStyleMaskNonactivatingPanel`):** показывает уровень микрофона и живой текст поверх активного приложения.
- **Безопасная вставка (`Ctrl+V` / `Cmd+V`):** независимо от раскладки клавиатуры, с предварительным сохранением и полным восстановлением переносимых форматов буфера обмена (текст, скриншоты/изображения, файлы, HTML/RTF) и маркером `org.nspasteboard.TransientType` на macOS.
- **Защита длинной речи и аварийное восстановление:**
  - Параллельная запись речи в 16 кГц WAV (`Recordings/` в каталоге данных приложения) с периодическими контрольными точками заголовка — при сбое или обрыве микрофона запись можно дораспознать через пункт меню *«Распознать последнюю незавершённую запись»*;
  - Восстановление незавершённого `draft.json` при старте;
  - Компактный ротируемый лог технических событий `app.log` (строго без записи распознанного текста и аудио).
- **Распознавание аудиофайлов офлайн:** откройте *«Распознать аудио…»* в настройках или *«Распознать аудиофайл…»* в трее, перетащите файл в окно (или выберите в проводнике). Поддерживаются **MP3, Opus, M4A (AAC-LC и ALAC), WAV, FLAC, AAC, Ogg Vorbis, AIFF, CAF**, а также совместимые аудиодорожки **MP4, WebM и MKV**. *(Форматы AMR, WMA и проприетарные форматы диктофонов не поддерживаются.)* Исходный файл открывается только на чтение; результат можно скопировать или сохранить в UTF-8 `.txt`.

---

## Локальная сборка из исходников

В репозитории уже присутствуют исходники `vendor/tinyasr` и сжатые веса моделей в `assets/models/`.

### Windows 10/11 x64

Требуются **Rust (MSVC toolchain)** и **Visual Studio Build Tools** с **Windows SDK**. При наличии локального кэша Cargo сборка работает полностью офлайн:

```powershell
cargo check --all-targets --locked --offline
cargo clippy --no-deps --all-targets --locked --offline -- -D warnings
cargo test --release --locked --offline
cargo build --release --locked --offline
```

Результат компиляции: `target\release\dictor.exe` *(при необходимости обновить/скачать веса модели из upstream `tinyasr` отдельно можно через `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\fetch-models.ps1`)*.

### macOS (Apple Silicon)

Требуются **Xcode Command Line Tools** и **Rust (`aarch64-apple-darwin`)**:

```bash
cargo clippy --no-deps --all-targets --locked -- -D warnings
cargo test --release --locked
bash scripts/build-macos-app.sh           # соберёт dist/Dictor.app
bash scripts/build-macos-app.sh --install # + установит в /Applications/Dictor.app
```

При первом запуске на macOS откроется окно настроек с подсказкой для выдачи прав **Специальные возможности** (*Accessibility* — для глобального `CGEventTap` и автовставки `Cmd+V`), а при первой записи система запросит доступ к **Микрофону**. В фоне приложение работает из строки меню (`Menu Bar`), а при открытии «Настроек» или «Распознавания аудио» отображается и в Dock / `Cmd+Tab`.

Дополнительная проектная документация: [Импорт аудио](specs/dictor-next.md) · [Спецификация диктовки](specs/001-tinyasr-desktop/spec.md) · [Устойчивость и слабые ПК](specs/002-resilience-and-weak-cpu/spec.md) · [Порт для macOS](specs/003-macos-port/spec.md).

---

## Лицензирование и сторонние компоненты

Проект **Диктор (`tinyasr-desktop`)** распространяется на условиях **[GNU General Public License v3.0 or later (`GPL-3.0-or-later`)](LICENSE)**, поскольку использует и включает исходный код и веса моделей **[tinyasr](https://github.com/dkaraush/tinyasr)** (`GPL-3.0-or-later`).

При распространении скомпилированных сборок (`dictor.exe` / `Dictor.app`) и исходного кода соблюдены все требования используемых лицензий:

| Компонент | Лицензия | Источник и примечание |
| :--- | :--- | :--- |
| **Dictor (`tinyasr-desktop`)** | `GPL-3.0-or-later` | Полный исходный код в этом репозитории и архивах релизов — [LICENSE](LICENSE), [NOTICE](NOTICE) |
| **tinyasr + веса `en-ru-uk.tzf.gz`** | `GPL-3.0-or-later` | [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) (commit `074a3276`), исходники в [`vendor/tinyasr/`](vendor/tinyasr/LICENSE); модели обучены преимущественно на [ESPnet YODAS v3](https://huggingface.co/datasets/espnet/yodas3) (`CC BY 3.0`) |
| **Silero VAD (`silero_vad.onnx.gz`)** | `MIT` | [snakers4/silero-vad](https://github.com/snakers4/silero-vad), `Copyright (c) 2020-present Silero Team` |
| **Symphonia** и **`symphonia-opus`** | `MPL-2.0` | [pdeljanov/Symphonia](https://github.com/pdeljanov/Symphonia), [symphonia-opus](https://crates.io/crates/symphonia-opus) — согласно MPL-2.0 (раздел 3.3) приведены ссылки на исходный код зафиксированных в `Cargo.lock` версий |
| **`cpal`**, **`windows-rs`**, **`objc2`**, **`crossbeam-channel`** и прочие Rust-крейты | `Apache-2.0`, `MIT`, `BSD-2/3-Clause`, `Unicode-3.0`, `Zlib`, `0BSD`, `Unlicense` | Полный список пакетов из `Cargo.lock`, уведомление `CC BY 3.0` (`matching.go` в `crossbeam-channel`) и полные тексты лицензий собраны в [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md) |

---

## Ключевые слова и хэштеги

`#tinyasr` `#zipformer` `#zipformer2` `#silerovad` `#silero-vad` `#rust` `#rustlang` `#rust-based` `#speechtotext` `#speech-to-text` `#speechrecognition` `#asr` `#offlineasr` `#offline-speech-recognition` `#voice-dictation` `#dictation` `#russian` `#english` `#windows` `#win32` `#macos` `#applesilicon` `#appkit` `#coreaudio` `#lowendpc` `#weak-cpu` `#cpu-inference` `#no-gpu` `#single-binary` `#symphonia` `#dictor`
