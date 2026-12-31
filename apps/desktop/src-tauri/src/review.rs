//! Commands of the review window (section 14): meetings, transcript player,
//! people, search, ask and action items. All data comes from the index,
//! which is a copy of the vault. Changes go to the vault first.

use std::path::{Path, PathBuf};

use lm_core::Settings;
use lm_core::types::{
    ActionItemInfo, AskDone, AskToken, MeetingDetail, MeetingItem, PersonItem, SearchResult, TranscriptLine, VoiceSample, events,
};
use lm_index::{Embedder, Index, MeetingRow, TextFilter};
use lm_llm::{Engine, Message};
use lm_pipeline::Ctx;
use lm_pipeline::ask::Asker;
use lm_pipeline::service::{find_audio_dir, obsidian_uri_for};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::state::{AppState, lock};

fn text(e: anyhow::Error) -> String {
    format!("{e:#}")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn open_index(state: &AppState) -> Result<Index, String> {
    Index::open(&state.paths.index_db).map_err(text)
}

fn uri(settings: &Settings, note: &str) -> Option<String> {
    obsidian_uri_for(settings, Path::new(note))
}

fn item(settings: &Settings, m: &MeetingRow) -> MeetingItem {
    MeetingItem {
        lm_id: m.lm_id.clone(),
        title: m.title.clone(),
        date: m.date.clone(),
        start: m.start.clone(),
        duration_min: m.duration_min,
        status: m.status.clone(),
        speakers: m.speakers.clone(),
        obsidian_uri: uri(settings, &m.note_path),
        note_name: m.note_name.clone(),
        transcript_name: m.transcript_name.clone(),
    }
}

/// Meetings, newest first. `query` filters by title, date or speaker.
#[tauri::command]
pub fn list_meetings(state: State<'_, AppState>, query: Option<String>) -> Result<Vec<MeetingItem>, String> {
    let settings = state.settings();
    let q = query.unwrap_or_default().trim().to_lowercase();
    let mut rows = open_index(&state)?.meetings().map_err(text)?;
    rows.sort_by(|a, b| (&b.date, &b.start).cmp(&(&a.date, &a.start)));
    Ok(rows
        .iter()
        .filter(|m| {
            q.is_empty()
                || m.title.to_lowercase().contains(&q)
                || m.date.contains(&q)
                || m.speakers.iter().any(|s| s.to_lowercase().contains(&q))
        })
        .map(|m| item(&settings, m))
        .collect())
}

/// The first audio file of a track (`others` or `me`): compressed or WAV.
fn track(dir: &Path, name: &str) -> Option<PathBuf> {
    ["m4a", "wav"].iter().map(|ext| dir.join(format!("{name}.{ext}"))).find(|p| p.is_file())
}

// The audio folder can be in the vault: not on the main thread.
#[tauri::command]
pub async fn get_meeting(app: AppHandle, lm_id: String) -> Result<MeetingDetail, String> {
    blocking(move || meeting_detail(&app, lm_id)).await
}

fn meeting_detail(app: &AppHandle, lm_id: String) -> Result<MeetingDetail, String> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    let index = open_index(&state)?;
    let m = index.meeting(&lm_id).map_err(text)?.ok_or("This meeting is not in the index.")?;
    let actions = index
        .action_items(None, None)
        .map_err(text)?
        .into_iter()
        .filter(|a| a.lm_id == lm_id)
        .map(|a| action_info(&settings, &m.title, a))
        .collect();
    // Only a folder in the app's audio folders (never a path from the note as it is).
    let dir = find_audio_dir(&state.paths, &settings, &lm_id).ok();
    let sound_warning = dir.as_deref().and_then(lm_pipeline::sound_warning);
    let (mut others, mut me) = (None, None);
    if let Some(dir) = dir {
        // The player reads the audio files through the asset protocol. Allow
        // only this meeting's folder, not the whole disk.
        if let Err(e) = app.asset_protocol_scope().allow_directory(&dir, false) {
            tracing::warn!("cannot allow the audio folder: {e}");
        } else {
            others = track(&dir, "others").map(|p| p.to_string_lossy().into_owned());
            me = track(&dir, "me").map(|p| p.to_string_lossy().into_owned());
        }
    }
    Ok(MeetingDetail {
        meeting: item(&settings, &m),
        summary: m.summary.clone(),
        action_items: actions,
        transcript_uri: m.transcript_path.as_deref().and_then(|p| uri(&settings, p)),
        audio_others: others,
        audio_me: me,
        sound_warning,
    })
}

