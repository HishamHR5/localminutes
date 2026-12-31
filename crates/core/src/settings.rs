//! User settings, stored as TOML in `~/LocalMinutes/settings.toml`.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::fsutil::atomic_write;
use crate::paths::{AppPaths, expand_tilde};

/// Where the WAV and compressed audio files go (section 9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "lowercase")]
#[ts(export, export_to = "types.ts")]
pub enum AudioLocation {
    /// `~/LocalMinutes/audio/<lm_id>/`
    #[default]
    Outside,
    /// `<vault>/_audio/<lm_id>/`
    Vault,
}

/// Format of action items in the meeting note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "kebab-case")]
#[ts(export, export_to = "types.ts")]
pub enum TasksFormat {
    /// `- [ ] Task 📅 2026-12-18` (Obsidian Tasks plugin format)
    #[default]
    ObsidianTasks,
    Plain,
}

/// The app you read the notes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "kebab-case")]
#[ts(export, export_to = "types.ts")]
pub enum NotesApp {
    /// `vault_path` is an Obsidian vault: links open in Obsidian.
    #[default]
    Obsidian,
    /// `vault_path` is a normal folder: links open the Markdown file in the
    /// default app for `.md` files. The review window shows everything.
    Folder,
}

/// When the app processes a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "kebab-case")]
#[ts(export, export_to = "types.ts")]
pub enum ProcessWhen {
    /// Right after each meeting, also while the next meeting records.
    RightAway,
    /// After the meeting, only while no meeting records. A recording that
    /// starts pauses the processing until the recording stops.
    #[default]
    WhenNotRecording,
}

/// How hard the processing works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "kebab-case")]
#[ts(export, export_to = "types.ts")]
pub enum ProcessingSpeed {
    /// As fast as possible: all performance cores.
    #[default]
    Normal,
    /// Slower, less load and heat: efficiency cores (macOS background
    /// priority), fewer speech threads, a smaller LLM context, and the LLM
    /// is unloaded right after the summary.
    Gentle,
}

impl ProcessingSpeed {
    /// Threads for speech to text.
    pub fn asr_threads(self) -> i32 {
        match self {
            Self::Normal => std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32,
            Self::Gentle => 2,
        }
    }

    /// Largest LLM context for the summary (tokens). A smaller context uses
    /// less memory; long meetings are then summarized in parts.
    pub fn max_llm_context(self) -> u32 {
        match self {
            Self::Normal => 32_768,
            Self::Gentle => 16_384,
        }
    }
}

/// Speech-to-text model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Default)]
#[serde(rename_all = "kebab-case")]
#[ts(export, export_to = "types.ts")]
pub enum AsrModel {
    /// Parakeet TDT 0.6B v3 int8 (English and 24 other European languages).
    #[default]
    ParakeetTdtV3,
    /// Parakeet TDT 0.6B v2 int8 (English only).
    ParakeetTdtV2,
    /// Whisper large-v3-turbo int8 (99 languages).
    WhisperLargeV3Turbo,
    /// SenseVoice small int8 (Chinese, English, Japanese, Korean, Cantonese).
    SenseVoice,
    /// Moonshine base int8 (English only, small and fast).
    MoonshineBaseEn,
}

impl AsrModel {
    /// All speech models, in the order the app shows them.
    pub const ALL: [AsrModel; 5] = [
        AsrModel::ParakeetTdtV3,
        AsrModel::ParakeetTdtV2,
        AsrModel::WhisperLargeV3Turbo,
        AsrModel::SenseVoice,
        AsrModel::MoonshineBaseEn,
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, deny_unknown_fields)]
#[ts(export, export_to = "types.ts")]
pub struct Settings {
    /// Name of the person note with `is_me: true`.
    pub my_name: String,
    /// Obsidian vault folder. Required before the first recording.
    #[ts(type = "string | null")]
    pub vault_path: Option<PathBuf>,
    /// Folder for meeting notes, relative to the vault. Subfolders `YYYY/MM`.
    pub meetings_folder: String,
    /// Folder for person notes, relative to the vault.
    pub people_folder: String,
    pub audio_location: AudioLocation,
    /// Placeholders: `{date}`, `{title}`.
    pub note_name_template: String,
    pub tasks_format: TasksFormat,

