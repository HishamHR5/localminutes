//! Library functions that the CLI and the tray app share: index sync, audio
//! folder lookup, startup recovery, audio retention, Obsidian links.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Result, bail};
use lm_capture::SessionInfo;
use lm_core::{AppPaths, Settings};
use lm_index::sync::{SyncReport, Syncer};
use lm_index::{Embedder, Index, VoiceprintStore};
use lm_vault::Vault;

use crate::transcribe::TRANSCRIPT_JSON;
use crate::{Ctx, list_pending};

/// The vault sync, the pipeline and the people commands change `index.db` and
/// `voiceprints.json`. In one process they take this lock first.
pub static STORE_LOCK: Mutex<()> = Mutex::new(());

pub fn store_lock() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `obsidian://open?vault=<name>&file=<path>` (section 8 step 11).
pub fn obsidian_uri(vault_name: &str, note: &Path) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>().replace('+', "%20");
    format!("obsidian://open?vault={}&file={}", enc(vault_name), enc(&note.to_string_lossy()))
}

/// The link of a note path (absolute or relative to the vault):
/// `obsidian://open?...` for an Obsidian vault, `file:///...` for a normal
/// notes folder (setting `notes_app`).
pub fn obsidian_uri_for(settings: &Settings, note: &Path) -> Option<String> {
    let vault = settings.vault_dir()?;
    match settings.notes_app {
        lm_core::settings::NotesApp::Obsidian => {
            let name = vault.file_name()?.to_string_lossy().to_string();
            let rel = note.strip_prefix(&vault).unwrap_or(note);
            Some(obsidian_uri(&name, rel))
        }
        lm_core::settings::NotesApp::Folder => {
            let abs = if note.is_absolute() { note.to_path_buf() } else { vault.join(note) };
            url::Url::from_file_path(abs).ok().map(String::from)
        }
    }
}

/// For a `file://` note link: the note path, if it is a Markdown file
/// inside the notes folder. Other files are refused.
pub fn note_path_of_link(settings: &Settings, link: &str) -> Option<std::path::PathBuf> {
    let path = url::Url::parse(link).ok().filter(|u| u.scheme() == "file")?.to_file_path().ok()?;
    let vault = settings.vault_dir()?.canonicalize().ok()?;
    let real = path.canonicalize().ok()?;
    (real.starts_with(&vault) && real.extension().is_some_and(|e| e == "md")).then_some(real)
}

fn with_syncer<T>(ctx: &Ctx, f: impl FnOnce(&mut Syncer) -> Result<T>) -> Result<T> {
    let vault = Vault::from_settings(ctx.settings)?;
    vault.check_available()?;
    let _g = store_lock();
    let mut index = Index::open(&ctx.paths.index_db)?;
    let mut vp = VoiceprintStore::load(&ctx.paths.voiceprints_backup)?;
    let emb = crate::embedder(ctx.settings);
    let mut sync = Syncer {
        vault: &vault,
        index: &mut index,
        voiceprints: &mut vp,
        voiceprints_path: &ctx.paths.voiceprints_backup,
        embedder: emb.as_ref().map(|e| e as &dyn Embedder),
    };
    f(&mut sync)
}

/// `reindex --full`: rebuilds the index from the vault.
pub fn reindex_full(ctx: &Ctx) -> Result<SyncReport> {
    with_syncer(ctx, |s| s.full())
}

/// Applies changed and removed vault files (from the watcher) to the index.
pub fn sync_changes(ctx: &Ctx, changed: &[PathBuf], removed: &[PathBuf]) -> Result<SyncReport> {
    with_syncer(ctx, |s| s.apply(changed, removed))
}

fn audio_roots(paths: &AppPaths, settings: &Settings) -> Vec<PathBuf> {
    let mut roots = vec![paths.audio_dir.clone()];
    if let Some(v) = settings.vault_dir() {
        roots.push(v.join("_audio"));
    }
    roots
}

/// `true` when `dir` is a folder directly in one of the audio roots. The audio
/// path in the index comes from the note front matter, which anyone can edit:
/// the app must not play, write into, or move to the trash a folder such as
/// `~/Documents` because a note names it.
pub fn is_audio_folder(paths: &AppPaths, settings: &Settings, dir: &Path) -> bool {
    let Ok(real) = dir.canonicalize() else { return false };
    real.is_dir()
        && audio_roots(paths, settings)
            .iter()
            .filter_map(|r| r.canonicalize().ok())
            .any(|root| real.parent() == Some(root.as_path()))
}

