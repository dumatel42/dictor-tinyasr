use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    IsDialogMessageW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer,
    TranslateMessage, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
};
use windows::core::PCWSTR;

use crate::app::single_instance::CONTROLLER_WINDOW_CLASS;
use crate::asr::engine::AsrEngine;
use crate::asr::worker::{AsrCommand, AsrUiEvent, AsrWorkerHandle};
use crate::audio::capture::{AudioCaptureHandle, AudioEvent};
use crate::audio::chime;
use crate::clipboard::paste::{PasteOutcome, paste_text_and_restore};
use crate::hotkey::state::HotkeyCommand;
use crate::hotkey::win32_hook::Win32KeyboardHook;
use crate::storage::autostart::sync_autostart;
use crate::storage::config::UserConfig;
use crate::storage::draft::{DraftSession, DraftStore};
use crate::storage::history::HistoryStore;
use crate::storage::logger::{LogLevel, log_event};
use crate::storage::paths;
use crate::ui::icon::IconState;
use crate::ui::overlay::{OverlayModel, OverlayPhase, OverlayWindow};
use crate::ui::settings::{HOTKEY_CAPTURE_RX, SettingsAction, SettingsWindow};
use crate::ui::tray::{TrayAction, TrayController};
use crate::ui::{
    WM_APP_COORDINATOR_WAKE, WM_APP_SHOW_SETTINGS, WM_APP_SHOW_SETTINGS_POSTED,
    WM_APP_TRAY_CALLBACK, WM_APP_TRAY_POSTED,
};

const TIMER_UI_TICK_ID: usize = 1;
const HANDS_FREE_LIMIT: Duration = Duration::from_secs(900);
const ASR_AUDIO_QUEUE_CAPACITY: usize = 256;

#[derive(Clone, Copy)]
struct WakeHwnd(isize);

impl WakeHwnd {
    fn from_hwnd(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    fn hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }

