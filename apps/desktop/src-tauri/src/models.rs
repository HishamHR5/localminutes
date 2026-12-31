//! The Models page: download, delete and select speech and summary models.
//!
//! Constraint 2: nothing downloads without a click on Download. Speech models
//! come from GitHub and Hugging Face, summary models from Hugging Face
//! (`lm_pipeline::models`). `lm_llm::engine` runs the summary models.
//!
//! The app works without models: it records, and processes the recordings
//! after the user downloads a model. A notification tells the user when a
//! model is missing.

use std::sync::atomic::Ordering;

use lm_core::Settings;
use lm_core::settings::AsrModel;
use lm_core::types::{DownloadProgress, SpeechModels, SummaryModels, events};
use lm_llm::models::{SEARCH_MODEL, catalog_model, same_model};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::jobs::Job;
use crate::state::{AppState, lock};

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// Changes the settings with `change` and saves them.
fn update_settings(state: &AppState, change: impl FnOnce(&mut Settings)) -> Result<Settings, String> {
    let mut settings = state.settings();
    change(&mut settings);
    settings.save(&state.paths).map_err(text)?;
    *lock(&state.settings) = settings.clone();
    Ok(settings)
}

fn refuse_while_busy(state: &AppState) -> Result<(), String> {
    if state.downloading.load(Ordering::SeqCst) {
        return Err("A download runs now. Wait until it ends, or stop it.".into());
    }
    if lock(&state.processing).is_some() {
        return Err("A meeting is processed now. Wait until the processing ends.".into());
    }
    Ok(())
}

fn speech_id(id: AsrModel) -> String {
    serde_json::to_value(id).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Speech models
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_speech_models(state: State<'_, AppState>) -> SpeechModels {
    lm_pipeline::models::speech_models(&state.settings())
}

/// Downloads one speech model, and the shared parts if they are missing.
/// Progress comes as `model_download_progress` events.
#[tauri::command]
pub fn download_speech_model(app: AppHandle, id: AsrModel) -> Result<(), String> {
    let target = speech_id(id);
    run_download(app, "speech", target, move |app, on_progress| {
        let state = app.state::<AppState>();
        let settings = state.settings();
        lm_pipeline::models::Downloader {
            models_dir: &settings.models_dir,
            specs: lm_pipeline::models::specs_for(id),
            kind: "speech",
            target: &speech_id(id),
            terminal: false,
            cancel: &state.cancel_download,
            on_progress,
        }
        .run()?;
        // The first model, or the selected one is missing: use the new one.
        if !lm_pipeline::models::asr_spec(settings.asr_model).is_installed(&settings.models_dir) {
            update_settings(&state, |s| s.asr_model = id).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    })
}

/// Deletes one speech model. If it was selected, another installed model
/// becomes the selected one.
#[tauri::command]
pub fn delete_speech_model(app: AppHandle, state: State<'_, AppState>, id: AsrModel) -> Result<SpeechModels, String> {
    refuse_while_busy(&state)?;
    let settings = state.settings();
    lm_pipeline::models::delete(&settings.models_dir, &lm_pipeline::models::asr_spec(id)).map_err(text)?;
    tracing::info!(model = %speech_id(id), "speech model deleted");
    if settings.asr_model == id
        && let Some(other) =
            AsrModel::ALL.into_iter().find(|m| lm_pipeline::models::asr_spec(*m).is_installed(&settings.models_dir))
    {
        update_settings(&state, |s| s.asr_model = other)?;
    }
    changed(&app);
    Ok(lm_pipeline::models::speech_models(&state.settings()))
}

/// Deletes the shared parts (voice activity and speaker detection).
#[tauri::command]
pub fn delete_speech_shared_parts(app: AppHandle, state: State<'_, AppState>) -> Result<SpeechModels, String> {
    refuse_while_busy(&state)?;
    let settings = state.settings();
    for spec in lm_pipeline::models::shared_specs() {
        lm_pipeline::models::delete(&settings.models_dir, &spec).map_err(text)?;
    }
    tracing::info!("shared speech parts deleted");
    changed(&app);
    Ok(lm_pipeline::models::speech_models(&state.settings()))
}

/// Selects the speech model for new meetings. It must be installed.
#[tauri::command]
pub fn select_speech_model(app: AppHandle, state: State<'_, AppState>, id: AsrModel) -> Result<SpeechModels, String> {
    let settings = state.settings();
    if !lm_pipeline::models::asr_spec(id).is_installed(&settings.models_dir) {
        return Err("Download this model first.".into());
    }
    update_settings(&state, |s| s.asr_model = id)?;
    tracing::info!(model = %speech_id(id), "speech model selected");
    changed(&app);
    Ok(lm_pipeline::models::speech_models(&state.settings()))
}

// ---------------------------------------------------------------------------
// Summary models
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_summary_models(app: AppHandle) -> Result<SummaryModels, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let list = lm_pipeline::models::summary_models(&state.settings());
        refresh_summary_problem(&app);
        Ok(list)
    })
    .await
}