    /// Start recording when a meeting app uses the microphone (Teams, and the
    /// apps below that are switched on).
    pub auto_record: bool,
    /// Show a consent prompt before each automatic recording.
    pub ask_before_recording: bool,
    /// Stop when the meeting app does not use the mic for this many seconds.
    pub stop_timeout_secs: u32,
    /// Also detect calls in a web browser (Google Meet). The app always asks
    /// before it records a browser call: it cannot see which site uses the mic.
    pub detect_browser_meetings: bool,
    /// Detect calls in the Zoom desktop app.
    pub detect_zoom: bool,
    /// Detect calls in the WhatsApp desktop app. The app always asks before it
    /// records a WhatsApp call, and voice messages do not count as calls.
    pub detect_whatsapp: bool,

    pub asr_model: AsrModel,
    /// `auto` or a language code such as `en` or `de`.
    pub language: String,
    /// Model for summaries and Ask: a name of the Models page. Empty means "not selected".
    pub llm_model: String,
    pub embedding_model: String,
    /// Cosine similarity for a voiceprint match.
    pub speaker_similarity_threshold: f32,

    /// Convert WAV to a compressed format after processing.
    pub compress_audio: bool,
    /// Delete audio after this many days (notes stay). `None` keeps audio.
    pub audio_retention_days: Option<u32>,
    /// Folder with the downloaded speech models.
    #[ts(type = "string")]
    pub models_dir: PathBuf,

    /// The app you read the notes in (Obsidian, or none: a normal folder).
    pub notes_app: NotesApp,
    /// When the app processes a recording.
    pub process_when: ProcessWhen,
    /// How hard the processing works.
    pub processing_speed: ProcessingSpeed,
}

/// Keys that older versions wrote. They are ignored, and the next save removes them.
const REMOVED_KEYS: &[&str] = &["ollama_url"];

impl Settings {
    /// Default values. `models_dir` comes from the data root.
    pub fn defaults_for(paths: &AppPaths) -> Self {
        Self {
            my_name: String::new(),
            vault_path: None,
            meetings_folder: "Meetings".into(),
            people_folder: "People".into(),
            audio_location: AudioLocation::Outside,
            note_name_template: "{date} {title}".into(),
            tasks_format: TasksFormat::ObsidianTasks,
            auto_record: true,
            ask_before_recording: true,
            stop_timeout_secs: 60,
            detect_browser_meetings: true,
            detect_zoom: true,
            detect_whatsapp: true,
            asr_model: AsrModel::ParakeetTdtV3,
            language: "auto".into(),
            llm_model: String::new(),
            embedding_model: "nomic-embed-text".into(),
            speaker_similarity_threshold: 0.70,
            compress_audio: true,
            audio_retention_days: None,
            models_dir: paths.models_dir.clone(),
            notes_app: NotesApp::Obsidian,
            process_when: ProcessWhen::WhenNotRecording,
            processing_speed: ProcessingSpeed::Normal,
        }
    }

    /// Reads the settings file. If it does not exist, writes the defaults first.
    /// Returns `true` as the second value when the file was created.
    pub fn load_or_create(paths: &AppPaths) -> Result<(Self, bool)> {
        if paths.settings_file.exists() {
            return Ok((Self::load(paths)?, false));
        }
        let s = Self::defaults_for(paths);
        s.save(paths)?;
        Ok((s, true))
    }

    pub fn load(paths: &AppPaths) -> Result<Self> {
        let text = std::fs::read_to_string(&paths.settings_file)
            .with_context(|| format!("cannot read {}", paths.settings_file.display()))?;
        Self::from_toml(&text, paths).with_context(|| format!("invalid settings file {}", paths.settings_file.display()))
    }

    /// Parses TOML. Keys that are missing get their default value.
    pub fn from_toml(text: &str, paths: &AppPaths) -> Result<Self> {
        // `#[serde(default)]` uses `Default`, which has no data root.
        // Fill the root-dependent default after the parse.
        let mut table: toml::Table = toml::from_str(text)?;
        // Keys of older versions.
        for old in REMOVED_KEYS {
            table.remove(*old);
        }
        let mut s: Self = table.try_into()?;
        if s.models_dir.as_os_str().is_empty() {
            s.models_dir = paths.models_dir.clone();
        }
        Ok(s)
    }

