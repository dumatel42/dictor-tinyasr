# Диктор (Dictor) — локальная офлайн-диктовка и расшифровка аудио на Rust (`tinyasr`)

[![Rust](https://img.shields.io/badge/Made%20with-Rust-orange.svg)](#)
[![Engine: tinyasr](https://img.shields.io/badge/Model-tinyasr%20(Zipformer2%20en--ru--uk)-blue.svg)](#нейросеть-и-стек)
[![VAD: Silero VAD](https://img.shields.io/badge/VAD-Silero%20VAD-green.svg)](#нейросеть-и-стек)
[![Platform: Windows x64 | macOS](https://img.shields.io/badge/Platform-Windows%20x64%20%7C%20macOS%20Apple%20Silicon-0078D6.svg)](#скачать-и-запустить)
[![Latest Release](https://img.shields.io/github/v/release/sefga/dictor-tinyasr?label=Release&color=2563EB)](https://github.com/sefga/dictor-tinyasr/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/License-GPL--3.0--or--later-brightgreen.svg)](LICENSE)

**Диктор (Dictor)** — десктоп-приложение для **Windows 10/11 x64** и **macOS (Apple Silicon)** на чистом **Rust**, которое превращает речь с микрофона в текст в любом окне (ChatGPT, Obsidian, Codex, Telegram, редакторы, терминалы) по горячей клавише и расшифровывает аудиофайлы **полностью офлайн**, без Python, Electron, FFmpeg, локальных серверов и видеокарты (**0 ГБ VRAM**).

Внутри одного бинарного файла (~37 МиБ: портативный [dictor.exe](dist/dictor.exe) на Windows или нативный бандл `Dictor.app` на macOS) уже встроены веса нейросети **[tinyasr](https://github.com/dkaraush/tinyasr) (`en-ru-uk`, Zipformer2)** со встроенной пунктуацией и заглавными буквами, а также **Silero VAD**.

<p align="center">
  <a href="https://github.com/sefga/dictor-tinyasr/releases/latest/download/dictor.exe"><img src="assets/badges/download-windows.svg" alt="Скачать для Windows — dictor.exe (x64)" height="68" /></a>
  &nbsp;&nbsp;
  <a href="https://github.com/sefga/dictor-tinyasr/releases/latest/download/Dictor-macos-arm64.dmg"><img src="assets/badges/download-macos.svg" alt="Скачать для Mac — Dictor-macos-arm64.dmg (Apple Silicon)" height="68" /></a>
  <br />
  <a href="https://github.com/sefga/dictor-tinyasr/releases/tag/android-v0.1.0-rc.3"><img src="https://img.shields.io/badge/Android-Тестовый_APK-3DDC84?style=for-the-badge&amp;logo=android&amp;logoColor=white" alt="Скачать тестовую версию для Android" height="40" /></a>
  <br />
  <sub>
    Актуальный релиз: <a href="https://github.com/sefga/dictor-tinyasr/releases/latest"><img src="https://img.shields.io/github/v/release/sefga/dictor-tinyasr?display_name=tag&amp;label=latest&amp;color=2563EB" alt="Последний релиз" valign="middle" /></a> ·
    Mac (ZIP-архив): <a href="https://github.com/sefga/dictor-tinyasr/releases/latest/download/Dictor-macos-arm64.zip"><code>Dictor-macos-arm64.zip</code></a> ·
    Windows из репозитория: <a href="dist/dictor.exe"><code>dist/dictor.exe</code></a> ·
    <a href="https://github.com/sefga/dictor-tinyasr/releases/latest/download/SHA256SUMS.txt"><code>SHA256SUMS.txt</code></a>
  </sub>
</p>

Android-версия предоставляется для тестирования. Выберите APK по архитектуре телефона в предварительном релизе. Прямая запись с плавающей кнопки и другие возможности требуют проверки на устройстве. Инструкция по установке и сохранению данных доступна в [android/README.md](android/README.md).

---

## English Summary (for search & global users)

**Dictor** is a **Rust-based** (`100% native Rust + Win32/Direct2D/WASAPI` on Windows and `AppKit/CGEvent/CoreAudio` on macOS), single-binary offline speech-to-text & audio transcription app for **Windows 10/11 x64** and **macOS (Apple Silicon)**, powered by **[tinyasr](https://github.com/dkaraush/tinyasr)** (**Zipformer2 `en-ru-uk`**, 63M params, `int4`) and **Silero VAD**.

- **One-click download**: [Windows x64 (`dictor.exe`)](https://github.com/sefga/dictor-tinyasr/releases/latest/download/dictor.exe) · [macOS Apple Silicon (`Dictor-macos-arm64.dmg`)](https://github.com/sefga/dictor-tinyasr/releases/latest/download/Dictor-macos-arm64.dmg) · [macOS ZIP](https://github.com/sefga/dictor-tinyasr/releases/latest/download/Dictor-macos-arm64.zip) · [All release assets](https://github.com/sefga/dictor-tinyasr/releases/latest) *(on macOS 15+, ad-hoc release builds require either **System Settings → Privacy & Security → Open Anyway** or `xattr -dr com.apple.quarantine /Applications/Dictor.app` on first launch — see `Как открыть на Mac.txt` inside the `.dmg`)*
- **Zero dependencies**: single portable ~37 MiB `dictor.exe` on Windows (static CRT `+crt-static`, no `VCRUNTIME140.dll`) and self-contained `Dictor.app` on macOS (system frameworks only; no Python, no Electron, no GPU/CUDA required).
- **Built for weak / low-end CPUs**: reserves at least 1 CPU core for OS/audio (`threads = (cores - 1).clamp(1, 4)`), automatically enables `low_cpu` mode on `<= 4` logical cores while preserving full `beam = 4` finalization, defaults to `Auto (RU + EN)` for lower decoder load, and uses high-priority audio capture (`MMCSS "Audio"` on Windows, lock-free packet pooling across platforms) to survive `Xrun` bursts without losing speech.
- **Data-safe & offline**: incremental WAV checkpointing + crash recovery, 15-minute hands-free cap, multi-format clipboard snapshot/restore (preserves screenshots/files/HTML/RTF), and pure-Rust offline file transcription via `Symphonia` (`MP3`, `Opus`, `M4A`, `WAV`, `FLAC`, `AAC`, `OGG`, `AIFF`, `CAF`, `MP4`, `WebM`, `MKV`).
- **License**: **GNU GPL v3.0 or later** (`GPL-3.0-or-later`).

---

## Скачать и запустить

- **Windows 10/11 x64 (в 1 клик):** [`dictor.exe` (GitHub Releases)](https://github.com/sefga/dictor-tinyasr/releases/latest/download/dictor.exe) · зеркало в репозитории: [`dist/dictor.exe`](dist/dictor.exe)
- **macOS Apple Silicon (в 1 клик):** [`Dictor-macos-arm64.dmg`](https://github.com/sefga/dictor-tinyasr/releases/latest/download/Dictor-macos-arm64.dmg) или [`Dictor-macos-arm64.zip`](https://github.com/sefga/dictor-tinyasr/releases/latest/download/Dictor-macos-arm64.zip) *(`Dictor.app`; также собирается одной командой из исходников — см. [Локальная сборка из исходников](#локальная-сборка-из-исходников))*
- **Все файлы последнего релиза и контрольные суммы:** [GitHub Releases (`latest`)](https://github.com/sefga/dictor-tinyasr/releases/latest) · [`SHA256SUMS.txt`](https://github.com/sefga/dictor-tinyasr/releases/latest/download/SHA256SUMS.txt) *(включает `LICENSE`, `NOTICE`, `THIRD_PARTY_LICENSES.md` и исходный код)*

**Запуск после скачивания:**
- **Windows:** установка не требуется — скачайте `dictor.exe` и запустите (данные и настройки хранятся в `%APPDATA%\TinyASR Desktop`).
- **macOS:** откройте `.dmg` и перетащите `Dictor.app` в папку **Программы** (`/Applications`). Релизный бандл распространяется бесплатно с `ad-hoc` подписью без платной нотаризации Apple, поэтому при скачивании через браузер Gatekeeper в первый раз блокирует запуск *(в macOS 15 Sequoia и новее прежний обход «ПКМ → Открыть» убран)*. Откройте приложение одним из двух способов (памятка также лежит прямо внутри `.dmg` в файле `Как открыть на Mac.txt`):
  1. **Через Системные настройки (без Терминала):** попробуйте открыть `Dictor.app` из «Программ» → нажмите **«Готово» / «ОК»** → перейдите в **Системные настройки → Конфиденциальность и безопасность** → пролистайте вниз и нажмите **«Всё равно открыть»**.
  2. **Через Терминал (1 команда):** откройте **Терминал** и снимите карантинную метку браузера:
     ```bash
     xattr -dr com.apple.quarantine /Applications/Dictor.app
     ```
  После запуска выдайте права **«Микрофон»** и **«Универсальный доступ»** (*Accessibility*). Данные хранятся в `~/Library/Application Support/TinyASR Desktop`.

Настроек и баз рядом с бинарником не создаётся. В каталоге данных приложения хранятся пользовательские настройки, история последних 10 фраз, резервные WAV-записи и технический лог (строго без текста речи).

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
  - Параллельная запись речи в 16 кГц WAV (`Recordings/` в каталоге данных приложения) с периодическими контрольными точками заголовка — при сбое или обрыве микрофона запись можно дораспознать через пункт меню *«Распознать последнюю незавершённую запись»* (файлы записей хранятся 7 дней и затем автоматически удаляются);
  - Восстановление незавершённого `draft.json` при старте;
  - Компактный ротируемый лог технических событий `app.log` (строго без записи распознанного текста и аудио).
- **Распознавание аудиофайлов офлайн (параллельно с диктовкой):** откройте *«Распознать аудио…»* в настройках или *«Распознать аудиофайл…»* в трее, перетащите файл в окно (или выберите в проводнике). Поддерживаются **MP3, Opus, M4A (AAC-LC и ALAC), WAV, FLAC, AAC, Ogg Vorbis, AIFF, CAF**, а также совместимые аудиодорожки **MP4, WebM и MKV**. *(Форматы AMR, WMA и проприетарные форматы диктофонов не поддерживаются.)* Расшифровка файла идёт в отдельном фоновом ASR-потоке (`tinyasr-import` с пониженным приоритетом CPU) поверх общей модели `Arc<Models>` и **не блокирует живую диктовку** (`tinyasr-dictation`) — как на Windows, так и на macOS можно одновременно расшифровывать длинный файл и диктовать текст горячей клавишей. Исходный файл открывается только на чтение; результат можно скопировать или сохранить в UTF-8 `.txt`.
- **Обновление в один клик (без установщика):** тихая read-only проверка стабильных релизов на GitHub раз в 24 часа (отключается в Настройках, без телеметрии), сверка `SHA256SUMS.txt`, ожидание окончания активной диктовки/импорта и атомарная замена `dictor.exe` или `Dictor.app` с сохранением имени файла, настроек и резервным `.bak`-откатом.

---

## Локальная сборка из исходников

В репозитории уже присутствуют исходники `vendor/tinyasr` и сжатые веса моделей в `assets/models/`. Платформенные части разделены через `#[cfg(target_os = ...)]` — при сборке под Windows код macOS не компилируется, и наоборот:

| Слой | Общее ядро | Windows (`x64`) | macOS (`Apple Silicon`) |
| :--- | :--- | :--- | :--- |
| **Интерфейс (UI)** | `src/ui/icon.rs`, `src/ui/mod.rs` | `src/ui/windows/` | `src/ui/macos/` |
| **Горячие клавиши** | `src/hotkey/state.rs`, `binding.rs` | `src/hotkey/win32_hook.rs` | `src/hotkey/macos_tap.rs` |
| **Системные адаптеры** | `src/asr/`, `src/audio/`, `src/storage/`, `src/app/` | Win32-ветки в `clipboard/paste.rs`, `single_instance.rs`, `autostart.rs` | AppKit/CGEvent-ветки в `clipboard/paste.rs`, `single_instance.rs`, `autostart.rs` |
| **Ресурсы и сборка** | `Cargo.toml`, `build.rs` | `assets/dictor.*`, `assets/app.manifest`, `.cargo/config.toml` | `assets/macos/`, `scripts/build-macos-app.sh` |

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
bash scripts/build-macos-app.sh --package # + упакует .zip и .dmg в dist/
```

При первом запуске на macOS откроется окно настроек с подсказкой для выдачи прав **Специальные возможности** (*Accessibility* — для глобального `CGEventTap` и автовставки `Cmd+V`), а при первой записи система запросит доступ к **Микрофону**. В фоне приложение работает из строки меню (`Menu Bar`), а при открытии «Настроек» или «Распознавания аудио» отображается и в Dock / `Cmd+Tab`.

#### Постоянная подпись релизов `.app` (чтобы при автообновлении не сбрасывались права macOS)

Без платного Apple Developer ID релизы в CI собираются с `ad-hoc` подписью (`-`), из-за чего при каждом обновлении меняется `CDHash` бинарника и macOS сбрасывает разрешение *Accessibility* (`tccutil reset` в апдейтере). Чтобы на вашем Mac (или при публикации с Apple Developer ID) подпись и права сохранялись между обновлениями:

1. Откройте **«Связка ключей» (Keychain Access)** на Mac -> меню **Связка ключей -> Ассистент сертификации -> Создать сертификат…** (`Имя`: например, `Dictor Local Signing`, `Тип`: *Подпись кода* / *Code Signing*) и выставите доверие **«Всегда доверять»** для подписи кода. Либо используйте сертификат `Developer ID Application`.
2. Экспортируйте сертификат вместе с закрытым ключом в файл `cert.p12` с паролем и закодируйте в base64: `base64 -i cert.p12 | pbcopy`.
3. В настройках репозитория на GitHub (**Settings -> Secrets and variables -> Actions**) добавьте секреты:
   - `MACOS_CERT_P12` — содержимое `cert.p12` в base64;
   - `MACOS_CERT_PASSWORD` — пароль от `.p12`;
   - `MACOS_SIGN_IDENTITY` *(необязательно)* — точное имя или SHA-1 сертификата (по умолчанию берётся первый сертификат из импортированного `.p12`).

Если `MACOS_CERT_P12` не задан (например, в форках или PR), workflow продолжает собирать `Dictor.app` с `ad-hoc` подписью.

Дополнительная проектная документация: [Импорт аудио](specs/dictor-next.md) · [Спецификация диктовки](specs/001-tinyasr-desktop/spec.md) · [Устойчивость и слабые ПК](specs/002-resilience-and-weak-cpu/spec.md) · [Порт для macOS](specs/003-macos-port/spec.md) · [Параллельный импорт файлов](specs/004-concurrent-file-import/spec.md) · [Безопасное обновление и Accessibility на macOS](specs/005-safe-update-and-accessibility/spec.md) · [Обновление в один клик](specs/006-one-click-updater/spec.md) · [Единый современный UI](specs/007-modern-minimal-ui/spec.md) · [Паритет UI на macOS](specs/008-macos-ui-parity/spec.md).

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
