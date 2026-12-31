//! "Ask past meetings" (section 12): tool calling over the index.
//! Every answer cites Obsidian links. No data gives "I could not find that".

use anyhow::{Result, bail};
use lm_index::{Embedder, Hit, Index, TextFilter};
use lm_llm::{ChatOptions, Engine, Message};
use serde_json::{Value, json};

pub const NOT_FOUND: &str = "I could not find that in your meetings.";
const MAX_ROUNDS: usize = 6;
const PRE_HITS: usize = 8;
/// Semantic hits below this cosine similarity are not relevant enough to show.
pub const SEMANTIC_MIN: f64 = 0.55;

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({ "type": "function", "function": {
        "name": name, "description": description,
        "parameters": { "type": "object", "properties": props, "required": required }
    }})
}

pub fn tools() -> Vec<Value> {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let i = |d: &str| json!({ "type": "integer", "description": d });
    vec![
        tool(
            "search_text",
            "Keyword search in all meeting transcripts.",
            json!({ "query": s("Words to find"), "date_from": s("YYYY-MM-DD, optional"),
                    "date_to": s("YYYY-MM-DD, optional"), "person": s("Speaker name, optional") }),
            &["query"],
        ),
        tool(
            "search_semantic",
            "Search transcripts and summaries by meaning.",
            json!({ "query": s("What to find"), "k": i("Number of results, default 8") }),
            &["query"],
        ),
        tool(
            "get_meeting",
            "Frontmatter and summary of one meeting.",
            json!({ "lm_id": s("Meeting ID from a search result") }),
            &["lm_id"],
        ),
        tool(
            "get_transcript_range",
            "Transcript lines of one meeting between two times.",
            json!({ "lm_id": s("Meeting ID"), "start_ms": i("Start in milliseconds"), "end_ms": i("End in milliseconds") }),
            &["lm_id", "start_ms", "end_ms"],
        ),
        tool(
            "list_action_items",
            "Action items of all meetings.",
            json!({ "owner": s("Owner name, optional"), "done": json!({ "type": "boolean", "description": "Optional filter" }) }),
            &[],
        ),
    ]
}

fn clock(ms: i64) -> String {
    lm_vault::render::clock(ms.max(0) as u64)
}

/// The citation link of a hit: the transcript line and its time, else the meeting note.
pub fn source_link(transcript: Option<&str>, block_id: Option<&str>, start_ms: Option<i64>, meeting: &str) -> String {
    match (transcript, block_id, start_ms) {
        (Some(t), Some(b), Some(ms)) if !b.is_empty() => format!("[[{t}#^{b}|{}]]", clock(ms)),
        _ => format!("[[{meeting}]]"),
    }
}

fn hit_json(h: &Hit) -> Value {
    json!({
        "lm_id": h.lm_id, "date": h.date, "title": h.title,
        "meeting": format!("[[{}]]", h.meeting_note),
        "source": source_link(h.transcript_note.as_deref(), h.block_id.as_deref(), h.start_ms, &h.meeting_note),
        "start_ms": h.start_ms, "speaker": h.speaker, "text": h.text,
    })
}

pub struct Asker<'a> {
    pub index: &'a Index,
    pub engine: &'a Engine,
    pub model: &'a str,
    pub embedder: Option<&'a dyn Embedder>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub text: String,
    /// False when no tool found data: `text` is then [`NOT_FOUND`].
    pub found: bool,
}

