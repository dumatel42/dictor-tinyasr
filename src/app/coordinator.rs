use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use crossbeam_channel::unbounded;
use crossbeam_channel::{Receiver, Sender};

use crate::app::single_instance::SingleInstanceGuard;
use crate::asr::engine::AsrEngine;
use crate::asr::worker::{AsrCommand, AsrUiEvent, AsrWorkerHandle};
use crate::audio::capture::{AudioCaptureHandle, CaptureOutcome};
use crate::audio::chime;
use crate::clipboard::paste::{PasteOutcome, WindowTarget, current_target, paste_text_and_restore};
use crate::hotkey::PlatformKeyboardHook;
use crate::hotkey::state::HotkeyCommand;
use crate::storage::autostart::sync_autostart;
use crate::storage::config::UserConfig;
use crate::storage::draft::DraftSession;
use crate::storage::history::HistoryStore;
use crate::storage::logger::{LogLevel, log_event};
use crate::storage::paths;
use crate::storage::recordings::{self, Recording};
use crate::ui::icon::IconState;
use crate::ui::{
    HOTKEY_CAPTURE_RX, ImportAction, ImportWindow, OverlayModel, OverlayPhase, OverlayWindow,
    SettingsAction, SettingsWindow, TrayAction, TrayController,
};
use crate::update::apply::{ApplyLaunchOutcome, prepare_and_launch_apply};
use crate::update::transport::open_url_in_browser;
use crate::update::{
    REPO_URL, ReleaseTarget, StagedUpdate, UpdateCommand, UpdateHandle, UpdateStatus,
    UpdateUiEvent, build_release_target, is_check_due,
};

const HANDS_FREE_LIMIT: Duration = Duration::from_secs(15 * 60);
const STORAGE_HOUSEKEEPING_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
struct WakeHandle(isize);

#[cfg(target_os = "windows")]
impl WakeHandle {
    fn post(self) {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.0 as *mut _)),
                crate::ui::WM_APP_COORDINATOR_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

#[cfg(target_os = "macos")]
use crate::ui::macos::WakeHandle;

fn spawn_wake_bridge<T: Send + 'static>(
    name: &str,
    rx: Receiver<T>,
    ev_tx: Sender<InternalEvent>,
    wake: WakeHandle,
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
    Asr(AsrUiEvent),
    Settings(SettingsAction),
    Import(ImportAction),
    Update(UpdateUiEvent),
    #[cfg(target_os = "macos")]
    Tray(TrayAction),
    PasteFinished {
        session_id: u64,
        outcome: PasteOutcome,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DictationState {
    Idle,
    Capturing,
    Stopping {
        cancelled: bool,
        paste_target: Option<WindowTarget>,
    },
    Recognizing {
        paste_target: Option<WindowTarget>,
    },
    Pasting,
}

pub fn run_application(
    engine: AsrEngine,
    instance_guard: &SingleInstanceGuard,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let _ = instance_guard;
        win32_runner::run(engine)
    }

    #[cfg(target_os = "macos")]
    {
        crate::ui::macos::run_macos_application(engine, instance_guard)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (engine, instance_guard);
        Err("Платформа не поддерживается".into())
    }
}

pub(crate) struct AppCoordinator {
    #[cfg(target_os = "windows")]
    hwnd: windows::Win32::Foundation::HWND,
    #[cfg(target_os = "macos")]
    mtm: objc2::MainThreadMarker,
    wake: WakeHandle,

    config: UserConfig,
    history: HistoryStore,
    paused: bool,

    tray: TrayController,
    overlay: OverlayWindow,
    settings: SettingsWindow,
    import: ImportWindow,
    import_cancel: Option<Arc<AtomicBool>>,
    _hook: PlatformKeyboardHook,

    asr: AsrWorkerHandle,
    updater: UpdateHandle,
    active_audio: Option<AudioCaptureHandle>,
    mic_test_audio: Option<AudioCaptureHandle>,
    paste_worker: Option<thread::JoinHandle<()>>,

    event_tx: Sender<InternalEvent>,
    event_rx: Receiver<InternalEvent>,

    active_session_id: u64,
    active_cancel_flag: Option<Arc<AtomicBool>>,
    active_recording: Option<Arc<Recording>>,
    capture_started_at: Option<Instant>,
    capture_target: Option<WindowTarget>,
    draft_path: Option<PathBuf>,
    recovered_draft: bool,
    state: DictationState,
    asr_failed: bool,
    session_status: Option<OverlayPhase>,
    overlay_model: OverlayModel,
    error_hide_ticks: u32,
    update_status: UpdateStatus,
    pending_apply: Option<StagedUpdate>,
    last_auto_check_tick: Instant,
    last_housekeeping_at: Instant,
}

