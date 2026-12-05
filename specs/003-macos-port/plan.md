# Implementation Plan: Кросс-платформенный порт Диктора для macOS (`003-macos-port`)

**Branch**: `003-macos-port` | **Date**: 2026-12-05 | **Spec**: [spec.md](spec.md)

## Summary

Перенести десктопное приложение **Диктор (`tinyasr-desktop`)** на macOS Apple Silicon (`aarch64-apple-darwin`) с сохранением всей Windows-ветки под `#[cfg(target_os = "windows")]` и полным функциональным паритетом на нативном стеке Rust + AppKit (`objc2`): иконка в строке меню с гибридным отображением в Dock, неактивный `NSPanel`-оверлей, глобальный `CGEventTap` (`Option + Command` по умолчанию + онбординг Accessibility), многоформатный снапшот/восстановление `NSPasteboard` + `Cmd+V`, CoreAudio (`cpal`), `Symponia` импорт аудио, хранение данных в `~/Library/Application Support/TinyASR Desktop/`, автозапуск `LaunchAgent` и упаковка в `/Applications/Dictor.app`.

## Technical Context

**Language/Version**: Rust `edition = "2024"`, `rustc 1.100.1` (`aarch64-apple-darwin`).
**Primary Dependencies**:
- Общие: `tinyasr`, `cpal = "0.18.2"`, `flate2`, `serde`, `serde_json`, `crossbeam-channel`, `symphonia`, `symphonia-opus`.
- Windows (`#[cfg(target_os = "windows")]`): `windows = "0.61"`, `embed-resource = "3"`.
- macOS (`#[cfg(target_os = "macos")]`): `objc2 = "0.6"`, `objc2-foundation = "0.3"`, `objc2-app-kit = "0.3"`, `objc2-core-foundation = "0.3"`, `objc2-core-graphics = "0.3"`, `block2 = "0.6"`, `dispatch2 = "0.3"`, `libc = "0.2"`.
**Storage**: `~/Library/Application Support/TinyASR Desktop/` (`config.json`, `history.json`, `draft.json`, `app.log`, `Recordings/`, `dictor.lock`, `dictor.sock`) и `~/Library/LaunchAgents/com.tinyasr.dictor.plist`.
**Testing**: `cargo clippy --no-deps --all-targets -- -D warnings`, `cargo test`, `cargo test --release`, `tests/asr_smoke.rs`, `otool -L`, `codesign --verify`.
**Target Platform**: macOS (Apple M1 / Apple Silicon `aarch64-apple-darwin`), без поломки Windows `x86_64-pc-windows-msvc`.
**Project Type**: Native desktop application (`Dictor.app` bundle).
**Constraints**: Только системные фреймворки Apple (`otool -L`), `100%` офлайн, неактивный оверлей без перехвата фокуса, нулевая потеря речи при сбоях.

## Constitution Check

| Принцип | Статус | Обоснование |
|---|---|---|
| I. Автономный бандл без внешних зависимостей | PASS | Используются только Rust-крейты (`objc2` и общие) + системные фреймворки macOS; модель вшита в бинарник. |
| II. 100% локальная приватность | PASS | Никаких сетевых вызовов/LLM/телеметрии; лог `app.log` не пишет текст речи и аудио. |
| III. Неинтрузивный UX | PASS | `NSPanel` `NonactivatingPanel`, `⌥ + ⌘`, вставка по `kVK_ANSI_V` независимо от раскладки с `TransientType` и восстановлением буфера. |
| IV. Переносимость и чистота рабочей папки | PASS | Все данные в `~/Library/Application Support/TinyASR Desktop/`, внутри `.app` ничего не пишется. |
| V. Границы и фактологическая верификация | PASS | Покрытие юнит-тестами, `clippy`, `cargo test --release`, проверка `otool -L` и сборки `Dictor.app`. |

## Project Structure

### Documentation (`specs/003-macos-port/`)

```text
specs/003-macos-port/
├── spec.md
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── tasks.md
├── checklists/requirements.md
└── contracts/platform-interfaces.md
```

### Source Code (repository root)

```text
Cargo.toml                                  # Target-gated [windows] & [macos] deps
build.rs                                    # embed-resource/manifest только при target_os = windows
assets/macos/
├── Info.plist                              # Bundle metadata, LSUIElement=true, NSMicrophoneUsageDescription
└── Dictor.icns                             # Сгенерировано из assets/dictor.ico через sips/iconutil
scripts/build-macos-app.sh                  # Сборка release -> dist/Dictor.app -> codesign -> /Applications/Dictor.app
src/
├── main.rs                                 # Platform entrypoint (#[cfg(windows)] / #[cfg(macos)])
├── lib.rs
├── app/
│   ├── coordinator.rs                      # Кросс-платформенный AppCoordinator + #[cfg] UI-мосты и WakeHandle
│   └── single_instance.rs                  # Windows mutex / macOS flock + Unix domain socket IPC
├── asr/
│   └── engine.rs                           # Affinity mask под #[cfg(windows)]
├── audio/
│   ├── capture.rs                          # MMCSS под #[cfg(windows)], CoreAudio QoS на macOS
│   └── chime.rs                            # PlaySoundW под windows / NSSound(data) под macOS
├── clipboard/
│   └── paste.rs                            # Win32 clipboard / macOS NSPasteboard + CGEventPost(Cmd+V)
├── hotkey/
│   ├── binding.rs                          # Кросс-платформенные VK/ModifierKey + macOS default (LAlt+LWin) и подписи
│   ├── state.rs                            # Без изменений (чистый детерминированный автомат)
│   ├── win32_hook.rs                       # #[cfg(target_os = "windows")]
│   └── macos_tap.rs                        # [NEW] #[cfg(target_os = "macos")] CGEventTap + AXIsProcessTrusted
├── storage/
│   ├── paths.rs                            # %APPDATA% на Windows / ~/Library/Application Support на macOS
│   └── autostart.rs                        # HKCU Run на Windows / LaunchAgents plist на macOS
└── ui/
    ├── mod.rs                              # #[cfg] модули окон + WM_APP под windows
    ├── icon.rs                             # RGBA-рендерер статус-иконки (общий пиксел-буфер + HICON/NSImage)
    ├── tray.rs                             # #[cfg(windows)] (или общий trait + macos/windows)
    ├── overlay.rs                          # #[cfg(windows)]
    ├── settings.rs                         # #[cfg(windows)]
    ├── import.rs                           # #[cfg(windows)]
    └── macos/                              # [NEW] #[cfg(target_os = "macos")]
        ├── mod.rs                          # Main loop (NSApp), dispatch wake, sync_dock_visibility
        ├── tray.rs                         # NSStatusItem + NSMenu + история + меню
        ├── overlay.rs                      # NSPanel (NonactivatingPanel) + custom NSView waveform/text
        ├── settings.rs                     # NSWindow настроек + Accessibility баннер + drag-and-drop
        └── import.rs                       # NSWindow импорта + NSOpenPanel/NSSavePanel + NSTextView + drag-and-drop
```

## Complexity Tracking

Отступлений от конституции v1.1.0 нет. Нативный слой `objc2` заменяет прямые вызовы Win32 прямыми вызовами AppKit/CoreGraphics без сторонних GUI-фреймворков и без промежуточного C-ABI слоя.