impl Asker<'_> {
    fn semantic(&self, query: &str, k: usize) -> Result<Vec<Hit>> {
        let Some(e) = self.embedder else { return Ok(Vec::new()) };
        let v = e.embed(&[query.to_string()])?.pop().unwrap_or_default();
        Ok(self.index.search_vector(&v, k)?.into_iter().filter(|h| h.score >= SEMANTIC_MIN).collect())
    }

    /// Runs one tool. Returns the JSON result and the number of records in it.
    pub fn run_tool(&self, name: &str, args: &Value) -> (Value, usize) {
        let s = |k: &str| args.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
        let n = |k: &str| args.get(k).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
        let result: Result<Vec<Value>> = match name {
            "search_text" => {
                let f = TextFilter { date_from: s("date_from"), date_to: s("date_to"), person: s("person") };
                self.index.search_text(s("query").unwrap_or_default(), f, 12).map(|h| h.iter().map(hit_json).collect())
            }
            "search_semantic" => {
                let k = n("k").unwrap_or(8).clamp(1, 20) as usize;
                self.semantic(s("query").unwrap_or_default(), k).map(|h| h.iter().map(hit_json).collect())
            }
            "get_meeting" => self.index.meeting(s("lm_id").unwrap_or_default()).map(|m| {
                m.into_iter()
                    .map(|m| {
                        json!({
                            "lm_id": m.lm_id, "meeting": format!("[[{}]]", m.note_name),
                            "transcript": m.transcript_name.as_ref().map(|t| format!("[[{t}]]")),
                            "title": m.title, "date": m.date, "start": m.start, "end": m.end,
                            "duration_min": m.duration_min, "status": m.status,
                            "speakers": m.speakers, "summary": m.summary,
                        })
                    })
                    .collect()
            }),
            "get_transcript_range" => {
                let id = s("lm_id").unwrap_or_default();
                let meeting = self.index.meeting(id).ok().flatten();
                self.index.transcript_range(id, n("start_ms").unwrap_or(0), n("end_ms").unwrap_or(i64::MAX)).map(|rows| {
                    rows.iter()
                        .take(80)
                        .map(|r| {
                            let (t, m) =
                                meeting.as_ref().map(|m| (m.transcript_name.clone(), m.note_name.clone())).unwrap_or_default();
                            json!({ "source": source_link(t.as_deref(), Some(&r.block_id), Some(r.start_ms), &m),
                                    "speaker": r.speaker, "text": r.text, "start_ms": r.start_ms })
                        })
                        .collect()
                })
            }
            "list_action_items" => {
                let done = args.get("done").and_then(|v| v.as_bool().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
                self.index.action_items(s("owner"), done).map(|rows| {
                    rows.iter()
                        .take(50)
                        .map(|a| {
                            json!({ "task": a.task, "owner": a.owner, "due": a.due, "done": a.done, "date": a.date,
                                    "meeting": format!("[[{}]]", a.meeting_note), "lm_id": a.lm_id,
                                    "source": source_link(a.transcript_note.as_deref(), a.block_id.as_deref(), a.start_ms, &a.meeting_note) })
                        })
                        .collect()
                })
            }
            other => Err(anyhow::anyhow!("unknown tool {other}")),
        };
        match result {
            Ok(items) => {
                let count = items.len();
                (json!({ "results": items }), count)
            }
            Err(e) => (json!({ "error": e.to_string() }), 0),
        }
    }

    /// Answers a question. `on_token` gets the answer after its citations are checked.
    pub fn ask(&self, question: &str, history: &[Message], on_token: &mut dyn FnMut(&str)) -> Result<Answer> {
        if self.model.trim().is_empty() {
            bail!("no summary model is selected. Open Models and download one");
        }
        let today = chrono::Local::now().format("%Y-%m-%d (%A)");
        let system = format!(
            "You answer questions about the user's past meetings. Today is {today}. \
Use the tools to find facts. Use only facts from tool results; never guess. \
After each fact, cite its source with the Obsidian link from the result, exactly as written, \
for example [[2026-12-15 Team sync - transcript#^t-0042|12:40]]. \
If the results do not answer the question, answer exactly: {NOT_FOUND} \
Answer in the language of the question. Be short."
        );
        // Search first, so that even a model that calls no tool sees data.
        let mut pre: Vec<Value> = Vec::new();
        let (text_hits, n1) = self.run_tool("search_text", &json!({ "query": question }));
        let (sem_hits, n2) = self.run_tool("search_semantic", &json!({ "query": question, "k": PRE_HITS }));
        let mut found = n1 + n2;
        for v in [text_hits, sem_hits] {
            if let Some(a) = v["results"].as_array() {
                pre.extend(a.iter().take(PRE_HITS).cloned());
            }
        }
        let mut messages = vec![Message::new("system", system)];
        messages.extend(history.iter().cloned());
        messages.push(Message::new(
            "user",
            format!(
                "{question}\n\nFirst search results (more with the tools):\n{}",
                serde_json::to_string(&json!({ "results": pre }))?
            ),
        ));
        let opts = ChatOptions { temperature: Some(0.1), num_ctx: Some(16_384), tools: tools(), ..Default::default() };
        // Note names that the searches returned: a valid answer cites one of them.
        let mut known: std::collections::HashSet<String> = std::collections::HashSet::new();
        collect_notes(&json!({ "results": pre }), &mut known);
        for _ in 0..MAX_ROUNDS {
            let reply = self.engine.chat(self.model, &messages, &opts)?;
            if reply.tool_calls.is_empty() {
                let text = reply.content.trim().to_string();
                let cited = cited_notes(&text).iter().any(|n| known.contains(&n.to_lowercase()));
                if found == 0 || !cited || text.contains(NOT_FOUND) {
                    if found > 0 && !cited && !text.contains(NOT_FOUND) {
                        tracing::info!("the answer had no valid source; not shown");
                    }
                    on_token(NOT_FOUND);
                    return Ok(Answer { text: NOT_FOUND.into(), found: false });
                }
                let text = fix_citations(self.index, &text);
                on_token(&text);
                return Ok(Answer { text, found: true });
            }
            messages.push(reply.clone());
            for call in &reply.tool_calls {
                let (result, count) = self.run_tool(&call.name, &call.arguments);
                tracing::info!(tool = %call.name, results = count, "ask tool call");
                found += count;
                collect_notes(&result, &mut known);
                messages.push(Message::new("tool", serde_json::to_string(&result)?));
            }
        }
        bail!("the model did not finish its answer after {MAX_ROUNDS} tool rounds")
    }
}

