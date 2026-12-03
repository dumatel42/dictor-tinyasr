use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage::{history::HistoryStore, paths};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSession {
    pub session_id: u64,
    pub committed_text: String,
    pub language: Option<String>,
    pub updated_at_unix_ms: u64,
}

impl DraftSession {
    pub fn new(session_id: u64, committed_text: String, language: Option<String>) -> Self {
        Self {
            session_id,
            committed_text,
            language,
            updated_at_unix_ms: paths::unix_time_ms(),
        }
    }
}

pub struct DraftStore {
    path: PathBuf,
}

impl DraftStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn save(&self, draft: &DraftSession) -> io::Result<()> {
        if draft.committed_text.trim().is_empty() {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(draft)?;
        paths::atomic_write(&self.path, &json)
    }

    pub fn load(&self) -> io::Result<Option<DraftSession>> {
        match fs::read(&self.path) {
            Ok(raw) if raw.iter().all(u8::is_ascii_whitespace) => Ok(None),
            Ok(raw) => serde_json::from_slice(&raw).map(Some).map_err(Into::into),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_file(&self.path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn recover_into_history(
        &self,
        history: &mut HistoryStore,
        history_path: &Path,
    ) -> io::Result<bool> {
        let Some(draft) = self.load()? else {
            self.clear()?;
            return Ok(false);
        };
        if draft.committed_text.trim().is_empty() {
            self.clear()?;
            return Ok(false);
        }

        // The session id keeps recovery idempotent if the app stops between save and clear.
        let mut recovered = history.clone();
        let inserted = recovered.push_session(
            draft.session_id,
            &draft.committed_text,
            draft.language,
            draft.updated_at_unix_ms,
        );
        recovered.save_to(history_path)?;
        *history = recovered;
        self.clear()?;
        Ok(inserted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("tinyasr_draft_{tag}_{nanos}"))
    }

    #[test]
    fn recovers_latest_committed_text_and_clears_draft_after_saving() {
        let dir = temp_dir("recover");
        let store = DraftStore::new(dir.join("draft.json"));
        let history_path = dir.join("history.json");
        store
            .save(&DraftSession::new(7, "Черновик.".into(), None))
            .unwrap();
        let draft = DraftSession::new(7, "Длинная диктовка.".into(), Some("ru".into()));
        store.save(&draft).unwrap();
        assert_eq!(store.load().unwrap(), Some(draft.clone()));

        let mut history = HistoryStore::default();
        assert!(
            store
                .recover_into_history(&mut history, &history_path)
                .unwrap()
        );
        let persisted = HistoryStore::load_from(&history_path);
        assert_eq!(persisted, history);
        assert_eq!(persisted.items[0].text, draft.committed_text);
        assert_eq!(persisted.items[0].language, draft.language);
        assert_eq!(
            persisted.items[0].created_at_unix_ms,
            draft.updated_at_unix_ms
        );
        assert_eq!(store.load().unwrap(), None);

        // Simulate a crash after a final entry was written but before its draft was removed.
        store
            .save(&DraftSession::new(7, "Более ранний текст.".into(), None))
            .unwrap();
        assert!(
            !store
                .recover_into_history(&mut history, &history_path)
                .unwrap()
        );
        assert_eq!(HistoryStore::load_from(&history_path), persisted);
        assert_eq!(store.load().unwrap(), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn keeps_draft_when_history_write_fails_and_recovers_on_retry() {
        let dir = temp_dir("retry");
        let store = DraftStore::new(dir.join("draft.json"));
        let blocked_history = dir.join("blocked");
        fs::create_dir_all(&blocked_history).unwrap();
        let draft = DraftSession::new(4, "Незавершённая фраза.".into(), None);
        store.save(&draft).unwrap();

        let mut history = HistoryStore::default();
        assert!(
            store
                .recover_into_history(&mut history, &blocked_history)
                .is_err()
        );
        assert_eq!(store.load().unwrap(), Some(draft));
        assert!(history.items.is_empty());
        assert!(
            store
                .recover_into_history(&mut history, &dir.join("history.json"))
                .unwrap()
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn clears_whitespace_draft_without_a_history_entry() {
        let dir = temp_dir("empty");
        let store = DraftStore::new(dir.join("draft.json"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &store.path,
            serde_json::to_vec(&DraftSession::new(1, "   ".into(), None)).unwrap(),
        )
        .unwrap();

        let history_path = dir.join("history.json");
        let mut history = HistoryStore::default();
        assert!(
            !store
                .recover_into_history(&mut history, &history_path)
                .unwrap()
        );
        assert!(!history_path.exists());
        assert_eq!(store.load().unwrap(), None);
        fs::write(&store.path, b"\n").unwrap();
        assert!(
            !store
                .recover_into_history(&mut history, &history_path)
                .unwrap()
        );
        assert!(!store.path.exists());
        let _ = fs::remove_dir_all(dir);
    }
}
