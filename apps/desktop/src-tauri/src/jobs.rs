//! Background work (section 8): one worker thread runs the jobs in order, so
//! two pipelines never run at the same time. A timer adds retries.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use lm_core::types::{IndexReport, MeetingProcessed, PipelineProgress, events};
use lm_pipeline::{Ctx, Outcome, Step};
use tauri::{AppHandle, Emitter, Manager};

use crate::notify;
use crate::state::{AppState, lock};
use crate::tray;

pub enum Job {
    /// A new recording, or one that the app found unfinished at startup.
    Process { dir: PathBuf },
    /// The tray action or the `reprocess_meeting` command.
    Reprocess { lm_id: String },
    /// Continue meetings that wait for a summary model or for the vault.
    RetryPending,
    /// Rebuild the index from the vault (startup).
    FullSync,
    /// Delete old audio (setting `audio_retention_days`).
    Retention,
}

const RETRY_EVERY: Duration = Duration::from_secs(5 * 60);
const RETENTION_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

pub fn run_worker(app: AppHandle, rx: Receiver<Job>) {
    for job in rx {
        let state = app.state::<AppState>();
        let result = match job {
            Job::Process { dir } => process(&app, &dir, false),
            Job::Reprocess { lm_id } => reprocess(&app, &lm_id),
            Job::RetryPending => retry_pending(&app),
            Job::FullSync => startup_sync(&app),
            Job::Retention => {
                let s = state.settings();
                lm_pipeline::service::apply_retention(&state.paths, &s).map(|v| {
                    if !v.is_empty() {
                        tracing::info!(folders = v.len(), "old audio deleted");
                    }
                })
            }
        };
        *lock(&state.processing) = None;
        if let Err(e) = result {
            let msg = format!("{e:#}");
            tracing::error!(error = %msg, "job failed");
            *lock(&state.error) = Some(msg.clone());
            let _ = app.emit(events::ERROR, lm_core::types::ErrorEvent { message: msg.clone() });
            notify::show(&app, "LocalMinutes: processing failed", &msg, None);
        }
        tray::refresh(&app);
    }
}

/// Startup work and the timers (section 16).
pub fn start_background(app: &AppHandle) {
    let _ = app.state::<AppState>().jobs.send(Job::FullSync);
    // The audio can be in the vault, and macOS can hold the first access to the
    // vault until the user allows it: not on the main thread.
    let (h, start) = (app.clone(), chrono::Local::now());
    let _ = std::thread::Builder::new().name("startup".into()).spawn(move || {
        let state = h.state::<AppState>();
        for dir in lm_pipeline::service::unfinished_recordings(&state.paths, &state.settings(), &[]) {
            // A recording of this run gets its own job when it stops.
            if started_after(&dir, start) {
                continue;
            }
            tracing::info!(dir = %dir.display(), "unfinished recording found; processing it");
            let _ = state.jobs.send(Job::Process { dir });
        }
        let _ = state.jobs.send(Job::RetryPending);
        let _ = state.jobs.send(Job::Retention);
    });
    let app = app.clone();
    let _ = std::thread::Builder::new().name("timers".into()).spawn(move || {
        let (mut last_retry, mut last_retention) = (Instant::now(), Instant::now());
        loop {
            std::thread::sleep(Duration::from_secs(30));
            let state = app.state::<AppState>();
            if last_retry.elapsed() >= RETRY_EVERY {
                last_retry = Instant::now();
                // The models folder can be on a disk that comes and goes.
                crate::models::refresh_summary_problem(&app);
                if !lm_pipeline::list_pending(&state.paths).is_empty() {
                    let _ = state.jobs.send(Job::RetryPending);
                }
            }
            if last_retention.elapsed() >= RETENTION_EVERY {
                last_retention = Instant::now();
                let _ = state.jobs.send(Job::Retention);
            }
        }
    });
}

fn started_after(dir: &Path, time: chrono::DateTime<chrono::Local>) -> bool {
    // `started_at` has whole seconds: compare whole seconds.
    lm_capture::SessionInfo::load(dir)
        .ok()
        .and_then(|i| chrono::DateTime::parse_from_rfc3339(&i.started_at).ok())
        .is_some_and(|t| t.timestamp() >= time.timestamp())
}

fn step_name(step: Step) -> &'static str {
    match step {
        Step::Transcribe => "transcribe",
        Step::Diarize => "diarize",
        Step::Speakers => "speakers",
        Step::Summary => "summary",
        Step::Notes => "notes",
        Step::Index => "index",
        Step::Done => "done",
    }
}