    /// Validates, then writes the file atomically.
    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        let problems = self.validate();
        if !problems.is_empty() {
            anyhow::bail!("settings are not valid: {}", problems.join("; "));
        }
        let body = toml::to_string_pretty(self)?;
        let text = format!(
            "# LocalMinutes settings. The app rewrites this file when you save settings in the app.\n\
             # Missing keys get their default value.\n\n{body}"
        );
        atomic_write(&paths.settings_file, text.as_bytes())
    }

    /// Returns a list of problems. An empty list means the settings are valid.
    /// A missing vault path is not a problem here; see [`Settings::needs_setup`].
    pub fn validate(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (key, value) in [("meetings_folder", &self.meetings_folder), ("people_folder", &self.people_folder)] {
            if let Err(e) = check_vault_subfolder(value) {
                problems.push(format!("{key}: {e}"));
            }
        }
        if self.meetings_folder.trim() == self.people_folder.trim() {
            problems.push("meetings_folder and people_folder must be different".into());
        }
        if !self.note_name_template.contains("{title}") {
            problems.push("note_name_template must contain {title}".into());
        }
        if !(10..=3600).contains(&self.stop_timeout_secs) {
            problems.push("stop_timeout_secs must be between 10 and 3600".into());
        }
        if !(0.0..=1.0).contains(&self.speaker_similarity_threshold) {
            problems.push("speaker_similarity_threshold must be between 0.0 and 1.0".into());
        }
        if self.embedding_model.trim().is_empty() {
            problems.push("embedding_model must not be empty".into());
        }
        if self.audio_retention_days == Some(0) {
            problems.push("audio_retention_days must be 1 or more (remove the key to keep audio)".into());
        }
        if let Some(v) = &self.vault_path {
            if !v.is_absolute() && !v.starts_with("~") {
                problems.push("vault_path must be an absolute path".into());
            }
            if v.components().any(|c| c.as_os_str() == ".obsidian") {
                problems.push("vault_path must not be inside .obsidian".into());
            }
        }
        problems
    }

    /// `true` when the user must still enter required values (first start).
    pub fn needs_setup(&self) -> bool {
        self.vault_path.is_none() || self.my_name.trim().is_empty()
    }

    /// The vault folder with `~` expanded.
    pub fn vault_dir(&self) -> Option<PathBuf> {
        self.vault_path.as_deref().map(expand_tilde)
    }
}

impl Default for Settings {
    /// Defaults with an empty `models_dir`. [`Settings::from_toml`] fills it.
    fn default() -> Self {
        let mut s = Self::defaults_for(&AppPaths::with_root(""));
        s.models_dir = PathBuf::new();
        s
    }
}

/// A vault subfolder must be a plain relative path that stays inside the
/// vault and does not touch the Obsidian config folder (hard constraint 8).
fn check_vault_subfolder(value: &str) -> Result<(), String> {
    let v = value.trim();
    if v.is_empty() {
        return Err("must not be empty".into());
    }
    let p = Path::new(v);
    for c in p.components() {
        match c {
            Component::Normal(s) if s == ".obsidian" => {
                return Err("must not be inside .obsidian".into());
            }
            Component::Normal(_) => {}
            _ => return Err("must be a relative path inside the vault, without '..'".into()),
        }
    }
    Ok(())
}

