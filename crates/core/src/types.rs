//! Shared types.
//!
//! Types with `#[ts(export, export_to = "types.ts")]` are IPC payloads for the
//! Angular UI. `cargo test` writes them to one file:
//! `apps/desktop/ui/src/app/core/generated/types.ts` (see `.cargo/config.toml`).
//! Do not edit that file by hand.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Event names (section 15). The UI listens to these names.
pub mod events {
    pub const RECORDING_STATE_CHANGED: &str = "recording_state_changed";
    pub const CONSENT_REQUESTED: &str = "consent_requested";
    pub const PIPELINE_PROGRESS: &str = "pipeline_progress";
    pub const MEETING_PROCESSED: &str = "meeting_processed";
    pub const VAULT_CHANGED: &str = "vault_changed";
    pub const ASK_TOKEN: &str = "ask_token";
    pub const ASK_DONE: &str = "ask_done";
    pub const MODEL_DOWNLOAD_PROGRESS: &str = "model_download_progress";
    pub const ERROR: &str = "error";
    /// A `localminutes://open?meeting=…&t=…` link was opened.
    pub const OPEN_MEETING: &str = "open_meeting";
    /// A model was downloaded, deleted or selected.
    pub const MODELS_CHANGED: &str = "models_changed";
    /// Show a page of the main window. Payload: the path, for example "models".
    pub const NAVIGATE: &str = "navigate";
    /// The sound levels of the running recording, some times each second.
    pub const RECORDING_LEVELS: &str = "recording_levels";
}

/// State of the recorder. Also the tray icon state (section 13).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export, export_to = "types.ts")]
pub enum RecordingState {
    Idle,
    WaitingForConsent {
        title: String,
    },
    Recording {
        lm_id: String,
        title: String,
        /// RFC 3339 local time.
        started_at: String,
    },
    Processing {
        lm_id: String,
        step: String,
        percent: u8,
    },
    Error {
        message: String,
    },
}

/// Payload of the `recording_levels` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct RecordingLevels {
    /// Peak level of the meeting app since the last event (0.0-1.0).
    pub others: f32,
    /// Peak level of the microphone since the last event (0.0-1.0).
    pub me: f32,
    /// The track had sound at least one time since the start.
    pub others_heard: bool,
    pub me_heard: bool,
    /// The meeting app gives no sound: text for the user.
    pub warning: Option<String>,
}

/// Payload of `get_status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct AppStatus {
    pub recording: RecordingState,
    /// `true` until the user sets a vault path and a name.
    pub needs_setup: bool,
    pub data_root: String,
    pub settings_file: String,
    /// Cloud sync warning for the vault folder, if any.
    pub vault_warning: Option<String>,
    /// Why the app cannot open the vault now (macOS waits for the user's
    /// answer, no access, no folder), with the action for the user.
    pub vault_problem: Option<String>,
    pub version: String,
    /// Parts of the selected speech model that are not installed yet.
    pub missing_models: Vec<String>,
    /// Why summaries cannot be written now (no summary
    /// model). `None` when the summary model is ready or not checked yet.
    pub summary_problem: Option<String>,
    /// Meetings that wait for a summary model or for the vault.
    pub pending_meetings: u32,
    /// Processing that runs now (also while a new recording runs).
    pub processing: Option<PipelineProgress>,
    /// `obsidian://` link of the last processed meeting.
    pub last_meeting_uri: Option<String>,
}

/// Payload of the `pipeline_progress` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct PipelineProgress {
    pub lm_id: String,
    pub step: String,
    pub percent: u8,
}

/// Payload of the `consent_requested` event, and the data of the consent window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct ConsentRequest {
    pub title: String,
    /// Display name of the meeting app, for example "Microsoft Teams".
    pub app: String,
    /// `true` for a browser: the app cannot see if the call is Google Meet.
    pub browser: bool,
    /// Icon of the meeting app: a PNG in base64.
    pub icon: Option<String>,
}

/// Payload of the `meeting_processed` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct MeetingProcessed {
    pub lm_id: String,
    pub title: String,
    /// `obsidian://open?...` link of the meeting note, when it is in the vault.
    pub obsidian_uri: Option<String>,
    pub summary_pending: Option<String>,
    /// Voices in this meeting that have no name yet.
    pub unknown_voices: u32,
    pub vault_pending: Option<String>,
}

/// One speech model, for the settings window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct ModelStatus {
    pub name: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub installed: bool,
}

/// Payload of the `model_download_progress` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct DownloadProgress {
    /// `speech` or `summary`.
    pub kind: String,
    /// What the user clicked: a speech model ID or a summary model name.
    pub target: String,
    /// The part that downloads now (a speech model can have several parts).
    pub model: String,
    pub file: String,
    /// Bytes of all missing models: done and total.
    #[ts(type = "number")]
    pub done_bytes: u64,
    #[ts(type = "number")]
    pub total_bytes: u64,
    pub message: String,
    /// `true` in the last event. `error` is set when the download failed.
    pub finished: bool,
    pub error: Option<String>,
}