/// The audio folder of a meeting: from the index, else below the audio roots.
/// The folder is always directly in an audio root (see [`is_audio_folder`]).
pub fn find_audio_dir(paths: &AppPaths, settings: &Settings, lm_id: &str) -> Result<PathBuf> {
    if let Ok(index) = Index::open(&paths.index_db)
        && let Ok(Some(m)) = index.meeting(lm_id)
        && let Some(d) = m.audio_dir.map(PathBuf::from)
    {
        if is_audio_folder(paths, settings, &d) {
            return Ok(d);
        }
        tracing::warn!(lm_id, dir = %d.display(), "audio path in the note is outside the audio folders; ignored");
    }
    for r in audio_roots(paths, settings) {
        let d = r.join(lm_id);
        if d.is_dir() {
            return Ok(d);
        }
    }
    bail!("no audio folder for meeting {lm_id}")
}

/// Recording folders that have no transcript and no pending marker: the app
/// quit during the recording or during processing (section 16, startup).
/// `skip` holds the `lm_id` of the recording that runs now.
pub fn unfinished_recordings(paths: &AppPaths, settings: &Settings, skip: &[String]) -> Vec<PathBuf> {
    let pending: Vec<String> = list_pending(paths).into_iter().map(|m| m.lm_id).collect();
    let mut out = Vec::new();
    for root in audio_roots(paths, settings) {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for e in rd.flatten() {
            let dir = e.path();
            let Ok(info) = SessionInfo::load(&dir) else { continue };
            if dir.join(TRANSCRIPT_JSON).is_file() || pending.contains(&info.lm_id) || skip.contains(&info.lm_id) {
                continue;
            }
            out.push(dir);
        }
    }
    out.sort();
    out
}

/// Deletes the audio of processed meetings older than `audio_retention_days`.
/// The notes and `transcript.json` stay. Returns the folders it cleaned.
pub fn apply_retention(paths: &AppPaths, settings: &Settings) -> Result<Vec<PathBuf>> {
    let Some(days) = settings.audio_retention_days else { return Ok(Vec::new()) };
    let limit = chrono::Local::now() - chrono::Duration::days(i64::from(days));
    let pending: Vec<String> = list_pending(paths).into_iter().map(|m| m.lm_id).collect();
    let mut cleaned = Vec::new();
    for root in audio_roots(paths, settings) {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for e in rd.flatten() {
            let dir = e.path();
            let Ok(info) = SessionInfo::load(&dir) else { continue };
            let Some(ended) = info.ended_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) else {
                continue;
            };
            if ended >= limit || !dir.join(TRANSCRIPT_JSON).is_file() || pending.contains(&info.lm_id) {
                continue;
            }
            let mut removed = false;
            for f in std::fs::read_dir(&dir)?.flatten() {
                let p = f.path();
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let is_audio = [".wav", ".m4a", ".pcm"].iter().any(|x| name.ends_with(x));
                let is_track = name.starts_with(lm_capture::ME) || name.starts_with(lm_capture::OTHERS);
                if p.is_file() && is_audio && is_track {
                    std::fs::remove_file(&p)?;
                    removed = true;
                } else if p.is_dir() && is_track {
                    std::fs::remove_dir_all(&p)?;
                    removed = true;
                }
            }
            if removed {
                tracing::info!(dir = %dir.display(), days, "audio deleted (retention)");
                cleaned.push(dir);
            }
        }
    }
    Ok(cleaned)
}

/// Renames a person: the note file, its `# heading`, and the links in the
/// app-owned parts of the meeting notes. Links in your own text stay as they
/// are (rename in Obsidian to change those too).
pub fn rename_person(ctx: &Ctx, lm_person_id: &str, new_name: &str) -> Result<PathBuf> {
    let vault = Vault::from_settings(ctx.settings)?;
    vault.check_available()?;
    let new = lm_vault::names::sanitize(new_name.trim());
    if new.is_empty() {
        bail!("the name is empty");
    }
    let notes = vault.scan();
    let person = notes
        .iter()
        .find(|n| n.kind == lm_vault::NoteKind::Person && n.lm_person_id.as_deref() == Some(lm_person_id))
        .ok_or_else(|| anyhow::anyhow!("the person note of {lm_person_id} is not in the vault"))?
        .clone();
    if person.name == new {
        return Ok(person.path);
    }
    if notes.iter().any(|n| n.path != person.path && n.name.eq_ignore_ascii_case(&new)) {
        bail!("a note with the name \"{new}\" exists. To join two people, use Merge");
    }
    let new_path = person.path.with_file_name(format!("{new}.md"));
    let mut changed = vec![new_path.clone()];
    {
        let _g = store_lock();
        lm_vault::rename_file(&person.path, &new_path)?;
        let old_heading = format!("# {}\n", person.name);
        lm_vault::update_file(&new_path, |t| {
            Ok(t.find(&old_heading).map(|i| format!("{}# {new}\n{}", &t[..i], &t[i + old_heading.len()..])))
        })?;
        for n in notes.iter().filter(|n| n.lm_id.is_some()) {
            let did = lm_vault::update_file(&n.path, |t| {
                let out = lm_vault::replace_links_in_owned_parts(t, &person.name, &new);
                Ok((out != t).then_some(out))
            })?;
            if did {
                changed.push(n.path.clone());
            }
        }
    }
    sync_changes(ctx, &changed, std::slice::from_ref(&person.path))?;
    Ok(new_path)
}