/// Your track for the player: your lines are as loud as the other voices.
/// The first call for an old meeting takes some seconds. `get_meeting` allows the folder.
#[tauri::command]
pub async fn get_voice_audio(app: AppHandle, lm_id: String) -> Result<Option<String>, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let dir = find_audio_dir(&state.paths, &state.settings(), &lm_id).map_err(text)?;
        let file = lm_pipeline::playback::voice_file(&dir).unwrap_or_else(|e| {
            tracing::warn!("cannot make the playback file: {e:#}");
            track(&dir, "me")
        });
        Ok(file.map(|p| p.to_string_lossy().into_owned()))
    })
    .await
}

#[tauri::command]
pub fn get_transcript(state: State<'_, AppState>, lm_id: String) -> Result<Vec<TranscriptLine>, String> {
    Ok(open_index(&state)?
        .transcript_range(&lm_id, 0, i64::MAX)
        .map_err(text)?
        .into_iter()
        .map(|s| TranscriptLine {
            block_id: s.block_id,
            start_ms: s.start_ms,
            end_ms: s.end_ms,
            speaker: s.speaker,
            text: s.text,
        })
        .collect())
}

/// For each person ID: the longest line in the newest meetings that still
/// have their audio.
fn voice_samples(
    state: &AppState,
    settings: &Settings,
    index: &Index,
) -> Result<std::collections::HashMap<String, VoiceSample>, String> {
    let mut has_audio: std::collections::HashMap<String, bool> = Default::default();
    let mut best: std::collections::HashMap<String, VoiceSample> = Default::default();
    for r in index.voice_samples().map_err(text)? {
        let audio = *has_audio.entry(r.lm_id.clone()).or_insert_with(|| {
            find_audio_dir(&state.paths, settings, &r.lm_id)
                .is_ok_and(|d| track(&d, "others").is_some() || track(&d, "me").is_some())
        });
        if audio && best.get(&r.lm_person_id).is_none_or(|b| b.text.len() < r.text.len()) {
            best.insert(
                r.lm_person_id,
                VoiceSample {
                    lm_id: r.lm_id,
                    meeting_title: r.title,
                    date: r.date,
                    start_ms: r.start_ms,
                    end_ms: r.end_ms,
                    text: r.text,
                },
            );
        }
    }
    Ok(best)
}

#[tauri::command]
pub async fn list_people(app: AppHandle) -> Result<Vec<PersonItem>, String> {
    blocking(move || people(&app.state::<AppState>())).await
}

fn people(state: &AppState) -> Result<Vec<PersonItem>, String> {
    let settings = state.settings();
    let index = open_index(state)?;
    let meetings = index.meetings().map_err(text)?;
    let mut samples = voice_samples(state, &settings, &index)?;
    let mut out: Vec<PersonItem> = index
        .people()
        .map_err(text)?
        .into_iter()
        .map(|p| PersonItem {
            meetings: meetings.iter().filter(|m| m.speakers.iter().any(|s| s.eq_ignore_ascii_case(&p.name))).count() as u32,
            obsidian_uri: uri(&settings, &p.note_path),
            sample: samples.remove(&p.lm_person_id),
            lm_person_id: p.lm_person_id,
            name: p.name,
            is_me: p.is_me,
            samples: p.samples,
        })
        .collect();
    out.sort_by(|a, b| b.is_me.cmp(&a.is_me).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

#[tauri::command]
pub async fn rename_person(app: AppHandle, lm_person_id: String, name: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        lm_pipeline::service::rename_person(&ctx, &lm_person_id, &name).map_err(text)?;
        let _ = app.emit(events::VAULT_CHANGED, ());
        Ok(())
    })
    .await
}

/// Joins `from` into `into` (sets `same_as` in the note of `from`).
#[tauri::command]
pub async fn merge_people(app: AppHandle, from: String, into: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        lm_pipeline::service::merge_people(&ctx, &from, &into).map_err(text)?;
        let _ = app.emit(events::VAULT_CHANGED, ());
        Ok(())
    })
    .await
}