/// Lower-case note names in the `meeting`, `transcript` and `source` links of a tool result.
fn collect_notes(result: &Value, out: &mut std::collections::HashSet<String>) {
    for item in result["results"].as_array().into_iter().flatten() {
        for key in ["meeting", "transcript", "source"] {
            if let Some(link) = item[key].as_str() {
                out.insert(lm_vault::scan::link_target(link).to_lowercase());
            }
        }
    }
}

/// Note names of all `[[...]]` links in a text.
/// Words that carry meaning (for the citation check): 3 letters or more,
/// without common words.
fn key_words(text: &str) -> std::collections::HashSet<String> {
    const COMMON: &[&str] = &[
        "the", "and", "for", "are", "was", "were", "will", "with", "that", "this", "have", "has", "had", "from", "they", "them",
        "their", "you", "your", "our", "not", "but", "can", "also", "about", "into", "then", "than", "said", "says", "who",
        "what", "when", "which", "there", "here", "been", "its", "his", "her", "she",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !COMMON.contains(&w.as_str()))
        .collect()
}

/// The line that matches `sentence` best, and its score (shared key words).
fn best_line<'a>(sentence: &str, lines: &'a [lm_index::SegmentRow]) -> Option<(&'a lm_index::SegmentRow, usize)> {
    let want = key_words(sentence);
    lines
        .iter()
        .map(|l| (l, key_words(&format!("{} {}", l.speaker, l.text)).intersection(&want).count()))
        .max_by_key(|(l, n)| (*n, std::cmp::Reverse(l.start_ms)))
}

