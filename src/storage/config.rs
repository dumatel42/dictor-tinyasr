use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hotkey::binding::{HotkeyBinding, TriggerMode};
use crate::storage::paths;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LanguageMode {
    Auto,
    Ru,
    En,
    Uk,
    AutoAll,
}

impl LanguageMode {
    /// Коды языков, передаваемые в `tinyasr::Session::new`.
    /// `Auto` использует `ru + en`; `AutoAll` включает все три языка модели.
    pub fn tinyasr_langs(self) -> &'static [&'static str] {
        match self {
            LanguageMode::Auto => &["ru", "en"],
            LanguageMode::Ru => &["ru"],
            LanguageMode::En => &["en"],
            LanguageMode::Uk => &["uk"],
            LanguageMode::AutoAll => &["ru", "en", "uk"],
        }
    }

    pub fn start_lang(self) -> &'static str {
        match self {
            LanguageMode::Auto | LanguageMode::AutoAll | LanguageMode::Ru => "ru",
            LanguageMode::En => "en",
            LanguageMode::Uk => "uk",
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            LanguageMode::Auto => "Авто (RU + EN)",
            LanguageMode::Ru => "Русский (RU)",
            LanguageMode::En => "English (EN)",
            LanguageMode::Uk => "Українська (UK)",
            LanguageMode::AutoAll => "Авто (RU + EN + UK)",
        }
    }

    pub fn all() -> [LanguageMode; 5] {
        [
            LanguageMode::Auto,
            LanguageMode::Ru,
            LanguageMode::En,
            LanguageMode::Uk,
            LanguageMode::AutoAll,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserConfig {
    pub version: u32,
    pub first_run_completed: bool,
    pub hotkey: HotkeyBinding,
    pub trigger_mode: TriggerMode,
    pub hold_threshold_ms: u32,
    pub input_device_id: Option<String>,
    pub language_mode: LanguageMode,
    pub show_live_text: bool,
    pub sound_cues: bool,
    pub autostart: bool,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            version: 1,
            first_run_completed: false,
            hotkey: HotkeyBinding::default(),
            trigger_mode: TriggerMode::Hybrid,
            hold_threshold_ms: 300,
            input_device_id: None,
            language_mode: LanguageMode::Auto,
            show_live_text: true,
            sound_cues: true,
            autostart: false,
        }
    }
}

impl UserConfig {
    pub fn sanitized(mut self) -> Self {
        self.version = 1;
        self.hold_threshold_ms = self.hold_threshold_ms.clamp(150, 1000);
        if !self.hotkey.is_valid() {
            self.hotkey = HotkeyBinding::default();
        }
        self
    }

    pub fn load_default_location() -> Self {
        match paths::config_file_path() {
            Ok(path) => Self::load_from(&path),
            Err(_) => Self::default(),
        }
    }

    pub fn save_default_location(&self) -> io::Result<()> {
        let path = paths::config_file_path()?;
        self.save_to(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let sanitized = self.clone().sanitized();
        let json = serde_json::to_vec_pretty(&sanitized)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        paths::atomic_write(path, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("tinyasr_test_{nanos}"))
            .join(name)
    }

    #[test]
    fn defaults_and_sanitization() {
        let cfg = UserConfig {
            hold_threshold_ms: 20,
            hotkey: HotkeyBinding {
                modifiers: vec![],
                key: None,
            },
            ..Default::default()
        };
        let s = cfg.sanitized();
        assert_eq!(s.hold_threshold_ms, 150);
        assert_eq!(s.hotkey, HotkeyBinding::default());
        assert_eq!(s.trigger_mode, TriggerMode::Hybrid);
        assert_eq!(s.language_mode, LanguageMode::Auto);
    }

    #[test]
    fn legacy_auto_keeps_other_settings_and_uses_two_languages() {
        let cfg: UserConfig = serde_json::from_str(
            r#"{"language_mode":"Auto","sound_cues":false,"first_run_completed":true}"#,
        )
        .unwrap();
        assert!(!cfg.sound_cues);
        assert!(cfg.first_run_completed);
        assert_eq!(cfg.language_mode.tinyasr_langs(), &["ru", "en"]);
        assert_eq!(cfg.language_mode.label_ru(), "Авто (RU + EN)");
        assert_eq!(LanguageMode::AutoAll.tinyasr_langs(), &["ru", "en", "uk"]);
        assert_eq!(LanguageMode::AutoAll.label_ru(), "Авто (RU + EN + UK)");
    }

    #[test]
    fn roundtrip_save_and_load() {
        let path = temp_path("config.json");
        let cfg = UserConfig {
            first_run_completed: true,
            language_mode: LanguageMode::Ru,
            sound_cues: false,
            ..Default::default()
        };
        cfg.save_to(&path).expect("save config");

        let loaded = UserConfig::load_from(&path);
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