/// `mode`: `text` (words, FTS5) or `semantic` (meaning, needs the search model).
#[tauri::command]
pub async fn search(app: AppHandle, query: String, mode: String) -> Result<Vec<SearchResult>, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let index = open_index(&state)?;
        let hits = if mode == "semantic" {
            let emb = lm_pipeline::embedder(&settings)
                .ok_or("Search by meaning needs the search model. Open Models and download it.")?;
            let v = emb.embed(std::slice::from_ref(&query)).map_err(text)?;
            let v = v.into_iter().next().ok_or("The search model gave no result.")?;
            index.search_vector(&v, 20).map_err(text)?
        } else {
            index.search_text(&query, TextFilter::default(), 30).map_err(text)?
        };
        Ok(hits
            .into_iter()
            .map(|h| SearchResult {
                obsidian_uri: match (&h.block_id, transcript_path(&index, &h.lm_id)) {
                    // `#^block` opens the transcript at the line.
                    // Obsidian opens the line (block); a file link opens the note.
                    (Some(b), Some(t)) if !b.is_empty() => {
                        uri(&settings, &t).map(|u| if u.starts_with("obsidian://") { format!("{u}%23%5E{b}") } else { u })
                    }
                    _ => meeting_path(&index, &h.lm_id).and_then(|p| uri(&settings, &p)),
                },
                lm_id: h.lm_id,
                title: h.title,
                date: h.date,
                speaker: h.speaker,
                text: h.text,
                start_ms: h.start_ms,
                score: h.score,
            })
            .collect())
    })
    .await
}

fn meeting_path(index: &Index, lm_id: &str) -> Option<String> {
    index.meeting(lm_id).ok().flatten().map(|m| m.note_path)
}

fn transcript_path(index: &Index, lm_id: &str) -> Option<String> {
    index.meeting(lm_id).ok().flatten().and_then(|m| m.transcript_path)
}

fn action_info(settings: &Settings, title: &str, a: lm_index::ActionRow) -> ActionItemInfo {
    ActionItemInfo {
        obsidian_uri: uri(settings, &a.meeting_note),
        lm_id: a.lm_id,
        ai_id: a.ai_id,
        task: a.task,
        owner: a.owner,
        due: a.due,
        done: a.done,
        date: a.date,
        meeting_title: title.to_string(),
    }
}

#[tauri::command]
pub fn list_action_items(
    state: State<'_, AppState>,
    owner: Option<String>,
    open_only: bool,
) -> Result<Vec<ActionItemInfo>, String> {
    let settings = state.settings();
    let index = open_index(&state)?;
    let titles: std::collections::HashMap<String, String> =
        index.meetings().map_err(text)?.into_iter().map(|m| (m.lm_id, m.title)).collect();
    let owner = owner.filter(|o| !o.trim().is_empty());
    let mut rows = index.action_items(owner.as_deref(), open_only.then_some(false)).map_err(text)?;
    rows.sort_by(|a, b| a.done.cmp(&b.done).then(b.date.cmp(&a.date)));
    Ok(rows
        .into_iter()
        .map(|a| {
            let title = titles.get(&a.lm_id).cloned().unwrap_or_default();
            action_info(&settings, &title, a)
        })
        .collect())
}

/// Runs a change of one action item in the meeting note.
async fn change_action(
    app: AppHandle,
    lm_id: String,
    ai_id: String,
    change: lm_vault::actions::ActionChange,
) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        lm_pipeline::service::change_action(&ctx, &lm_id, &ai_id, &change).map_err(text)?;
        let _ = app.emit(events::VAULT_CHANGED, ());
        Ok(())
    })
    .await
}

/// Ticks an action item, or opens it again.
#[tauri::command]
pub async fn set_action_done(app: AppHandle, lm_id: String, ai_id: String, done: bool) -> Result<(), String> {
    change_action(app, lm_id, ai_id, lm_vault::actions::ActionChange::Done(done)).await
}

/// Changes the text, the owner and the due date (`YYYY-MM-DD`) of an action item.
#[tauri::command]
pub async fn edit_action(
    app: AppHandle,
    lm_id: String,
    ai_id: String,
    task: String,
    owner: Option<String>,
    due: Option<String>,
) -> Result<(), String> {
    let some = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let change = lm_vault::actions::ActionChange::Edit { task, owner: some(owner), due: some(due) };
    change_action(app, lm_id, ai_id, change).await
}

/// Deletes an action item from the meeting note. The app keeps the line for `restore_action`.
#[tauri::command]
pub async fn delete_action(app: AppHandle, lm_id: String, ai_id: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        let line = lm_pipeline::service::delete_action(&ctx, &lm_id, &ai_id).map_err(text)?;
        lock(&state.deleted_actions).insert((lm_id, ai_id), line);
        let _ = app.emit(events::VAULT_CHANGED, ());
        Ok(())
    })
    .await
}

