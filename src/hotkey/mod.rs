pub mod binding;
#[cfg(target_os = "macos")]
pub mod macos_tap;
pub mod state;
#[cfg(target_os = "windows")]
pub mod win32_hook;

#[cfg(target_os = "macos")]
pub use macos_tap::MacosEventTap as PlatformKeyboardHook;
#[cfg(target_os = "windows")]
pub use win32_hook::Win32KeyboardHook as PlatformKeyboardHook;
