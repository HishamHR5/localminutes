//! The processing pipeline after a meeting (section 8): transcript, speaker
//! naming, summary, vault notes, index, audio compression.
//!
//! Failures that can heal (no summary model, vault not available) leave a
//! marker in `~/LocalMinutes/pending/`; [`retry_pending`] continues later.

pub mod ask;
pub mod audio;
pub mod models;
pub mod playback;
pub mod service;
pub mod speakers;
pub mod transcribe;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lm_capture::{ME, OTHERS, SessionInfo};
use lm_core::Settings;
use lm_core::paths::AppPaths;
use lm_core::summary::Summary;
use lm_core::transcript::TranscriptFile;
use lm_index::sync::Syncer;
use lm_index::{Embedder, Index, VoiceprintStore};
use lm_llm::Engine;
use lm_llm::summary::{Line, SummaryRequest};
use lm_vault::{MeetingMeta, MeetingWrite, Status, SummaryContent, Turn, Vault, VaultState};
use serde::{Deserialize, Serialize};

pub use transcribe::load_transcript;

pub const SUMMARY_JSON: &str = "summary.json";
/// Two turns of one speaker with a smaller gap become one turn (step 6).
const JOIN_GAP_MS: u64 = 1_500;
const DASHBOARD_MARKER: &str = ".dashboard_created";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Transcribe,
    Diarize,
    Speakers,
    Summary,
    Notes,
    Index,
    Done,
}

impl Step {
    /// Rough share of the total work before this step (for one progress bar).
    pub fn base_percent(self) -> u8 {
        match self {
            Self::Transcribe => 0,
            Self::Diarize => 45,
            Self::Speakers => 60,
            Self::Summary => 62,
            Self::Notes => 90,
            Self::Index => 94,
            Self::Done => 100,
        }
    }
}

/// `(step, percent within the step)`.
pub type Progress<'a> = &'a (dyn Fn(Step, u8) + Sync);

pub fn no_progress(_: Step, _: u8) {}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Outcome {
    pub lm_id: String,
    pub title: String,
    pub meeting_note: Option<PathBuf>,
    pub vault_name: Option<String>,
    /// The note path inside the vault (for `obsidian://open`).
    pub note_in_vault: Option<PathBuf>,
    /// Why the summary is not there yet.
    pub summary_pending: Option<String>,
    /// Why the notes are not in the vault yet.
    pub vault_pending: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingMarker {
    pub lm_id: String,
    pub audio_dir: PathBuf,
    pub reason: String,
    pub since: String,
}

pub struct Ctx<'a> {
    pub settings: &'a Settings,
    pub paths: &'a AppPaths,
}

/// The folder for new recordings (setting `audio_location`).
pub fn audio_root(paths: &AppPaths, settings: &Settings) -> Result<PathBuf> {
    match settings.audio_location {
        lm_core::settings::AudioLocation::Outside => Ok(paths.audio_dir.clone()),
        lm_core::settings::AudioLocation::Vault => {
            Ok(settings.vault_dir().context("audio_location = vault, but vault_path is not set")?.join("_audio"))
        }
    }
}

/// `Meeting HH:MM` is the default title: the LLM title can replace it.
pub fn is_default_title(title: &str) -> bool {
    let t = title.trim();
    t.is_empty()
        || t.strip_prefix("Meeting ")
            .is_some_and(|hm| hm.len() == 5 && hm.as_bytes()[2] == b':' && hm.chars().filter(|c| c.is_ascii_digit()).count() == 4)
}

/// Runs the full pipeline on a recording folder (also a re-process).
pub fn process(ctx: &Ctx, dir: &Path, progress: Progress) -> Result<Outcome> {
    let t = transcribe::run(ctx.settings, dir, progress)?;
    finish(ctx, dir, &t, false, progress)
}

/// Joins turns of one speaker with a gap under 1.5 s and numbers the blocks.
pub fn build_turns(t: &TranscriptFile, names: &speakers::SpeakerNames) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for u in &t.utterances {
        let name = names.get(u.speaker).name.clone();
        if let Some(last) = turns.last_mut()
            && last.speaker == name
            && u.start_ms.saturating_sub(last.end_ms) < JOIN_GAP_MS
        {
            last.text.push(' ');
            last.text.push_str(u.text.trim());
            last.end_ms = last.end_ms.max(u.end_ms);
            continue;
        }
        turns.push(Turn {
            block_id: String::new(),
            start_ms: u.start_ms,
            end_ms: u.end_ms,
            speaker: name,
            text: u.text.trim().to_string(),
        });
    }
    for (i, t) in turns.iter_mut().enumerate() {
        t.block_id = lm_vault::render::block_id(i + 1);
    }
    turns
}