/// Puts a deleted action item back into the meeting note.
#[tauri::command]
pub async fn restore_action(app: AppHandle, lm_id: String, ai_id: String) -> Result<(), String> {
    blocking(move || {
        let state = app.state::<AppState>();
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        let key = (lm_id, ai_id);
        let line = lock(&state.deleted_actions).get(&key).cloned();
        let line = line.ok_or("The app does not have this task any more. Add it in the note.")?;
        lm_pipeline::service::restore_action(&ctx, &key.0, &line).map_err(text)?;
        lock(&state.deleted_actions).remove(&key);
        let _ = app.emit(events::VAULT_CHANGED, ());
        Ok(())
    })
    .await
}

/// Asks a question about past meetings. Returns the conversation id at once;
/// the answer comes as `ask_done` (and `ask_token`) events.
#[tauri::command]
pub fn ask(
    app: AppHandle,
    state: State<'_, AppState>,
    question: String,
    conversation_id: Option<String>,
) -> Result<String, String> {
    let question = question.trim().to_string();
    if question.is_empty() {
        return Err("Write a question first.".into());
    }
    let settings = state.settings();
    if settings.llm_model.trim().is_empty() {
        return Err("Download a summary model on the Models page first.".into());
    }
    let id = conversation_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let conv = id.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let history = lock(&state.conversations).get(&conv).cloned().unwrap_or_default();
        let result = (|| -> anyhow::Result<lm_pipeline::ask::Answer> {
            let index = Index::open(&state.paths.index_db)?;
            let engine = Engine::new(&settings.models_dir);
            let emb = lm_pipeline::embedder(&settings);
            let asker = Asker {
                index: &index,
                engine: &engine,
                model: &settings.llm_model,
                embedder: emb.as_ref().map(|e| e as &dyn Embedder),
            };
            asker.ask(&question, &history, &mut |t| {
                let _ = app.emit(events::ASK_TOKEN, AskToken { conversation_id: conv.clone(), token: t.to_string() });
            })
        })();
        let done = match result {
            Ok(a) => {
                let mut c = lock(&state.conversations);
                let h = c.entry(conv.clone()).or_default();
                h.push(Message::new("user", question.clone()));
                h.push(Message::new("assistant", a.text.clone()));
                AskDone { conversation_id: conv.clone(), text: a.text, found: a.found, error: None }
            }
            Err(e) => AskDone { conversation_id: conv.clone(), text: String::new(), found: false, error: Some(text(e)) },
        };
        let _ = app.emit(events::ASK_DONE, done);
    });
    Ok(id)
}

/// Saves an answer as a note in `<vault>/Questions/`. Returns its Obsidian link.
#[tauri::command]
pub async fn save_answer(app: AppHandle, question: String, answer: String) -> Result<Option<String>, String> {
    blocking(move || {
        let settings = app.state::<AppState>().settings();
        let vault = lm_vault::Vault::from_settings(&settings).map_err(text)?;
        let p = lm_pipeline::ask::save_answer(&vault, &question, &answer, &settings.llm_model).map_err(text)?;
        Ok(obsidian_uri_for(&settings, &p))
    })
    .await
}

/// Opens an `obsidian://` link (only that scheme).
#[tauri::command]
pub fn open_obsidian_link(app: AppHandle, uri: String) -> Result<(), String> {
    open_note_link(&app, &uri)
}

/// Opens a note link: `obsidian://open?...` in Obsidian, or a `file://`
/// link of a Markdown note in the notes folder with the default app for
/// `.md` files. All other links are refused.
pub fn open_note_link(app: &AppHandle, link: &str) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if link.starts_with("obsidian://open?") {
        return app.opener().open_url(link, None::<&str>).map_err(|e| e.to_string());
    }
    let settings = app.state::<AppState>().settings();
    match lm_pipeline::service::note_path_of_link(&settings, link) {
        Some(p) => app.opener().open_path(p.to_string_lossy(), None::<&str>).map_err(|e| e.to_string()),
        None => Err("Only links to notes in your notes folder can be opened.".into()),
    }
}

#[tauri::command]
pub fn open_review_window(app: AppHandle) -> Result<(), String> {
    crate::tray::open_review(&app, None).map_err(|e| e.to_string())
}

/// Handles `localminutes://open?meeting=<lm_id>&t=<seconds>`.
pub fn handle_url(app: &AppHandle, url: &tauri::Url) {
    let Some(target) = parse_open_link(url) else {
        tracing::warn!(%url, "unknown or bad link; ignored");
        return;
    };
    tracing::info!(lm_id = %target.lm_id, at_ms = target.at_ms, "open link");
    crate::tray::on_main_thread_later(app, move |app| match crate::tray::open_review(app, Some(&target)) {
        Ok(()) => tracing::info!("review window shown"),
        Err(e) => tracing::error!("cannot open the review window: {e}"),
    });
}