impl AppCoordinator {
    fn init_storage() -> (UserConfig, HistoryStore, Option<PathBuf>, bool) {
        let config = UserConfig::load_default_location();
        let mut history = if config.persist_history {
            HistoryStore::load_default_location()
        } else {
            HistoryStore::default()
        };
        let mut recovered_draft = false;
        let draft_path = if config.persist_history {
            paths::draft_file_path().ok().filter(|path| {
                match DraftSession::recover(path, &mut history, HistoryStore::save_default_location)
                {
                    Ok(recovered) => {
                        recovered_draft = recovered;
                        if recovered {
                            log_event(
                                LogLevel::Info,
                                "draft",
                                "Recovered a saved checkpoint into history",
                            );
                        }
                        true
                    }
                    Err(_) => {
                        log_event(
                            LogLevel::Warn,
                            "draft",
                            "Existing checkpoint preserved after failed recovery",
                        );
                        false
                    }
                }
            })
        } else {
            None
        };
        (config, history, draft_path, recovered_draft)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn new_macos(
        engine: AsrEngine,
        mtm: objc2::MainThreadMarker,
    ) -> Result<Self, String> {
        let (config, history, draft_path, recovered_draft) = Self::init_storage();
        let (event_tx, event_rx) = unbounded::<InternalEvent>();
        let wake = WakeHandle;

        let (hk_tx, hk_rx) = unbounded::<HotkeyCommand>();
        spawn_wake_bridge("hk-bridge", hk_rx, event_tx.clone(), wake, InternalEvent::Hotkey)?;

        let hook = PlatformKeyboardHook::install(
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

        let ev_tx_upd = event_tx.clone();
        let updater = UpdateHandle::spawn(Box::new(move |ev| {
            let _ = ev_tx_upd.send(InternalEvent::Update(ev));
            wake.post();
        }));

        let (set_tx, set_rx) = unbounded::<SettingsAction>();
        spawn_wake_bridge(
            "settings-bridge",
            set_rx,
            event_tx.clone(),
            wake,
            InternalEvent::Settings,
        )?;

        let (tray_tx, tray_rx) = unbounded::<TrayAction>();
        spawn_wake_bridge("tray-bridge", tray_rx, event_tx.clone(), wake, InternalEvent::Tray)?;

        let mut tray = TrayController::install(tray_tx, wake, mtm)?;
        tray.set_state(IconState::Idle, &config.hotkey.display_label());
        tray.set_history(&history.items);

        let overlay = OverlayWindow::create(mtm)?;
        let settings = SettingsWindow::create(config.clone(), set_tx, wake, mtm)?;
        let (import_tx, import_rx) = unbounded();
        spawn_wake_bridge(
            "import-bridge",
            import_rx,
            event_tx.clone(),
            wake,
            InternalEvent::Import,
        )?;
        let import = ImportWindow::create(import_tx, wake, mtm)?;

        Ok(Self {
            mtm,
            wake,
            overlay_model: OverlayModel {
                show_live_text: config.show_live_text,
                ..Default::default()
            },
            config,
            history,
            paused: false,
            tray,
            overlay,
            settings,
            import,
            import_cancel: None,
            _hook: hook,
            asr,
            updater,
            active_audio: None,
            mic_test_audio: None,
            paste_worker: None,
            event_tx,
            event_rx,
            active_session_id: 0,
            active_cancel_flag: None,
            active_recording: None,
            capture_started_at: None,
            capture_target: None,
            draft_path,
            recovered_draft,
            state: DictationState::Idle,
            asr_failed: false,
            session_status: None,
            error_hide_ticks: 0,
            update_status: UpdateStatus::Idle,
            pending_apply: None,
            last_auto_check_tick: Instant::now(),
            last_housekeeping_at: Instant::now(),
        })
    }

    pub(crate) fn on_startup(&mut self) {
        self.run_storage_housekeeping();
        if self.recovered_draft {
            self.show_status(OverlayPhase::Notice(
                "Черновик восстановлен в истории меню.".into(),
            ));
        }
        #[cfg(target_os = "macos")]
        let needs_ax = !crate::hotkey::macos_tap::MacosEventTap::is_trusted_cached();
        #[cfg(not(target_os = "macos"))]
        let needs_ax = false;

        if !self.config.first_run_completed || needs_ax {
            self.settings.show(&self.config);
        }

        self.sync_update_ui();
        if is_check_due(
            self.config.auto_check_updates,
            self.config.last_update_check_unix_ms,
            paths::unix_time_ms(),
        ) {
            self.start_update_check(false);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn sync_macos_dock(&self) {
        let any_open = self.settings.is_visible() || self.import.is_visible();
        crate::ui::macos::sync_dock_visibility(any_open, self.mtm);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn show_settings_from_ipc(&mut self) {
        self.settings.show(&self.config);
        self.sync_macos_dock();
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn drain_and_sync(&mut self) {
        self.drain_events();
        self.sync_macos_dock();
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn on_tick_macos(&mut self, check_ax: bool) {
        self.on_ui_tick();
        if check_ax && self.settings.is_visible() {
            self.settings.refresh_accessibility_status();
        }
        self.sync_macos_dock();
    }

    fn on_ui_tick(&mut self) {
        self.drain_events();
        self.drain_audio();
        if let Ok(mut rx_guard) = HOTKEY_CAPTURE_RX.try_lock()
            && rx_guard.is_some()
        {
            self.settings.poll_hotkey_capture(&mut rx_guard);
        }
        if self.state == DictationState::Capturing {
            self.overlay.update(self.overlay_model.clone());
        } else if self.error_hide_ticks > 0 {
            self.error_hide_ticks -= 1;
            if self.error_hide_ticks == 0 && self.state == DictationState::Idle {
                self.overlay.hide();
            }
        }
        #[cfg(target_os = "windows")]
        self.overlay.maintain_z_order();

        if self.last_auto_check_tick.elapsed() >= Duration::from_secs(600) {
            self.last_auto_check_tick = Instant::now();
            if !self.update_status.is_busy()
                && self.pending_apply.is_none()
                && is_check_due(
                    self.config.auto_check_updates,
                    self.config.last_update_check_unix_ms,
                    paths::unix_time_ms(),
                )
            {
                self.start_update_check(false);
            }
        }
        if self.state == DictationState::Idle
            && self.last_housekeeping_at.elapsed() >= STORAGE_HOUSEKEEPING_INTERVAL
        {
            self.run_storage_housekeeping();
        }
    }

    fn run_storage_housekeeping(&mut self) {
        self.last_housekeeping_at = Instant::now();
        let exclude_stem = self
            .active_recording
            .as_ref()
            .and_then(|recording| recording.stem());
        match recordings::prune_expired_default_location(exclude_stem) {
            Ok(removed) if removed > 0 => {
                log_event(
                    LogLevel::Info,
                    "storage",
                    format_args!("Pruned {removed} expired recording file(s) older than 7 days"),
                );
            }
            Ok(_) => {}
            Err(err) => {
                log_event(
                    LogLevel::Warn,
                    "storage",
                    format_args!("Failed to prune expired recordings: {err}"),
                );
            }
        }
        match crate::update::apply::prune_stale_staging_dirs() {
            Ok(removed) if removed > 0 => {
                log_event(
                    LogLevel::Info,
                    "update",
                    format_args!("Pruned {removed} stale update staging dir(s)"),
                );
            }
            Ok(_) => {}
            Err(err) => {
                log_event(
                    LogLevel::Warn,
                    "update",
                    format_args!("Failed to prune stale update staging dirs: {err}"),
                );
            }
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                InternalEvent::Hotkey(cmd) => self.on_hotkey_command(cmd),
                InternalEvent::Asr(asrev) => self.on_asr_event(asrev),
                InternalEvent::Settings(sact) => self.on_settings_action(sact),
                InternalEvent::Import(action) => self.on_import_action(action),
                InternalEvent::Update(uev) => self.on_update_event(uev),
                #[cfg(target_os = "macos")]
                InternalEvent::Tray(act) => self.on_tray_action(act),
                InternalEvent::PasteFinished {
                    session_id,
                    outcome,
                } => self.on_paste_finished(session_id, outcome),
            }
        }
    }

    fn on_tray_action(&mut self, act: TrayAction) {
        match act {
            TrayAction::OpenSettings => self.settings.show(&self.config),
            TrayAction::ImportAudio => self.import.show(self.config.language_mode),
            TrayAction::TogglePause => self.toggle_pause(),
            TrayAction::CopyHistory(_) => {}
            TrayAction::OpenRecordings => self.open_recordings(),
            TrayAction::RecoverRecording => self.recover_recording(),
            TrayAction::TriggerUpdate => {
                if let Some(target) = self.update_status.available_target().cloned()
                    && !matches!(self.update_status, UpdateStatus::WaitingForIdle(_))
                {
                    self.start_update_download(target);
                } else {
                    self.settings.show(&self.config);
                }
            }
            TrayAction::Exit => self.request_exit(),
        }
    }

    fn request_exit(&self) {
        #[cfg(target_os = "windows")]
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
        }
        #[cfg(target_os = "macos")]
        crate::ui::macos::request_quit();
    }

    fn drain_audio(&mut self) {
        if let Some(capture) = self.active_audio.as_ref() {
            if self.state == DictationState::Capturing {
                self.overlay_model.level_rms = capture.level();
                if self.overlay_model.phase == OverlayPhase::Starting && capture.has_started() {
                    self.capture_started_at = Some(Instant::now());
                    self.overlay_model.phase = OverlayPhase::Listening;
                    chime::play_start(self.config.sound_cues);
                }
            }
            if let Some(outcome) = capture.finished() {
                self.on_capture_finished(outcome);
            }
        }
        if self.state == DictationState::Capturing
            && self
                .capture_started_at
                .is_some_and(|start| start.elapsed() >= HANDS_FREE_LIMIT)
            && PlatformKeyboardHook::is_hands_free()
        {
            log_event(
                LogLevel::Info,
                "audio",
                "Hands-free capture reached the 15 minute limit",
            );
            self.session_status = Some(OverlayPhase::Notice("15 минут записи сохранены.".into()));
            self.stop_capture(self.original_target(), false);
            chime::play_stop(self.config.sound_cues);
        }
        if let Some(test) = self.mic_test_audio.as_ref() {
            self.settings.set_mic_level(test.level());
            if let Some(outcome) = test.finished() {
                self.stop_mic_test();
                if let Some(error) = outcome.failure {
                    self.show_status(OverlayPhase::Error(error));
                }
            }
        }
    }

    fn set_tray_state(&mut self) {
        let icon = if self.state == DictationState::Capturing {
            IconState::Listening
        } else if self.paused {
            IconState::Paused
        } else {
            IconState::Idle
        };
        self.tray
            .set_state(icon, &self.config.hotkey.display_label());
    }

    fn sync_tray_history(&mut self) {
        #[cfg(target_os = "macos")]
        self.tray.set_history(&self.history.items);
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        PlatformKeyboardHook::set_paused(self.paused);
        if self.paused && self.state == DictationState::Capturing {
            self.cancel_dictation();
        }
        self.set_tray_state();
    }

    fn on_hotkey_command(&mut self, cmd: HotkeyCommand) {
        match cmd {
            HotkeyCommand::StartRecording if !self.paused && self.state == DictationState::Idle => {
                self.stop_mic_test();
                self.start_dictation();
            }
            HotkeyCommand::StopAndFinalize if self.state == DictationState::Capturing => {
                let target = current_target();
                let was_listening = self.overlay_model.phase == OverlayPhase::Listening;
                self.stop_capture(target, false);
                chime::play_stop(self.config.sound_cues && was_listening);
            }
            HotkeyCommand::CancelRecording => self.cancel_dictation(),
            _ => {}
        }
    }

    fn begin_asr(&mut self, recording: Arc<Recording>) {
        self.active_session_id = self.active_session_id.wrapping_add(1);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.active_cancel_flag = Some(cancel_flag.clone());
        self.active_recording = Some(recording.clone());
        self.asr_failed = false;
        self.session_status = None;
        self.error_hide_ticks = 0;
        self.asr.send(AsrCommand::StartSession {
            session_id: self.active_session_id,
            language_mode: self.config.language_mode,
            cancel_flag,
            recording,
            draft_path: self.draft_path.clone(),
        });
    }

    fn start_dictation(&mut self) {
        let result = recordings::folder()
            .map_err(|error| error.to_string())
            .and_then(|folder| {
                let recording = Recording::new(&folder);
                let audio = AudioCaptureHandle::start(
                    self.config.input_device_id.clone(),
                    Some(recording.clone()),
                )?;
                Ok((recording, audio))
            });
        let (recording, audio) = match result {
            Ok(session) => session,
            Err(error) => {
                PlatformKeyboardHook::abort_recording();
                self.show_status(OverlayPhase::Error(error));
                return;
            }
        };
        self.active_audio = Some(audio);
        self.capture_started_at = None;
        self.capture_target = current_target();
        self.begin_asr(recording);
        self.state = DictationState::Capturing;
        self.set_tray_state();
        self.overlay_model = OverlayModel {
            phase: OverlayPhase::Starting,
            level_rms: 0.0,
            live_text: String::new(),
            show_live_text: self.config.show_live_text,
        };
        self.overlay.update(self.overlay_model.clone());
    }

    fn stop_capture(&mut self, paste_target: Option<WindowTarget>, cancelled: bool) {
        self.state = DictationState::Stopping {
            cancelled,
            paste_target,
        };
        PlatformKeyboardHook::hold_finalization();
        if let Some(capture) = self.active_audio.as_mut() {
            capture.request_stop();
        }
        self.set_tray_state();
        if cancelled {
            self.overlay.hide();
        } else {
            self.overlay_model.phase = OverlayPhase::Finalizing;
            self.overlay_model.level_rms = 0.0;
            self.overlay.update(self.overlay_model.clone());
        }
    }

    fn cancel_dictation(&mut self) {
        if matches!(self.state, DictationState::Idle | DictationState::Pasting) {
            return;
        }
        if let Some(flag) = self.active_cancel_flag.take() {
            flag.store(true, Ordering::Release);
        }
        self.asr.send(AsrCommand::CancelSession {
            session_id: self.active_session_id,
            draft_path: self.draft_path.clone(),
        });
        if self.active_audio.is_some() {
            self.stop_capture(None, true);
        } else {
            self.end_session();
        }
    }

    fn on_capture_finished(&mut self, outcome: CaptureOutcome) {
        drop(self.active_audio.take());
        let (cancelled, target) = match self.state {
            DictationState::Capturing => (false, self.original_target()),
            DictationState::Stopping {
                cancelled,
                paste_target,
            } => (cancelled, paste_target),
            _ => return,
        };
        if self.session_status.is_none()
            && let Some(mut warning) = outcome.warning()
        {
            if self
                .active_recording
                .as_ref()
                .is_some_and(|recording| recording.has_audio())
            {
                warning.push_str(" Принятый звук сохранён в папке записей.");
            }
            self.session_status = Some(OverlayPhase::Error(warning));
        }
        if cancelled || self.asr_failed {
            self.end_session();
            return;
        }
        let paste_target = if outcome.failure.is_some() {
            self.original_target()
                .filter(|window| target == Some(*window))
        } else {
            target
        };
        self.begin_finalization(paste_target);
    }

    fn original_target(&self) -> Option<WindowTarget> {
        self.capture_target
            .filter(|&target| current_target() == Some(target))
    }

    fn begin_finalization(&mut self, paste_target: Option<WindowTarget>) {
        self.state = DictationState::Recognizing { paste_target };
        PlatformKeyboardHook::hold_finalization();
        self.set_tray_state();
        self.overlay_model.phase = OverlayPhase::Finalizing;
        self.overlay_model.level_rms = 0.0;
        self.overlay.update(self.overlay_model.clone());
        self.asr.send(AsrCommand::FinishSession {
            session_id: self.active_session_id,
        });
    }

    fn recover_recording(&mut self) {
        if self.state != DictationState::Idle {
            return;
        }
        match recordings::latest_unfinished() {
            Ok(Some(recording)) => {
                self.begin_asr(recording);
                self.overlay_model.live_text.clear();
                self.session_status = Some(OverlayPhase::Notice(
                    "Запись распознана. Текст доступен в папке записей.".into(),
                ));
                self.begin_finalization(None);
            }
            Ok(None) => self.show_status(OverlayPhase::Notice("Нет незавершённых записей".into())),
            Err(error) => self.show_status(OverlayPhase::Error(format!(
                "Не удалось открыть сохранённую запись: {error}"
            ))),
        }
    }

    fn open_recordings(&mut self) {
        let path = recordings::folder().and_then(|folder| {
            fs::create_dir_all(&folder)?;
            Ok(folder)
        });
        match path {
            Ok(folder) => {
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::ffi::OsStrExt;
                    use windows::Win32::UI::Shell::ShellExecuteW;
                    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
                    use windows::core::{PCWSTR, w};

                    let wide: Vec<u16> = folder
                        .as_os_str()
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .collect();
                    let result = unsafe {
                        ShellExecuteW(
                            Some(self.hwnd),
                            w!("open"),
                            PCWSTR(wide.as_ptr()),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            SW_SHOWNORMAL,
                        )
                    };
                    if result.0 as isize <= 32 {
                        self.show_status(OverlayPhase::Error(
                            "Не удалось открыть папку записей".into(),
                        ));
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    if std::process::Command::new("open").arg(&folder).spawn().is_err() {
                        self.show_status(OverlayPhase::Error(
                            "Не удалось открыть папку записей".into(),
                        ));
                    }
                }
            }
            Err(error) => self.show_status(OverlayPhase::Error(error.to_string())),
        }
    }

    fn on_asr_event(&mut self, event: AsrUiEvent) {
        match event {
            AsrUiEvent::FileProgress(percent) => self.import.progress(percent),
            AsrUiEvent::FileFinished(result) => {
                self.import_cancel = None;
                self.import.finish(result);
                self.try_apply_pending_update();
            }
            AsrUiEvent::Partial { session_id, text } => {
                if session_id == self.active_session_id
                    && matches!(
                        self.state,
                        DictationState::Capturing | DictationState::Recognizing { .. }
                    )
                {
                    self.overlay_model.live_text = text;
                    self.overlay.update(self.overlay_model.clone());
                }
            }
            AsrUiEvent::Completed {
                session_id,
                text,
                language,
            } => {
                if session_id != self.active_session_id {
                    return;
                }
                let DictationState::Recognizing { paste_target } = self.state else {
                    return;
                };
                let transcript_saved = self.active_recording.as_ref().is_some_and(|recording| {
                    recording.has_audio() && recording.save_text(&text).is_ok()
                });
                if !transcript_saved && !text.trim().is_empty() {
                    self.session_status = Some(OverlayPhase::Error(
                        "Не удалось записать TXT. WAV можно распознать повторно.".into(),
                    ));
                    log_event(
                        LogLevel::Error,
                        "storage",
                        "Could not save final transcript",
                    );
                }
                if text.trim().is_empty() {
                    if matches!(self.session_status, Some(OverlayPhase::Notice(_))) {
                        self.session_status = Some(OverlayPhase::Notice(
                            "В записи нет распознанной речи".into(),
                        ));
                    }
                    self.end_session();
                    return;
                }
                self.history.push_phrase(&text, language);
                self.sync_tray_history();
                let history_saved =
                    !self.config.persist_history || self.history.save_default_location().is_ok();
                if transcript_saved
                    && history_saved
                    && let Some(path) = &self.draft_path
                {
                    let _ = DraftSession::clear(path);
                }

                let Some(target) = paste_target else {
                    self.end_session();
                    return;
                };
                self.overlay.hide();
                self.state = DictationState::Pasting;
                let tx = self.event_tx.clone();
                let wake = self.wake;
                match thread::Builder::new()
                    .name("clipboard-paste".into())
                    .spawn(move || {
                        let outcome = paste_text_and_restore(&text, target);
                        let _ = tx.send(InternalEvent::PasteFinished {
                            session_id,
                            outcome,
                        });
                        wake.post();
                    }) {
                    Ok(worker) => self.paste_worker = Some(worker),
                    Err(error) => {
                        log_event(
                            LogLevel::Warn,
                            "clipboard",
                            format_args!("worker spawn: {:?}", error.kind()),
                        );
                        self.on_paste_finished(
                            session_id,
                            PasteOutcome::Failed(
                                "Не удалось запустить вставку. Фраза доступна в трее.".into(),
                            ),
                        );
                    }
                }
            }
            AsrUiEvent::Failed { session_id, error } if session_id == self.active_session_id => {
                self.asr_failed = true;
                let status =
                    OverlayPhase::Error(format!("{error}. Звук доступен в папке записей."));
                self.session_status = Some(status.clone());
                if self.active_audio.is_none() {
                    self.end_session();
                } else {
                    self.show_status(status);
                }
            }
            _ => {}
        }
    }

    fn on_paste_finished(&mut self, session_id: u64, outcome: PasteOutcome) {
        if session_id != self.active_session_id {
            return;
        }
        self.join_paste_worker();
        match outcome {
            PasteOutcome::Failed(error) => {
                log_event(
                    LogLevel::Warn,
                    "clipboard",
                    "Automatic input did not complete",
                );
                self.session_status = Some(OverlayPhase::Error(error));
            }
            PasteOutcome::SentRestoreFailed => {
                self.session_status = Some(OverlayPhase::Notice(
                    "Ввод отправлен. Не удалось восстановить буфер обмена.".into(),
                ));
            }
            PasteOutcome::EmptySkipped
            | PasteOutcome::PastedRestored
            | PasteOutcome::SentWithoutClipboard
            | PasteOutcome::SentClipboardChanged => {}
        }
        self.end_session();
    }

    fn end_session(&mut self) {
        self.active_cancel_flag = None;
        self.active_recording = None;
        self.capture_started_at = None;
        self.capture_target = None;
        self.state = DictationState::Idle;
        self.set_tray_state();
        PlatformKeyboardHook::mark_finalization_done();
        self.overlay.hide();
        if let Some(status) = self.session_status.take() {
            self.show_status(status);
        }
        self.try_apply_pending_update();
    }

    fn join_paste_worker(&mut self) {
        if let Some(worker) = self.paste_worker.take() {
            let _ = worker.join();
        }
    }

    fn show_status(&mut self, phase: OverlayPhase) {
        self.overlay_model = OverlayModel {
            phase,
            level_rms: 0.0,
            live_text: String::new(),
            show_live_text: true,
        };
        self.overlay.update(self.overlay_model.clone());
        self.error_hide_ticks = 150;
    }

    fn on_settings_action(&mut self, action: SettingsAction) {
        match action {
            SettingsAction::OpenImport => self.import.show(self.config.language_mode),
            SettingsAction::DroppedAudio(path) => {
                self.import.show(self.config.language_mode);
                self.on_import_action(ImportAction::Drop(path));
            }
            SettingsAction::ConfigUpdated(new_cfg) => {
                let autostart_changed = new_cfg.autostart != self.config.autostart;
                let device_changed = new_cfg.input_device_id != self.config.input_device_id;
                let hotkey_changed = new_cfg.hotkey != self.config.hotkey
                    || new_cfg.trigger_mode != self.config.trigger_mode
                    || new_cfg.hold_threshold_ms != self.config.hold_threshold_ms;
                if hotkey_changed && self.state == DictationState::Capturing {
                    self.cancel_dictation();
                }
                let prev_last_check = self.config.last_update_check_unix_ms;
                let auto_updates_enabled_now =
                    !self.config.auto_check_updates && new_cfg.auto_check_updates;
                self.config = new_cfg.sanitized();
                self.config.last_update_check_unix_ms =
                    self.config.last_update_check_unix_ms.max(prev_last_check);
                let _ = self.config.save_default_location();

                PlatformKeyboardHook::update_config(
                    self.config.hotkey.clone(),
                    self.config.trigger_mode,
                    self.config.hold_threshold_ms,
                );
                self.overlay_model.show_live_text = self.config.show_live_text;

                self.set_tray_state();

                if autostart_changed && let Err(error) = sync_autostart(self.config.autostart) {
                    self.show_status(OverlayPhase::Error(format!(
                        "Не удалось настроить автозапуск. {error}"
                    )));
                }
                if device_changed && self.mic_test_audio.is_some() {
                    self.start_mic_test();
                }
                if auto_updates_enabled_now
                    && is_check_due(
                        self.config.auto_check_updates,
                        self.config.last_update_check_unix_ms,
                        paths::unix_time_ms(),
                    )
                {
                    self.start_update_check(false);
                }
            }
            SettingsAction::CheckUpdates => self.start_update_check(true),
            SettingsAction::InstallUpdate => {
                if let Some(target) = self.update_status.available_target().cloned() {
                    self.start_update_download(target);
                }
            }
            SettingsAction::OpenReleaseNotes => {
                let url = self
                    .update_status
                    .available_target()
                    .map(|t| t.release_page_url.clone())
                    .unwrap_or_else(|| format!("{REPO_URL}/releases/latest"));
                if let Err(err) = open_url_in_browser(&url) {
                    self.show_status(OverlayPhase::Error(err));
                }
            }
            SettingsAction::ToggleMicTest(enable) => {
                if enable {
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
                self.stop_mic_test();
                if !self.config.first_run_completed {
                    self.config.first_run_completed = true;
                    let _ = self.config.save_default_location();
                }
                self.request_exit();
            }
        }
    }

    fn on_import_action(&mut self, action: ImportAction) {
        match action {
            ImportAction::Choose => match self.import.choose() {
                Ok(Some(path)) => self.start_file_import(path),
                Ok(None) => {}
                Err(error) => self.import.report(&error),
            },
            ImportAction::Drop(Ok(path)) => self.start_file_import(path),
            ImportAction::Drop(Err(error)) => self.import.report(&error),
            ImportAction::Cancel => {
                if let Some(flag) = &self.import_cancel {
                    flag.store(true, Ordering::Release);
                    self.import.report("Отмена распознавания…");
                }
            }
            ImportAction::Copy => match self.import.copy() {
                Ok(()) => self.import.report("Текст скопирован."),
                Err(error) => self.import.report(&error),
            },
            ImportAction::Save => match self.import.save() {
                Ok(true) => self.import.report("Текст сохранён в TXT."),
                Ok(false) => {}
                Err(error) => self.import.report(&error),
            },
            #[cfg(target_os = "macos")]
            ImportAction::VisibilityChanged => self.sync_macos_dock(),
        }
    }

    fn start_file_import(&mut self, path: PathBuf) {
        if self.import_cancel.is_some() {
            self.import.report(
                "Файл уже обрабатывается. Дождитесь результата или отмените распознавание.",
            );
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.import_cancel = Some(cancel.clone());
        self.import.progress(0);
        self.import.set_busy(true);
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        self.import.report(&format!("Распознаю {name}…"));
        self.asr.send(AsrCommand::TranscribeFile {
            path,
            language: self.import.language(),
            cancel,
        });
    }

    fn start_mic_test(&mut self) {
        drop(self.mic_test_audio.take());
        if self.state != DictationState::Idle {
            self.settings.set_mic_test_stopped();
            return;
        }
        match AudioCaptureHandle::start(self.config.input_device_id.clone(), None) {
            Ok(h) => self.mic_test_audio = Some(h),
            Err(error) => {
                self.settings.set_mic_test_stopped();
                self.show_status(OverlayPhase::Error(error));
            }
        }
    }

    fn stop_mic_test(&mut self) {
        drop(self.mic_test_audio.take());
        self.settings.set_mic_test_stopped();
    }

    fn sync_update_ui(&mut self) {
        let hotkey_label = self.config.hotkey.display_label();
        self.tray
            .set_update_status(&self.update_status, &hotkey_label);
        self.settings.set_update_status(&self.update_status);
    }

    fn start_update_check(&mut self, manual: bool) {
        if self.update_status.is_busy() || self.pending_apply.is_some() {
            return;
        }
        self.update_status = UpdateStatus::Checking { manual };
        self.sync_update_ui();
        self.updater.send(UpdateCommand::CheckLatest { manual });
    }

    fn start_update_download(&mut self, target: ReleaseTarget) {
        if matches!(
            self.update_status,
            UpdateStatus::Downloading { .. }
                | UpdateStatus::WaitingForIdle(_)
                | UpdateStatus::Applying { .. }
        ) || self.pending_apply.is_some()
        {
            return;
        }
        self.update_status = UpdateStatus::Downloading {
            version: target.version.to_string(),
            received_bytes: 0,
            total_bytes: None,
        };
        self.sync_update_ui();
        self.updater.send(UpdateCommand::DownloadAndVerify(target));
    }

    fn on_update_event(&mut self, event: UpdateUiEvent) {
        match event {
            UpdateUiEvent::CheckFinished {
                manual,
                checked_at_unix_ms,
                result,
            } => {
                match result {
                    Ok(Some(target)) => {
                        self.config.last_update_check_unix_ms = checked_at_unix_ms;
                        let _ = self.config.save_default_location();
                        self.update_status = UpdateStatus::Available(target);
                    }
                    Ok(None) => {
                        self.config.last_update_check_unix_ms = checked_at_unix_ms;
                        let _ = self.config.save_default_location();
                        self.update_status = if manual {
                            UpdateStatus::UpToDate {
                                current_version: crate::update::current_version().to_string(),
                            }
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                    Err(message) => {
                        self.update_status = if manual {
                            UpdateStatus::Error {
                                message,
                                manual: true,
                            }
                        } else {
                            UpdateStatus::Idle
                        };
                    }
                }
                self.sync_update_ui();
            }
            UpdateUiEvent::DownloadProgress {
                version,
                received_bytes,
                total_bytes,
            } => {
                self.update_status = UpdateStatus::Downloading {
                    version,
                    received_bytes,
                    total_bytes,
                };
                self.sync_update_ui();
            }
            UpdateUiEvent::DownloadReady(Ok(staged)) => {
                self.pending_apply = Some(staged);
                self.try_apply_pending_update();
            }
            UpdateUiEvent::DownloadReady(Err(message)) => {
                self.update_status = UpdateStatus::Error {
                    message,
                    manual: true,
                };
                self.sync_update_ui();
            }
        }
    }

    fn try_apply_pending_update(&mut self) {
        let Some(staged) = self.pending_apply.as_ref() else {
            return;
        };
        if self.state != DictationState::Idle || self.import_cancel.is_some() {
            let target = build_release_target(staged.tag.clone(), staged.version);
            self.update_status = UpdateStatus::WaitingForIdle(target);
            self.sync_update_ui();
            return;
        }
        let Some(staged) = self.pending_apply.take() else {
            return;
        };
        self.update_status = UpdateStatus::Applying {
            version: staged.version.to_string(),
        };
        self.sync_update_ui();
        self.stop_mic_test();

        match prepare_and_launch_apply(&staged, self.config.autostart) {
            Ok(ApplyLaunchOutcome::TrampolineStarted) => {
                self.request_exit();
            }
            Ok(ApplyLaunchOutcome::SavedToDownloads(path)) => {
                self.update_status = UpdateStatus::SavedToDownloads {
                    version: staged.version.to_string(),
                    path,
                };
                self.sync_update_ui();
            }
            Ok(ApplyLaunchOutcome::CancelledByUser) => {
                self.update_status =
                    UpdateStatus::Available(build_release_target(staged.tag, staged.version));
                self.sync_update_ui();
            }
            Err(message) => {
                let _ = fs::remove_dir_all(&staged.staging_dir);
                self.update_status = UpdateStatus::Error {
                    message,
                    manual: true,
                };
                self.sync_update_ui();
            }
        }
    }
}

impl Drop for AppCoordinator {
    fn drop(&mut self) {
        if let Some(flag) = self.import_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        if let Some(flag) = self.active_cancel_flag.take() {
            flag.store(true, Ordering::Release);
        }
        if let Some(audio) = self.active_audio.take() {
            audio.wait();
        }
        self.join_paste_worker();
    }
}

#[cfg(target_os = "windows")]
mod win32_runner {
    use std::time::Instant;

    use crossbeam_channel::unbounded;
    use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        IsDialogMessageW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer,
        TranslateMessage, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW,
    };
    use windows::core::{PCWSTR, w};

    use super::{AppCoordinator, DictationState, InternalEvent, WakeHandle, spawn_wake_bridge};
    use crate::app::single_instance::CONTROLLER_WINDOW_CLASS;
    use crate::asr::engine::AsrEngine;
    use crate::asr::worker::AsrWorkerHandle;
    use crate::hotkey::PlatformKeyboardHook;
    use crate::hotkey::state::HotkeyCommand;
    use crate::ui::icon::IconState;
    use crate::ui::{
        ImportWindow, OverlayModel, OverlayWindow, SettingsAction, SettingsWindow, TrayController,
        WM_APP_COORDINATOR_WAKE, WM_APP_SHOW_SETTINGS, WM_APP_SHOW_SETTINGS_POSTED,
        WM_APP_TRAY_CALLBACK, WM_APP_TRAY_POSTED,
    };
    use crate::update::{UpdateHandle, UpdateStatus};

    const TIMER_UI_TICK_ID: usize = 1;

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn run(engine: AsrEngine) -> Result<(), String> {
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

            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(class_w.as_ptr()),
                w!("Dictor Controller"),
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

            let _ = SetTimer(Some(hwnd), TIMER_UI_TICK_ID, 33, None);

            let mut app = new_windows_coordinator(hwnd, engine)?;
            app.on_startup();

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if handle_win32_message(&mut app, &msg) {
                    continue;
                }
                if IsDialogMessageW(app.settings.hwnd(), &msg).as_bool()
                    || IsDialogMessageW(app.import.hwnd(), &msg).as_bool()
                {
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

    fn new_windows_coordinator(hwnd: HWND, engine: AsrEngine) -> Result<AppCoordinator, String> {
        let (config, history, draft_path, recovered_draft) = AppCoordinator::init_storage();
        let (event_tx, event_rx) = unbounded::<InternalEvent>();
        let wake = WakeHandle(hwnd.0 as isize);

        let (hk_tx, hk_rx) = unbounded::<HotkeyCommand>();
        spawn_wake_bridge("hk-bridge", hk_rx, event_tx.clone(), wake, InternalEvent::Hotkey)?;

        let hook = PlatformKeyboardHook::install(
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

        let ev_tx_upd = event_tx.clone();
        let updater = UpdateHandle::spawn(Box::new(move |ev| {
            let _ = ev_tx_upd.send(InternalEvent::Update(ev));
            wake.post();
        }));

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
        let (import_tx, import_rx) = unbounded();
        spawn_wake_bridge(
            "import-bridge",
            import_rx,
            event_tx.clone(),
            wake,
            InternalEvent::Import,
        )?;
        let import = ImportWindow::create(import_tx)?;

        Ok(AppCoordinator {
            hwnd,
            wake,
            overlay_model: OverlayModel {
                show_live_text: config.show_live_text,
                ..Default::default()
            },
            config,
            history,
            paused: false,
            tray,
            overlay,
            settings,
            import,
            import_cancel: None,
            _hook: hook,
            asr,
            updater,
            active_audio: None,
            mic_test_audio: None,
            paste_worker: None,
            event_tx,
            event_rx,
            active_session_id: 0,
            active_cancel_flag: None,
            active_recording: None,
            capture_started_at: None,
            capture_target: None,
            draft_path,
            recovered_draft,
            state: DictationState::Idle,
            asr_failed: false,
            session_status: None,
            error_hide_ticks: 0,
            update_status: UpdateStatus::Idle,
            pending_apply: None,
            last_auto_check_tick: Instant::now(),
            last_housekeeping_at: Instant::now(),
        })
    }

    fn handle_win32_message(app: &mut AppCoordinator, msg: &MSG) -> bool {
        if msg.hwnd != app.hwnd {
            return false;
        }
        match msg.message {
            WM_APP_COORDINATOR_WAKE => {
                app.drain_events();
                true
            }
            WM_APP_SHOW_SETTINGS | WM_APP_SHOW_SETTINGS_POSTED => {
                app.settings.show(&app.config);
                true
            }
            WM_APP_TRAY_CALLBACK | WM_APP_TRAY_POSTED => {
                let mouse_msg = msg.lParam.0 as u32;
                if mouse_msg == WM_LBUTTONUP {
                    app.settings.show(&app.config);
                } else if mouse_msg == WM_RBUTTONUP
                    && let Some(act) = app
                        .tray
                        .show_context_menu(app.paused, &app.history.items)
                {
                    app.on_tray_action(act);
                }
                true
            }
            WM_TIMER if msg.wParam.0 == TIMER_UI_TICK_ID => {
                app.on_ui_tick();
                true
            }
            _ => false,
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
}
