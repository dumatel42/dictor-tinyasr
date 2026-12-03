use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, select_biased, unbounded};
use tinyasr::{Event, Options, Session, Word};

use crate::asr::engine::AsrEngine;
use crate::asr::formatting::{append_words, compose_with_prefix};
use crate::storage::config::LanguageMode;

pub enum AsrCommand {
    StartSession {
        session_id: u64,
        language_mode: LanguageMode,
        cancel_flag: Arc<AtomicBool>,
        audio: Receiver<Vec<f32>>,
    },
    FinishSession {
        session_id: u64,
    },
    CancelSession {
        session_id: u64,
    },
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum AsrUiEvent {
    Partial {
        session_id: u64,
        text: String,
    },
    CommittedProgress {
        session_id: u64,
        committed_text: String,
        language: Option<String>,
    },
    Completed {
        session_id: u64,
        text: String,
        language: Option<String>,
    },
    Cancelled {
        session_id: u64,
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
    audio: Option<Receiver<Vec<f32>>>,
    committed_prefix: String,
    committed_has_any: bool,
    open: Vec<Word>,
    tail: Vec<Word>,
    last_lang: Option<String>,
    cancel_flag: Arc<AtomicBool>,
}

impl<'m> ActiveSession<'m> {
    fn apply_events(&mut self, events: Vec<Event>, emit: &dyn Fn(AsrUiEvent)) -> bool {
        let previous_prefix_len = self.committed_prefix.len();
        let mut changed = false;
        for ev in events {
            match ev {
                Event::Commit(words) => {
                    append_words(
                        &mut self.committed_prefix,
                        &mut self.committed_has_any,
                        &words,
                    );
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
        if self.committed_prefix.len() > previous_prefix_len
            && !self.committed_prefix.trim().is_empty()
        {
            emit(AsrUiEvent::CommittedProgress {
                session_id: self.id,
                committed_text: self.committed_prefix.clone(),
                language: self.last_lang.clone(),
            });
        }
        changed
    }

    fn push_samples(&mut self, samples: &[f32], emit: &dyn Fn(AsrUiEvent)) {
        let events = self.session.push(samples);
        if self.apply_events(events, emit) {
            emit(AsrUiEvent::Partial {
                session_id: self.id,
                text: compose_with_prefix(
                    &self.committed_prefix,
                    self.committed_has_any,
                    &self.open,
                    &self.tail,
                ),
            });
        }
    }
}

fn run_worker_loop(
    engine: AsrEngine,
    rx: Receiver<AsrCommand>,
    emit: Box<dyn Fn(AsrUiEvent) + Send + Sync>,
) {
    let models = engine.models().clone();
    let cpu_profile = engine.cpu_profile();
    let mut active: Option<ActiveSession<'_>> = None;

    loop {
        let command = if let Some(cur) = active.as_mut()
            && let Some(audio) = &cur.audio
        {
            select_biased! {
                recv(rx) -> cmd => cmd,
                recv(audio) -> samples => {
                    match samples {
                        Ok(samples) if !cur.cancel_flag.load(Ordering::Acquire) => {
                            cur.push_samples(&samples, &*emit);
                        }
                        Ok(_) => {},
                        Err(_) => cur.audio = None,
                    }
                    continue;
                }
            }
        } else {
            rx.recv()
        };
        let Ok(cmd) = command else { break };
        match cmd {
            AsrCommand::StartSession {
                session_id,
                language_mode,
                cancel_flag,
                audio,
            } => {
                if cancel_flag.load(Ordering::Acquire) {
                    emit(AsrUiEvent::Cancelled { session_id });
                    continue;
                }
                let t0 = Instant::now();
                let opts = Options {
                    start_lang: language_mode.start_lang().to_string(),
                    clock: Some(Box::new(move || t0.elapsed().as_secs_f64())),
                    decode_rtf: 0.1,
                    beam: tinyasr::DEFAULT_BEAM,
                    low_cpu: cpu_profile.low_cpu,
                };
                let session = Session::new(&models, language_mode.tinyasr_langs(), opts);
                active = Some(ActiveSession {
                    id: session_id,
                    session,
                    audio: Some(audio),
                    committed_prefix: String::new(),
                    committed_has_any: false,
                    open: Vec::new(),
                    tail: Vec::new(),
                    last_lang: Some(language_mode.start_lang().to_string()),
                    cancel_flag,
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
                // Capture has stopped. Drain everything the preprocessor accepted before finish().
                if let Some(audio) = cur.audio.take() {
                    for samples in audio {
                        if cur.cancel_flag.load(Ordering::Acquire) {
                            break;
                        }
                        cur.push_samples(&samples, &*emit);
                    }
                }
                if cur.cancel_flag.load(Ordering::Acquire) {
                    emit(AsrUiEvent::Cancelled { session_id });
                    continue;
                }
                let events = cur.session.finish();
                cur.apply_events(events, &*emit);
                let lang = cur
                    .last_lang
                    .or_else(|| Some(cur.session.lang().to_string()));
                emit(AsrUiEvent::Completed {
                    session_id,
                    text: cur.committed_prefix,
                    language: lang,
                });
            }
            AsrCommand::CancelSession { session_id } => {
                if let Some(cur) = &active
                    && cur.id == session_id
                {
                    active = None;
                    emit(AsrUiEvent::Cancelled { session_id });
                }
            }
            AsrCommand::Shutdown => {
                break;
            }
        }
    }
}
