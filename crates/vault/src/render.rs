//! Markdown for the meeting, transcript, person and dashboard notes (section 9.3).

use lm_core::settings::TasksFormat;
use lm_core::summary::{Summary, UNKNOWN, parse_mmss};

use crate::blocks::wrap;
use crate::frontmatter::{FmValue, render as render_fm};

/// One transcript turn (a `^t-NNNN` block).
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub block_id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Person note name.
    pub speaker: String,
    pub text: String,
}

pub fn block_id(n: usize) -> String {
    format!("t-{n:04}")
}

/// `05:10`, or `1:02:03` from one hour.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}

/// `[[Name]]`
pub fn link(name: &str) -> String {
    format!("[[{name}]]")
}

/// The link that plays the meeting from a time in the LocalMinutes app.
pub fn play_link(lm_id: &str, start_ms: u64) -> String {
    format!("[▶](localminutes://open?meeting={lm_id}&t={})", start_ms / 1000)
}

pub fn render_transcript(turns: &[Turn], lm_id: &str) -> String {
    if turns.is_empty() {
        return "No speech found in this recording.".into();
    }
    turns
        .iter()
        .map(|t| {
            format!(
                "**[{}] {}:** {} {} ^{}",
                clock(t.start_ms),
                link(&t.speaker),
                t.text.trim(),
                play_link(lm_id, t.start_ms),
                t.block_id
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The turn for a time: the last turn that starts at or before it. The time
/// has whole seconds (`mm:ss`), so a turn that starts in that second counts.
pub fn nearest_turn(turns: &[Turn], ms: u64) -> Option<&Turn> {
    let i = turns.partition_point(|t| t.start_ms <= ms + 999);
    turns.get(i.saturating_sub(1))
}

pub struct LinkCtx<'a> {
    pub transcript_name: &'a str,
    pub turns: &'a [Turn],
    /// Note names of the people in the meeting.
    pub people: &'a [String],
}

impl LinkCtx<'_> {
    /// `([[T#^t-0042|12:40]])`, or empty when the time is not usable.
    pub fn time(&self, at: &str) -> String {
        match parse_mmss(at).and_then(|ms| nearest_turn(self.turns, ms)) {
            Some(t) => format!(" ([[{}#^{}|{}]])", self.transcript_name, t.block_id, clock(t.start_ms)),
            None => String::new(),
        }
    }

    /// A person link when the name is a participant, else the plain name.
    pub fn person(&self, name: &str) -> String {
        let n = name.trim();
        match self.people.iter().find(|p| p.eq_ignore_ascii_case(n)) {
            Some(p) => link(p),
            None => n.to_string(),
        }
    }

    fn known(v: &str) -> bool {
        let v = v.trim();
        !v.is_empty() && !v.eq_ignore_ascii_case(UNKNOWN)
    }
}

fn bullets(items: Vec<String>) -> String {
    if items.is_empty() { "- None.".into() } else { items.join("\n") }
}

pub fn render_summary(ctx: &LinkCtx, s: &Summary) -> String {
    let decisions = s
        .decisions
        .iter()
        .map(|d| {
            let by = if LinkCtx::known(&d.by) { format!(" — {}", ctx.person(&d.by)) } else { String::new() };
            format!("- {}{by}{}", d.text.trim(), ctx.time(&d.at))
        })
        .collect();
    let questions = s.open_questions.iter().map(|q| format!("- {}{}", q.text.trim(), ctx.time(&q.at))).collect();
    let topics = if s.topics.is_empty() {
        "- None.".to_string()
    } else {
        s.topics
            .iter()
            .map(|t| format!("### {}{}\n{}", t.title.trim(), ctx.time(&t.start), t.summary.trim()))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let per_speaker = s
        .per_speaker
        .iter()
        .filter(|p| !p.main_points.is_empty())
        .map(|p| format!("- **{}:** {}", ctx.person(&p.name), p.main_points.join(" ")))
        .collect();
    format!(
        "## Overview\n{}\n\n## Decisions\n{}\n\n## Open questions\n{}\n\n## Topics\n{}\n\n## Per speaker\n{}",
        s.overview.trim(),
        bullets(decisions),
        bullets(questions),
        topics,
        bullets(per_speaker)
    )
}

/// Puts a warning (an Obsidian callout) above the summary.
pub fn with_warning(warning: Option<&str>, summary: String) -> String {
    match warning {
        Some(w) => format!("> [!warning] Sound problem\n> {w}\n\n{summary}"),
        None => summary,
    }
}

pub fn pending_summary(reason: &str) -> String {
    format!("## Overview\nSummary pending. {reason}")
}

/// An action item from the summary, before it gets an ID.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionOut {
    pub task: String,
    /// The line text without `- [ ] ` and without the block ID.
    pub body: String,
}

pub fn render_actions(ctx: &LinkCtx, s: &Summary, format: TasksFormat) -> Vec<ActionOut> {
    s.action_items
        .iter()
        .map(|a| {
            let owner = if LinkCtx::known(&a.owner) { format!(" — {}", ctx.person(&a.owner)) } else { String::new() };
            let due = match (LinkCtx::known(&a.due), format) {
                (false, _) => String::new(),
                (true, TasksFormat::ObsidianTasks) => format!(" 📅 {}", a.due.trim()),
                (true, TasksFormat::Plain) => format!(" (due {})", a.due.trim()),
            };
            ActionOut { task: a.task.trim().to_string(), body: format!("{}{owner}{due}{}", a.task.trim(), ctx.time(&a.at)) }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Recording,
    Processing,
    Processed,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recording => "recording",
            Self::Processing => "processing",
            Self::Processed => "processed",
            Self::Failed => "failed",
        }
    }
}

/// Values of the owned frontmatter keys of a meeting note.
#[derive(Debug, Clone, PartialEq)]
pub struct MeetingMeta {
    pub lm_id: String,
    pub title: String,
    /// `YYYY-MM-DD`
    pub date: String,
    /// `HH:MM`
    pub start: String,
    pub end: String,
    pub duration_min: i64,
    pub app: String,
    pub status: Status,
    /// Person note names.
    pub speakers: Vec<String>,
    pub transcript_name: String,
    pub audio_others: String,
    pub audio_me: String,
    pub llm_model: String,
}

pub fn meeting_keys(m: &MeetingMeta) -> Vec<(&'static str, FmValue)> {
    vec![
        ("type", "meeting".into()),
        ("lm_id", m.lm_id.clone().into()),
        ("date", m.date.clone().into()),
        ("start", m.start.clone().into()),
        ("end", m.end.clone().into()),
        ("duration_min", FmValue::Int(m.duration_min)),
        ("app", m.app.clone().into()),
        ("status", m.status.as_str().into()),
        ("speakers", FmValue::List(m.speakers.iter().map(|s| link(s)).collect())),
        ("transcript", link(&m.transcript_name).into()),
        ("audio_others", m.audio_others.clone().into()),
        ("audio_me", m.audio_me.clone().into()),
        ("llm_model", m.llm_model.clone().into()),
    ]
}

pub fn new_meeting_note(m: &MeetingMeta, summary: &str, actions: &str) -> String {
    let mut keys = meeting_keys(m);
    keys.push(("tags", FmValue::List(vec!["meeting".into()])));
    format!("{}\n# {}\n\n{}\n{}\n## My notes\n\n", render_fm(&keys), m.title, wrap("summary", summary), wrap("actions", actions))
}

pub fn transcript_keys(lm_id: &str, meeting_name: &str) -> Vec<(&'static str, FmValue)> {
    vec![("type", "transcript".into()), ("lm_id", lm_id.into()), ("meeting", link(meeting_name).into())]
}

pub fn new_transcript_note(lm_id: &str, meeting_name: &str, body: &str) -> String {
    format!("{}\n{}", render_fm(&transcript_keys(lm_id, meeting_name)), wrap("transcript", body))
}

pub fn meetings_block(meetings: &[String]) -> String {
    let mut out = String::from("## Meetings");
    for m in meetings {
        out.push_str(&format!("\n- {}", link(m)));
    }
    out
}

pub fn new_person_note(lm_person_id: &str, name: &str, is_me: bool, meetings: &[String]) -> String {
    let fm = render_fm(&[
        ("type", "person".into()),
        ("lm_person_id", lm_person_id.into()),
        ("is_me", FmValue::Bool(is_me)),
        ("same_as", "".into()),
        ("aliases", FmValue::List(Vec::new())),
    ]);
    format!("{fm}\n# {name}\n\n{}\n## Notes\n\n", wrap("meetings", &meetings_block(meetings)))
}

pub fn dashboard(meetings_folder: &str) -> String {
    format!(
        "## Open action items\n```tasks\nnot done\npath includes {meetings_folder}\n```\n\n## Recent meetings\n```dataview\nTABLE date, duration_min AS \"Min\", speakers\nFROM \"{meetings_folder}\" WHERE type = \"meeting\"\nSORT date DESC LIMIT 20\n```\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lm_core::summary::*;

    fn turns() -> Vec<Turn> {
        (0..3)
            .map(|i| Turn {
                block_id: block_id(i + 1),
                start_ms: i as u64 * 60_000,
                end_ms: i as u64 * 60_000 + 50_000,
                speaker: if i == 1 { "Asha".into() } else { "Hisham".into() },
                text: format!("line {i}"),
            })
            .collect()
    }

    #[test]
    fn transcript_and_links() {
        let t = turns();
        let body = render_transcript(&t, "m1");
        assert!(body.starts_with(
            "**[00:00] [[Hisham]]:** line 0 [▶](localminutes://open?meeting=m1&t=0) ^t-0001\n\n**[01:00] [[Asha]]:**"
        ));
        assert_eq!(nearest_turn(&t, 90_000).unwrap().block_id, "t-0002");
        assert_eq!(nearest_turn(&t, 0).unwrap().block_id, "t-0001");
        assert_eq!(clock(3_723_000), "1:02:03");
        let people = vec!["Asha".to_string(), "Hisham".to_string()];
        let ctx = LinkCtx { transcript_name: "D - transcript", turns: &t, people: &people };
        assert_eq!(ctx.time("01:30"), " ([[D - transcript#^t-0002|01:00]])");
        assert_eq!(ctx.time("x"), "");
        let s = Summary {
            title: "T".into(),
            overview: "O.".into(),
            topics: vec![],
            decisions: vec![Decision { text: "Ship".into(), by: "asha".into(), at: "02:05".into() }],
            action_items: vec![ActionItem {
                task: "Fix bug".into(),
                owner: "Hisham".into(),
                due: "2026-12-18".into(),
                at: "00:10".into(),
            }],
            open_questions: vec![],
            per_speaker: vec![SpeakerPoints { name: "Asha".into(), main_points: vec!["A.".into()] }],
        };
        let md = render_summary(&ctx, &s);
        assert!(md.contains("- Ship — [[Asha]] ([[D - transcript#^t-0003|02:00]])"));
        assert!(md.contains("## Open questions\n- None."));
        assert!(md.contains("- **[[Asha]]:** A."));
        let a = render_actions(&ctx, &s, TasksFormat::ObsidianTasks);
        assert_eq!(a[0].body, "Fix bug — [[Hisham]] 📅 2026-12-18 ([[D - transcript#^t-0001|00:00]])");
    }
}