/// What [`rename_meeting`] did.
#[derive(Debug, Clone, PartialEq)]
pub struct RenameReport {
    pub title: String,
    pub note: PathBuf,
    /// `false`: the note file keeps its name.
    pub file_renamed: bool,
    /// The file keeps its name because my own text has a link to it.
    pub kept_name_for_links: bool,
}

/// `true` when the text has a link to the note `name`.
fn has_link(text: &str, name: &str) -> bool {
    let t = text.to_lowercase();
    let n = name.to_lowercase();
    ["]]", "|", "#"].iter().any(|end| t.contains(&format!("[[{n}{end}")))
}

/// Gives a meeting a new title. The heading of the note changes, and a later
/// re-process keeps the title. The note file gets the new name too, but only
/// when the app made the old name and no link in my own text points to it.
pub fn rename_meeting(ctx: &Ctx, lm_id: &str, new_title: &str) -> Result<RenameReport> {
    use lm_vault::frontmatter::set_keys;
    let title = new_title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        bail!("write a title first");
    }
    if title.chars().count() > 120 {
        bail!("the title is too long (120 characters or fewer)");
    }
    if crate::is_default_title(&title) {
        bail!("\"{title}\" is the name of a meeting without a title. Write a different title");
    }
    let vault = Vault::from_settings(ctx.settings)?;
    vault.check_available()?;
    let audio = find_audio_dir(ctx.paths, ctx.settings, lm_id).ok();
    let mut changed: Vec<PathBuf> = Vec::new();
    let mut removed: Vec<PathBuf> = Vec::new();
    let report;
    {
        let _g = store_lock();
        let notes = vault.scan();
        let find = |k| notes.iter().find(|n| n.kind == k && n.lm_id.as_deref() == Some(lm_id)).cloned();
        let meeting = find(lm_vault::NoteKind::Meeting)
            .ok_or_else(|| anyhow::anyhow!("the note of this meeting is not in the notes folder"))?;
        let transcript = find(lm_vault::NoteKind::Transcript);
        let mut state = audio.as_deref().map(lm_vault::VaultState::load).unwrap_or_default();

        // The new note names: (note, new name).
        let mut moves: Vec<(lm_vault::NoteRef, String)> = Vec::new();
        if state.generated_name.as_deref() == Some(meeting.name.as_str()) {
            let mine: Vec<&PathBuf> = std::iter::once(&meeting).chain(&transcript).map(|n| &n.path).collect();
            let mut taken: std::collections::HashSet<String> =
                notes.iter().filter(|n| !mine.contains(&&n.path)).map(|n| n.name.to_lowercase()).collect();
            let date = std::fs::read_to_string(&meeting.path)
                .ok()
                .and_then(|t| lm_vault::frontmatter::parse(&t).ok())
                .and_then(|fm| lm_vault::frontmatter::get_str(&fm, "date"))
                .unwrap_or_default();
            let wanted = lm_vault::names::from_template(&vault.note_name_template, &date, &title);
            let name = lm_vault::names::unique(&wanted, &taken);
            if name != meeting.name {
                taken.insert(name.to_lowercase());
                moves.push((meeting.clone(), name.clone()));
                if let Some(t) = transcript.filter(|t| t.name == format!("{} - transcript", meeting.name)) {
                    let tr = lm_vault::names::unique(&format!("{name} - transcript"), &taken);
                    moves.push((t, tr));
                }
            }
        }
        // The app's own links move to the new names.
        let relink = |text: &str| {
            let mut out = text.to_string();
            for (n, new) in &moves {
                out = lm_vault::replace_links_in_owned_parts(&out, &n.name, new);
            }
            out
        };
        let keys_of = |path: &Path| -> Vec<(&'static str, lm_vault::frontmatter::FmValue)> {
            let link = |i: usize| moves.get(i).map(|(_, new)| format!("[[{new}]]"));
            if *path == meeting.path {
                link(1).map(|l| ("transcript", l.into())).into_iter().collect()
            } else if moves.get(1).is_some_and(|(t, _)| t.path == path) {
                link(0).map(|l| ("meeting", l.into())).into_iter().collect()
            } else {
                Vec::new()
            }
        };
        let relink_note = |path: &Path, text: &str| {
            let keys = keys_of(path);
            let out = relink(text);
            if keys.is_empty() { out } else { set_keys(&out, &keys) }
        };
        // A link in my own text would break: then the file keeps its name.
        let mut linked = Vec::new();
        if !moves.is_empty() {
            for path in lm_vault::scan::walk(&vault.root) {
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                if !moves.iter().any(|(n, _)| has_link(&text, &n.name)) {
                    continue;
                }
                let after = relink_note(&path, &text);
                if moves.iter().any(|(n, _)| has_link(&after, &n.name)) {
                    tracing::info!(note = %path.display(), "my own text links to the meeting; the note file keeps its name");
                    linked.clear();
                    linked.push(None);
                    break;
                }
                linked.push(Some(path));
            }
        }
        let rename = !moves.is_empty() && !linked.contains(&None);

        // First the title (session.json), so a later re-process keeps it.
        if let Some(dir) = &audio
            && let Ok(mut info) = SessionInfo::load(dir)
        {
            info.title = title.clone();
            info.save(dir)?;
        }
        lm_vault::update_file(&meeting.path, |t| Ok(Some(lm_vault::set_heading(t, &title))))?;
        let mut note = meeting.path.clone();
        if rename {
            for path in linked.iter().flatten() {
                if lm_vault::update_file(path, |t| Ok(Some(relink_note(path, t))))? {
                    changed.push(path.clone());
                }
            }
            for (n, new) in &moves {
                let to = n.path.with_file_name(format!("{new}.md"));
                lm_vault::rename_file(&n.path, &to)?;
                changed.retain(|p| p != &n.path);
                changed.push(to.clone());
                removed.push(n.path.clone());
                if n.path == meeting.path {
                    note = to;
                    state.generated_name = Some(new.clone());
                }
            }
        } else {
            changed.push(meeting.path.clone());
            if !moves.is_empty() {
                // A later re-process must not rename the file either.
                state.generated_name = None;
            }
        }
        state.generated_title = None;
        if let Some(dir) = &audio {
            state.save(dir)?;
        }
        report = RenameReport { title, note, file_renamed: rename, kept_name_for_links: !moves.is_empty() && !rename };
    }
    sync_changes(ctx, &changed, &removed)?;
    tracing::info!(lm_id, file_renamed = report.file_renamed, "meeting renamed");
    Ok(report)
}

