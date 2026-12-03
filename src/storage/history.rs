use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::storage::paths;

pub const MAX_HISTORY_ITEMS: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryItem {
    pub id: u64,
    pub text: String,
    pub created_at_unix_ms: u64,
    pub language: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStore {
    pub items: Vec<HistoryItem>,
}

impl HistoryStore {
    pub fn load_default_location() -> Self {
        match paths::history_file_path() {
            Ok(path) => Self::load_from(&path),
            Err(_) => Self::default(),
        }
    }

    pub fn save_default_location(&self) -> io::Result<()> {
        let path = paths::history_file_path()?;
        self.save_to(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut store = serde_json::from_str::<Self>(&raw).unwrap_or_default();
        store.items.retain(|item| !item.text.trim().is_empty());
        store.items.truncate(MAX_HISTORY_ITEMS);
        store
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        paths::atomic_write(path, &json)
    }

    /// Добавляет непустую фразу в начало списка (хранится максимум 10 записей).
    pub fn push_phrase(&mut self, text: &str, language: Option<String>) -> bool {
        self.push_session(self.next_id(), text, language, paths::unix_time_ms())
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.items
            .iter()
            .map(|i| i.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
            .max(paths::unix_time_ms())
    }

    pub(crate) fn push_session(
        &mut self,
        id: u64,
        text: &str,
        language: Option<String>,
        created_at_unix_ms: u64,
    ) -> bool {
        if text.trim().is_empty() || self.items.iter().any(|item| item.id == id) {
            return false;
        }
        self.items.insert(
            0,
            HistoryItem {
                id,
                text: text.to_string(),
                created_at_unix_ms,
                language,
            },
        );
        self.items.truncate(MAX_HISTORY_ITEMS);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn ignores_empty_and_caps_at_ten() {
        let mut store = HistoryStore::default();
        assert!(!store.push_phrase("   ", None));
        assert!(store.items.is_empty());

        for i in 1..=15 {
            assert!(store.push_phrase(&format!("Фраза {i}"), Some("ru".into())));
        }
        assert_eq!(store.items.len(), MAX_HISTORY_ITEMS);
        assert_eq!(store.items[0].text, "Фраза 15");
        assert_eq!(store.items[9].text, "Фраза 6");
    }

    #[test]
    fn roundtrip_persistence() {
        let dir = std::env::temp_dir().join(format!(
            "tinyasr_hist_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("history.json");

        let mut store = HistoryStore::default();
        store.push_phrase("Привет мир.", Some("ru".into()));
        store.save_to(&path).expect("save history");

        let loaded = HistoryStore::load_from(&path);
        assert_eq!(loaded.items.len(), 1);
        assert_eq!(loaded.items[0].text, "Привет мир.");

        let _ = fs::remove_dir_all(dir);
    }
}
