//! Markdown notes, frontmatter, managed blocks and person notes (section 9).
//!
//! Rules: write only inside `<!-- lm:begin X -->` blocks and owned frontmatter
//! keys, write atomically, find notes by ID, never touch `.obsidian/`.

pub mod actions;
pub mod blocks;
pub mod frontmatter;
pub mod names;
pub mod render;
pub mod scan;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use lm_core::Settings;
use lm_core::fsutil::atomic_write;
use lm_core::settings::TasksFormat;
use lm_core::summary::Summary;
use lm_core::transcript::SpeakerRef;
use serde::{Deserialize, Serialize};

pub use actions::ActionsState;
pub use render::{MeetingMeta, Status, Turn};
pub use scan::{NoteKind, NoteRef};

/// The Obsidian config folder. The app never reads or writes it.
pub const OBSIDIAN_CONFIG_DIR: &str = ".obsidian";
pub const DASHBOARD_NAME: &str = "Meeting dashboard";
/// Obsidian's own trash folder inside the vault.
pub const TRASH_DIR: &str = ".trash";

// ---------------------------------------------------------------- own writes

fn content_hash(data: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut h);
    h.finish()
}

fn own_writes() -> &'static Mutex<HashMap<PathBuf, u64>> {
    static W: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// True when the file content is what the app wrote last (the watcher ignores it).
pub fn is_own_write(path: &Path, data: &[u8]) -> bool {
    own_writes().lock().map(|m| m.get(path) == Some(&content_hash(data))).unwrap_or(false)
}

/// Writes a vault file atomically and remembers its hash.
pub fn write_file(path: &Path, data: &str) -> Result<()> {
    if let Ok(mut m) = own_writes().lock() {
        m.insert(path.to_path_buf(), content_hash(data.as_bytes()));
    }
    atomic_write(path, data.as_bytes())
}

/// Renames a vault file and remembers the move.
pub fn rename_file(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        bail!("cannot rename {}: {} exists", from.display(), to.display());
    }
    let data = std::fs::read(from)?;
    if let Ok(mut m) = own_writes().lock() {
        m.insert(to.to_path_buf(), content_hash(&data));
    }
    std::fs::rename(from, to).with_context(|| format!("cannot rename {}", from.display()))
}

/// Changes a note with `f`. When the file changes on disk during the edit,
/// reads it again and retries, at most 3 times (rule 6). `f` returns `None`
/// for "no change".
pub fn update_file(path: &Path, f: impl Fn(&str) -> Result<Option<String>>) -> Result<bool> {
    for _ in 0..3 {
        let old = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        let Some(new) = f(&old)? else { return Ok(false) };
        if new == old {
            return Ok(false);
        }
        let now = std::fs::read_to_string(path)?;
        if now != old {
            tracing::info!(path = %path.display(), "note changed during the update; retry");
            continue;
        }
        write_file(path, &new)?;
        return Ok(true);
    }
    bail!("{} changes all the time; try again later", path.display())
}

// ---------------------------------------------------------------- state

/// What the app remembers about its notes of one meeting. Stored as
/// `vault_state.json` in the audio folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VaultState {
    /// The meeting note name that the app made. When the note still has this
    /// name, the app can rename it (for example to the LLM title).
    #[serde(default)]
    pub generated_name: Option<String>,
    /// The title that the app wrote in the note heading. When the heading
    /// still has it, a new summary can replace it.
    #[serde(default)]
    pub generated_title: Option<String>,
    #[serde(default)]
    pub actions: ActionsState,
    /// This meeting's voices are already in the voiceprints (do not add twice).
    #[serde(default)]
    pub voiceprints_added: bool,
    /// The person of each voice, so that a retry gives the same persons.
    #[serde(default)]
    pub voices: Vec<SavedVoice>,
}

/// One voice of a meeting and the person that the app gave to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedVoice {
    pub speaker: SpeakerRef,
    /// Another value means that the transcript is new: the voice can be a different one.
    pub speech_ms: u64,
    pub lm_person_id: String,
}