/// Changes the action items block of a meeting note with `f`, then the index.
fn update_actions(ctx: &Ctx, lm_id: &str, f: impl Fn(&Vault, &[lm_vault::NoteRef], &str) -> Result<String>) -> Result<()> {
    let vault = Vault::from_settings(ctx.settings)?;
    vault.check_available()?;
    let path;
    {
        let _g = store_lock();
        let notes = vault.scan();
        path = notes
            .iter()
            .find(|n| n.kind == lm_vault::NoteKind::Meeting && n.lm_id.as_deref() == Some(lm_id))
            .ok_or_else(|| anyhow::anyhow!("the note of this meeting is not in the notes folder"))?
            .path
            .clone();
        lm_vault::update_file(&path, |t| {
            let block = lm_vault::blocks::get(t, "actions")
                .ok_or_else(|| anyhow::anyhow!("the note has no action items block. Change the task in the note"))?;
            Ok(lm_vault::blocks::replace(t, "actions", &f(&vault, &notes, block)?))
        })?;
    }
    sync_changes(ctx, std::slice::from_ref(&path), &[])?;
    Ok(())
}

/// Ticks or edits one action item in the meeting note. The line keeps its ID
/// and its time link, and a later re-process keeps the change.
pub fn change_action(ctx: &Ctx, lm_id: &str, ai_id: &str, change: &lm_vault::actions::ActionChange) -> Result<()> {
    use lm_vault::actions::ActionChange;
    if let ActionChange::Edit { due: Some(d), .. } = change
        && chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err()
    {
        bail!("\"{d}\" is not a date (YYYY-MM-DD)");
    }
    update_actions(ctx, lm_id, |vault, notes, block| {
        let mut change = change.clone();
        // A known person becomes a link to the person note.
        if let ActionChange::Edit { owner: Some(o), .. } = &mut change {
            let typed = o.trim().to_lowercase();
            if let Some(p) = notes.iter().find(|n| {
                n.kind == lm_vault::NoteKind::Person
                    && (n.name.to_lowercase() == typed || n.aliases.iter().any(|a| a.to_lowercase() == typed))
            }) {
                *o = format!("[[{}]]", p.name);
            }
        }
        lm_vault::actions::change_line(block, ai_id, &change, vault.tasks_format)
    })
}

/// Deletes one action item from the meeting note. A later re-process does not
/// add it again. `restore_action` puts the returned line back.
pub fn delete_action(ctx: &Ctx, lm_id: &str, ai_id: &str) -> Result<lm_vault::actions::DeletedLine> {
    let deleted = std::cell::RefCell::new(None);
    update_actions(ctx, lm_id, |_, _, block| {
        let (new, line) = lm_vault::actions::delete_line(block, ai_id)?;
        *deleted.borrow_mut() = Some(line);
        Ok(new)
    })?;
    deleted.into_inner().ok_or_else(|| anyhow::anyhow!("the task was not deleted"))
}

/// Puts an action item back that `delete_action` deleted.
pub fn restore_action(ctx: &Ctx, lm_id: &str, deleted: &lm_vault::actions::DeletedLine) -> Result<()> {
    update_actions(ctx, lm_id, |_, _, block| lm_vault::actions::restore_line(block, deleted))
}

