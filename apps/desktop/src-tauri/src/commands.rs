//! Tauri commands (section 15). Payload types are in `lm_core::types` and
//! `lm_core::settings`, and are exported to TypeScript.
//!
//! Commands return `Result<T, String>` so the UI gets a readable message.
//! Commands that can take time are `async` and run on a worker thread, so
//! the main thread (menu, windows) never blocks.

use lm_core::Settings;
use lm_core::types::{AppStatus, ConsentRequest, IndexReport};
use tauri::{AppHandle, State};

use crate::engine;
use crate::jobs::{self, Job};
use crate::state::{AppState, lock};

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> AppStatus {
    state.status()
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

/// Validates and saves the settings. Returns the saved settings.
#[tauri::command]
pub fn set_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<Settings, String> {
    let mut settings = settings;
    settings.my_name = settings.my_name.trim().to_string();
    // The Models page owns the model choice: a Settings window that was open
    // before a change on the Models page must not undo it.
    let current = state.settings();
    settings.asr_model = current.asr_model;
    settings.llm_model = current.llm_model;
    if let Some(v) = settings.vault_dir()
        && !v.is_dir()
    {
        return Err(format!("The vault folder {} does not exist.", v.display()));
    }
    let old = state.settings();
    settings.save(&state.paths).map_err(text)?;
    tracing::info!("settings saved");
    *lock(&state.settings) = settings.clone();
    if old.vault_dir() != settings.vault_dir()
        || old.meetings_folder != settings.meetings_folder
        || old.people_folder != settings.people_folder
    {
        crate::vaultsync::restart(&app);
        let _ = state.jobs.send(Job::FullSync);
    }
    if old.llm_model != settings.llm_model || old.vault_dir() != settings.vault_dir() {
        let _ = state.jobs.send(Job::RetryPending);
    }
    crate::tray::refresh(&app);
    Ok(settings)
}

#[tauri::command]
pub async fn start_recording(app: AppHandle) -> Result<String, String> {
    blocking(move || engine::start_recording(&app, None, false).map_err(text)).await
}

/// Returns the `lm_id` of the stopped recording, or `null` when none ran.
#[tauri::command]
pub async fn stop_recording(app: AppHandle) -> Result<Option<String>, String> {
    blocking(move || engine::stop_recording(&app, "You stopped the recording").map_err(text)).await
}

/// The meeting that waits for consent (for the consent window).
#[tauri::command]
pub fn get_consent(app: AppHandle) -> Option<ConsentRequest> {
    engine::consent_request(&app)
}

#[tauri::command]
pub async fn answer_consent(app: AppHandle, record: bool) -> Result<(), String> {
    blocking(move || engine::answer_consent(&app, record).map_err(text)).await
}

/// Queues a re-process. Without `lm_id`: the last meeting.
#[tauri::command]
pub fn reprocess_meeting(state: State<'_, AppState>, lm_id: Option<String>) -> Result<(), String> {
    let lm_id = match lm_id {
        Some(id) => id,
        None => state.last_meeting().map(|(id, _)| id).ok_or("There is no processed meeting yet.")?,
    };
    state.jobs.send(Job::Reprocess { lm_id }).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn rebuild_index(app: AppHandle) -> Result<IndexReport, String> {
    blocking(move || jobs::full_sync(&app).map_err(text)).await
}

/// Opens a meeting note in Obsidian. Without `lm_id`: the last meeting.
#[tauri::command]
pub fn open_in_obsidian(app: AppHandle, state: State<'_, AppState>, lm_id: Option<String>) -> Result<(), String> {
    let settings = state.settings();
    let uri = match lm_id {
        None => state.last_meeting().and_then(|(_, u)| u),
        Some(id) => lm_index::Index::open(&state.paths.index_db)
            .and_then(|i| i.meeting(&id))
            .map_err(text)?
            .and_then(|m| lm_pipeline::service::obsidian_uri_for(&settings, std::path::Path::new(&m.note_path))),
    }
    .ok_or("The meeting note is not in the vault index.")?;
    crate::review::open_note_link(&app, &uri)
}

/// Makes `~/Documents/LocalMinutes Notes` (for users without Obsidian) and
/// returns its path. An existing folder is used as it is.
#[tauri::command]
pub fn create_notes_folder() -> Result<String, String> {
    let docs = dirs::document_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Documents")))
        .ok_or("cannot find the Documents folder")?;
    let dir = docs.join("LocalMinutes Notes");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn open_settings_window(app: AppHandle) -> Result<(), String> {
    crate::tray::open_settings(&app).map_err(|e| e.to_string())
}