pub const STATE_FILE: &str = "vault_state.json";

impl VaultState {
    pub fn load(audio_dir: &Path) -> Self {
        std::fs::read_to_string(audio_dir.join(STATE_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, audio_dir: &Path) -> Result<()> {
        atomic_write(&audio_dir.join(STATE_FILE), serde_json::to_string_pretty(self)?.as_bytes())
    }
}

// ---------------------------------------------------------------- vault

#[derive(Debug, Clone)]
pub struct Vault {
    pub root: PathBuf,
    pub meetings_folder: String,
    pub people_folder: String,
    pub tasks_format: TasksFormat,
    pub note_name_template: String,
}

pub enum SummaryContent<'a> {
    Ready(&'a Summary),
    /// The reason, for the "Summary pending" text.
    Pending(String),
}

pub struct MeetingWrite<'a> {
    /// `transcript_name` is filled by the writer.
    pub meta: MeetingMeta,
    /// The title is the default (`Meeting HH:MM`): the LLM title can replace it.
    pub title_is_default: bool,
    pub turns: &'a [Turn],
    pub summary: SummaryContent<'a>,
    /// A problem with the recording, shown above the summary.
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WrittenMeeting {
    pub meeting_path: PathBuf,
    pub meeting_name: String,
    /// The name before a rename, if the writer renamed the note.
    pub old_meeting_name: Option<String>,
    pub transcript_path: PathBuf,
    pub transcript_name: String,
    pub title: String,
}

/// The text of the first `# heading` of a note.
pub fn heading_of(text: &str) -> Option<String> {
    let (_, body) = frontmatter::split(text);
    body.lines().find_map(|l| l.strip_prefix("# ")).map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Replaces the first `# heading` of a note. Adds nothing when there is none.
pub fn set_heading(text: &str, title: &str) -> String {
    let (_, body) = frontmatter::split(text);
    let start = text.len() - body.len();
    let mut at = start;
    for line in body.split_inclusive('\n') {
        if line.starts_with("# ") {
            let end = at + line.trim_end_matches(['\n', '\r']).len();
            return format!("{}# {title}{}", &text[..at], &text[end..]);
        }
        at += line.len();
    }
    text.to_string()
}

fn md(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.md"))
}

/// See [`Vault::check_readable`].
pub fn check_readable(root: &Path) -> Result<()> {
    std::fs::read_dir(root).map(|_| ()).with_context(|| format!("cannot read the vault folder {}", root.display()))
}

impl Vault {
    pub fn from_settings(s: &Settings) -> Result<Self> {
        let Some(root) = s.vault_path.as_ref().filter(|p| !p.as_os_str().is_empty()) else {
            bail!("no vault folder is set. Run: localminutes init --vault <folder>");
        };
        Ok(Self {
            root: lm_core::paths::expand_tilde(root),
            meetings_folder: s.meetings_folder.clone(),
            people_folder: s.people_folder.clone(),
            tasks_format: s.tasks_format,
            note_name_template: s.note_name_template.clone(),
        })
    }

    /// The vault folder exists and the app can write to it.
    pub fn check_available(&self) -> Result<()> {
        if !self.root.is_dir() {
            bail!("the vault folder {} is not available", self.root.display());
        }
        let probe = self.root.join(format!(".lm-probe-{}", std::process::id()));
        std::fs::write(&probe, b"").with_context(|| format!("cannot write to the vault {}", self.root.display()))?;
        let _ = std::fs::remove_file(probe);
        Ok(())
    }

    /// Lists the vault folder. The first time, macOS can hold this call until
    /// the user answers the "access files" message: do not call it on the main
    /// thread. [`Vault::scan`] skips folders that it cannot read, so check this
    /// first where an empty result would be wrong.
    pub fn check_readable(&self) -> Result<()> {
        check_readable(&self.root)
    }

    pub fn scan(&self) -> Vec<NoteRef> {
        scan::scan(&self.root)
    }

    pub fn people_dir(&self) -> PathBuf {
        self.root.join(&self.people_folder)
    }

    fn taken(notes: &[NoteRef], except: &[&Path]) -> HashSet<String> {
        notes.iter().filter(|n| !except.contains(&n.path.as_path())).map(|n| n.name.to_lowercase()).collect()
    }

    /// Finds the person note, or creates it in the people folder.
    pub fn ensure_person(&self, notes: &mut Vec<NoteRef>, lm_person_id: &str, name: &str, is_me: bool) -> Result<NoteRef> {
        if let Some(n) = notes.iter().find(|n| n.kind == NoteKind::Person && n.lm_person_id.as_deref() == Some(lm_person_id)) {
            return Ok(n.clone());
        }
        let name = names::unique(&names::sanitize(name), &Self::taken(notes, &[]));
        let path = md(&self.people_dir(), &name);
        write_file(&path, &render::new_person_note(lm_person_id, &name, is_me, &[]))?;
        tracing::info!(person = lm_person_id, "created a person note");
        let n = scan::read_note(&path).context("cannot read the new person note")?;
        notes.push(n.clone());
        Ok(n)
    }

    /// Adds `[[meeting]]` to the `meetings` block of a person note. Replaces
    /// the old link after a rename of the meeting note.
    pub fn add_meeting_link(&self, person: &Path, meeting: &str, old_name: Option<&str>) -> Result<()> {
        let new_link = render::link(meeting);
        update_file(person, |text| {
            let Some(block) = blocks::get(text, "meetings") else {
                tracing::info!(path = %person.display(), "meetings block missing; not added again");
                return Ok(None);
            };
            let mut lines: Vec<String> = block.lines().map(String::from).collect();
            if let Some(old) = old_name {
                let old_link = render::link(old);
                for l in &mut lines {
                    if l.trim() == format!("- {old_link}") {
                        *l = format!("- {new_link}");
                    }
                }
            }
            if !lines.iter().any(|l| l.trim() == format!("- {new_link}")) {
                let at = lines.iter().position(|l| l.starts_with("- ")).unwrap_or(lines.len());
                lines.insert(at, format!("- {new_link}"));
            }
            Ok(blocks::replace(text, "meetings", &lines.join("\n")))
        })?;
        Ok(())
    }

    /// Creates the dashboard note if it does not exist. Returns true when created.
    pub fn ensure_dashboard(&self) -> Result<bool> {
        let path = md(&self.root, DASHBOARD_NAME);
        if path.exists() {
            return Ok(false);
        }
        write_file(&path, &render::dashboard(&self.meetings_folder))?;
        Ok(true)
    }

    fn meeting_dir(&self, date: &str) -> PathBuf {
        let mut parts = date.split('-');
        let (y, m) = (parts.next().unwrap_or("0000"), parts.next().unwrap_or("00"));
        self.root.join(&self.meetings_folder).join(y).join(m)
    }

    /// Writes the transcript note and the meeting note of one meeting.
    pub fn write_meeting(&self, w: &mut MeetingWrite, notes: &[NoteRef], state: &mut VaultState) -> Result<WrittenMeeting> {
        let lm_id = w.meta.lm_id.clone();
        let find = |k: NoteKind| notes.iter().find(|n| n.kind == k && n.lm_id.as_deref() == Some(lm_id.as_str())).cloned();
        let meeting = find(NoteKind::Meeting);
        let transcript = find(NoteKind::Transcript);
        let except: Vec<&Path> = meeting.iter().chain(transcript.iter()).map(|n| n.path.as_path()).collect();
        let mut taken = Self::taken(notes, &except);

        // When I changed the heading of the note, my heading is the title.
        let heading = meeting.as_ref().and_then(|n| heading_of(&std::fs::read_to_string(&n.path).ok()?));
        if let Some(h) = &heading
            && w.title_is_default
        {
            let by_app = match &state.generated_title {
                Some(t) => t == h,
                // Notes from before this field: the app made the note name from the title.
                None => {
                    let name = names::from_template(&self.note_name_template, &w.meta.date, h);
                    *h == w.meta.title || state.generated_name.as_deref().is_some_and(|g| names::is_unique_form(g, &name))
                }
            };
            w.title_is_default = by_app;
            w.meta.title = h.clone();
        }
        if let SummaryContent::Ready(s) = &w.summary
            && w.title_is_default
            && !s.title.trim().is_empty()
        {
            w.meta.title = s.title.trim().to_string();
        }
        if w.title_is_default {
            state.generated_title = Some(w.meta.title.clone());
        }
        let desired = names::from_template(&self.note_name_template, &w.meta.date, &w.meta.title);

        // Meeting note name and path.
        let (meeting_path, meeting_name, old_meeting_name) = match &meeting {
            Some(n) if state.generated_name.as_deref() == Some(n.name.as_str()) && names::unique(&desired, &taken) != n.name => {
                let name = names::unique(&desired, &taken);
                let path = md(n.path.parent().unwrap_or(&self.root), &name);
                rename_file(&n.path, &path)?;
                (path, name, Some(n.name.clone()))
            }
            Some(n) => (n.path.clone(), n.name.clone(), None),
            None => {
                let name = names::unique(&desired, &taken);
                (md(&self.meeting_dir(&w.meta.date), &name), name, None)
            }
        };
        if meeting.is_none() || old_meeting_name.is_some() {
            state.generated_name = Some(meeting_name.clone());
        }
        taken.insert(meeting_name.to_lowercase());

        // Transcript note name and path.
        let (transcript_path, transcript_name) = match &transcript {
            Some(t) => match &old_meeting_name {
                Some(old) if t.name == format!("{old} - transcript") => {
                    let name = names::unique(&format!("{meeting_name} - transcript"), &taken);
                    let path = md(t.path.parent().unwrap_or(&self.root), &name);
                    rename_file(&t.path, &path)?;
                    (path, name)
                }
                _ => (t.path.clone(), t.name.clone()),
            },
            None => {
                let name = names::unique(&format!("{meeting_name} - transcript"), &taken);
                (md(meeting_path.parent().unwrap_or(&self.root), &name), name)
            }
        };
        w.meta.transcript_name = transcript_name.clone();

        // Transcript note.
        let body = render::render_transcript(w.turns, &lm_id);
        if transcript.is_none() {
            write_file(&transcript_path, &render::new_transcript_note(&lm_id, &meeting_name, &body))?;
        } else {
            update_file(&transcript_path, |text| {
                let text = frontmatter::set_keys(text, &render::transcript_keys(&lm_id, &meeting_name));
                Ok(Some(blocks::replace(&text, "transcript", &body).unwrap_or_else(|| {
                    tracing::info!("transcript block missing; not added again");
                    text
                })))
            })?;
        }

        // Meeting note.
        let ctx = render::LinkCtx { transcript_name: &transcript_name, turns: w.turns, people: &w.meta.speakers };
        let ready = match &w.summary {
            SummaryContent::Ready(s) => Some((
                render::with_warning(w.warning.as_deref(), render::render_summary(&ctx, s)),
                render::render_actions(&ctx, s, self.tasks_format),
            )),
            SummaryContent::Pending(_) => None,
        };
        if meeting.is_none() {
            let (summary_md, actions_md) = match (&ready, &w.summary) {
                (Some((s, a)), _) => {
                    let (block, new_state) = actions::merge(None, a, &state.actions);
                    state.actions = new_state;
                    (s.clone(), block)
                }
                (None, SummaryContent::Pending(reason)) => {
                    let text = render::with_warning(w.warning.as_deref(), render::pending_summary(reason));
                    (text, format!("{}\n- None yet. The summary is pending.", actions::HEADER))
                }
                (None, SummaryContent::Ready(_)) => unreachable!(),
            };
            write_file(&meeting_path, &render::new_meeting_note(&w.meta, &summary_md, &actions_md))?;
        } else {
            let keys = render::meeting_keys(&w.meta);
            let new_state = Mutex::new(None);
            update_file(&meeting_path, |text| {
                let mut text = frontmatter::set_keys(text, &keys);
                // The heading follows a new title, if nobody changed it meanwhile.
                if w.title_is_default && heading_of(&text) == heading {
                    text = set_heading(&text, &w.meta.title);
                }
                if let Some((summary_md, items)) = &ready {
                    match blocks::replace(&text, "summary", summary_md) {
                        Some(t) => text = t,
                        None => tracing::info!("summary block missing; not added again"),
                    }
                    let (block, st) = actions::merge(blocks::get(&text, "actions"), items, &state.actions);
                    match blocks::replace(&text, "actions", &block) {
                        Some(t) => {
                            text = t;
                            *new_state.lock().unwrap() = Some(st);
                        }
                        None => tracing::info!("actions block missing; not added again"),
                    }
                }
                Ok(Some(text))
            })?;
            if let Some(st) = new_state.into_inner().unwrap() {
                state.actions = st;
            }
        }
        Ok(WrittenMeeting {
            meeting_path,
            meeting_name,
            old_meeting_name,
            transcript_path,
            transcript_name,
            title: w.meta.title.clone(),
        })
    }

    /// Sets only the `status` key of a meeting note.
    pub fn set_status(&self, note: &Path, status: Status) -> Result<()> {
        update_file(note, |t| Ok(Some(frontmatter::set_keys(t, &[("status", status.as_str().into())]))))?;
        Ok(())
    }

    /// Moves a note to `<vault>/.trash/` (Obsidian's local trash).
    pub fn trash(&self, note: &Path) -> Result<PathBuf> {
        let dir = self.root.join(TRASH_DIR);
        std::fs::create_dir_all(&dir)?;
        let stem = note.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let mut target = md(&dir, &stem);
        let mut n = 2;
        while target.exists() {
            target = md(&dir, &format!("{stem} ({n})"));
            n += 1;
        }
        std::fs::rename(note, &target)?;
        Ok(target)
    }
}

/// Replaces links to `old` with links to `new` in the app-owned parts of a
/// note (managed blocks and the `speakers` key). Keeps aliases and anchors.
pub fn replace_links_in_owned_parts(text: &str, old: &str, new: &str) -> String {
    let swap = |s: &str| -> String {
        let mut out = s.replace(&format!("[[{old}]]"), &format!("[[{new}]]"));
        out = out.replace(&format!("[[{old}|"), &format!("[[{new}|"));
        out.replace(&format!("[[{old}#"), &format!("[[{new}#"))
    };
    let (fm, body) = frontmatter::split(text);
    let mut out = String::new();
    if let Some(fm) = fm {
        out.push_str("---\n");
        for line in fm.split_inclusive('\n') {
            if line.starts_with("speakers:") { out.push_str(&swap(line)) } else { out.push_str(line) }
        }
        out.push_str("---\n");
    }
    let mut rest = body;
    loop {
        let Some(b) = rest.find("<!-- lm:begin ") else {
            out.push_str(rest);
            break;
        };
        let after_begin = b + rest[b..].find("-->").map_or(0, |i| i + 3);
        let Some(e) = rest[after_begin..].find("<!-- lm:end ") else {
            out.push_str(rest);
            break;
        };
        let e = after_begin + e;
        out.push_str(&rest[..after_begin]);
        out.push_str(&swap(&rest[after_begin..e]));
        rest = &rest[e..];
        let end_line = rest.find("-->").map_or(rest.len(), |i| i + 3);
        out.push_str(&rest[..end_line]);
        rest = &rest[end_line..];
    }
    out
}

#[cfg(test)]
mod tests;
