use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use tinyasr::{Event, Models, Options, Session, Word};

use crate::asr::engine::AsrEngine;
use crate::asr::formatting::{append_words, compose_with_prefix};
use crate::storage::config::LanguageMode;
use crate::storage::draft::DraftSession;
use crate::storage::logger::{LogLevel, log_event};
use crate::storage::recordings::{Recording, RecordingReader};

pub enum AsrCommand {
    TranscribeFile {
        path: PathBuf,
        language: LanguageMode,
        cancel: Arc<AtomicBool>,
    },
    StartSession {
        session_id: u64,
        language_mode: LanguageMode,
        cancel_flag: Arc<AtomicBool>,
        recording: Arc<Recording>,
        draft_path: Option<PathBuf>,
    },
    FinishSession {
        session_id: u64,
    },
    CancelSession {
        session_id: u64,
        draft_path: Option<PathBuf>,
    },
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum AsrUiEvent {
    FileProgress(u32),
    FileFinished(Result<Option<String>, String>),
    Partial {
        session_id: u64,
        text: String,
    },
    Completed {
        session_id: u64,
        text: String,
        language: Option<String>,
    },
    Cancelled {
        session_id: u64,
    },
    Failed {
        session_id: u64,
        error: String,
    },
}

pub struct AsrWorkerHandle {
    tx: Sender<AsrCommand>,
    join: Option<JoinHandle<()>>,
}

impl AsrWorkerHandle {
    pub fn spawn(engine: AsrEngine, event_callback: Box<dyn Fn(AsrUiEvent) + Send + Sync>) -> Self {
        let (tx, rx) = unbounded::<AsrCommand>();
        let join = thread::Builder::new()
            .name("tinyasr-worker".to_string())
            .spawn(move || run_worker_loop(engine, rx, event_callback))
            .expect("spawn tinyasr worker thread");

        Self {
            tx,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: AsrCommand) {
        let _ = self.tx.send(cmd);
    }
}

impl Drop for AsrWorkerHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(AsrCommand::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct ActiveSession<'m> {
    id: u64,
    session: Session<'m>,
    committed: String,
    has_committed: bool,
    draft_path: Option<PathBuf>,
    draft_len: usize,
    next_checkpoint: Instant,
    open: Vec<Word>,
    tail: Vec<Word>,
    last_lang: Option<String>,
    cancel_flag: Arc<AtomicBool>,
    recording: Arc<Recording>,
    reader: RecordingReader,
}

impl<'m> ActiveSession<'m> {
    fn apply_events(&mut self, events: Vec<Event>) -> bool {
        let mut changed = false;
        for ev in events {
            match ev {
                Event::Commit(words) => {
                    append_words(&mut self.committed, &mut self.has_committed, &words);
                    self.open.clear();
                    self.tail.clear();
                    changed = true;
                }
                Event::Partial { open, tail } => {
                    self.open = open;
                    self.tail = tail;
                    changed = true;
                }
                Event::Language(lang) => {
                    self.last_lang = Some(lang);
                }
                Event::Eou { .. } => {}
            }
        }
        changed
    }

    fn current_text(&self) -> String {
        let start = self
            .committed
            .char_indices()
            .rev()
            .nth(360)
            .map_or(0, |(idx, _)| idx);
        compose_with_prefix(
            &self.committed[start..],
            self.has_committed,
            &self.open,
            &self.tail,
        )
    }

    fn checkpoint_draft(&mut self, force: bool) {
        let Some(path) = &self.draft_path else { return };
        let now = Instant::now();
        if self.committed.len() == self.draft_len || (!force && now < self.next_checkpoint) {
            return;
        }
        self.next_checkpoint = now + Duration::from_secs(1);
        if DraftSession::checkpoint(path, self.id, &self.committed, self.last_lang.clone()).is_ok()
        {
            self.draft_len = self.committed.len();
        } else {
            log_event(
                LogLevel::Warn,
                "draft",
                "Could not save the committed transcript checkpoint",
            );
        }
    }

    fn advance_from_disk(&mut self) -> io::Result<Option<bool>> {
        let Some(samples) = self.reader.read(&self.recording)? else {
            return Ok(None);
        };
        let events = self.session.push(&samples);
        Ok(Some(self.apply_events(events)))
    }