/// Downloads a summary model of the list, or the search model. If Ollama on
/// this Mac has the same model, the app copies it and downloads nothing.
#[tauri::command]
pub fn download_summary_model(app: AppHandle, name: String) -> Result<(), String> {
    let model = catalog_model(&name).ok_or("The app does not know this model.")?;
    run_download(app, "summary", model.id.into(), move |app, on_progress| {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let progress = |message: String, finished: bool| {
            on_progress(&DownloadProgress {
                kind: "summary".into(),
                target: model.id.into(),
                model: model.title.into(),
                file: String::new(),
                done_bytes: 0,
                total_bytes: 0,
                message,
                finished,
                error: None,
            });
        };
        progress("Checking the files on this Mac…".into(), false);
        let copied = lm_pipeline::models::copy_from_ollama(&settings.models_dir, model).unwrap_or_else(|e| {
            tracing::warn!(error = %format!("{e:#}"), "no copy from Ollama; the app downloads the model");
            false
        });
        if !copied {
            lm_pipeline::models::Downloader {
                models_dir: &settings.models_dir,
                specs: vec![model.spec()],
                kind: "summary",
                target: model.id,
                terminal: false,
                cancel: &state.cancel_download,
                on_progress,
            }
            .run()?;
        }
        // The first summary model, or the selected one is missing: use the new one.
        let selected = lm_llm::models::installed_path(&settings.models_dir, &settings.llm_model);
        if model.id != SEARCH_MODEL.id && selected.is_none() {
            update_settings(&state, |s| s.llm_model = model.id.into()).map_err(anyhow::Error::msg)?;
        }
        if copied {
            progress(format!("{} is installed. The app copied it from Ollama.", model.title), true);
        }
        Ok(())
    })
}

/// Deletes a summary model or the search model. If it was the summary model,
/// another installed model becomes the summary model.
#[tauri::command]
pub async fn delete_summary_model(app: AppHandle, name: String) -> Result<SummaryModels, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        refuse_while_busy(&state)?;
        let settings = state.settings();
        lm_pipeline::models::delete_summary_model(&settings, &name).map_err(text)?;
        tracing::info!(model = %name, "summary model deleted");
        if same_model(&name, &settings.llm_model) {
            let next = lm_pipeline::models::installed_summary_models(&settings).into_iter().next();
            update_settings(&state, |s| s.llm_model = next.unwrap_or_default())?;
        }
        refresh_summary_problem(&app);
        changed(&app);
        Ok(lm_pipeline::models::summary_models(&state.settings()))
    })
    .await
}

/// Selects the summary model. It must be installed.
#[tauri::command]
pub async fn select_summary_model(app: AppHandle, name: String) -> Result<SummaryModels, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let installed = lm_pipeline::models::installed_summary_models(&state.settings());
        let Some(name) = installed.into_iter().find(|m| same_model(m, &name)) else {
            return Err("Download this model first.".into());
        };
        update_settings(&state, |s| s.llm_model = name.clone())?;
        tracing::info!(model = %name, "summary model selected");
        // Meetings can wait for a summary model.
        let _ = state.jobs.send(Job::RetryPending);
        refresh_summary_problem(&app);
        changed(&app);
        Ok(lm_pipeline::models::summary_models(&state.settings()))
    })
    .await
}