/// Joins person `from` into person `into`: sets `same_as` in the note of
/// `from`. The index sync then moves the voiceprint and the links.
pub fn merge_people(ctx: &Ctx, from: &str, into: &str) -> Result<()> {
    if from == into {
        bail!("select two different people");
    }
    let vault = Vault::from_settings(ctx.settings)?;
    vault.check_available()?;
    let notes = vault.scan();
    let find = |id: &str| {
        notes
            .iter()
            .find(|n| n.kind == lm_vault::NoteKind::Person && n.lm_person_id.as_deref() == Some(id))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("the person note of {id} is not in the vault"))
    };
    let (a, b) = (find(from)?, find(into)?);
    if a.is_me {
        bail!("your own note cannot be merged into another person. Merge the other person into yours");
    }
    {
        let _g = store_lock();
        let value = lm_vault::frontmatter::FmValue::Str(format!("[[{}]]", b.name));
        lm_vault::update_file(&a.path, |t| Ok(Some(lm_vault::frontmatter::set_keys(t, &[("same_as", value.clone())]))))?;
    }
    sync_changes(ctx, std::slice::from_ref(&a.path), &[])?;
    Ok(())
}

/// What [`delete_meeting`] moved, for the message to the user.
#[derive(Debug, Default)]
pub struct DeleteReport {
    /// Notes moved to `<vault>/.trash/`.
    pub notes: Vec<PathBuf>,
    /// The audio folder, moved to `<data folder>/trash/`.
    pub audio: Option<PathBuf>,
}