/// One speech model on the Models page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct SpeechModelInfo {
    pub id: crate::settings::AsrModel,
    pub name: String,
    pub languages: String,
    pub note: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub installed: bool,
    /// The model that the app uses for new meetings.
    pub selected: bool,
    pub recommended: bool,
}

/// Payload of `list_speech_models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct SpeechModels {
    pub models: Vec<SpeechModelInfo>,
    /// Voice activity and speaker detection: needed by every speech model.
    /// They download with the first speech model.
    #[ts(type = "number")]
    pub shared_size_bytes: u64,
    pub shared_installed: bool,
    pub models_dir: String,
}

/// One summary model on the Models page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct SummaryModelInfo {
    /// The name in the settings: `qwen3:8b`, or the file name of a model that
    /// the user added.
    pub name: String,
    #[ts(type = "number | null")]
    pub size_bytes: Option<u64>,
    /// Empty for a model that is not in the app's list.
    pub note: String,
    pub installed: bool,
    pub selected: bool,
    pub recommended: bool,
    /// `false` for a model that the user added. The app does not know if it
    /// can use tools (needed for Ask).
    pub in_catalog: bool,
    /// Not installed, but Ollama on this Mac has it: the app copies it
    /// without a download.
    pub in_ollama: bool,
}

/// Payload of `list_summary_models`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct SummaryModels {
    pub models: Vec<SummaryModelInfo>,
    /// The search model (embeddings), needed for "search by meaning".
    pub search: SummaryModelInfo,
    /// The folder for model files (`.gguf`) that the user adds.
    pub own_folder: String,
}

/// Result of `rebuild_index`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct IndexReport {
    pub meetings: u32,
    pub people: u32,
    pub merges: u32,
}

// ---------------------------------------------------------------------------
// Review app (section 14). All data comes from the index (a copy of the vault).
// ---------------------------------------------------------------------------

/// One meeting in the list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct MeetingItem {
    pub lm_id: String,
    pub title: String,
    /// `YYYY-MM-DD`
    pub date: String,
    pub start: Option<String>,
    #[ts(type = "number | null")]
    pub duration_min: Option<i64>,
    /// `recording`, `processing`, `processed` or `failed`.
    pub status: String,
    pub speakers: Vec<String>,
    pub obsidian_uri: Option<String>,
    /// Note names (Obsidian link targets): they resolve citations such as
    /// `[[<transcript_name>#^t-0005|00:20]]`.
    pub note_name: String,
    pub transcript_name: Option<String>,
}

/// Payload of `get_meeting`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct MeetingDetail {
    pub meeting: MeetingItem,
    /// The summary block as Markdown, without the managed-block markers.
    pub summary: Option<String>,
    pub action_items: Vec<ActionItemInfo>,
    pub transcript_uri: Option<String>,
    /// Absolute paths of the audio files (the UI turns them into asset URLs).
    pub audio_others: Option<String>,
    pub audio_me: Option<String>,
    /// A track of the recording is empty: text for the user.
    pub sound_warning: Option<String>,
}

/// One line of a transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct TranscriptLine {
    pub block_id: String,
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct PersonItem {
    pub lm_person_id: String,
    pub name: String,
    pub is_me: bool,
    /// Voice samples in the voiceprint (0 = no voiceprint).
    pub samples: u32,
    pub meetings: u32,
    pub obsidian_uri: Option<String>,
    /// A line of this person in a meeting that still has its audio.
    pub sample: Option<VoiceSample>,
}

/// Where to hear a person: a part of the audio of one meeting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct VoiceSample {
    pub lm_id: String,
    pub meeting_title: String,
    pub date: String,
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct SearchResult {
    pub lm_id: String,
    pub title: String,
    pub date: String,
    pub speaker: Option<String>,
    pub text: String,
    #[ts(type = "number | null")]
    pub start_ms: Option<i64>,
    pub obsidian_uri: Option<String>,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct ActionItemInfo {
    pub lm_id: String,
    pub ai_id: String,
    pub task: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub done: bool,
    pub date: String,
    pub meeting_title: String,
    pub obsidian_uri: Option<String>,
}

/// Payload of the `ask_token` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct AskToken {
    pub conversation_id: String,
    pub token: String,
}

/// Payload of the `ask_done` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct AskDone {
    pub conversation_id: String,
    pub text: String,
    /// `false` when the meetings have no data for the question.
    pub found: bool,
    pub error: Option<String>,
}

/// Payload of the `open_meeting` event (a `localminutes://open` link).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct OpenMeeting {
    pub lm_id: String,
    /// Play from this time. `None`: only show the meeting.
    #[ts(type = "number | null")]
    pub at_ms: Option<u64>,
}

/// Payload of the `error` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "types.ts")]
pub struct ErrorEvent {
    pub message: String,
}

