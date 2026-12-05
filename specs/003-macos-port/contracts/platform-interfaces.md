# Platform Interface Contracts (`003-macos-port`)

## 1. Абстракция платформенного слоя (без нарушения Windows-ветки)

| Подсистема | Общий контракт | Windows (`#[cfg(target_os = "windows")]`) | macOS (`#[cfg(target_os = "macos")]`) |
|---|---|---|---|
| **Single Instance** | `acquire_or_notify_existing() -> Result<InstanceCheck, String>` | `CreateMutexW` + `PostMessageW(WM_APP_SHOW_SETTINGS)` | `flock` на `dictor.lock` + подключение к `dictor.sock` для сигнала открытия настроек |
| **Keyboard Hook** | `PlatformKeyboardHook::install(...)`, `set_paused`, `set_capture_channel`, `update_config`, `abort_recording`, `hold_finalization`, `mark_finalization_done`, `is_hands_free` | `Win32KeyboardHook` (`WH_KEYBOARD_LL`) | `MacosEventTap` (`CGEventTapCreate` + `CFRunLoop` поток) + проверка `is_accessibility_trusted()` |
| **Wake Signal** | `WakeHandle::post(&self)` (потокобезопасный `Clone + Send + Sync`) | `PostMessageW(hwnd, WM_APP_COORDINATOR_WAKE)` | `dispatch_async_f` / `CFRunLoopSourceSignal` + `CFRunLoopWakeUp` на главный AppKit-поток |
| **Target Window** | `WindowTarget` (`Copy + Eq + Send`) + `foreground_target() -> Option<WindowTarget>` | `HWND` (`GetForegroundWindow`) | `pid_t` (`NSWorkspace.frontmostApplication.processIdentifier`) |
| **Paste & Restore** | `paste_text_and_restore(text, target) -> PasteOutcome`, `copy_text_to_clipboard(text)` | `OpenClipboard` + `SendInput(Ctrl+V)` | `NSPasteboard` (snapshot/transient/restore) + `CGEventPost(Cmd+V)` |
| **Menu Bar / Tray** | `TrayController` (`set_state(IconState, hotkey)`, события `TrayAction`) | `Shell_NotifyIconW` + `TrackPopupMenu` | `NSStatusItem` + `NSMenu` с делегатом/таргетами |
| **Overlay** | `OverlayWindow` (`update(OverlayModel)`, `hide()`) | `WS_EX_NOACTIVATE` + Direct2D layered window | `NSPanel` (`NonactivatingPanel`, `hidesOnDeactivate = false`, custom `NSView` drawRect) |
| **Settings Window** | `SettingsWindow` (`show(&UserConfig, accessibility_ok)`, `hide()`, `set_mic_level(f32)`, `set_mic_test_stopped()`, `is_visible() -> bool`) | Win32 controls + `DragAcceptFiles` | `NSWindow` + AppKit controls + `NSDraggingDestination` + баннер Accessibility |
| **Import Window** | `ImportWindow` (`show(LanguageMode)`, `language()`, `set_busy(bool)`, `progress(u32)`, `report(&str)`, `finish(Result<Option<String>, String>)`, `choose()`, `copy()`, `save()`, `is_visible() -> bool`) | Win32 controls + `GetOpenFileNameW` / `GetSaveFileNameW` | `NSWindow` + `NSOpenPanel` / `NSSavePanel` + `NSScrollView`/`NSTextView` + `NSDraggingDestination` |
| **Dock Policy** | `sync_dock_visibility(any_window_visible: bool)` | No-op (управляется стилями Win32 окон) | `NSApp.setActivationPolicy(Regular / Accessory)` |
| **Audio Chime** | `play_start(enabled)`, `play_stop(enabled)` | `PlaySoundW` (`SND_MEMORY`) | `NSSound::initWithData` (асинхронно из встроенного WAV-буфера) |
| **Autostart** | `sync_autostart(enabled: bool) -> io::Result<()>` | `HKCU\...\Run\TinyASRDesktop` | `~/Library/LaunchAgents/com.tinyasr.dictor.plist` |
| **Paths** | `app_data_dir() -> io::Result<PathBuf>` | `%APPDATA%\TinyASR Desktop` | `$HOME/Library/Application Support/TinyASR Desktop` |

## 2. Контракт Accessibility на macOS

1. При старте `MacosEventTap::install` проверяет `AXIsProcessTrusted()`:
   - Если `true` → сразу создаёт и запускает `CGEventTap` в фоновом потоке `CFRunLoop`.
   - Если `false` → переходит в режим ожидания (`PermissionPending`), **не падает**, выставляет флаг `needs_accessibility = true`, чтобы `AppCoordinator::on_startup()` автоматически открыл окно «Настройки» с предупреждением и кнопкой запроса/перехода в настройки доступа.
2. По таймеру (~1 сек при `PermissionPending`) или при нажатии кнопки в Настройках приложение повторно проверяет `AXIsProcessTrusted()`, и как только доступ выдан — автоматически устанавливает `CGEventTap` без перезапуска приложения.