/// Deletes a meeting so that it can be restored: the meeting note and the
/// transcript note go to the vault trash (as in Obsidian), the audio folder
/// goes to `<data folder>/trash/`. The index forgets the meeting, and the
/// people notes lose the link (in their app-owned meetings block only).
pub fn delete_meeting(ctx: &Ctx, lm_id: &str) -> Result<DeleteReport> {
    let vault = Vault::from_settings(ctx.settings)?;
    vault.check_available()?;
    let audio = find_audio_dir(ctx.paths, ctx.settings, lm_id).ok();
    let notes = vault.scan();
    let mine: Vec<_> = notes.iter().filter(|n| n.lm_id.as_deref() == Some(lm_id)).cloned().collect();
    if mine.is_empty() && audio.is_none() {
        bail!("meeting {lm_id} is not in the vault and has no audio folder");
    }
    let mut report = DeleteReport::default();
    let mut changed = Vec::new();
    {
        let _g = store_lock();
        let meeting_names: Vec<String> =
            mine.iter().filter(|n| n.kind == lm_vault::NoteKind::Meeting).map(|n| n.name.clone()).collect();
        for n in &mine {
            report.notes.push(vault.trash(&n.path)?);
        }
        // Remove the link from the people notes (managed block only).
        for p in notes.iter().filter(|n| n.kind == lm_vault::NoteKind::Person) {
            let did = lm_vault::update_file(&p.path, |t| {
                let Some(block) = lm_vault::blocks::get(t, "meetings") else { return Ok(None) };
                let kept: Vec<&str> =
                    block.lines().filter(|l| !meeting_names.iter().any(|m| l.trim() == format!("- [[{m}]]"))).collect();
                if kept.len() == block.lines().count() {
                    return Ok(None);
                }
                Ok(lm_vault::blocks::replace(t, "meetings", &kept.join("\n")))
            })?;
            if did {
                changed.push(p.path.clone());
            }
        }
        if let Some(dir) = audio {
            let trash = ctx.paths.root.join("trash");
            std::fs::create_dir_all(&trash)?;
            let mut target = trash.join(lm_id);
            let mut n = 2;
            while target.exists() {
                target = trash.join(format!("{lm_id} ({n})"));
                n += 1;
            }
            std::fs::rename(&dir, &target)?;
            report.audio = Some(target);
        }
        let _ = std::fs::remove_file(crate::pending_path(ctx.paths, lm_id));
        let mut index = Index::open(&ctx.paths.index_db)?;
        index.remove_meeting(lm_id)?;
    }
    let removed: Vec<PathBuf> = mine.iter().map(|n| n.path.clone()).collect();
    sync_changes(ctx, &changed, &removed)?;
    tracing::info!(lm_id, notes = report.notes.len(), audio = report.audio.is_some(), "meeting deleted");
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsidian_links_are_encoded() {
        assert_eq!(
            obsidian_uri("My vault", Path::new("Meetings/2026/12/2026-12-15 Sync (2).md")),
            "obsidian://open?vault=My%20vault&file=Meetings%2F2026%2F12%2F2026-12-15%20Sync%20%282%29.md"
        );
    }

    #[test]
    fn folder_mode_links_open_only_notes_in_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = tmp.path().join("My notes");
        std::fs::create_dir_all(notes.join("Meetings")).unwrap();
        std::fs::write(notes.join("Meetings/A b.md"), "x").unwrap();
        std::fs::write(notes.join("secret.sh"), "x").unwrap();
        std::fs::write(tmp.path().join("outside.md"), "x").unwrap();
        let mut s = Settings { vault_path: Some(notes.clone()), ..Settings::default() };
        // Obsidian mode: obsidian:// links.
        assert!(obsidian_uri_for(&s, Path::new("Meetings/A b.md")).unwrap().starts_with("obsidian://open?vault=My%20notes"));
        // Folder mode: a file:// link that maps back to the note.
        s.notes_app = lm_core::settings::NotesApp::Folder;
        let link = obsidian_uri_for(&s, Path::new("Meetings/A b.md")).unwrap();
        assert!(link.starts_with("file:///") && link.ends_with("A%20b.md"), "{link}");
        assert!(note_path_of_link(&s, &link).is_some());
        // Not a note, or outside the folder: refused.
        let sh = url::Url::from_file_path(notes.join("secret.sh")).unwrap().to_string();
        let out = url::Url::from_file_path(tmp.path().join("outside.md")).unwrap().to_string();
        let up = format!("{}/Meetings/../../outside.md", url::Url::from_file_path(&notes).unwrap());
        assert!(note_path_of_link(&s, &sh).is_none());
        assert!(note_path_of_link(&s, &out).is_none());
        assert!(note_path_of_link(&s, &up).is_none());
        assert!(note_path_of_link(&s, "obsidian://open?vault=x").is_none());
    }

    #[test]
    fn audio_folder_must_be_in_an_audio_root() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        let (mut settings, _) = lm_core::bootstrap(&paths).unwrap();
        let vault = tmp.path().join("vault");
        std::fs::create_dir_all(vault.join("_audio/m2")).unwrap();
        settings.vault_path = Some(vault.clone());
        let good = paths.audio_dir.join("m1");
        let other = tmp.path().join("Documents");
        let nested = paths.audio_dir.join("m1/sub");
        for d in [&good, &other, &nested] {
            std::fs::create_dir_all(d).unwrap();
        }
        assert!(is_audio_folder(&paths, &settings, &good));
        assert!(is_audio_folder(&paths, &settings, &vault.join("_audio/m2")));
        // A note can name any folder: refuse all others.
        assert!(!is_audio_folder(&paths, &settings, &other));
        assert!(!is_audio_folder(&paths, &settings, &nested));
        assert!(!is_audio_folder(&paths, &settings, &paths.audio_dir));
        assert!(!is_audio_folder(&paths, &settings, &paths.audio_dir.join("m1/..")));
        assert!(!is_audio_folder(&paths, &settings, &paths.audio_dir.join("../..")));
        #[cfg(unix)]
        {
            let link = paths.audio_dir.join("link");
            std::os::unix::fs::symlink(&other, &link).unwrap();
            assert!(!is_audio_folder(&paths, &settings, &link), "a symbolic link out of the root");
        }
    }

    #[test]
    fn rename_and_merge_people_change_only_owned_parts() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        let (mut settings, _) = lm_core::bootstrap(&paths).unwrap();
        let vault = tmp.path().join("vault");
        let w = |rel: &str, text: &str| {
            let p = vault.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w(
            "People/Unknown speaker 001.md",
            "---\ntype: person\nlm_person_id: p-0001\nis_me: false\nsame_as: \"\"\naliases: []\n---\n# Unknown speaker 001\n\n## Notes\n",
        );
        w("People/Bob.md", "---\ntype: person\nlm_person_id: p-0002\nis_me: false\nsame_as: \"\"\naliases: []\n---\n# Bob\n");
        w(
            "Meetings/2026-12-16 Sync.md",
            "---\ntype: meeting\nlm_id: m-1\ndate: 2026-12-16\nspeakers: [\"[[Unknown speaker 001]]\"]\n---\n# Sync\n\n<!-- lm:begin summary -->\n- **[[Unknown speaker 001]]:** Spoke.\n<!-- lm:end summary -->\n\n## My notes\nAsk [[Unknown speaker 001]] later.\n",
        );
        settings.vault_path = Some(vault.clone());
        settings.my_name = "Me".into();
        let ctx = Ctx { settings: &settings, paths: &paths };

        let new = rename_person(&ctx, "p-0001", "Asha").unwrap();
        assert_eq!(new, vault.join("People/Asha.md"));
        assert!(!vault.join("People/Unknown speaker 001.md").exists());
        assert!(std::fs::read_to_string(&new).unwrap().contains("# Asha\n"));
        let m = std::fs::read_to_string(vault.join("Meetings/2026-12-16 Sync.md")).unwrap();
        assert!(m.contains("speakers: [\"[[Asha]]\"]"));
        assert!(m.contains("- **[[Asha]]:** Spoke."));
        // My own text is not changed.
        assert!(m.contains("Ask [[Unknown speaker 001]] later."));
        // A second person with the same name is refused.
        assert!(rename_person(&ctx, "p-0002", "asha").is_err());

        merge_people(&ctx, "p-0002", "p-0001").unwrap();
        // The merged note goes to the vault trash, as a deletion in Obsidian does.
        assert!(!vault.join("People/Bob.md").exists());
        let bob = std::fs::read_to_string(vault.join(".trash/Bob.md")).unwrap();
        assert!(bob.contains("same_as: \"[[Asha]]\""), "{bob}");
        assert!(merge_people(&ctx, "p-0001", "p-0001").is_err());
    }

    #[test]
    fn rename_meeting_keeps_my_text_and_my_links() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        let (mut settings, _) = lm_core::bootstrap(&paths).unwrap();
        settings.embedding_model = String::new();
        let vault = tmp.path().join("vault");
        let w = |rel: &str, text: &str| {
            let p = vault.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let r = |rel: &str| std::fs::read_to_string(vault.join(rel)).unwrap();
        w(
            "Meetings/2026-12-16 Old.md",
            "---\ntype: meeting\nlm_id: m-1\ndate: 2026-12-16\ntranscript: \"[[2026-12-16 Old - transcript]]\"\n---\n\n# Old\n\n<!-- lm:begin summary -->\n## Overview\nx ([[2026-12-16 Old - transcript#^t-0001|00:01]])\n<!-- lm:end summary -->\n\n## My notes\n# Old\n",
        );
        w("Meetings/2026-12-16 Old - transcript.md", "---\ntype: transcript\nlm_id: m-1\nmeeting: \"[[2026-12-16 Old]]\"\n---\n");
        w(
            "People/Asha.md",
            "---\ntype: person\nlm_person_id: p-0001\nis_me: false\nsame_as: \"\"\naliases: []\n---\n# Asha\n\n<!-- lm:begin meetings -->\n## Meetings\n- [[2026-12-16 Old]]\n<!-- lm:end meetings -->\n",
        );
        let audio = paths.audio_dir.join("m-1");
        std::fs::create_dir_all(&audio).unwrap();
        std::fs::write(
            audio.join("session.json"),
            r#"{"lm_id":"m-1","app":"teams","title":"Meeting 11:00","started_at":"2026-12-16T11:00:00+05:30","ended_at":null,"sample_rate":48000,"app_pids":[]}"#,
        )
        .unwrap();
        let state = lm_vault::VaultState { generated_name: Some("2026-12-16 Old".into()), ..Default::default() };
        state.save(&audio).unwrap();
        settings.vault_path = Some(vault.clone());
        let ctx = Ctx { settings: &settings, paths: &paths };

        let rep = rename_meeting(&ctx, "m-1", "  Release: plan ").unwrap();
        assert!(rep.file_renamed);
        let m = r("Meetings/2026-12-16 Release plan.md");
        assert!(m.contains("\n# Release: plan\n") && m.ends_with("## My notes\n# Old\n"), "{m}");
        assert!(m.contains("transcript: \"[[2026-12-16 Release plan - transcript]]\""), "{m}");
        assert!(m.contains("([[2026-12-16 Release plan - transcript#^t-0001|00:01]])"), "{m}");
        assert!(r("Meetings/2026-12-16 Release plan - transcript.md").contains("meeting: \"[[2026-12-16 Release plan]]\""));
        assert!(r("People/Asha.md").contains("- [[2026-12-16 Release plan]]"));
        assert!(!vault.join("Meetings/2026-12-16 Old.md").exists());
        assert_eq!(SessionInfo::load(&audio).unwrap().title, "Release: plan");
        let index = Index::open(&paths.index_db).unwrap();
        assert_eq!(index.meetings().unwrap().iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Release: plan"]);

        // My own note links to the meeting: the title changes, the file name does not.
        w("Ideas.md", "See [[2026-12-16 Release plan#^t-0001|the plan]].\n");
        let rep = rename_meeting(&ctx, "m-1", "Budget").unwrap();
        assert!(!rep.file_renamed && rep.kept_name_for_links);
        assert!(r("Meetings/2026-12-16 Release plan.md").contains("\n# Budget\n"));
        assert_eq!(r("Ideas.md"), "See [[2026-12-16 Release plan#^t-0001|the plan]].\n");

        assert!(rename_meeting(&ctx, "m-1", " ").is_err());
        assert!(rename_meeting(&ctx, "m-1", "Meeting 10:00").is_err());
        assert!(rename_meeting(&ctx, "m-2", "X").is_err());
    }

    #[test]
    fn action_items_change_in_the_note_and_the_index() {
        use lm_vault::actions::ActionChange;
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        let (mut settings, _) = lm_core::bootstrap(&paths).unwrap();
        settings.embedding_model = String::new();
        let vault = tmp.path().join("vault");
        std::fs::create_dir_all(vault.join("People")).unwrap();
        std::fs::write(
            vault.join("People/Asha.md"),
            "---\ntype: person\nlm_person_id: p-1\nis_me: false\nsame_as: \"\"\naliases: [\"Ash\"]\n---\n# Asha\n",
        )
        .unwrap();
        let note = vault.join("M.md");
        std::fs::write(
            &note,
            "---\ntype: meeting\nlm_id: m-1\ndate: 2026-12-16\n---\n# M\n\n<!-- lm:begin actions -->\n## Action items\n- [ ] Fix it ([[T#^t-0002|00:20]]) ^lm-ai-001\n<!-- lm:end actions -->\n\n## My notes\n- [ ] Fix it ^lm-ai-001\n",
        )
        .unwrap();
        settings.vault_path = Some(vault.clone());
        let ctx = Ctx { settings: &settings, paths: &paths };

        change_action(&ctx, "m-1", "lm-ai-001", &ActionChange::Done(true)).unwrap();
        let edit =
            |due: &str| ActionChange::Edit { task: "Fix the login".into(), owner: Some("ash".into()), due: Some(due.into()) };
        change_action(&ctx, "m-1", "lm-ai-001", &edit("2026-12-20")).unwrap();
        let text = std::fs::read_to_string(&note).unwrap();
        assert!(text.contains("- [x] Fix the login — [[Asha]] 📅 2026-12-20 ([[T#^t-0002|00:20]]) ^lm-ai-001"), "{text}");
        assert!(text.ends_with("## My notes\n- [ ] Fix it ^lm-ai-001\n"), "my own text does not change");
        let index = Index::open(&paths.index_db).unwrap();
        let rows = index.action_items(Some("Asha"), None).unwrap();
        assert_eq!((rows[0].task.as_str(), rows[0].due.as_deref(), rows[0].done), ("Fix the login", Some("2026-12-20"), true));

        assert!(change_action(&ctx, "m-1", "lm-ai-001", &edit("Friday")).is_err());
        assert!(change_action(&ctx, "m-1", "lm-ai-009", &ActionChange::Done(true)).is_err());

        // Delete, then undo: the note and the index are as before.
        let deleted = delete_action(&ctx, "m-1", "lm-ai-001").unwrap();
        let gone = std::fs::read_to_string(&note).unwrap();
        assert!(gone.contains("## Action items\n- None.\n<!-- lm:end actions -->"), "{gone}");
        assert!(gone.ends_with("## My notes\n- [ ] Fix it ^lm-ai-001\n"), "my own text does not change");
        assert!(index.action_items(None, None).unwrap().is_empty());
        assert!(delete_action(&ctx, "m-1", "lm-ai-001").is_err());
        restore_action(&ctx, "m-1", &deleted).unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), text);
        assert_eq!(index.action_items(None, None).unwrap().len(), 1);
    }

    #[test]
    fn delete_meeting_moves_everything_to_trash() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        let (mut settings, _) = lm_core::bootstrap(&paths).unwrap();
        let vault = tmp.path().join("vault");
        let w = |rel: &str, text: &str| {
            let p = vault.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w("Meetings/D.md", "---\ntype: meeting\nlm_id: m-9\ndate: 2026-12-16\n---\n# D\n");
        w("Meetings/D - transcript.md", "---\ntype: transcript\nlm_id: m-9\nmeeting: \"[[D]]\"\n---\n");
        w("Meetings/Other.md", "---\ntype: meeting\nlm_id: m-1\ndate: 2026-12-15\n---\n# Other\n");
        w(
            "People/Asha.md",
            "---\ntype: person\nlm_person_id: p-0001\nis_me: false\nsame_as: \"\"\naliases: []\n---\n# Asha\n\n<!-- lm:begin meetings -->\n## Meetings\n- [[D]]\n- [[Other]]\n<!-- lm:end meetings -->\n\n## Notes\n[[D]] was good.\n",
        );
        let audio = paths.audio_dir.join("m-9");
        std::fs::create_dir_all(&audio).unwrap();
        std::fs::write(audio.join("me.m4a"), b"x").unwrap();
        settings.vault_path = Some(vault.clone());
        let ctx = Ctx { settings: &settings, paths: &paths };

        let r = delete_meeting(&ctx, "m-9").unwrap();
        assert_eq!(r.notes.len(), 2);
        assert!(!vault.join("Meetings/D.md").exists() && vault.join(".trash/D.md").exists());
        assert!(vault.join(".trash/D - transcript.md").exists());
        assert!(vault.join("Meetings/Other.md").exists());
        assert!(!audio.exists() && paths.root.join("trash/m-9/me.m4a").exists());
        let asha = std::fs::read_to_string(vault.join("People/Asha.md")).unwrap();
        assert!(!asha.contains("- [[D]]") && asha.contains("- [[Other]]"), "{asha}");
        // My own text stays.
        assert!(asha.contains("[[D]] was good."));
        assert!(delete_meeting(&ctx, "m-9").is_err());
    }
}
