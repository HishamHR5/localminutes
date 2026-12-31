//! Meeting summary with the summary engine (section 10).
//!
//! - Structured output: `format` = the JSON schema, temperature 0.2.
//! - The transcript goes in as `[mm:ss] Name: text` lines.
//! - Long transcripts: map-reduce over windows of about 15 minutes.
//! - The result is validated; on failure the model gets one retry with the error.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::engine::{ChatOptions, Engine, Message};
pub use lm_core::summary::*;

/// The JSON schema given to the engine as `format`.
/// Largest list sizes. The engine enforces them while the model writes, so the
/// JSON of a long meeting stays under the answer limit (`ANSWER_TOKENS`).
pub const MAX_TOPICS: u32 = 8;
pub const MAX_DECISIONS: u32 = 12;
pub const MAX_ACTIONS: u32 = 15;
pub const MAX_QUESTIONS: u32 = 8;
pub const MAX_SPEAKERS: u32 = 10;
pub const MAX_POINTS: u32 = 4;
/// Longest texts (characters). A small model can repeat a sentence without
/// an end; the limit stops it. A normal text is much shorter.
pub const MAX_OVERVIEW: usize = 1_500;
pub const MAX_TOPIC_TEXT: usize = 800;
pub const MAX_TEXT: usize = 400;

pub fn schema() -> Value {
    let text = |max: usize| json!({ "type": "string", "maxLength": max });
    let s = text(MAX_TEXT);
    let obj = |props: Value, req: &[&str]| json!({ "type": "object", "properties": props, "required": req });
    let list = |items: Value, max: u32| json!({ "type": "array", "items": items, "maxItems": max });
    json!({
        "type": "object",
        "properties": {
            "title": s,
            "overview": text(MAX_OVERVIEW),
            "topics": list(obj(json!({
                "title": s, "summary": text(MAX_TOPIC_TEXT), "speakers": list(s.clone(), MAX_SPEAKERS), "start": s
            }), &["title", "summary", "speakers", "start"]), MAX_TOPICS),
            "decisions": list(obj(json!({ "text": s, "by": s, "at": s }), &["text", "by", "at"]), MAX_DECISIONS),
            "action_items": list(obj(json!({
                "task": s, "owner": s, "due": s, "at": s
            }), &["task", "owner", "due", "at"]), MAX_ACTIONS),
            "open_questions": list(obj(json!({ "text": s, "at": s }), &["text", "at"]), MAX_QUESTIONS),
            "per_speaker": list(obj(json!({
                "name": s, "main_points": list(s.clone(), MAX_POINTS)
            }), &["name", "main_points"]), MAX_SPEAKERS)
        },
        "required": ["title", "overview", "topics", "decisions", "action_items", "open_questions", "per_speaker"]
    })
}

/// One transcript line for the model.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start_ms: u64,
    pub speaker: String,
    pub text: String,
}

fn is_date(d: &str) -> bool {
    chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
}

