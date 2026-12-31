//! Finds the app's notes in the vault by their IDs, not by file name (rule 5).

use std::path::{Path, PathBuf};

use crate::frontmatter::{self, get_bool, get_list, get_str};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Meeting,
    Transcript,
    Person,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteRef {
    pub path: PathBuf,
    /// File name without `.md` (the Obsidian link target).
    pub name: String,
    pub kind: NoteKind,
    pub lm_id: Option<String>,
    pub lm_person_id: Option<String>,
    pub is_me: bool,
    pub same_as: String,
    pub aliases: Vec<String>,
}

/// Folders the app never enters: dot folders (`.obsidian`, `.trash`, `.git`)
/// and the audio folder.
pub fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name == "_audio"
}

/// True for a Markdown file that the app must look at (not in a skipped folder).
pub fn is_vault_note(vault: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(vault) else { return false };
    let mut parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let Some(file) = parts.pop() else { return false };
    file.ends_with(".md") && !file.starts_with('.') && !parts.iter().any(|p| skip_dir(p))
}

/// Reads one note. Files that the app does not own give `kind: Other`.
pub fn read_note(path: &Path) -> Option<NoteRef> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(note_from_text(path, &text))
}

pub fn note_from_text(path: &Path, text: &str) -> NoteRef {
    let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let fm = match frontmatter::parse(text) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "frontmatter not readable");
            Default::default()
        }
    };
    let kind = match get_str(&fm, "type").as_deref() {
        Some("meeting") if fm.contains_key("lm_id") => NoteKind::Meeting,
        Some("transcript") if fm.contains_key("lm_id") => NoteKind::Transcript,
        Some("person") if fm.contains_key("lm_person_id") => NoteKind::Person,
        _ => NoteKind::Other,
    };
    NoteRef {
        path: path.to_path_buf(),
        name,
        kind,
        lm_id: get_str(&fm, "lm_id"),
        lm_person_id: get_str(&fm, "lm_person_id"),
        is_me: get_bool(&fm, "is_me"),
        same_as: get_str(&fm, "same_as").unwrap_or_default(),
        aliases: get_list(&fm, "aliases"),
    }
}

/// Every Markdown note in the vault (outside skipped folders).
pub fn walk(vault: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![vault.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !skip_dir(&name) {
                    stack.push(e.path());
                }
            } else if ft.is_file() && name.ends_with(".md") && !name.starts_with('.') {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// All notes of the vault with their IDs.
pub fn scan(vault: &Path) -> Vec<NoteRef> {
    walk(vault).iter().filter_map(|p| read_note(p)).collect()
}

/// Strips `[[` `]]`, an alias part and a heading part from a link.
pub fn link_target(link: &str) -> String {
    let s = link.trim().trim_start_matches("[[").trim_end_matches("]]");
    let s = s.split('|').next().unwrap_or(s);
    let s = s.split('#').next().unwrap_or(s);
    s.rsplit('/').next().unwrap_or(s).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_finds_notes_and_skips_config() {
        let v = tempfile::tempdir().unwrap();
        let w = |p: &str, t: &str| {
            let f = v.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        };
        w("Meetings/2026/12/A.md", "---\ntype: meeting\nlm_id: m1\n---\n");
        w("People/Asha.md", "---\ntype: person\nlm_person_id: p-0001\nis_me: false\nsame_as: \"[[Bob]]\"\naliases: [Ash]\n---\n");
        w("Free.md", "# no frontmatter");
        w(".obsidian/x.md", "---\ntype: meeting\nlm_id: bad\n---\n");
        w(".trash/y.md", "---\ntype: meeting\nlm_id: bad\n---\n");
        let notes = scan(v.path());
        assert_eq!(notes.len(), 3);
        let p = notes.iter().find(|n| n.kind == NoteKind::Person).unwrap();
        assert_eq!(p.name, "Asha");
        assert_eq!(link_target(&p.same_as), "Bob");
        assert_eq!(p.aliases, vec!["Ash"]);
        assert!(notes.iter().all(|n| n.lm_id.as_deref() != Some("bad")));
        assert!(!is_vault_note(v.path(), &v.path().join(".obsidian/x.md")));
        assert!(is_vault_note(v.path(), &v.path().join("People/Asha.md")));
        assert_eq!(link_target("[[Folder/Note#^t-0001|12:00]]"), "Note");
    }
}