/// Returns a warning when the vault is in a folder that a cloud service syncs.
/// The app does not block this (section 9.1).
pub fn cloud_sync_warning(vault: &Path) -> Option<String> {
    let real = vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf());
    let text = real.to_string_lossy().replace('\\', "/");
    let provider = if text.contains("/Library/Mobile Documents/") || text.contains("/iCloudDrive/") {
        Some("iCloud Drive")
    } else {
        // Split the text, not the `Path`, so Windows paths also work on macOS tests.
        text.split('/').find_map(|name| {
            if name == "Dropbox" || name.starts_with("Dropbox-") || name.starts_with("Dropbox (") {
                Some("Dropbox")
            } else if name.starts_with("OneDrive") {
                Some("OneDrive")
            } else if name.starts_with("GoogleDrive") || name == "Google Drive" || name == "My Drive" {
                Some("Google Drive")
            } else {
                None
            }
        })
    }
    .or_else(|| text.contains("/Library/CloudStorage/").then_some("a cloud storage service"));
    provider.map(|p| format!("Notes in this folder go to the cloud ({p})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, AppPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let p = AppPaths::with_root(tmp.path().join("LM"));
        (tmp, p)
    }

    #[test]
    fn defaults_are_valid_and_need_setup() {
        let (_t, p) = paths();
        let s = Settings::defaults_for(&p);
        assert!(s.validate().is_empty(), "{:?}", s.validate());
        assert!(s.needs_setup());
        assert!(s.ask_before_recording, "consent prompt must default to ON");
        assert_eq!(s.speaker_similarity_threshold, 0.70);
    }

    #[test]
    fn create_then_load_round_trip() {
        let (_t, p) = paths();
        let (mut s, created) = Settings::load_or_create(&p).unwrap();
        assert!(created);
        assert!(p.settings_file.is_file());
        s.my_name = "Hisham".into();
        s.vault_path = Some("/tmp/vault".into());
        s.audio_retention_days = Some(30);
        s.save(&p).unwrap();
        let (again, created) = Settings::load_or_create(&p).unwrap();
        assert!(!created);
        assert_eq!(again, s);
        assert!(!again.needs_setup());
    }

    #[test]
    fn missing_keys_get_defaults() {
        let (_t, p) = paths();
        let s = Settings::from_toml("my_name = \"A\"\n", &p).unwrap();
        assert_eq!(s.my_name, "A");
        assert_eq!(s.meetings_folder, "Meetings");
        assert_eq!(s.models_dir, p.models_dir);
    }

    #[test]
    fn unknown_keys_are_refused() {
        let (_t, p) = paths();
        assert!(Settings::from_toml("my_nmae = \"typo\"\n", &p).is_err());
    }

    #[test]
    fn keys_of_older_versions_are_ignored() {
        let (_t, p) = paths();
        let s = Settings::from_toml("my_name = \"Hisham\"\nollama_url = \"http://127.0.0.1:11434\"\n", &p).unwrap();
        assert_eq!(s.my_name, "Hisham");
        assert!(!toml::to_string(&s).unwrap().contains("ollama"));
        // Other unknown keys are still an error (a typing mistake).
        assert!(Settings::from_toml("my_nam = \"x\"\n", &p).is_err());
    }

    #[test]
    fn old_settings_files_get_the_new_detection_switches() {
        let (_t, p) = paths();
        // A file from a version before Zoom and WhatsApp support.
        let s = Settings::from_toml("my_name = \"Hisham\"\nauto_record = true\ndetect_browser_meetings = false\n", &p).unwrap();
        assert!(s.detect_zoom && s.detect_whatsapp);
        assert!(!s.detect_browser_meetings);
        let s = Settings::from_toml("detect_zoom = false\n", &p).unwrap();
        assert!(!s.detect_zoom && s.detect_whatsapp);
    }

    #[test]
    fn bad_folders_are_refused() {
        let (_t, p) = paths();
        for bad in ["", "../x", "/abs", ".obsidian", "a/.obsidian/b"] {
            let mut s = Settings::defaults_for(&p);
            s.meetings_folder = bad.into();
            assert!(!s.validate().is_empty(), "{bad:?} must be refused");
        }
        let mut s = Settings::defaults_for(&p);
        s.meetings_folder = "Work/Meetings".into();
        assert!(s.validate().is_empty());
    }

    #[test]
    fn cloud_warning() {
        assert!(cloud_sync_warning(Path::new("/Users/a/Library/Mobile Documents/iCloud~md~obsidian/Documents/V")).is_some());
        assert!(cloud_sync_warning(Path::new("/Users/a/Library/CloudStorage/Dropbox/V")).is_some());
        assert!(cloud_sync_warning(Path::new("/Users/a/Library/CloudStorage/OneDrive-Personal/V")).is_some());
        assert!(cloud_sync_warning(Path::new("/Users/a/Library/CloudStorage/GoogleDrive-a@b.c/My Drive/V")).is_some());
        assert!(cloud_sync_warning(Path::new("C:\\Users\\a\\OneDrive\\V")).is_some());
        assert!(cloud_sync_warning(Path::new("/Users/a/Documents/Vault")).is_none());
    }
}
