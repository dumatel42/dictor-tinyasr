pub mod icon;
#[cfg(target_os = "windows")]
pub mod import;
#[cfg(target_os = "windows")]
pub mod overlay;
#[cfg(target_os = "windows")]
pub mod settings;
#[cfg(target_os = "windows")]
pub mod tray;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "macos")]
pub use macos::import::{ImportAction, ImportWindow};
#[cfg(target_os = "macos")]
pub use macos::overlay::{OverlayModel, OverlayPhase, OverlayWindow};
#[cfg(target_os = "macos")]
pub use macos::settings::{HOTKEY_CAPTURE_RX, SettingsAction, SettingsWindow};
#[cfg(target_os = "macos")]
pub use macos::tray::{TrayAction, TrayController};

#[cfg(target_os = "windows")]
pub use import::{ImportAction, ImportWindow};
#[cfg(target_os = "windows")]
pub use overlay::{OverlayModel, OverlayPhase, OverlayWindow};
#[cfg(target_os = "windows")]
pub use settings::{HOTKEY_CAPTURE_RX, SettingsAction, SettingsWindow};
#[cfg(target_os = "windows")]
pub use tray::{TrayAction, TrayController};

/// Пользовательские Win32-сообщения приложения (диапазон WM_APP + N).
#[cfg(target_os = "windows")]
pub const WM_APP_TRAY_CALLBACK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;
#[cfg(target_os = "windows")]
pub const WM_APP_COORDINATOR_WAKE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;
#[cfg(target_os = "windows")]
pub const WM_APP_SHOW_SETTINGS: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 3;
#[cfg(target_os = "windows")]
pub const WM_APP_TRAY_POSTED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 4;
#[cfg(target_os = "windows")]
pub const WM_APP_SHOW_SETTINGS_POSTED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 5;