/// Models often cite the correct transcript but a wrong line. For each time
/// link, the sentence before it is compared with the lines of that
/// transcript, and the link moves to the line that matches best. The source of
/// an action item stays. The time in a link is always the time of its line.
pub fn fix_citations(index: &Index, text: &str) -> String {
    let Ok(meetings) = index.meetings() else { return text.to_string() };
    let actions = index.action_items(None, None).unwrap_or_default();
    let re_start = "[[";
    let mut out = String::new();
    let mut rest = text;
    let mut sentence_start = 0usize;
    while let Some(i) = rest.find(re_start) {
        let Some(j) = rest[i..].find("]]").map(|j| i + j + 2) else { break };
        let link = &rest[i..j];
        out.push_str(&rest[..i]);
        let inner = &link[2..link.len() - 2];
        let fixed = (|| {
            let (target, _) = inner.split_once('|').unwrap_or((inner, ""));
            let (note, block) = target.split_once("#^")?;
            if !block.starts_with("t-") {
                return None;
            }
            let m = meetings.iter().find(|m| m.transcript_name.as_deref() == Some(note))?;
            let lines = index.transcript_range(&m.lm_id, 0, i64::MAX).ok()?;
            // The text from the last sentence end up to this link.
            let before = &out[sentence_start..];
            let sentence = before.trim_end().rfind(['.', '!', '?', '\n']).map_or(before, |k| &before[k + 1..]);
            let current = lines.iter().find(|l| l.block_id == block);
            let want = key_words(sentence);
            let of_line = current.map_or(0, |c| key_words(&format!("{} {}", c.speaker, c.text)).intersection(&want).count());
            let of_task = actions
                .iter()
                .filter(|a| a.lm_id == m.lm_id && a.block_id.as_deref() == Some(block))
                .map(|a| key_words(&a.task).intersection(&want).count())
                .max()
                .unwrap_or(0);
            let now = of_line.max(of_task);
            let (best, score) = best_line(sentence, &lines)?;
            if score > now && score >= 2 && best.block_id != block {
                Some(format!("[[{note}#^{}|{}]]", best.block_id, clock(best.start_ms)))
            } else {
                current.map(|c| format!("[[{note}#^{block}|{}]]", clock(c.start_ms)))
            }
        })();
        out.push_str(fixed.as_deref().unwrap_or(link));
        rest = &rest[j..];
        // The text for the next link starts after this link.
        sentence_start = out.len();
    }
    out.push_str(rest);
    out
}

pub fn cited_notes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(b) = rest.find("[[") {
        let Some(e) = rest[b..].find("]]") else { break };
        out.push(lm_vault::scan::link_target(&rest[b..b + e + 2]));
        rest = &rest[b + e + 2..];
    }
    out
}