/// Reads `localminutes://open?meeting=<lm_id>&t=<seconds>`. Any other app or
/// web page can open such a link, so it can only show a meeting: never
/// record, delete or change data. Returns `None` for all other links.
pub fn parse_open_link(url: &tauri::Url) -> Option<lm_core::types::OpenMeeting> {
    if url.scheme() != "localminutes" || url.host_str() != Some("open") {
        return None;
    }
    let q: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    let lm_id = q
        .get("meeting")
        .filter(|id| !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))?;
    // At most one day: a meeting is never longer, and a bad link cannot overflow.
    let secs = q.get("t").map(|t| t.parse::<u64>().unwrap_or(0).min(86_400));
    Some(lm_core::types::OpenMeeting { lm_id: lm_id.clone(), at_ms: secs.map(|s| s * 1000) })
}

/// The app changes this meeting now: another change must wait.
fn check_not_busy(state: &AppState, lm_id: &str) -> Result<(), String> {
    if state.recording_id().as_deref() == Some(lm_id) {
        return Err("This meeting records now. Stop the recording first.".into());
    }
    if lock(&state.processing).as_ref().is_some_and(|p| p.lm_id == lm_id) {
        return Err("The app processes this meeting now. Try again when it is done.".into());
    }
    Ok(())
}

/// Gives a meeting a new title. Returns a message for the user when the note
/// file keeps its old name.
#[tauri::command]
pub async fn rename_meeting(app: AppHandle, lm_id: String, title: String) -> Result<Option<String>, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        check_not_busy(&state, &lm_id)?;
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        let r = lm_pipeline::service::rename_meeting(&ctx, &lm_id, &title).map_err(text)?;
        let _ = app.emit(events::VAULT_CHANGED, ());
        Ok(r.kept_name_for_links
            .then(|| "The title is new. The note file keeps its name, because a different note has a link to it.".to_string()))
    })
    .await
}

/// Deletes a meeting: the notes go to the vault trash, the audio goes to
/// `<data folder>/trash/`. Both can be restored. Returns a message for the user.
#[tauri::command]
pub async fn delete_meeting(app: AppHandle, lm_id: String) -> Result<String, String> {
    blocking(move || {
        let state = app.state::<AppState>();
        check_not_busy(&state, &lm_id)?;
        let settings = state.settings();
        let ctx = Ctx { settings: &settings, paths: &state.paths };
        let r = lm_pipeline::service::delete_meeting(&ctx, &lm_id).map_err(text)?;
        let _ = app.emit(events::VAULT_CHANGED, ());
        let mut msg = String::from("The meeting is deleted.");
        if !r.notes.is_empty() {
            msg.push_str(" The notes are in the .trash folder of your vault.");
        }
        if let Some(a) = r.audio {
            msg.push_str(&format!(" The audio is in {}.", a.display()));
        }
        Ok(msg)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::parse_open_link;

    fn parse(s: &str) -> Option<(String, Option<u64>)> {
        parse_open_link(&tauri::Url::parse(s).unwrap()).map(|o| (o.lm_id, o.at_ms))
    }

    #[test]
    fn open_links_are_checked() {
        let id = "11111111-2222-4333-8444-555555555555";
        assert_eq!(parse(&format!("localminutes://open?meeting={id}&t=90")), Some((id.into(), Some(90_000))));
        // No time: show the meeting, do not play.
        assert_eq!(parse(&format!("localminutes://open?meeting={id}")), Some((id.into(), None)));
        // A bad or huge time: start at 0 or at most one day, never overflow.
        assert_eq!(parse(&format!("localminutes://open?meeting={id}&t=-5")), Some((id.into(), Some(0))));
        assert_eq!(
            parse(&format!("localminutes://open?meeting={id}&t=18446744073709551615")),
            Some((id.into(), Some(86_400_000)))
        );
        // Refused: other actions, schemes, bad or missing IDs.
        for bad in [
            "localminutes://record?meeting=a",
            "localminutes://delete?meeting=a",
            "https://open?meeting=a",
            "localminutes://open",
            "localminutes://open?meeting=",
            "localminutes://open?meeting=../../etc",
            "localminutes://open?meeting=a%2Fb",
            "localminutes://open?meeting=a%00b",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&format!("localminutes://open?meeting={}", "a".repeat(65))), None);
    }
}
