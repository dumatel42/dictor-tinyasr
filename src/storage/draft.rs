use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{history::HistoryStore, paths};

#[derive(Serialize, Deserialize)]
pub struct DraftSession {
    session_id: u64,
    committed_text: String,
    language: Option<String>,
    updated_at_unix_ms: u64,
}

impl DraftSession {
    pub fn checkpoint(
        path: &Path,
        id: u64,
        text: &str,
        language: Option<String>,
    ) -> io::Result<()> {
        let draft = Self {
            session_id: id,
            committed_text: text.into(),
            language,
            updated_at_unix_ms: paths::unix_time_ms(),
        };
        paths::atomic_write(path, &serde_json::to_vec(&draft)?)
    }

    pub fn clear(path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn recover(
        path: &Path,
        history: &mut HistoryStore,
        persist: impl FnOnce(&HistoryStore) -> io::Result<()>,
    ) -> io::Result<bool> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let draft: Self = serde_json::from_slice(&bytes)?;
        if draft.committed_text.trim().is_empty() {
            Self::clear(path)?;
            return Ok(false);
        }
        history.push_phrase(&draft.committed_text, draft.language);
        persist(history)?;
        Self::clear(path)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_legacy_draft_until_history_has_been_saved() {
        let dir = std::env::temp_dir().join(format!("tinyasr-draft-{}", std::process::id()));
        let path = dir.join("draft.json");
        let history_path = dir.join("history.json");
        DraftSession::checkpoint(&path, 3, "Сохранённая фраза.", Some("ru".into())).unwrap();
        let mut history = HistoryStore::default();
        assert!(
            DraftSession::recover(&path, &mut history, |_| Err(io::Error::other(
                "disk unavailable"
            )))
            .is_err()
        );
        assert!(path.is_file());
        assert!(
            DraftSession::recover(&path, &mut history, |history| history
                .save_to(&history_path))
            .unwrap()
        );
        assert!(!path.exists());
        assert_eq!(
            HistoryStore::load_from(&history_path).items[0].text,
            "Сохранённая фраза."
        );
        fs::remove_file(history_path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