struct MeetingInfo {
    lm_id: String,
    title: String,
    date: String,
    start: String,
    end: String,
    duration_min: i64,
    app: String,
}

fn meeting_info(dir: &Path, t: &TranscriptFile) -> MeetingInfo {
    let session = SessionInfo::load(dir).ok();
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&chrono::Local));
    let started =
        session.as_ref().and_then(|s| parse(&s.started_at)).or_else(|| parse(&t.created_at)).unwrap_or_else(chrono::Local::now);
    let ended = session
        .as_ref()
        .and_then(|s| s.ended_at.as_deref().and_then(parse))
        .unwrap_or(started + chrono::Duration::milliseconds(t.duration_ms as i64));
    let title = session
        .as_ref()
        .map(|s| s.title.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Meeting {}", started.format("%H:%M")));
    MeetingInfo {
        lm_id: t.lm_id.clone(),
        title,
        date: started.format("%Y-%m-%d").to_string(),
        start: started.format("%H:%M").to_string(),
        end: ended.format("%H:%M").to_string(),
        duration_min: ((t.duration_ms + 30_000) / 60_000) as i64,
        app: session.map(|s| s.app.as_str().to_string()).unwrap_or_else(|| "teams".into()),
    }
}

/// The warning for a recording with an empty track (see [`lm_capture::watch`]).
pub fn sound_warning(dir: &Path) -> Option<String> {
    lm_capture::watch::empty_track_warning(&SessionInfo::load(dir).ok()?)
}

fn pending_path(paths: &AppPaths, lm_id: &str) -> PathBuf {
    paths.pending_dir.join(format!("{lm_id}.json"))
}

fn write_pending(paths: &AppPaths, lm_id: &str, dir: &Path, reason: &str) -> Result<()> {
    let m = PendingMarker {
        lm_id: lm_id.into(),
        audio_dir: dir.to_path_buf(),
        reason: reason.into(),
        since: chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
    };
    lm_core::fsutil::atomic_write(&pending_path(paths, lm_id), serde_json::to_string_pretty(&m)?.as_bytes())
}

pub fn list_pending(paths: &AppPaths) -> Vec<PendingMarker> {
    let Ok(rd) = std::fs::read_dir(&paths.pending_dir) else { return Vec::new() };
    let mut out: Vec<PendingMarker> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str(&t).ok())
        .collect();
    out.sort_by(|a, b| a.since.cmp(&b.since));
    out
}

pub struct EngineEmbedder {
    engine: Engine,
    model: String,
    /// The key of the vectors in the index. The vectors of Ollama (used
    /// before 2026-12-31) are different, so the engine is part of the key.
    key: String,
}

impl Embedder for EngineEmbedder {
    // The key on purpose, not the model name: see `key`.
    #[allow(clippy::misnamed_getters)]
    fn model(&self) -> &str {
        &self.key
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.engine.embed(&self.model, texts)
    }
}

/// The search model, or `None` when it is not installed.
pub fn embedder(settings: &Settings) -> Option<EngineEmbedder> {
    let model = match settings.embedding_model.trim() {
        own if lm_llm::models::is_own_model(own) => own,
        _ => lm_llm::models::SEARCH_MODEL.id,
    }
    .to_string();
    lm_llm::models::installed_path(&settings.models_dir, &model)?;
    Some(EngineEmbedder { engine: Engine::new(&settings.models_dir), key: format!("{model}@llama.cpp"), model })
}

fn summarize(settings: &Settings, turns: &[Turn], info: &MeetingInfo, duration_ms: u64) -> std::result::Result<Summary, String> {
    if settings.llm_model.trim().is_empty() {
        return Err("No summary model is selected. Open Models and download one.".into());
    }
    if turns.is_empty() {
        return Err("The recording has no speech.".into());
    }
    let engine = Engine::new(&settings.models_dir);
    let lines: Vec<Line> =
        turns.iter().map(|t| Line { start_ms: t.start_ms, speaker: t.speaker.clone(), text: t.text.clone() }).collect();
    let req = SummaryRequest {
        model: &settings.llm_model,
        lines: &lines,
        duration_ms,
        date: &info.date,
        max_ctx: settings.processing_speed.max_llm_context(),
        unload_after: settings.processing_speed == lm_core::settings::ProcessingSpeed::Gentle,
    };
    lm_llm::summary::summarize(&engine, &req).map_err(|e| {
        if lm_llm::is_not_installed(&e) || lm_llm::is_unavailable(&e) {
            e.root_cause().to_string()
        } else {
            format!("The summary failed ({e:#}). The app tries again later.")
        }
    })
}