/// Saves an answer as `<vault>/Questions/YYYY-MM-DD <question>.md`.
pub fn save_answer(vault: &lm_vault::Vault, question: &str, answer: &str, model: &str) -> Result<std::path::PathBuf> {
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let dir = vault.root.join("Questions");
    let taken: std::collections::HashSet<String> = vault.scan().iter().map(|n| n.name.to_lowercase()).collect();
    let name = lm_vault::names::unique(&lm_vault::names::sanitize(&format!("{date} {question}")), &taken);
    let path = dir.join(format!("{name}.md"));
    let fm = lm_vault::frontmatter::render(&[("type", "question".into()), ("date", date.into()), ("llm_model", model.into())]);
    lm_vault::write_file(&path, &format!("{fm}\n# {}\n\n{answer}\n", question.trim()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citations_are_found() {
        let t = "Asha fixes it [[2026-12-15 Sync - transcript#^t-0042|12:40]] and [[2026-12-15 Sync]].";
        assert_eq!(cited_notes(t), vec!["2026-12-15 Sync - transcript", "2026-12-15 Sync"]);
        let mut known = std::collections::HashSet::new();
        collect_notes(&json!({ "results": [{ "meeting": "[[A]]", "source": "[[A - transcript#^t-0001|00:01]]" }] }), &mut known);
        assert!(known.contains("a - transcript") && known.contains("a"));
    }

    /// One meeting with three lines and one action item at the second line.
    fn small_index(root: &std::path::Path) -> Index {
        use lm_core::summary::{ActionItem, Summary};
        use lm_vault::{MeetingMeta, MeetingWrite, Status, SummaryContent, Turn, Vault, VaultState};
        std::fs::create_dir_all(root.join("vault")).unwrap();
        let settings = lm_core::Settings { vault_path: Some(root.join("vault")), ..Default::default() };
        let vault = Vault::from_settings(&settings).unwrap();
        let line = |n: u64, text: &str| Turn {
            block_id: format!("t-000{n}"),
            start_ms: n * 60_000,
            end_ms: n * 60_000 + 4_000,
            speaker: "Asha".into(),
            text: text.into(),
        };
        let turns = [
            line(1, "Hello, we look at the release."),
            line(2, "Can you do that until Friday?"),
            line(3, "The login code has an old bug report."),
        ];
        let summary = Summary {
            title: "Sync".into(),
            overview: "A call.".into(),
            topics: vec![],
            decisions: vec![],
            action_items: vec![ActionItem {
                task: "Fix the login bug".into(),
                owner: "Asha".into(),
                due: "unknown".into(),
                at: "02:00".into(),
            }],
            open_questions: vec![],
            per_speaker: vec![],
        };
        let mut w = MeetingWrite {
            meta: MeetingMeta {
                lm_id: "m-1".into(),
                title: "Sync".into(),
                date: "2026-12-15".into(),
                start: "10:00".into(),
                end: "10:30".into(),
                duration_min: 30,
                app: "teams".into(),
                status: Status::Processed,
                speakers: vec!["Asha".into()],
                transcript_name: String::new(),
                audio_others: String::new(),
                audio_me: String::new(),
                llm_model: "m".into(),
            },
            title_is_default: false,
            turns: &turns,
            summary: SummaryContent::Ready(&summary),
            warning: None,
        };
        vault.write_meeting(&mut w, &vault.scan(), &mut VaultState::default()).unwrap();
        let mut index = Index::open_in_memory().unwrap();
        let mut voiceprints = lm_index::VoiceprintStore::default();
        lm_index::sync::Syncer {
            vault: &vault,
            index: &mut index,
            voiceprints: &mut voiceprints,
            voiceprints_path: &root.join("voiceprints.json"),
            embedder: None,
        }
        .full()
        .unwrap();
        index
    }

    #[test]
    fn tasks_have_the_time_of_their_line() {
        let tmp = tempfile::tempdir().unwrap();
        let index = small_index(tmp.path());
        let engine = Engine::new(tmp.path());
        let asker = Asker { index: &index, engine: &engine, model: "m", embedder: None };
        let (result, n) = asker.run_tool("list_action_items", &json!({}));
        assert_eq!(n, 1);
        let source = result["results"][0]["source"].as_str().unwrap().to_string();
        assert!(source.ends_with("transcript#^t-0002|02:00]]"), "{source}");

        // Line 3 has more words of the task, but the link of a task stays.
        let answer = format!("- Fix the login bug {source}");
        assert_eq!(fix_citations(&index, &answer), answer);
        // The model wrote a wrong time.
        assert_eq!(fix_citations(&index, &answer.replace("02:00", "00:00")), answer);
    }

    #[test]
    fn citations_move_to_the_matching_line() {
        let rows = |v: &[(&str, &str)]| -> Vec<lm_index::SegmentRow> {
            v.iter()
                .enumerate()
                .map(|(i, (who, t))| lm_index::SegmentRow {
                    block_id: format!("t-{:04}", i + 1),
                    start_ms: i as i64 * 5000,
                    end_ms: i as i64 * 5000 + 4000,
                    speaker: who.to_string(),
                    text: t.to_string(),
                })
                .collect()
        };
        let lines = rows(&[("Asha", "Hello, we review the release plan."), ("Bob", "I can review the login code on Thursday.")]);
        let (best, n) = best_line("Bob will review the login code on Thursday", &lines).unwrap();
        assert_eq!(best.block_id, "t-0002");
        assert!(n >= 3);
    }
}