/// Runs the pipeline on one folder and tells the user the result.
fn process(app: &AppHandle, dir: &Path, reuse_transcript: bool) -> Result<()> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    let lm_id = lm_capture::SessionInfo::load(dir)
        .map(|i| i.lm_id)
        .unwrap_or_else(|_| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    if state.recording_id().as_deref() == Some(lm_id.as_str()) {
        anyhow::bail!("this meeting is still recording");
    }
    let missing: Vec<String> =
        lm_pipeline::models::status(&settings).into_iter().filter(|m| !m.installed).map(|m| m.name).collect();
    if !missing.is_empty() && !reuse_transcript {
        anyhow::bail!(
            "No speech model is installed ({} missing). Open Models and download a speech model. \
             The recording is safe: the app processes it after the download.",
            missing.join(", ")
        );
    }

    lm_core::priority::apply(settings.processing_speed);
    let wait_for_recording = settings.process_when == lm_core::settings::ProcessWhen::WhenNotRecording;
    // "After the meeting only": wait until no meeting records.
    if wait_for_recording {
        wait_while_recording(app, &lm_id, 0);
    }

    let last = std::sync::Mutex::new((Step::Transcribe, 255u8));
    let progress = |step: Step, pct: u8| {
        // A recording that starts during the processing pauses it. The notes
        // and index steps are short and hold the vault lock: no pause there.
        if wait_for_recording && matches!(step, Step::Transcribe | Step::Diarize | Step::Speakers | Step::Summary) {
            let total = (step.base_percent() as u32 + pct as u32 * step_share(step) / 100).min(100) as u8;
            wait_while_recording(app, &lm_id, total);
        }
        let total = (step.base_percent() as u32 + pct as u32 * step_share(step) / 100).min(100) as u8;
        let mut l = lock(&last);
        if l.0 == step && l.1 == total {
            return;
        }
        *l = (step, total);
        let p = PipelineProgress { lm_id: lm_id.clone(), step: step_name(step).into(), percent: total };
        *lock(&state.processing) = Some(p.clone());
        let _ = app.emit(events::PIPELINE_PROGRESS, p);
        tray::refresh(app);
    };
    progress(Step::Transcribe, 0);
    let ctx = Ctx { settings: &settings, paths: &state.paths };
    let outcome = match lm_pipeline::load_transcript(dir) {
        Ok(t) if reuse_transcript => lm_pipeline::finish(&ctx, dir, &t, true, &progress)?,
        _ => lm_pipeline::process(&ctx, dir, &progress)?,
    };
    *lock(&state.error) = None;
    report(app, &settings, &outcome);
    Ok(())
}

/// Blocks while a meeting records. The status shows the step "waiting".
fn wait_while_recording(app: &AppHandle, lm_id: &str, percent: u8) {
    let state = app.state::<AppState>();
    if state.recording_id().is_none() {
        return;
    }
    tracing::info!(lm_id, "a meeting records: the processing waits");
    let p = PipelineProgress { lm_id: lm_id.to_string(), step: "waiting".into(), percent };
    *lock(&state.processing) = Some(p.clone());
    let _ = app.emit(events::PIPELINE_PROGRESS, p);
    tray::refresh(app);
    while state.recording_id().is_some() {
        std::thread::sleep(Duration::from_secs(2));
    }
    tracing::info!(lm_id, "the recording stopped: the processing continues");
}

/// Percent of the progress bar for each step (see `Step::base_percent`).
fn step_share(step: Step) -> u32 {
    match step {
        Step::Transcribe => 45,
        Step::Diarize => 15,
        Step::Speakers => 2,
        Step::Summary => 28,
        Step::Notes => 4,
        Step::Index => 6,
        Step::Done => 0,
    }
}