/// Opens the folder for the model files (`.gguf`) of the user in Finder.
#[tauri::command]
pub fn open_own_models_folder(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = state.settings().models_dir.join(lm_llm::models::OWN_MODELS_FOLDER);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

/// The last progress event of the running download, so that a page that
/// opens during a download can show it.
#[tauri::command]
pub fn current_download(state: State<'_, AppState>) -> Option<DownloadProgress> {
    if state.downloading.load(Ordering::SeqCst) { lock(&state.last_download).clone() } else { None }
}

#[tauri::command]
pub fn cancel_download(state: State<'_, AppState>) {
    state.cancel_download.store(true, Ordering::SeqCst);
}

/// Shows the Models page of the main window (from the Settings window).
#[tauri::command]
pub fn open_models_page(app: AppHandle) -> Result<(), String> {
    crate::tray::open_review_page(&app, "models").map_err(|e| e.to_string())
}

type ProgressFn<'a> = &'a (dyn Fn(&DownloadProgress) + Sync);

/// Runs one download on its own thread. Only one download runs at a time.
fn run_download(
    app: AppHandle,
    kind: &'static str,
    target: String,
    work: impl FnOnce(&AppHandle, ProgressFn<'_>) -> anyhow::Result<()> + Send + 'static,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    if state.downloading.swap(true, Ordering::SeqCst) {
        return Err("A download is already running. Wait until it ends, or stop it.".into());
    }
    state.cancel_download.store(false, Ordering::SeqCst);
    tracing::info!(kind, model = %target, "download started");
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let last = std::sync::Mutex::new(std::time::Instant::now() - std::time::Duration::from_secs(1));
        let on_progress = |p: &DownloadProgress| {
            *lock(&state.last_download) = Some(p.clone());
            let mut l = lock(&last);
            if l.elapsed().as_millis() >= 250 || !p.message.is_empty() || p.finished {
                *l = std::time::Instant::now();
                let _ = app.emit(events::MODEL_DOWNLOAD_PROGRESS, p.clone());
            }
        };
        let result = work(&app, &on_progress);
        state.downloading.store(false, Ordering::SeqCst);
        *lock(&state.last_download) = None;
        match result {
            Ok(()) => {
                tracing::info!(kind, model = %target, "download finished");
                // Recordings that waited for a model can be processed now.
                let settings = state.settings();
                for dir in lm_pipeline::service::unfinished_recordings(
                    &state.paths,
                    &settings,
                    &state.recording_id().into_iter().collect::<Vec<_>>(),
                ) {
                    let _ = state.jobs.send(Job::Process { dir });
                }
                if kind == "summary" {
                    // The search model makes the text vectors of all meetings.
                    let job = if same_model(&target, SEARCH_MODEL.id) { Job::FullSync } else { Job::RetryPending };
                    let _ = state.jobs.send(job);
                }
            }
            Err(e) => {
                let msg = text(e);
                tracing::error!(kind, model = %target, error = %msg, "download failed");
                let _ = app.emit(
                    events::MODEL_DOWNLOAD_PROGRESS,
                    DownloadProgress {
                        kind: kind.into(),
                        target: target.clone(),
                        model: String::new(),
                        file: String::new(),
                        done_bytes: 0,
                        total_bytes: 0,
                        message: String::new(),
                        finished: true,
                        error: Some(msg),
                    },
                );
            }
        }
        refresh_summary_problem(&app);
        changed(&app);
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Missing models: status and notification
// ---------------------------------------------------------------------------

/// Tells the menu bar and the windows that the model state changed.
fn changed(app: &AppHandle) {
    let _ = app.emit(events::MODELS_CHANGED, ());
    crate::tray::refresh(app);
}

/// Checks if the summary model is ready, and keeps the answer for `get_status`.
pub fn refresh_summary_problem(app: &AppHandle) -> Option<String> {
    let state = app.state::<AppState>();
    let problem = lm_pipeline::models::summary_problem(&state.settings());
    *lock(&state.summary_problem) = problem.clone();
    problem
}

/// The text of the "models are missing" notification, or `None` when the
/// speech model and the summary model are ready.
pub fn missing_text(speech_missing: bool, summary_problem: Option<&str>) -> Option<String> {
    let mut lines = Vec::new();
    if speech_missing {
        lines.push("No speech model: the app records, but makes no transcripts.".to_string());
    }
    if let Some(p) = summary_problem {
        lines.push(format!("Summaries: {p}"));
    }
    if lines.is_empty() {
        return None;
    }
    lines.push("Click to open Models.".into());
    Some(lines.join(" "))
}

/// Checks the models and shows one notification when one is missing.
/// Called a few seconds after the start.
pub fn notify_if_missing(app: &AppHandle) {
    let state = app.state::<AppState>();
    let settings = state.settings();
    let speech_missing = !lm_pipeline::models::required_specs(&settings).iter().all(|s| s.is_installed(&settings.models_dir));
    let summary = refresh_summary_problem(app);
    if let Some(body) = missing_text(speech_missing, summary.as_deref()) {
        tracing::info!(speech_missing, summary = ?summary, "a model is missing");
        crate::notify::show(app, "LocalMinutes needs a model", &body, Some(crate::notify::MODELS_LINK.into()));
    }
    crate::tray::refresh(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_text_names_each_missing_model() {
        assert_eq!(missing_text(false, None), None);
        let t = missing_text(true, None).unwrap();
        assert!(t.contains("No speech model") && !t.contains("Summaries"));
        let t = missing_text(false, Some("Qwen 3 8B is not installed.")).unwrap();
        assert!(t.contains("Summaries: Qwen 3 8B is not installed.") && !t.contains("speech"));
        let t = missing_text(true, Some("No summary model is selected.")).unwrap();
        assert!(t.contains("No speech model") && t.contains("No summary model") && t.ends_with("Click to open Models."));
    }
}