/// The person names in the `speakers` list of the meeting note.
fn speakers_in_note(notes: &[lm_vault::NoteRef], lm_id: &str) -> Vec<String> {
    let note = notes.iter().find(|n| n.kind == lm_vault::NoteKind::Meeting && n.lm_id.as_deref() == Some(lm_id));
    note.and_then(|n| std::fs::read_to_string(&n.path).ok())
        .and_then(|text| lm_vault::frontmatter::parse(&text).ok())
        .map(|fm| lm_vault::frontmatter::get_list(&fm, "speakers").iter().map(|s| lm_vault::scan::link_target(s)).collect())
        .unwrap_or_default()
}

/// Steps 5-11 from an existing `transcript.json`. With `reuse_summary`, an
/// existing `summary.json` is used (a retry); else a new summary is made.
pub fn finish(ctx: &Ctx, dir: &Path, t: &TranscriptFile, reuse_summary: bool, progress: Progress) -> Result<Outcome> {
    let settings = ctx.settings;
    let info = meeting_info(dir, t);
    let mut outcome = Outcome {
        lm_id: info.lm_id.clone(),
        title: info.title.clone(),
        meeting_note: None,
        vault_name: None,
        note_in_vault: None,
        summary_pending: None,
        vault_pending: None,
    };
    let vault = match Vault::from_settings(settings).and_then(|v| v.check_available().map(|_| v)) {
        Ok(v) => v,
        Err(e) => {
            let reason = format!("{e:#}");
            tracing::warn!(lm_id = %info.lm_id, reason, "vault not available; notes wait in pending");
            write_pending(ctx.paths, &info.lm_id, dir, &reason)?;
            outcome.vault_pending = Some(reason);
            return Ok(outcome);
        }
    };
    outcome.vault_name = vault.root.file_name().map(|n| n.to_string_lossy().into_owned());

    progress(Step::Speakers, 0);
    // The watcher can change people and voiceprints meanwhile: hold the store
    // lock while this step reads and writes them (not during the summary).
    let guard = service::store_lock();
    let mut notes = vault.scan();
    let mut store = VoiceprintStore::load(&ctx.paths.voiceprints_backup)?;
    let mut state = VaultState::load(dir);
    let in_note = speakers_in_note(&notes, &info.lm_id);
    let voices =
        speakers::MeetingVoices { transcript: t, saved: &state.voices, in_note: &in_note, add_samples: !state.voiceprints_added };
    let names = speakers::name_speakers(
        &vault,
        &mut notes,
        &mut store,
        &voices,
        &settings.my_name,
        settings.speaker_similarity_threshold,
    )?;
    state.voices = speakers::saved_voices(t, &names);
    store.save(&ctx.paths.voiceprints_backup)?;
    state.voiceprints_added = true;
    state.save(dir)?;
    drop(guard);
    let turns = build_turns(t, &names);

    progress(Step::Summary, 0);
    let summary_file = dir.join(SUMMARY_JSON);
    let summary = if reuse_summary && summary_file.exists() {
        lm_llm::summary::load(&summary_file).map_err(|e| e.to_string())
    } else {
        let s = summarize(settings, &turns, &info, t.duration_ms);
        if let Ok(s) = &s {
            lm_core::fsutil::atomic_write(&summary_file, serde_json::to_string_pretty(s)?.as_bytes())?;
        }
        s
    };

    progress(Step::Notes, 0);
    let _guard = service::store_lock();
    let notes = vault.scan();
    let mut people: Vec<speakers::Person> = Vec::new();
    for t in &turns {
        if let Some(p) = std::iter::once(&names.me).chain(names.map.iter().map(|(_, p)| p)).find(|p| p.name == t.speaker)
            && !people.contains(p)
        {
            people.push(p.clone());
        }
    }
    let audio = |track: &str| audio::track_file(dir, track).map(|p| audio::display_path(&p)).unwrap_or_default();
    let mut w = MeetingWrite {
        meta: MeetingMeta {
            lm_id: info.lm_id.clone(),
            title: info.title.clone(),
            date: info.date.clone(),
            start: info.start.clone(),
            end: info.end.clone(),
            duration_min: info.duration_min,
            app: info.app.clone(),
            status: if summary.is_ok() { Status::Processed } else { Status::Processing },
            speakers: people.iter().map(|p| p.name.clone()).collect(),
            transcript_name: String::new(),
            audio_others: audio(OTHERS),
            audio_me: audio(ME),
            llm_model: settings.llm_model.clone(),
        },
        title_is_default: is_default_title(&info.title),
        turns: &turns,
        summary: match &summary {
            Ok(s) => SummaryContent::Ready(s),
            Err(reason) => SummaryContent::Pending(reason.clone()),
        },
        warning: sound_warning(dir),
    };
    let written = vault.write_meeting(&mut w, &notes, &mut state)?;
    state.save(dir)?;
    // A person note can move while the summary runs (a rename in Obsidian).
    for p in people.iter_mut() {
        if let Some(n) = notes.iter().find(|n| n.lm_person_id.as_deref() == Some(p.lm_person_id.as_str())) {
            p.path = n.path.clone();
        }
        vault.add_meeting_link(&p.path, &written.meeting_name, written.old_meeting_name.as_deref())?;
    }
    let marker = ctx.paths.root.join(DASHBOARD_MARKER);
    if !marker.exists() {
        vault.ensure_dashboard()?;
        std::fs::write(&marker, b"")?;
    }
    outcome.title = written.title.clone();
    outcome.meeting_note = Some(written.meeting_path.clone());
    outcome.note_in_vault = written.meeting_path.strip_prefix(&vault.root).ok().map(Path::to_path_buf);

    // Compress after success; the WAV files stay until then.
    if summary.is_ok() && settings.compress_audio && audio::wav_path(dir, OTHERS).exists() {
        match audio::compress(dir) {
            Ok(()) => {
                let keys = [("audio_others", audio(OTHERS).into()), ("audio_me", audio(ME).into())];
                lm_vault::update_file(&written.meeting_path, |text| Ok(Some(lm_vault::frontmatter::set_keys(text, &keys))))?;
            }
            Err(e) => tracing::warn!(error = %e, "audio compression failed; WAV files kept"),
        }
    }

    // Your voice for the player, as loud as the other voices. The player makes it later if this fails.
    if summary.is_ok()
        && let Err(e) = playback::voice_file(dir)
    {
        tracing::warn!(error = %e, "cannot make the playback file of the microphone track");
    }

    progress(Step::Index, 0);
    let mut changed = vec![written.meeting_path.clone(), written.transcript_path.clone()];
    changed.extend(people.iter().map(|p| p.path.clone()));
    if let Err(e) = index_changes(ctx, &vault, &changed) {
        tracing::warn!(error = %e, "index update failed; run: localminutes reindex --full");
    }

    match &summary {
        Ok(_) => {
            let _ = std::fs::remove_file(pending_path(ctx.paths, &info.lm_id));
        }
        Err(reason) => {
            write_pending(ctx.paths, &info.lm_id, dir, reason)?;
            outcome.summary_pending = Some(reason.clone());
        }
    }
    progress(Step::Done, 100);
    Ok(outcome)
}

