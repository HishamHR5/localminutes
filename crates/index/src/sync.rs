//! Vault -> index (section 9.5). The watcher and `reindex --full` use the same
//! functions, so both give the same index.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use lm_vault::{NoteKind, NoteRef, Vault, scan};

use crate::{Embedder, Index, PersonRow, VoiceprintStore, parse};

pub struct Syncer<'a> {
    pub vault: &'a Vault,
    pub index: &'a mut Index,
    pub voiceprints: &'a mut VoiceprintStore,
    pub voiceprints_path: &'a Path,
    pub embedder: Option<&'a dyn Embedder>,
}

/// What a sync run did (for logs and the CLI).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SyncReport {
    pub meetings_indexed: Vec<String>,
    pub meetings_removed: Vec<String>,
    pub people_updated: Vec<String>,
    pub people_removed: Vec<String>,
    /// (from, into) person note names.
    pub merges: Vec<(String, String)>,
}

fn person_row(n: &NoteRef) -> PersonRow {
    PersonRow {
        lm_person_id: n.lm_person_id.clone().unwrap_or_default(),
        note_path: n.path.to_string_lossy().into_owned(),
        name: n.name.clone(),
        is_me: n.is_me,
        aliases: n.aliases.clone(),
        samples: 0,
    }
}

impl Syncer<'_> {
    /// Rebuilds the full index from the vault and the voiceprint file.
    pub fn full(&mut self) -> Result<SyncReport> {
        // Read the vault first: when it cannot be read, or while macOS asks
        // the user for access, the old index stays.
        self.vault.check_readable()?;
        let notes = self.vault.scan();
        self.index.clear()?;
        let mut report = SyncReport::default();
        // Merges first: they change other notes.
        self.apply_merges(&notes, &mut report)?;
        let notes = if report.merges.is_empty() { notes } else { self.vault.scan() };
        for n in notes.iter().filter(|n| n.kind == NoteKind::Person) {
            self.index.upsert_person(&person_row(n))?;
            report.people_updated.push(n.name.clone());
        }
        self.index.sync_voiceprints(self.voiceprints)?;
        let ids: BTreeSet<String> =
            notes.iter().filter(|n| n.kind == NoteKind::Meeting).filter_map(|n| n.lm_id.clone()).collect();
        for id in ids {
            self.index_meeting(&notes, &id)?;
            report.meetings_indexed.push(id);
        }
        Ok(report)
    }

    /// Indexes one meeting from its meeting note and transcript note.
    pub fn index_meeting(&mut self, notes: &[NoteRef], lm_id: &str) -> Result<bool> {
        let find = |k| notes.iter().find(|n| n.kind == k && n.lm_id.as_deref() == Some(lm_id));
        let Some(note) = find(NoteKind::Meeting) else { return Ok(false) };
        let text = std::fs::read_to_string(&note.path)?;
        let Some(m) = parse::parse_meeting(&note.path, &text) else { return Ok(false) };
        let transcript = find(NoteKind::Transcript);
        let turns = match transcript {
            Some(t) => std::fs::read_to_string(&t.path)
                .ok()
                .and_then(|tx| lm_vault::blocks::get(&tx, "transcript").map(parse::parse_transcript))
                .unwrap_or_default(),
            None => Vec::new(),
        };
        self.index.index_meeting(&m, &note.path, transcript.map(|t| t.path.as_path()), &turns, self.embedder)?;
        Ok(true)
    }

    /// Handles changed and removed vault files (from the watcher).
    pub fn apply(&mut self, changed: &[PathBuf], removed: &[PathBuf]) -> Result<SyncReport> {
        let mut report = SyncReport::default();
        let mut notes = self.vault.scan();
        let touched: Vec<NoteRef> = changed
            .iter()
            .filter(|p| scan::is_vault_note(&self.vault.root, p))
            .filter_map(|p| notes.iter().find(|n| &n.path == p).cloned())
            .collect();
        let mut meeting_ids = BTreeSet::new();
        if touched.iter().any(|n| n.kind == NoteKind::Person && !n.same_as.trim().is_empty()) {
            meeting_ids = self.apply_merges(&notes, &mut report)?;
            if !report.merges.is_empty() {
                notes = self.vault.scan();
            }
        }
        // People first: meetings map speaker names to people.
        for n in &touched {
            match n.kind {
                NoteKind::Person if notes.iter().any(|x| x.path == n.path) => {
                    let old = self.index.person_by_path(&n.path)?;
                    self.index.upsert_person(&person_row(n))?;
                    if let Some(vp) = self.voiceprints.people.get(n.lm_person_id.as_deref().unwrap_or_default()) {
                        self.index.set_voiceprint(n.lm_person_id.as_deref().unwrap_or_default(), &vp.embedding, vp.samples)?;
                    }
                    report.people_updated.push(n.name.clone());
                    // A rename changes the speaker names: re-index this person's meetings.
                    if old.is_some_and(|o| o.name != n.name) {
                        meeting_ids.extend(self.meetings_with_person(&notes, &n.name));
                    }
                }
                NoteKind::Meeting | NoteKind::Transcript => {
                    if let Some(id) = &n.lm_id {
                        meeting_ids.insert(id.clone());
                    }
                }
                _ => {}
            }
        }
        // A person note that moved: the new path came as a change (above).
        for p in removed {
            if let Some(m) = self.index.meeting_by_path(p)? {
                let still = notes.iter().any(|n| n.kind == NoteKind::Meeting && n.lm_id.as_deref() == Some(m.lm_id.as_str()));
                if still {
                    meeting_ids.insert(m.lm_id);
                } else {
                    tracing::info!(lm_id = %m.lm_id, "meeting note deleted; removed from the index (audio kept)");
                    self.index.remove_meeting(&m.lm_id)?;
                    report.meetings_removed.push(m.lm_id);
                }
            }
            if let Some(person) = self.index.person_by_path(p)? {
                let still = notes
                    .iter()
                    .any(|n| n.kind == NoteKind::Person && n.lm_person_id.as_deref() == Some(person.lm_person_id.as_str()));
                if !still {
                    tracing::info!(person = %person.lm_person_id, "person note deleted; voiceprint removed");
                    self.index.remove_person(&person.lm_person_id)?;
                    self.voiceprints.people.remove(&person.lm_person_id);
                    self.voiceprints.save(self.voiceprints_path)?;
                    report.people_removed.push(person.name);
                }
            }
        }
        for id in meeting_ids {
            if self.index_meeting(&notes, &id)? {
                report.meetings_indexed.push(id);
            }
        }
        Ok(report)
    }

    fn meetings_with_person(&self, notes: &[NoteRef], name: &str) -> Vec<String> {
        let link = format!("[[{name}");
        notes
            .iter()
            .filter(|n| matches!(n.kind, NoteKind::Meeting | NoteKind::Transcript))
            .filter(|n| std::fs::read_to_string(&n.path).is_ok_and(|t| t.contains(&link)))
            .filter_map(|n| n.lm_id.clone())
            .collect()
    }

    /// `same_as: "[[Asha]]"` in a person note: move the voiceprint into Asha,
    /// rewrite the links, add the meetings to Asha's note, then move the old
    /// note to `<vault>/.trash/`.
    /// Returns the IDs of the meetings whose notes changed.
    fn apply_merges(&mut self, notes: &[NoteRef], report: &mut SyncReport) -> Result<BTreeSet<String>> {
        let mut changed_ids = BTreeSet::new();
        for from in notes.iter().filter(|n| n.kind == NoteKind::Person && !n.same_as.trim().is_empty()) {
            let target_name = scan::link_target(&from.same_as);
            let lower = target_name.to_lowercase();
            let Some(into) = notes.iter().find(|n| {
                n.kind == NoteKind::Person
                    && n.path != from.path
                    && (n.name.to_lowercase() == lower || n.aliases.iter().any(|a| a.to_lowercase() == lower))
            }) else {
                tracing::warn!(from = %from.name, target = %target_name, "same_as: no person note with this name");
                continue;
            };
            let (from_id, into_id) =
                (from.lm_person_id.clone().unwrap_or_default(), into.lm_person_id.clone().unwrap_or_default());
            self.voiceprints.merge(&from_id, &into_id);
            self.voiceprints.save(self.voiceprints_path)?;
            if let Some(vp) = self.voiceprints.people.get(&into_id) {
                self.index.set_voiceprint(&into_id, &vp.embedding, vp.samples)?;
            }
            // Links in meeting and transcript notes (app-owned parts only).
            let mut moved_meetings = Vec::new();
            for n in notes.iter().filter(|n| matches!(n.kind, NoteKind::Meeting | NoteKind::Transcript)) {
                let changed = lm_vault::update_file(&n.path, |t| {
                    Ok(Some(lm_vault::replace_links_in_owned_parts(t, &from.name, &into.name)))
                })?;
                if changed {
                    changed_ids.extend(n.lm_id.clone());
                    if n.kind == NoteKind::Meeting {
                        moved_meetings.push(n.name.clone());
                    }
                }
            }
            for m in &moved_meetings {
                self.vault.add_meeting_link(&into.path, m, None)?;
            }
            let trashed = self.vault.trash(&from.path)?;
            tracing::info!(from = %from.name, into = %into.name, trash = %trashed.display(), "merged person notes");
            self.index.remove_person(&from_id)?;
            report.merges.push((from.name.clone(), into.name.clone()));
        }
        Ok(changed_ids)
    }
}