    fn post(self) {
        unsafe {
            let _ = PostMessageW(
                Some(self.hwnd()),
                WM_APP_COORDINATOR_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

fn spawn_wake_bridge<T: Send + 'static>(
    name: &str,
    rx: Receiver<T>,
    ev_tx: Sender<InternalEvent>,
    wake: WakeHwnd,
    map: impl Fn(T) -> InternalEvent + Send + 'static,
) -> Result<(), String> {
    thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            while let Ok(item) = rx.recv() {
                let _ = ev_tx.send(map(item));
                wake.post();
            }
        })
        .map(|_| ())
        .map_err(|e| format!("spawn {name}: {e}"))
}

enum InternalEvent {
    Hotkey(HotkeyCommand),
    Audio(u64, AudioEvent),
    MicTest(u64, AudioEvent),
    Asr(AsrUiEvent),
    Settings(SettingsAction),
    PasteFinished {
        session_id: u64,
        outcome: PasteOutcome,
    },
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn run_application(engine: AsrEngine) -> Result<(), String> {
    unsafe {
        let hinst: HMODULE =
            GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
        let class_w = wide_null(CONTROLLER_WINDOW_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(controller_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_w.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        // Обычное невидимое окно (НЕ HWND_MESSAGE!), чтобы FindWindowW от второго экземпляра
        // и Shell_NotifyIconW стабильно находили его.
        let hwnd = CreateWindowExW(
            Default::default(),
            PCWSTR(class_w.as_ptr()),
            PCWSTR(wide_null("TinyASR Desktop Controller").as_ptr()),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW controller failed: {e}"))?;

        let _ = HWND_MESSAGE;
        let _ = SetTimer(Some(hwnd), TIMER_UI_TICK_ID, 33, None);

        let mut app = AppCoordinator::new(hwnd, engine)?;
        app.on_startup();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if app.handle_window_message(&msg) {
                continue;
            }
            // Позволяем стандартную Tab-навигацию внутри окна настроек
            if IsDialogMessageW(app.settings.hwnd(), &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        drop(app);
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

struct AppCoordinator {
    hwnd: HWND,
    config: UserConfig,
    history: HistoryStore,
    draft: Option<DraftStore>,
    paused: bool,

    tray: TrayController,
    overlay: OverlayWindow,
    settings: SettingsWindow,
    _hook: Win32KeyboardHook,

    asr: AsrWorkerHandle,
    active_audio: Option<AudioCaptureHandle>,
    mic_test_audio: Option<AudioCaptureHandle>,
    mic_test_id: u64,

    event_tx: Sender<InternalEvent>,
    event_rx: Receiver<InternalEvent>,

    active_session_id: u64,
    active_cancel_flag: Option<Arc<AtomicBool>>,
    draft_available: bool,
    overlay_model: OverlayModel,
    recording_started_at: Option<Instant>,
    is_finalizing: bool,
    exit_requested: bool,
    error_hide_ticks: u32,
}

impl AppCoordinator {
    fn new(hwnd: HWND, engine: AsrEngine) -> Result<Self, String> {
        let config = UserConfig::load_default_location();
        let history = HistoryStore::load_default_location();
        let draft = paths::draft_file_path().ok().map(DraftStore::new);
        let (event_tx, event_rx) = unbounded::<InternalEvent>();
        let profile = engine.cpu_profile();
        log_event(
            LogLevel::Info,
            "coordinator",
            format_args!(
                "AsrProfile cores={} threads={} low_cpu={}",
                profile.logical_cores, profile.threads, profile.low_cpu,
            ),
        );

        let wake = WakeHwnd::from_hwnd(hwnd);

        // Канал команд от Win32KeyboardHook -> wake controller
        let (hk_tx, hk_rx) = unbounded::<HotkeyCommand>();
        spawn_wake_bridge(
            "hk-bridge",
            hk_rx,
            event_tx.clone(),
            wake,
            InternalEvent::Hotkey,
        )?;

        let hook = Win32KeyboardHook::install(
            config.hotkey.clone(),
            config.trigger_mode,
            config.hold_threshold_ms,
            hk_tx,
        )?;

        let ev_tx_asr = event_tx.clone();
        let asr = AsrWorkerHandle::spawn(
            engine,
            Box::new(move |ev| {
                let _ = ev_tx_asr.send(InternalEvent::Asr(ev));
                wake.post();
            }),
        );

        let (set_tx, set_rx) = unbounded::<SettingsAction>();
        spawn_wake_bridge(
            "settings-bridge",
            set_rx,
            event_tx.clone(),
            wake,
            InternalEvent::Settings,
        )?;

        let mut tray = TrayController::install(hwnd)?;
        tray.set_state(IconState::Idle, &config.hotkey.display_label());

        let overlay = OverlayWindow::create()?;
        let settings = SettingsWindow::create(config.clone(), set_tx)?;

        Ok(Self {
            hwnd,
            overlay_model: OverlayModel {
                show_live_text: config.show_live_text,
                ..Default::default()
            },
            config,
            history,
            draft,
            paused: false,
            tray,
            overlay,
            settings,
            _hook: hook,
            asr,
            active_audio: None,
            mic_test_audio: None,
            mic_test_id: 0,
            event_tx,
            event_rx,
            active_session_id: 0,
            active_cancel_flag: None,
            draft_available: false,
            recording_started_at: None,
            is_finalizing: false,
            exit_requested: false,
            error_hide_ticks: 0,
        })
    }

    fn on_startup(&mut self) {
        self.recover_pending_draft();
        if !self.config.first_run_completed {
            self.settings.show(&self.config);
        }
    }

    fn handle_window_message(&mut self, msg: &MSG) -> bool {
        if msg.hwnd != self.hwnd {
            return false;
        }
        match msg.message {
            WM_APP_COORDINATOR_WAKE => {
                self.drain_events();
                true
            }
            WM_APP_SHOW_SETTINGS | WM_APP_SHOW_SETTINGS_POSTED => {
                self.settings.show(&self.config);
                true
            }
            WM_APP_TRAY_CALLBACK | WM_APP_TRAY_POSTED => {
                let mouse_msg = msg.lParam.0 as u32;
                if mouse_msg == WM_LBUTTONUP {
                    self.settings.show(&self.config);
                } else if mouse_msg == WM_RBUTTONUP
                    && let Some(act) = self
                        .tray
                        .show_context_menu(self.paused, &self.history.items)
                {
                    match act {
                        TrayAction::OpenSettings => self.settings.show(&self.config),
                        TrayAction::TogglePause => self.toggle_pause(),
                        TrayAction::CopyHistory(_) => {}
                        TrayAction::Exit => self.request_exit(),
                    }
                }
                true
            }
            WM_TIMER => {
                let id = msg.wParam.0;
                if id == TIMER_UI_TICK_ID {
                    self.drain_events();
                    if let Ok(mut rx_guard) = HOTKEY_CAPTURE_RX.try_lock()
                        && rx_guard.is_some()
                    {
                        self.settings.poll_hotkey_capture(&mut rx_guard);
                    }
                    if let Some(started_at) = self.recording_started_at {
                        if started_at.elapsed() >= HANDS_FREE_LIMIT
                            && Win32KeyboardHook::is_hands_free()
                        {
                            log_event(LogLevel::Info, "coordinator", "HandsFreeLimitReached");
                            self.stop_and_finalize_dictation(Some(
                                "Достигнут лимит 15 минут. Завершаю распознавание.",
                            ));
                        } else {
                            self.overlay.update(self.overlay_model.clone());
                        }
                    } else if self.error_hide_ticks > 0 {
                        self.error_hide_ticks -= 1;
                        if self.error_hide_ticks == 0 && !self.is_finalizing {
                            self.overlay.hide();
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                InternalEvent::Hotkey(cmd) => self.on_hotkey_command(cmd),
                InternalEvent::Audio(session_id, event) => {
                    self.on_dictation_audio(session_id, event)
                }
                InternalEvent::MicTest(test_id, event) => self.on_mic_test_audio(test_id, event),
                InternalEvent::Asr(asrev) => self.on_asr_event(asrev),
                InternalEvent::Settings(sact) => self.on_settings_action(sact),
                InternalEvent::PasteFinished {
                    session_id,
                    outcome,
                } => self.on_paste_finished(session_id, outcome),
            }
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        Win32KeyboardHook::set_paused(self.paused);
        let state = if self.paused {
            IconState::Paused
        } else {
            IconState::Idle
        };
        self.tray
            .set_state(state, &self.config.hotkey.display_label());
    }

    fn on_hotkey_command(&mut self, cmd: HotkeyCommand) {
        match cmd {
            HotkeyCommand::StartRecording => {
                if self.recording_started_at.is_some() || self.is_finalizing || self.exit_requested
                {
                    return;
                }
                self.stop_mic_test();
                self.start_dictation();
            }
            HotkeyCommand::StopAndFinalize => {
                self.stop_and_finalize_dictation(None);
            }
            HotkeyCommand::CancelRecording => {
                self.cancel_dictation();
            }
        }
    }

    fn start_dictation(&mut self) {
        self.draft_available = self.recover_pending_draft();
        self.active_session_id = self
            .history
            .next_id()
            .max(self.active_session_id.saturating_add(1));
        let session_id = self.active_session_id;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.error_hide_ticks = 0;

        let (sample_tx, sample_rx) = bounded(ASR_AUDIO_QUEUE_CAPACITY);
        let wake = WakeHwnd::from_hwnd(self.hwnd);
        let events = self.event_tx.clone();

        match AudioCaptureHandle::start(
            self.config.input_device_id.clone(),
            Some(sample_tx),
            move |event| {
                let _ = events.send(InternalEvent::Audio(session_id, event));
                wake.post();
            },
        ) {
            Ok(handle) => {
                self.active_audio = Some(handle);
                self.recording_started_at = Some(Instant::now());
                self.active_cancel_flag = Some(cancel_flag.clone());
                self.asr.send(AsrCommand::StartSession {
                    session_id,
                    language_mode: self.config.language_mode,
                    cancel_flag,
                    audio: sample_rx,
                });
                chime::play_start(self.config.sound_cues);
                self.tray
                    .set_state(IconState::Listening, &self.config.hotkey.display_label());
                self.overlay_model = OverlayModel {
                    phase: OverlayPhase::Listening,
                    level_rms: 0.0,
                    live_text: String::new(),
                    show_live_text: self.config.show_live_text,
                };
                self.overlay.update(self.overlay_model.clone());
            }
            Err(err) => {
                Win32KeyboardHook::begin_finalization();
                self.finish_finalization();
                self.show_error(err);
            }
        }
    }

    fn stop_and_finalize_dictation(&mut self, reason: Option<&'static str>) {
        if self.recording_started_at.take().is_none() {
            return;
        }
        self.is_finalizing = true;
        Win32KeyboardHook::begin_finalization();
        if let Some(handle) = self.active_audio.take() {
            handle.stop();
        }
        chime::play_stop(self.config.sound_cues);
        self.overlay_model.phase = OverlayPhase::Finalizing(reason);
        self.overlay_model.level_rms = 0.0;
        self.overlay.update(self.overlay_model.clone());
        self.asr.send(AsrCommand::FinishSession {
            session_id: self.active_session_id,
        });
    }

    fn cancel_dictation(&mut self) {
        let Some(flag) = self.active_cancel_flag.take() else {
            return;
        };
        flag.store(true, Ordering::Release);
        self.recording_started_at = None;
        if let Some(handle) = self.active_audio.take() {
            handle.stop();
        }
        self.asr.send(AsrCommand::CancelSession {
            session_id: self.active_session_id,
        });
        self.clear_active_draft();
        self.overlay.hide();
        let tray_state = if self.paused {
            IconState::Paused
        } else {
            IconState::Idle
        };
        self.tray
            .set_state(tray_state, &self.config.hotkey.display_label());
        self.finish_finalization();
    }

    fn on_dictation_audio(&mut self, session_id: u64, event: AudioEvent) {
        if session_id != self.active_session_id || self.recording_started_at.is_none() {
            return;
        }
        match event {
            AudioEvent::Level(level) => self.overlay_model.level_rms = level,
            AudioEvent::FatalDisconnect(kind) => {
                let reason = match kind {
                    cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
                        "Микрофон отключён. Завершаю распознавание."
                    }
                    _ => "Сбой микрофона. Завершаю распознавание.",
                };
                self.stop_and_finalize_dictation(Some(reason));
            }
        }
    }

    fn on_asr_event(&mut self, ev: AsrUiEvent) {
        match ev {
            AsrUiEvent::Partial { session_id, text } => {
                if session_id == self.active_session_id && self.active_cancel_flag.is_some() {
                    self.overlay_model.live_text = text;
                    if self.overlay_model.phase == OverlayPhase::Finalizing(None) {
                        self.overlay.update(self.overlay_model.clone());
                    }
                }
            }
            AsrUiEvent::CommittedProgress {
                session_id,
                committed_text,
                language,
            } => {
                if session_id == self.active_session_id && self.active_cancel_flag.is_some() {
                    self.save_active_draft(&DraftSession::new(
                        session_id,
                        committed_text,
                        language,
                    ));
                }
            }
            AsrUiEvent::Completed {
                session_id,
                text,
                language,
            } => {
                if session_id != self.active_session_id || self.active_cancel_flag.take().is_none()
                {
                    return;
                }
                self.overlay.hide();

                let tray_state = if self.paused {
                    IconState::Paused
                } else {
                    IconState::Idle
                };
                self.tray
                    .set_state(tray_state, &self.config.hotkey.display_label());

                if text.trim().is_empty() {
                    self.clear_active_draft();
                    self.finish_finalization();
                    return;
                }

                let finished = DraftSession::new(session_id, text, language);
                self.history.push_session(
                    session_id,
                    &finished.committed_text,
                    finished.language.clone(),
                    finished.updated_at_unix_ms,
                );
                if self.history.save_default_location().is_ok() {
                    self.clear_active_draft();
                } else {
                    self.save_active_draft(&finished);
                    log_event(LogLevel::Error, "coordinator", "HistorySaveFailed");
                    self.show_error(
                        "Не удалось записать историю на диск. Текст доступен в меню трея.",
                    );
                }
                if self.exit_requested {
                    self.finish_finalization();
                    return;
                }

                let ev_tx = self.event_tx.clone();
                let wake = WakeHwnd::from_hwnd(self.hwnd);
                let text = finished.committed_text;
                let paste =
                    thread::Builder::new()
                        .name("clipboard-paste".into())
                        .spawn(move || {
                            let outcome = paste_text_and_restore(wake.hwnd(), &text);
                            let _ = ev_tx.send(InternalEvent::PasteFinished {
                                session_id,
                                outcome,
                            });
                            wake.post();
                        });
                if paste.is_err() {
                    log_event(LogLevel::Error, "coordinator", "PasteThreadStartFailed");
                    self.finish_finalization();
                    self.show_error("Не удалось начать вставку. Текст доступен в истории трея.");
                }
            }
            AsrUiEvent::Cancelled { session_id } => {
                if session_id == self.active_session_id && self.active_cancel_flag.is_some() {
                    self.cancel_dictation();
                }
            }
        }
    }

    fn on_paste_finished(&mut self, session_id: u64, outcome: PasteOutcome) {
        if session_id != self.active_session_id || !self.is_finalizing {
            return;
        }
        self.finish_finalization();
        if let PasteOutcome::Failed(err) = outcome {
            self.show_error(format!("{err}. Текст доступен в истории трея."));
        }
    }

    fn recover_pending_draft(&mut self) -> bool {
        let Some(draft) = &self.draft else {
            return false;
        };
        match paths::history_file_path()
            .and_then(|path| draft.recover_into_history(&mut self.history, &path))
        {
            Ok(recovered) => {
                if recovered {
                    log_event(LogLevel::Info, "coordinator", "DraftRecovered");
                }
                true
            }
            Err(err) => {
                log_event(
                    LogLevel::Error,
                    "coordinator",
                    format_args!("DraftRecoveryFailed {:?}", err.kind()),
                );
                false
            }
        }
    }

    fn save_active_draft(&self, draft: &DraftSession) {
        if self.draft_available
            && let Some(store) = &self.draft
            && let Err(err) = store.save(draft)
        {
            log_event(
                LogLevel::Error,
                "coordinator",
                format_args!("DraftSaveFailed {:?}", err.kind()),
            );
        }
    }

    fn clear_active_draft(&mut self) {
        if std::mem::take(&mut self.draft_available)
            && let Some(store) = &self.draft
            && let Err(err) = store.clear()
        {
            log_event(
                LogLevel::Error,
                "coordinator",
                format_args!("DraftClearFailed {:?}", err.kind()),
            );
        }
    }

    fn finish_finalization(&mut self) {
        self.is_finalizing = false;
        Win32KeyboardHook::mark_finalization_done();
        if self.exit_requested {
            unsafe { PostQuitMessage(0) };
        }
    }

    fn request_exit(&mut self) {
        self.stop_mic_test();
        self.exit_requested = true;
        self.stop_and_finalize_dictation(None);
        if !self.is_finalizing {
            self.finish_finalization();
        }
    }

    fn show_error(&mut self, message: impl Into<String>) {
        self.overlay_model = OverlayModel {
            phase: OverlayPhase::Error(message.into()),
            level_rms: 0.0,
            live_text: String::new(),
            show_live_text: true,
        };
        self.overlay.update(self.overlay_model.clone());
        self.error_hide_ticks = 90;
    }

    fn on_settings_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::ConfigUpdated(new_cfg) => {
                let autostart_changed = new_cfg.autostart != self.config.autostart;
                self.config = new_cfg.sanitized();
                let _ = self.config.save_default_location();

                Win32KeyboardHook::update_config(
                    self.config.hotkey.clone(),
                    self.config.trigger_mode,
                    self.config.hold_threshold_ms,
                );
                self.overlay_model.show_live_text = self.config.show_live_text;

                let state = if self.paused {
                    IconState::Paused
                } else {
                    IconState::Idle
                };
                self.tray
                    .set_state(state, &self.config.hotkey.display_label());

                if autostart_changed {
                    let _ = sync_autostart(self.config.autostart);
                }
            }
            SettingsAction::ToggleMicTest(enable) => {
                if enable && self.recording_started_at.is_none() {
                    self.start_mic_test();
                } else {
                    self.stop_mic_test();
                }
            }
            SettingsAction::MinimizedToTray => {
                self.stop_mic_test();
                if !self.config.first_run_completed {
                    self.config.first_run_completed = true;
                    let _ = self.config.save_default_location();
                }
                self.settings.hide();
            }
            SettingsAction::ExitRequested => {
                if !self.config.first_run_completed {
                    self.config.first_run_completed = true;
                    let _ = self.config.save_default_location();
                }
                self.request_exit();
            }
        }
    }

    fn start_mic_test(&mut self) {
        self.stop_mic_test();
        self.mic_test_id = self.mic_test_id.wrapping_add(1);
        let test_id = self.mic_test_id;
        let wake = WakeHwnd::from_hwnd(self.hwnd);
        let events = self.event_tx.clone();

        match AudioCaptureHandle::start(self.config.input_device_id.clone(), None, move |event| {
            let _ = events.send(InternalEvent::MicTest(test_id, event));
            wake.post();
        }) {
            Ok(h) => self.mic_test_audio = Some(h),
            Err(_) => self.settings.set_mic_test_stopped(),
        }
    }

    fn stop_mic_test(&mut self) {
        if let Some(h) = self.mic_test_audio.take() {
            h.stop();
        }
        self.settings.set_mic_test_stopped();
    }

    fn on_mic_test_audio(&mut self, test_id: u64, event: AudioEvent) {
        if test_id != self.mic_test_id || self.mic_test_audio.is_none() {
            return;
        }
        match event {
            AudioEvent::Level(level) => self.settings.set_mic_level(level),
            AudioEvent::FatalDisconnect(_) => self.stop_mic_test(),
        }
    }
}

unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_APP_TRAY_CALLBACK => {
                let _ = PostMessageW(Some(hwnd), WM_APP_TRAY_POSTED, wparam, lparam);
                LRESULT(0)
            }
            WM_APP_SHOW_SETTINGS => {
                let _ = PostMessageW(Some(hwnd), WM_APP_SHOW_SETTINGS_POSTED, wparam, lparam);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