/// Checks the rules the schema cannot express. Fixes small problems
/// (whitespace, empty owner) and returns an error text for real ones.
pub fn validate(s: &mut Summary, duration_ms: u64) -> std::result::Result<(), String> {
    let mut errors = Vec::new();
    let limit = duration_ms + 60_000;
    let check_at = |at: &str, what: &str, errors: &mut Vec<String>| match parse_mmss(at) {
        Some(ms) if ms <= limit => {}
        Some(_) => errors.push(format!("{what}: time \"{at}\" is after the end of the meeting")),
        None => errors.push(format!("{what}: time \"{at}\" is not mm:ss")),
    };
    let fix = |v: &mut String| {
        *v = v.trim().to_string();
        if v.is_empty() {
            *v = UNKNOWN.into();
        }
    };
    s.title = s.title.trim().to_string();
    s.overview = s.overview.trim().to_string();
    if s.overview.is_empty() {
        errors.push("overview is empty".into());
    }
    for (i, t) in s.topics.iter().enumerate() {
        check_at(&t.start, &format!("topics[{i}].start"), &mut errors);
    }
    for (i, d) in s.decisions.iter_mut().enumerate() {
        fix(&mut d.by);
        check_at(&d.at, &format!("decisions[{i}].at"), &mut errors);
    }
    for (i, a) in s.action_items.iter_mut().enumerate() {
        fix(&mut a.owner);
        fix(&mut a.due);
        if a.due != UNKNOWN && !is_date(&a.due) {
            errors.push(format!("action_items[{i}].due: \"{}\" is not YYYY-MM-DD or unknown", a.due));
        }
        if a.task.trim().is_empty() {
            errors.push(format!("action_items[{i}].task is empty"));
        }
        check_at(&a.at, &format!("action_items[{i}].at"), &mut errors);
    }
    for (i, q) in s.open_questions.iter().enumerate() {
        check_at(&q.at, &format!("open_questions[{i}].at"), &mut errors);
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

const SYSTEM: &str = "You write meeting minutes. Use only facts from the transcript. \
Do not invent names, dates or tasks. Write \"unknown\" for an owner, a person or a due date \
that nobody said. Every decision, action item, open question and topic must have the time \
(mm:ss) of the transcript line it comes from. Write the minutes in the language of the transcript. \
Use the speaker names exactly as they appear in the transcript. \
Be brief: the overview has 3-5 sentences, each topic summary 1-3 sentences, each other item one sentence. \
Keep only the important topics, decisions and open questions. \
The title names the main subject of the meeting in 3 to 8 words, for example \"Login bug and release date\". \
Do not put the word \"meeting\" or \"minutes\" or a date in the title. \
An action item is a task that a person agreed to do or was asked to do, best with an owner and a due date; \
general remarks (\"we should keep an eye on it\", \"I can share details later\", \"it needs an owner\") are not action items. \
Do not list the same task twice.";

fn transcript_text(lines: &[Line]) -> String {
    lines.iter().map(|l| format!("[{}] {}: {}", mmss(l.start_ms), l.speaker, l.text)).collect::<Vec<_>>().join("\n")
}

/// Rough token count: about 3.5 characters per token, and one token for each
/// character that is not ASCII (for example Chinese or Hindi).
fn tokens(text: &str) -> u32 {
    let ascii = text.bytes().filter(u8::is_ascii).count();
    let other = text.chars().filter(|c| !c.is_ascii()).count();
    (ascii as f64 / 3.5).ceil() as u32 + other as u32
}

/// The context to reserve for a prompt of about `prompt` tokens. A context
/// uses memory (about 2.4 GB for 16k tokens with an 8B model), so the engine
/// gets only what the call needs. 16k is also the context of Ask: then the
/// engine does not start again between a summary and a question.
fn needed_ctx(prompt: u32, max: u32) -> u32 {
    (prompt + prompt / 2 + ANSWER_TOKENS + 1_024).max(16_384).next_multiple_of(4_096).min(max)
}

pub struct SummaryRequest<'a> {
    pub model: &'a str,
    pub lines: &'a [Line],
    pub duration_ms: u64,
    /// Meeting date, so the model can turn "on Friday" into a date.
    pub date: &'a str,
    /// Largest context to use (tokens). A smaller one uses less memory.
    pub max_ctx: u32,
    /// Unload the model right after the summary (frees its memory).
    pub unload_after: bool,
}

/// Context to use: the model's own length, at most 32k tokens (memory).
const MAX_CTX: u32 = 32_768;
/// Tokens kept free for the answer.
const ANSWER_TOKENS: u32 = 4_096;
const WINDOW_MS: u64 = 15 * 60_000;
/// Longer meetings are summarized in parts, even when they fit in the
/// context: in one pass, models lose the facts from the middle and the end.
const SINGLE_PASS_MAX_MS: u64 = 20 * 60_000;
/// Points per speaker after the parts are joined.
const MAX_POINTS_MERGED: usize = 6;

/// Writes the summary. The title always names a subject, or it is empty.
pub fn summarize(engine: &Engine, req: &SummaryRequest) -> Result<Summary> {
    let mut s = write_summary(engine, req)?;
    s.title = match crate::title::clean(&s.title) {
        Some(t) => t,
        None => {
            tracing::info!("the title is too general; ask for a better one");
            better_title(engine, req, &s)
        }
    };
    Ok(s)
}

/// Asks only for a title: much faster than a new summary. When the answer is
/// also too general, the first topic is the title.
fn better_title(engine: &Engine, req: &SummaryRequest, s: &Summary) -> String {
    let topics: Vec<&str> = s.topics.iter().map(|t| t.title.as_str()).collect();
    let prompt = format!(
        "Write a title for this meeting: the main subject in 3 to 8 words, in the language of the text. \
Do not use the words \"meeting\" and \"minutes\". Do not write a date.\n\nOverview: {}\nTopics: {}",
        s.overview,
        topics.join("; ")
    );
    let opts = ChatOptions {
        temperature: Some(0.2),
        num_ctx: Some(4_096),
        format: Some(json!({ "type": "object", "properties": { "title": { "type": "string" } }, "required": ["title"] })),
        think: Some(false),
        num_predict: Some(100),
        unload_after: req.unload_after,
        ..Default::default()
    };
    let asked = engine
        .chat(req.model, &[Message::new("user", prompt)], &opts)
        .ok()
        .and_then(|a| serde_json::from_str::<Value>(&a.content).ok())
        .and_then(|v| v["title"].as_str().and_then(crate::title::clean));
    asked.or_else(|| topics.iter().find_map(|t| crate::title::clean(t))).unwrap_or_default()
}

fn write_summary(engine: &Engine, req: &SummaryRequest) -> Result<Summary> {
    let ctx = engine.context_length(req.model)?.unwrap_or(8_192).min(MAX_CTX).min(req.max_ctx.max(4_096));
    let text = transcript_text(req.lines);
    let budget = ctx.saturating_sub(ANSWER_TOKENS + 600);
    let opts = ChatOptions {
        temperature: Some(0.2),
        num_ctx: Some(needed_ctx(tokens(&text), ctx)),
        format: Some(schema()),
        // The summary is a JSON extraction task: hidden reasoning makes it
        // much slower (minutes on long meetings) and can fill the context.
        think: Some(false),
        // A limit, so a model that does not stop cannot run for ever.
        num_predict: Some(ANSWER_TOKENS as i32),
        ..Default::default()
    };
    // The last call can unload the model.
    let last_opts = ChatOptions { unload_after: req.unload_after, ..opts.clone() };
    if tokens(&text) <= budget && req.duration_ms <= SINGLE_PASS_MAX_MS {
        let prompt = format!("Meeting date: {}. Write the minutes of this meeting as JSON.\n\nTranscript:\n{text}", req.date);
        return ask_valid(engine, req.model, &prompt, &last_opts, req.duration_ms);
    }
    // Map: one partial summary per window.
    let mut partials = Vec::new();
    let parts = windows(req.lines, WINDOW_MS, budget);
    let longest = parts.iter().map(|w| tokens(&transcript_text(w))).max().unwrap_or(0);
    let opts = ChatOptions { num_ctx: Some(needed_ctx(longest, ctx)), ..opts };
    for (i, window) in parts.iter().enumerate() {
        tracing::info!(window = i + 1, lines = window.len(), "summary window");
        let prompt = format!(
            "Meeting date: {}. This is part {} of a longer meeting. Write the minutes of this part as JSON.\n\nTranscript:\n{}",
            req.date,
            i + 1,
            transcript_text(window)
        );
        partials.push(ask_valid(engine, req.model, &prompt, &opts, req.duration_ms)?);
    }
    // Reduce. The lists are joined in code, so no item of a part is lost.
    // The model only writes the title, the overview and the merged topics.
    let mut merged = merge_parts(&partials);
    let input: Vec<Value> = partials
        .iter()
        .enumerate()
        .map(|(i, p)| json!({ "part": i + 1, "title": p.title, "overview": p.overview, "topics": p.topics }))
        .collect();
    let prompt = format!(
        "Meeting date: {}. These are the overviews and topics of the consecutive parts of one meeting, as JSON. \
Write one title for the whole meeting, one overview of 3-5 sentences for the whole meeting, and at most {MAX_TOPICS} \
merged topics with the start time of each (mm:ss, from the input). Remove duplicates.\n\n{}",
        req.date,
        serde_json::to_string(&input)?
    );
    let num_ctx = opts.num_ctx.max(Some(needed_ctx(tokens(&prompt), ctx)));
    let head_opts = ChatOptions { format: Some(head_schema()), num_ctx, ..last_opts };
    match ask_head(engine, req.model, &prompt, &head_opts, req.duration_ms) {
        Ok(h) => {
            merged.title = h.title;
            merged.overview = h.overview;
            merged.topics = h.topics;
        }
        Err(e) => {
            // The parts are still good: keep their joined topics.
            tracing::warn!(error = %e, "the merged overview failed; the overview of the parts is used");
            merged.topics.truncate(MAX_TOPICS as usize);
        }
    }
    Ok(merged)
}

/// Title, overview and topics of the whole meeting (the reduce step).
#[derive(Debug, serde::Deserialize)]
struct Head {
    title: String,
    overview: String,
    topics: Vec<Topic>,
}

fn head_schema() -> Value {
    let full = schema();
    json!({
        "type": "object",
        "properties": {
            "title": full["properties"]["title"],
            "overview": full["properties"]["overview"],
            "topics": full["properties"]["topics"],
        },
        "required": ["title", "overview", "topics"]
    })
}

fn ask_head(engine: &Engine, model: &str, prompt: &str, opts: &ChatOptions, duration_ms: u64) -> Result<Head> {
    let messages = vec![Message::new("system", SYSTEM), Message::new("user", prompt)];
    let answer = engine.chat(model, &messages, opts)?;
    let mut h: Head = serde_json::from_str(&answer.content).context("invalid JSON")?;
    h.title = h.title.trim().to_string();
    h.overview = h.overview.trim().to_string();
    if h.overview.is_empty() {
        bail!("the overview is empty");
    }
    let endless = h.overview.chars().count() >= MAX_OVERVIEW;
    if endless || h.topics.iter().any(|t| t.summary.chars().count() >= MAX_TOPIC_TEXT) {
        bail!("the model repeated itself");
    }
    h.topics.retain(|t| parse_mmss(&t.start).is_some_and(|ms| ms <= duration_ms + 60_000));
    Ok(h)
}

/// Lower-case letters and digits only: "Ship it!" and "ship it" are the same item.
fn norm(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Joins the summaries of consecutive parts. Decisions, action items and
/// open questions are kept in time order without duplicates. Each speaker
/// gets points from all parts (one from each part in turn).
pub fn merge_parts(parts: &[Summary]) -> Summary {
    let mut out = Summary {
        title: parts.first().map(|p| p.title.clone()).unwrap_or_default(),
        overview: parts.iter().map(|p| p.overview.trim()).filter(|o| !o.is_empty()).collect::<Vec<_>>().join(" "),
        topics: parts.iter().flat_map(|p| p.topics.iter().cloned()).collect(),
        decisions: Vec::new(),
        action_items: Vec::new(),
        open_questions: Vec::new(),
        per_speaker: Vec::new(),
    };
    let mut seen = std::collections::HashSet::new();
    for p in parts {
        for d in &p.decisions {
            if seen.insert(("d", norm(&d.text))) {
                out.decisions.push(d.clone());
            }
        }
        for a in &p.action_items {
            if seen.insert(("a", norm(&a.task))) {
                out.action_items.push(a.clone());
            }
        }
        for q in &p.open_questions {
            if seen.insert(("q", norm(&q.text))) {
                out.open_questions.push(q.clone());
            }
        }
    }
    // Speakers in order of first appearance; points round-robin over the parts.
    for p in parts {
        for sp in &p.per_speaker {
            if !out.per_speaker.iter().any(|o| o.name == sp.name) {
                out.per_speaker.push(SpeakerPoints { name: sp.name.clone(), main_points: Vec::new() });
            }
        }
    }
    for o in &mut out.per_speaker {
        let lists: Vec<&Vec<String>> =
            parts.iter().filter_map(|p| p.per_speaker.iter().find(|s| s.name == o.name)).map(|s| &s.main_points).collect();
        let mut i = 0;
        while o.main_points.len() < MAX_POINTS_MERGED && lists.iter().any(|l| i < l.len()) {
            for l in &lists {
                if let Some(pt) = l.get(i)
                    && o.main_points.len() < MAX_POINTS_MERGED
                    && !o.main_points.iter().any(|x| norm(x) == norm(pt))
                {
                    o.main_points.push(pt.clone());
                }
            }
            i += 1;
        }
    }
    out
}

/// Splits lines into windows of about `window_ms`, also kept under `max_tokens`.
pub fn windows(lines: &[Line], window_ms: u64, max_tokens: u32) -> Vec<Vec<Line>> {
    let mut out: Vec<Vec<Line>> = Vec::new();
    let mut cur: Vec<Line> = Vec::new();
    let mut cur_tokens = 0;
    let mut start = 0;
    for l in lines {
        let t = tokens(&l.text) + 8;
        if !cur.is_empty() && (l.start_ms >= start + window_ms || cur_tokens + t > max_tokens) {
            out.push(std::mem::take(&mut cur));
            cur_tokens = 0;
        }
        if cur.is_empty() {
            start = l.start_ms;
        }
        cur_tokens += t;
        cur.push(l.clone());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Cuts the texts that reached their length limit after the last full
/// sentence. Returns `true` when there was one: the model repeated itself.
fn cut_endless(s: &mut Summary) -> bool {
    let mut found = false;
    let mut check = |t: &mut String, max: usize| {
        if t.chars().count() >= max {
            found = true;
            // Only the start is useful; the rest is repeated text.
            let start: String = t.chars().take(MAX_TEXT / 2).collect();
            *t = match start.rfind(['.', '!', '?', '。']) {
                Some(i) => start[..i].to_string() + ".",
                None => start.trim_end().to_string() + "…",
            };
        }
    };
    check(&mut s.overview, MAX_OVERVIEW);
    for t in &mut s.topics {
        check(&mut t.summary, MAX_TOPIC_TEXT);
        check(&mut t.title, MAX_TEXT);
    }
    s.decisions.iter_mut().for_each(|d| check(&mut d.text, MAX_TEXT));
    s.action_items.iter_mut().for_each(|a| check(&mut a.task, MAX_TEXT));
    s.open_questions.iter_mut().for_each(|q| check(&mut q.text, MAX_TEXT));
    s.per_speaker.iter_mut().flat_map(|p| &mut p.main_points).for_each(|m| check(m, MAX_TEXT));
    found
}

fn ask_valid(engine: &Engine, model: &str, prompt: &str, opts: &ChatOptions, duration_ms: u64) -> Result<Summary> {
    let mut messages = vec![Message::new("system", SYSTEM), Message::new("user", prompt)];
    let mut opts = opts.clone();
    let mut last_error = String::new();
    // A summary with a text that was cut: better than no summary.
    let mut spare = None;
    for attempt in 0..2 {
        let answer = engine.chat(model, &messages, &opts)?;
        let parsed: std::result::Result<Summary, String> =
            serde_json::from_str::<Summary>(&answer.content).map_err(|e| format!("invalid JSON: {e}"));
        match parsed.and_then(|mut s| validate(&mut s, duration_ms).map(|_| s)) {
            Ok(mut s) => {
                if !cut_endless(&mut s) {
                    return Ok(s);
                }
                tracing::warn!(attempt, "the model repeated itself in the summary");
                spare = Some(s);
                // The same request gives the same loop: use more variation.
                messages.truncate(2);
                opts.temperature = Some(0.6);
            }
            Err(e) => {
                tracing::warn!(attempt, error = %e, "summary JSON is not valid");
                last_error = e.clone();
                if e.contains("EOF while parsing") {
                    // The answer was cut off at the length limit. Sending it
                    // back only fills the context: ask again, shorter.
                    messages.truncate(2);
                    messages.push(Message::new(
                        "user",
                        "Your last answer was too long and was cut off. Write the minutes again, much shorter: \
fewer topics, one short sentence for each item.",
                    ));
                } else {
                    messages.push(answer);
                    messages.push(Message::new("user", format!("Your JSON is not valid: {e}. Send the corrected JSON only.")));
                }
            }
        }
    }
    spare.with_context(|| format!("the model did not return a valid summary: {last_error}"))
}

/// Loads and checks a `summary.json`.
pub fn load(path: &std::path::Path) -> Result<Summary> {
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Summary {
        Summary {
            title: "Release sync".into(),
            overview: "We planned the release.".into(),
            topics: vec![Topic {
                title: "Release".into(),
                summary: "Plan".into(),
                speakers: vec!["Asha".into()],
                start: "00:05".into(),
            }],
            decisions: vec![Decision { text: "Ship on Monday".into(), by: " ".into(), at: "00:25".into() }],
            action_items: vec![ActionItem {
                task: "Tell support".into(),
                owner: "Me".into(),
                due: "unknown".into(),
                at: "00:26".into(),
            }],
            open_questions: vec![],
            per_speaker: vec![],
        }
    }

    #[test]
    fn times_parse_and_format() {
        assert_eq!(mmss(75_000), "01:15");
        assert_eq!(mmss(4_510_000), "75:10");
        assert_eq!(parse_mmss("75:10"), Some(4_510_000));
        assert_eq!(parse_mmss("1:02:03"), Some(3_723_000));
        assert_eq!(parse_mmss("1:75"), None);
        assert_eq!(parse_mmss("soon"), None);
    }

    #[test]
    fn validation_fixes_and_reports() {
        let mut s = sample();
        assert!(validate(&mut s, 60_000).is_ok());
        assert_eq!(s.decisions[0].by, "unknown");
        s.action_items[0].due = "next Friday".into();
        s.action_items[0].at = "99:00".into();
        let e = validate(&mut s, 60_000).unwrap_err();
        assert!(e.contains("not YYYY-MM-DD"), "{e}");
        assert!(e.contains("after the end"), "{e}");
    }

    #[test]
    fn schema_requires_all_keys_and_round_trips() {
        let schema = schema();
        let keys: Vec<&str> = schema["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(keys.len(), 7);
        assert_eq!(schema["properties"]["topics"]["maxItems"], json!(MAX_TOPICS));
        assert_eq!(schema["properties"]["per_speaker"]["items"]["properties"]["main_points"]["maxItems"], json!(MAX_POINTS));
        let s = sample();
        let back: Summary = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert!(serde_json::from_str::<Summary>(r#"{"title":"x"}"#).is_err());
    }

    #[test]
    fn repeated_text_is_found_and_cut() {
        let mut s = sample();
        let before = s.clone();
        assert!(!cut_endless(&mut s));
        assert_eq!(s, before);
        s.overview = "We planned the release. ".repeat(200).chars().take(MAX_OVERVIEW).collect();
        assert!(cut_endless(&mut s));
        assert!(s.overview.len() <= MAX_TEXT / 2 + 1 && s.overview.ends_with("release."));
        assert_eq!(schema()["properties"]["overview"]["maxLength"], json!(MAX_OVERVIEW));
    }

    #[test]
    fn context_is_not_larger_than_needed() {
        assert_eq!(needed_ctx(4_000, 32_768), 16_384);
        assert_eq!(needed_ctx(9_000, 32_768), 20_480);
        assert_eq!(needed_ctx(27_000, 32_768), 32_768);
        // A smaller limit (Gentle, or a small model) wins.
        assert_eq!(needed_ctx(4_000, 8_192), 8_192);
        assert_eq!((tokens("abcdefg"), tokens("会議です")), (2, 4));
    }

    #[test]
    fn windows_split_by_time_and_size() {
        let lines: Vec<Line> =
            (0..40).map(|i| Line { start_ms: i * 60_000, speaker: "A".into(), text: "word ".repeat(20) }).collect();
        let w = windows(&lines, 15 * 60_000, 100_000);
        assert_eq!(w.iter().map(Vec::len).collect::<Vec<_>>(), vec![15, 15, 10]);
        let w = windows(&lines, 15 * 60_000, 100);
        assert!(w.len() > 3);
        assert_eq!(w.iter().map(Vec::len).sum::<usize>(), 40);
    }

    #[test]
    fn parts_are_joined_without_loss() {
        let part = |n: u32, task: &str, who: &str, pts: &[&str]| Summary {
            title: format!("Part {n}"),
            overview: format!("Overview {n}."),
            topics: vec![Topic {
                title: format!("T{n}"),
                summary: "s".into(),
                speakers: vec![],
                start: format!("{:02}:00", n * 15),
            }],
            decisions: vec![Decision { text: "Ship on Monday".into(), by: UNKNOWN.into(), at: format!("{:02}:01", n * 15) }],
            action_items: vec![ActionItem {
                task: task.into(),
                owner: who.into(),
                due: UNKNOWN.into(),
                at: format!("{:02}:02", n * 15),
            }],
            open_questions: vec![],
            per_speaker: vec![SpeakerPoints { name: who.into(), main_points: pts.iter().map(|p| p.to_string()).collect() }],
        };
        let m = merge_parts(&[
            part(0, "Fix the login", "Asha", &["a1", "a2", "a3", "a4"]),
            part(1, "Book the venue", "Asha", &["b1", "b2", "b3", "b4"]),
            part(2, "fix the login!", "Bob", &["c1"]),
        ]);
        // The same decision once; both distinct tasks; the duplicate task once.
        assert_eq!(m.decisions.len(), 1);
        let tasks: Vec<&str> = m.action_items.iter().map(|a| a.task.as_str()).collect();
        assert_eq!(tasks, ["Fix the login", "Book the venue"]);
        assert_eq!(m.topics.len(), 3);
        // Points from both parts, one from each in turn.
        assert_eq!(m.per_speaker[0].main_points, ["a1", "b1", "a2", "b2", "a3", "b3"]);
        assert_eq!(m.per_speaker[1].name, "Bob");
    }
}