// ---------------------------------------------------------------------------
// Domain types for the core traits (section 5). Not sent over IPC.
// ---------------------------------------------------------------------------

/// The meeting app. This is the `app:` value in the meeting note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeetingApp {
    /// Microsoft Teams desktop app (also Teams Free, which replaced Skype).
    Teams,
    /// A call in a web browser (Google Meet or another site).
    Meet,
    /// Zoom desktop app.
    Zoom,
    /// WhatsApp desktop app.
    WhatsApp,
}

impl MeetingApp {
    pub fn as_str(self) -> &'static str {
        match self {
            MeetingApp::Teams => "teams",
            MeetingApp::Meet => "meet",
            MeetingApp::Zoom => "zoom",
            MeetingApp::WhatsApp => "whatsapp",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            MeetingApp::Teams => "Microsoft Teams",
            MeetingApp::Meet => "Google Meet",
            MeetingApp::Zoom => "Zoom",
            MeetingApp::WhatsApp => "WhatsApp",
        }
    }
}

/// A web browser that can run Google Meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Chrome,
    Brave,
    Edge,
    Arc,
    Safari,
    Firefox,
}

impl Browser {
    /// Chrome first: it is the preferred browser when the choice is not clear.
    pub const ALL: [Browser; 6] =
        [Browser::Chrome, Browser::Brave, Browser::Edge, Browser::Arc, Browser::Safari, Browser::Firefox];

    pub fn display_name(self) -> &'static str {
        match self {
            Browser::Chrome => "Google Chrome",
            Browser::Brave => "Brave",
            Browser::Edge => "Microsoft Edge",
            Browser::Arc => "Arc",
            Browser::Safari => "Safari",
            Browser::Firefox => "Firefox",
        }
    }
}

/// What to record: the meeting app, and for a browser call the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTarget {
    Teams,
    Zoom,
    WhatsApp,
    Meet { browser: Browser },
}

impl AppTarget {
    /// Desktop meeting apps, in priority order (when two use the mic, the first wins).
    pub const DESKTOP: [AppTarget; 3] = [AppTarget::Teams, AppTarget::Zoom, AppTarget::WhatsApp];

    /// All targets: the desktop apps first, then the browsers.
    pub fn all() -> impl Iterator<Item = AppTarget> {
        Self::DESKTOP.into_iter().chain(Browser::ALL.into_iter().map(|browser| AppTarget::Meet { browser }))
    }

    pub fn app(self) -> MeetingApp {
        match self {
            AppTarget::Teams => MeetingApp::Teams,
            AppTarget::Zoom => MeetingApp::Zoom,
            AppTarget::WhatsApp => MeetingApp::WhatsApp,
            AppTarget::Meet { .. } => MeetingApp::Meet,
        }
    }

    pub fn is_browser(self) -> bool {
        matches!(self, AppTarget::Meet { .. })
    }

    /// The app always asks before it records, also when "Ask before recording"
    /// is off: in a browser it cannot see the site, and WhatsApp calls are
    /// personal calls.
    pub fn always_asks(self) -> bool {
        matches!(self, AppTarget::Meet { .. } | AppTarget::WhatsApp)
    }

    /// A call needs the microphone and the speaker at the same time. WhatsApp
    /// also uses the microphone alone for voice messages: these are not calls.
    pub fn call_needs_output(self) -> bool {
        matches!(self, AppTarget::WhatsApp)
    }

    /// The name in notifications and in the consent window. For a browser it is
    /// the browser name: the app cannot see which site uses the microphone.
    pub fn display_name(self) -> String {
        match self {
            AppTarget::Meet { browser } => browser.display_name().into(),
            other => other.app().display_name().into(),
        }
    }
}

/// Result of one `MeetingDetector::poll` when a meeting is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingSignal {
    pub app: MeetingApp,
    /// All PIDs of the meeting app (main and helper processes).
    pub pids: Vec<u32>,
    /// Window title, if the detector can read it without extra permissions.
    pub window_title: Option<String>,
}

/// Files that a capture session wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedFiles {
    /// Teams output audio (the other participants).
    pub others_wav: PathBuf,
    /// The local microphone.
    pub me_wav: PathBuf,
}

/// Which recorded track a segment comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Others,
    Me,
}

/// One word with its time. Times are in milliseconds from the track start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// One speech-to-text segment (one VAD speech region).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AsrSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// Word times, when the model gives them. Used to split a segment at a
    /// speaker change.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Word>,
}

/// One diarization segment with a local speaker ID (valid in one meeting only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiarSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub local_speaker: u32,
}

/// One speaker that diarization found in a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalSpeaker {
    pub local_speaker: u32,
    /// Mean voice embedding, L2-normalized (voiceprint candidate for M7).
    pub embedding: Vec<f32>,
    pub speech_ms: u64,
}

/// Result of diarization for one track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Diarization {
    pub segments: Vec<DiarSegment>,
    pub speakers: Vec<LocalSpeaker>,
}
