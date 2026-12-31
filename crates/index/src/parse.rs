//! Reads the app's notes back for the index. The vault is the main record:
//! the index takes everything from the notes, so my edits are in the index.

use std::path::Path;

use lm_core::summary::parse_mmss;
use lm_vault::{blocks, frontmatter};

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTurn {
    pub block_id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: String,
    pub text: String,
}

/// Lines `**[00:12] [[Name]]:** text ^t-0001`. Other lines are skipped.
pub fn parse_transcript(block: &str) -> Vec<ParsedTurn> {
    let mut out: Vec<ParsedTurn> = Vec::new();
    for line in block.lines() {
        let Some(rest) = line.trim().strip_prefix("**[") else { continue };
        let Some((time, rest)) = rest.split_once("] ") else { continue };
        let Some(start_ms) = parse_mmss(time) else { continue };
        let Some((speaker, text)) = rest.split_once(":** ") else { continue };
        let speaker = lm_vault::scan::link_target(speaker);
        let (text, block_id) = match text.rfind(" ^t-") {
            Some(i) => (text[..i].trim().to_string(), text[i + 2..].trim().to_string()),
            None => (text.trim().to_string(), String::new()),
        };
        // The play link at the end of the line is not part of the text.
        let text = match text.rfind(" [▶](localminutes://") {
            Some(i) if text.ends_with(')') => text[..i].trim_end().to_string(),
            _ => text,
        };
        out.push(ParsedTurn { block_id, start_ms, end_ms: start_ms, speaker, text });
    }
    // A turn ends where the next one starts (the note has no end times).
    for i in 0..out.len() {
        let next = out.get(i + 1).map(|t| t.start_ms);
        let words = out[i].text.split_whitespace().count() as u64;
        out[i].end_ms = next.unwrap_or(out[i].start_ms + 400 * words.max(1)).max(out[i].start_ms);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAction {
    pub ai_id: String,
    pub task: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub block_id: Option<String>,
    pub done: bool,
}

/// The first `^t-NNNN` anchor in a line.
pub fn first_block_ref(line: &str) -> Option<String> {
    let i = line.find("#^t-")?;
    let id: String = line[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    Some(id)
}

pub use lm_vault::actions::plain;

pub fn parse_actions(block: &str) -> Vec<ParsedAction> {
    let mut out = Vec::new();
    for line in block.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("- [") else { continue };
        let mut chars = rest.chars();
        let Some(mark) = chars.next() else { continue };
        let Some(rest) = chars.as_str().strip_prefix("] ") else { continue };
        let Some(i) = rest.rfind(" ^lm-ai-") else { continue };
        let (body, ai_id) = (&rest[..i], rest[i + 2..].trim().to_string());
        let block_id = first_block_ref(body);
        let p = lm_vault::actions::split_body(body);
        let owner = p.owner.map(lm_vault::scan::link_target).filter(|o| !o.is_empty());
        let (task, due) = (p.task, p.due.map(String::from));
        out.push(ParsedAction { ai_id, task: plain(task).trim().to_string(), owner, due, block_id, done: mark != ' ' });
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedMeeting {
    pub lm_id: String,
    pub title: String,
    pub date: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub duration_min: Option<i64>,
    pub status: String,
    pub audio_dir: Option<String>,
    pub speakers: Vec<String>,
    /// The summary block, if the note has one.
    pub summary: Option<String>,
    pub actions: Vec<ParsedAction>,
}

/// The `# Title` line of the note body, else the file name.
fn title_of(path: &Path, body: &str) -> String {
    body.lines()
        .find_map(|l| l.strip_prefix("# "))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned())
}

pub fn parse_meeting(path: &Path, text: &str) -> Option<ParsedMeeting> {
    let fm = frontmatter::parse(text).ok()?;
    let get = |k: &str| frontmatter::get_str(&fm, k).filter(|v| !v.is_empty());
    let lm_id = get("lm_id")?;
    let (_, body) = frontmatter::split(text);
    let audio_dir = get("audio_others").or_else(|| get("audio_me")).map(|a| {
        let p = lm_core::paths::expand_tilde(Path::new(&a));
        p.parent().map(Path::to_path_buf).unwrap_or_default().to_string_lossy().into_owned()
    });
    Some(ParsedMeeting {
        lm_id,
        title: title_of(path, body),
        date: get("date").unwrap_or_default(),
        start: get("start"),
        end: get("end"),
        duration_min: get("duration_min").and_then(|d| d.parse().ok()),
        status: get("status").unwrap_or_else(|| "processed".into()),
        audio_dir,
        speakers: frontmatter::get_list(&fm, "speakers").iter().map(|s| lm_vault::scan::link_target(s)).collect(),
        summary: blocks::get(text, "summary").map(String::from),
        actions: blocks::get(text, "actions").map(parse_actions).unwrap_or_default(),
    })
}

/// Text pieces of the summary block for semantic search: the overview, each
/// list item and each topic, with the transcript block they point to.
pub fn summary_items(summary: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut overview = String::new();
    let mut section = "";
    let mut topic: Option<(String, Option<String>)> = None;
    for line in summary.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            if let Some(tp) = topic.take() {
                out.push(tp);
            }
            section = if h.starts_with("Overview") { "overview" } else { "list" };
            continue;
        }
        if let Some(h) = t.strip_prefix("### ") {
            if let Some(tp) = topic.take() {
                out.push(tp);
            }
            topic = Some((format!("Topic: {}", plain(strip_time(h))), first_block_ref(h)));
            continue;
        }
        if t.is_empty() || t.starts_with("- None") {
            continue;
        }
        match (&mut topic, section) {
            (Some((text, _)), _) => {
                text.push_str(". ");
                text.push_str(&plain(t));
            }
            (None, "overview") => {
                overview.push_str(t);
                overview.push(' ');
            }
            (None, _) => {
                if let Some(item) = t.strip_prefix("- ") {
                    out.push((plain(strip_time(item)).replace("**", ""), first_block_ref(item)));
                }
            }
        }
    }
    if let Some(tp) = topic {
        out.push(tp);
    }
    if !overview.trim().is_empty() && !overview.contains("Summary pending") {
        out.insert(0, (overview.trim().to_string(), None));
    }
    out
}

fn strip_time(s: &str) -> &str {
    match s.find(" ([[") {
        Some(i) => &s[..i],
        None => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_lines() {
        let t =
            parse_transcript("**[00:12] [[Hisham]]:** Hi all. ^t-0001\n\n**[1:00:20] [[Asha|A]]:** Sure: yes. ^t-0002\nnoise");
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].start_ms, t[0].end_ms), (12_000, 3_620_000));
        assert_eq!(t[1].speaker, "Asha");
        assert_eq!(t[1].text, "Sure: yes.");
        assert_eq!(t[1].block_id, "t-0002");
    }

    #[test]
    fn action_lines() {
        let a = parse_actions(
            "## Action items\n- [x] Fix the [[Login]] bug — [[Hisham]] 📅 2026-12-18 ([[T#^t-0055|15:02]]) ^lm-ai-001\n- [ ] Plain one (due 2026-12-20) ^lm-ai-002\n- [ ] mine",
        );
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].task, "Fix the Login bug");
        assert_eq!(a[0].owner.as_deref(), Some("Hisham"));
        assert_eq!(a[0].due.as_deref(), Some("2026-12-18"));
        assert_eq!(a[0].block_id.as_deref(), Some("t-0055"));
        assert!(a[0].done && !a[1].done);
        assert_eq!(a[1].due.as_deref(), Some("2026-12-20"));
    }

    #[test]
    fn summary_pieces() {
        let s = "## Overview\nWe met.\n\n## Decisions\n- Ship Friday — [[Asha]] ([[T#^t-0042|12:40]])\n\n## Open questions\n- None.\n\n## Topics\n### Release ([[T#^t-0007|05:10]])\nPlan it.";
        let items = summary_items(s);
        assert_eq!(items[0], ("We met.".to_string(), None));
        assert_eq!(items[1], ("Ship Friday — Asha".to_string(), Some("t-0042".to_string())));
        assert_eq!(items[2], ("Topic: Release. Plan it.".to_string(), Some("t-0007".to_string())));
    }
}