fn report(app: &AppHandle, settings: &lm_core::Settings, o: &Outcome) {
    let uri = o.note_in_vault.as_deref().and_then(|p| lm_pipeline::service::obsidian_uri_for(settings, p));
    let unknown = unknown_speakers(app, &o.lm_id).unwrap_or(0);
    let _ = app.emit(
        events::MEETING_PROCESSED,
        MeetingProcessed {
            lm_id: o.lm_id.clone(),
            title: o.title.clone(),
            obsidian_uri: uri.clone(),
            summary_pending: o.summary_pending.clone(),
            unknown_voices: unknown as u32,
            vault_pending: o.vault_pending.clone(),
        },
    );
    let _ = app.emit(events::VAULT_CHANGED, ());
    if let Some(r) = &o.vault_pending {
        notify::show(
            app,
            &format!("Notes wait: {}", o.title),
            &format!("The vault is not available ({r}). The app writes the notes later."),
            None,
        );
    } else if let Some(r) = &o.summary_pending {
        notify::show(app, &format!("Transcript ready: {}", o.title), &format!("Summary pending: {r}"), uri);
    } else if unknown > 0 {
        let n = unknown;
        // Ask for the names: a click opens the meeting in the app.
        let voices = if n == 1 { "1 voice has".to_string() } else { format!("{n} voices have") };
        notify::show(
            app,
            &format!("Summary ready: {}", o.title),
            &format!("{voices} no name yet. Click to name them."),
            Some(format!("localminutes://open?meeting={}", o.lm_id)),
        );
    } else {
        let body = match settings.notes_app {
            lm_core::settings::NotesApp::Obsidian => "Click to open the note in Obsidian.",
            lm_core::settings::NotesApp::Folder => "Click to open the note.",
        };
        notify::show(app, &format!("Summary ready: {}", o.title), body, uri);
    }
}

/// The number of "Unknown speaker NNN" in a meeting, from the index.
fn unknown_speakers(app: &AppHandle, lm_id: &str) -> Option<usize> {
    let state = app.state::<AppState>();
    let index = lm_index::Index::open(&state.paths.index_db).ok()?;
    let m = index.meeting(lm_id).ok()??;
    Some(m.speakers.iter().filter(|s| lm_pipeline::speakers::is_unknown_name(s)).count())
}

fn reprocess(app: &AppHandle, lm_id: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let dir = lm_pipeline::service::find_audio_dir(&state.paths, &state.settings(), lm_id)?;
    // A re-process runs steps 2-11 again (section 8).
    process(app, &dir, false)
}

/// Continues pending meetings when their problem is gone (section 16).
fn retry_pending(app: &AppHandle) -> Result<()> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    let pending = lm_pipeline::list_pending(&state.paths);
    if pending.is_empty() {
        return Ok(());
    }
    let vault_ok = lm_vault::Vault::from_settings(&settings).and_then(|v| v.check_available()).is_ok();
    if !vault_ok {
        tracing::info!(count = pending.len(), "pending meetings wait: the vault is not available");
        return Ok(());
    }
    let llm_ok = lm_pipeline::models::summary_problem(&settings).is_none();
    for m in pending {
        // Notes that are not in the vault yet can be written without the LLM.
        let notes_written = lm_vault::VaultState::load(&m.audio_dir).generated_name.is_some();
        if notes_written && !llm_ok {
            continue;
        }
        tracing::info!(lm_id = %m.lm_id, "retry a pending meeting");
        if let Err(e) = process(app, &m.audio_dir, true) {
            tracing::warn!(lm_id = %m.lm_id, error = %format!("{e:#}"), "retry failed");
        }
    }
    Ok(())
}

/// The sync at the start. Without access to the vault there is no error here:
/// `vaultsync` shows the problem and asks for this sync again after it.
fn startup_sync(app: &AppHandle) -> Result<()> {
    let vault = app.state::<AppState>().settings().vault_dir();
    if let Some(e) = vault.and_then(|v| lm_vault::check_readable(&v).err()) {
        tracing::warn!(error = %format!("{e:#}"), "the index stays as it is");
        return Ok(());
    }
    full_sync(app).map(|_| ())
}

pub fn full_sync(app: &AppHandle) -> Result<IndexReport> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    if settings.vault_dir().is_none() {
        return Ok(IndexReport { meetings: 0, people: 0, merges: 0 });
    }
    let r = lm_pipeline::service::reindex_full(&Ctx { settings: &settings, paths: &state.paths })
        .context("cannot rebuild the index")?;
    let _ = app.emit(events::VAULT_CHANGED, ());
    Ok(IndexReport {
        meetings: r.meetings_indexed.len() as u32,
        people: r.people_updated.len() as u32,
        merges: r.merges.len() as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_recordings_of_this_run() {
        let dir = tempfile::tempdir().unwrap();
        let session = r#"{"lm_id":"a","app":"teams","title":"t","started_at":"2026-12-24T10:00:00+05:30","ended_at":null,"sample_rate":16000,"app_pids":[]}"#;
        std::fs::write(dir.path().join("session.json"), session).unwrap();
        let at = |t: &str| chrono::DateTime::parse_from_rfc3339(t).unwrap().with_timezone(&chrono::Local);
        assert!(started_after(dir.path(), at("2026-12-24T10:00:00.700+05:30")));
        assert!(started_after(dir.path(), at("2026-12-24T09:59:00+05:30")));
        assert!(!started_after(dir.path(), at("2026-12-24T10:00:01+05:30")));
    }
}