fn index_changes(ctx: &Ctx, vault: &Vault, changed: &[PathBuf]) -> Result<()> {
    let mut store = VoiceprintStore::load(&ctx.paths.voiceprints_backup)?;
    let store = &mut store;
    let mut index = Index::open(&ctx.paths.index_db)?;
    let emb = embedder(ctx.settings);
    let mut sync = Syncer {
        vault,
        index: &mut index,
        voiceprints: store,
        voiceprints_path: &ctx.paths.voiceprints_backup,
        embedder: emb.as_ref().map(|e| e as &dyn Embedder),
    };
    sync.apply(changed, &[])?;
    index.sync_voiceprints(store)?;
    Ok(())
}

/// Continues every pending meeting whose problem is gone now.
pub fn retry_pending(ctx: &Ctx, progress: Progress) -> Vec<(PendingMarker, Result<Outcome>)> {
    let mut out = Vec::new();
    for m in list_pending(ctx.paths) {
        let dir = &m.audio_dir;
        let result = match load_transcript(dir) {
            Ok(t) => finish(ctx, dir, &t, true, progress),
            Err(_) => process(ctx, dir, progress),
        };
        out.push((m, result));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_titles() {
        assert!(is_default_title("Meeting 18:30"));
        assert!(is_default_title(""));
        assert!(!is_default_title("Meeting with Asha"));
        assert!(!is_default_title("Team sync"));
    }
}
