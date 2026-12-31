//! Shared app state, managed by Tauri.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lm_capture::Recorder;
use lm_core::settings::cloud_sync_warning;
use lm_core::types::{AppStatus, AppTarget, PipelineProgress, RecordingState};
use lm_core::{AppPaths, Settings};

use crate::jobs::Job;

/// A recording that runs now.
pub struct Active {
    pub recorder: Recorder,
    pub lm_id: String,
    pub title: String,
    pub dir: PathBuf,
    pub target: AppTarget,
    pub started: Instant,
    pub started_at: String,
    /// Started by meeting detection: it also stops automatically.
    pub auto: bool,
    /// Is there sound from the meeting app?
    pub sound: lm_capture::watch::SoundWatch,
    /// Set by a capture thread when the recording cannot go on (disk full).
    pub fatal: Arc<Mutex<Option<String>>>,
}

/// A detected meeting that waits for the user's answer.
#[derive(Debug, Clone)]
pub struct PendingConsent {
    pub target: AppTarget,
    pub pids: Vec<u32>,
    pub title: String,
    /// Icon of the meeting app: a PNG in base64.
    pub icon: Option<String>,
    /// When the app asked. It tells one question from the next.
    pub asked: std::time::Instant,
}

impl PendingConsent {
    pub fn request(&self) -> lm_core::types::ConsentRequest {
        lm_core::types::ConsentRequest {
            title: self.title.clone(),
            app: self.target.display_name(),
            browser: self.target.is_browser(),
            icon: self.icon.clone(),
        }
    }
}

#[derive(Default)]
pub enum Session {
    #[default]
    Idle,
    Consent(PendingConsent),
    Recording(Box<Active>),
}

pub struct AppState {
    pub paths: AppPaths,
    pub settings: Mutex<Settings>,
    pub session: Mutex<Session>,
    pub processing: Mutex<Option<PipelineProgress>>,
    /// The last error, shown in the tray until the next success.
    pub error: Mutex<Option<String>>,
    pub jobs: Sender<Job>,
    pub vault: Mutex<crate::vaultsync::VaultLink>,
    pub downloading: AtomicBool,
    pub cancel_download: AtomicBool,
    /// The last progress of the running download (for a page that opens later).
    pub last_download: Mutex<Option<lm_core::types::DownloadProgress>>,
    /// Why summaries cannot be written now. Updated by `models::refresh_summary_problem`.
    pub summary_problem: Mutex<Option<String>>,
    /// Action items deleted since the start of the app, for **Undo**: (meeting, task) -> line.
    pub deleted_actions: Mutex<std::collections::HashMap<(String, String), lm_vault::actions::DeletedLine>>,
    /// "Ask" chats of the review window: id -> earlier questions and answers.
    pub conversations: Mutex<std::collections::HashMap<String, Vec<lm_llm::Message>>>,
}

impl AppState {
    pub fn new(paths: AppPaths, settings: Settings, jobs: Sender<Job>) -> Self {
        Self {
            paths,
            settings: Mutex::new(settings),
            session: Mutex::new(Session::Idle),
            processing: Mutex::new(None),
            error: Mutex::new(None),
            jobs,
            vault: Default::default(),
            downloading: AtomicBool::new(false),
            cancel_download: AtomicBool::new(false),
            last_download: Mutex::new(None),
            summary_problem: Mutex::new(None),
            deleted_actions: Mutex::new(std::collections::HashMap::new()),
            conversations: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    /// The state for the tray icon and the UI (section 13).
    pub fn recording_state(&self) -> RecordingState {
        match &*lock(&self.session) {
            Session::Consent(c) => return RecordingState::WaitingForConsent { title: c.title.clone() },
            Session::Recording(a) => {
                return RecordingState::Recording {
                    lm_id: a.lm_id.clone(),
                    title: a.title.clone(),
                    started_at: a.started_at.clone(),
                };
            }
            Session::Idle => {}
        }
        if let Some(p) = lock(&self.processing).clone() {
            return RecordingState::Processing { lm_id: p.lm_id, step: p.step, percent: p.percent };
        }
        if let Some(message) = lock(&self.error).clone() {
            return RecordingState::Error { message };
        }
        RecordingState::Idle
    }

    pub fn is_recording(&self) -> bool {
        matches!(&*lock(&self.session), Session::Recording(_))
    }

    pub fn recording_id(&self) -> Option<String> {
        match &*lock(&self.session) {
            Session::Recording(a) => Some(a.lm_id.clone()),
            _ => None,
        }
    }

    pub fn status_processing(&self) -> Option<PipelineProgress> {
        lock(&self.processing).clone()
    }

    /// Seconds of the running recording.
    pub fn recording_seconds(&self) -> Option<u64> {
        match &*lock(&self.session) {
            Session::Recording(a) => Some(a.started.elapsed().as_secs()),
            _ => None,
        }
    }

    pub fn status(&self) -> AppStatus {
        let settings = self.settings();
        let missing_models =
            lm_pipeline::models::status(&settings).into_iter().filter(|m| !m.installed).map(|m| m.name).collect();
        AppStatus {
            recording: self.recording_state(),
            needs_setup: settings.needs_setup(),
            data_root: self.paths.root.display().to_string(),
            settings_file: self.paths.settings_file.display().to_string(),
            vault_warning: settings.vault_dir().and_then(|v| cloud_sync_warning(&v)),
            vault_problem: lock(&self.vault).problem(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            missing_models,
            summary_problem: lock(&self.summary_problem).clone(),
            pending_meetings: lm_pipeline::list_pending(&self.paths).len() as u32,
            processing: lock(&self.processing).clone(),
            last_meeting_uri: self.last_meeting().and_then(|(_, uri)| uri),
        }
    }

    /// The newest meeting in the index: `(lm_id, obsidian:// link)`.
    pub fn last_meeting(&self) -> Option<(String, Option<String>)> {
        let index = lm_index::Index::open(&self.paths.index_db).ok()?;
        let m = index.meetings().ok()?.into_iter().next()?;
        let uri = lm_pipeline::service::obsidian_uri_for(&self.settings(), std::path::Path::new(&m.note_path));
        Some((m.lm_id, uri))
    }
}

/// Locks a mutex. A poisoned lock still holds valid data here, so use it.
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