    fn report_read_failure(&self, error: io::Error, emit: &dyn Fn(AsrUiEvent)) {
        let mut message = format!("Не удалось прочитать запись: {error}");
        let partial =
            compose_with_prefix(&self.committed, self.has_committed, &self.open, &self.tail);
        if !partial.is_empty() && self.recording.save_partial(&partial).is_ok() {
            message.push_str(". Промежуточный текст сохранён");
        }
        emit(AsrUiEvent::Failed {
            session_id: self.id,
            error: message,
        });
    }
}

pub(super) fn speech_session(
    models: &Models,
    language: LanguageMode,
    low_cpu: bool,
) -> Session<'_> {
    let started = Instant::now();
    Session::new(
        models,
        language.tinyasr_langs(),
        Options {
            start_lang: language.start_lang().to_string(),
            clock: Some(Box::new(move || started.elapsed().as_secs_f64())),
            decode_rtf: 0.1,
            beam: tinyasr::DEFAULT_BEAM,
            low_cpu,
        },
    )
}

fn run_worker_loop(
    engine: AsrEngine,
    rx: Receiver<AsrCommand>,
    emit: Box<dyn Fn(AsrUiEvent) + Send + Sync>,
) {
    let models = engine.models().clone();
    let mut active: Option<ActiveSession<'_>> = None;
    let low_cpu = engine.cpu_profile().low_cpu;

    loop {
        let command = if let Some(cur) = active.as_ref() {
            let wait = if cur.reader.has_samples(&cur.recording) {
                Duration::ZERO
            } else {
                Duration::from_millis(15)
            };
            match rx.recv_timeout(wait) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => None,
            }
        } else {
            let Ok(command) = rx.recv() else { break };
            Some(command)
        };
        let Some(cmd) = command else {
            if let Some(cur) = active.as_mut() {
                if cur.cancel_flag.load(Ordering::Acquire) {
                    cur.checkpoint_draft(true);
                    emit(AsrUiEvent::Cancelled { session_id: cur.id });
                    active = None;
                    continue;
                }
                match cur.advance_from_disk() {
                    Ok(Some(true)) => emit(AsrUiEvent::Partial {
                        session_id: cur.id,
                        text: cur.current_text(),
                    }),
                    Ok(_) => {}
                    Err(error) => {
                        cur.report_read_failure(error, &emit);
                        active = None;
                    }
                }
                if let Some(cur) = active.as_mut() {
                    cur.checkpoint_draft(false);
                }
            }
            continue;
        };
        match cmd {
            AsrCommand::TranscribeFile {
                path,
                language,
                cancel,
            } => {
                if active.is_some() {
                    emit(AsrUiEvent::FileFinished(Err(
                        "Сначала завершите диктовку.".into()
                    )));
                    continue;
                }
                let result = super::file::transcribe(
                    &models,
                    &path,
                    language,
                    low_cpu,
                    &cancel,
                    |progress| {
                        emit(AsrUiEvent::FileProgress(progress));
                    },
                );
                emit(AsrUiEvent::FileFinished(result));
            }
            AsrCommand::StartSession {
                session_id,
                language_mode,
                cancel_flag,
                recording,
                draft_path,
            } => {
                if cancel_flag.load(Ordering::Acquire) {
                    emit(AsrUiEvent::Cancelled { session_id });
                    continue;
                }
                let session = speech_session(&models, language_mode, low_cpu);
                active = Some(ActiveSession {
                    id: session_id,
                    session,
                    committed: String::new(),
                    has_committed: false,
                    draft_path,
                    draft_len: 0,
                    next_checkpoint: Instant::now(),
                    open: Vec::new(),
                    tail: Vec::new(),
                    last_lang: Some(language_mode.start_lang().to_string()),
                    cancel_flag,
                    recording,
                    reader: RecordingReader::default(),
                });
            }
            AsrCommand::FinishSession { session_id } => {
                let Some(mut cur) = active.take() else {
                    continue;
                };
                if cur.id != session_id {
                    active = Some(cur);
                    continue;
                }
                let ready = loop {
                    if cur.cancel_flag.load(Ordering::Acquire) {
                        cur.checkpoint_draft(true);
                        emit(AsrUiEvent::Cancelled { session_id });
                        break false;
                    }
                    match cur.advance_from_disk() {
                        Ok(Some(_)) => cur.checkpoint_draft(false),
                        Ok(None) => break true,
                        Err(error) => {
                            cur.report_read_failure(error, &emit);
                            break false;
                        }
                    }
                };
                if !ready {
                    continue;
                }
                let events = cur.session.finish();
                cur.apply_events(events);
                cur.checkpoint_draft(true);
                let final_text = cur.committed;
                let lang = cur
                    .last_lang
                    .or_else(|| Some(cur.session.lang().to_string()));
                emit(AsrUiEvent::Completed {
                    session_id,
                    text: final_text,
                    language: lang,
                });
            }
            AsrCommand::CancelSession {
                session_id,
                draft_path,
            } => {
                if let Some(cur) = &active
                    && cur.id == session_id
                {
                    active = None;
                    emit(AsrUiEvent::Cancelled { session_id });
                }
                if let Some(path) = draft_path {
                    let _ = DraftSession::clear(&path);
                }
            }
            AsrCommand::Shutdown => {
                break;
            }
        }
    }
}
