//! The `actions` block: keeps my ticks and my edits (section 9.4 rule 4).
//!
//! The app remembers the text it wrote for each `^lm-ai-NNN` item (in
//! `vault_state.json` next to the audio). When the line in the note differs
//! from that text, I edited it, and the app keeps my line.

use std::collections::{BTreeMap, HashSet};

use lm_core::transcript::{dice, normalize};
use serde::{Deserialize, Serialize};

use anyhow::{Result, bail};
use lm_core::settings::TasksFormat;

use crate::render::ActionOut;

pub const HEADER: &str = "## Action items";
const NONE_LINE: &str = "- None.";
/// Lines the app writes when there is nothing to list.
pub const NONE_PREFIX: &str = "- None";
const ID_PREFIX: &str = "lm-ai-";
/// New and old task texts with at least this similarity are the same item.
const SAME_ITEM: f64 = 0.6;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WrittenAction {
    pub task: String,
    pub body: String,
}

/// ID -> what the app wrote last time.
pub type ActionsState = BTreeMap<String, WrittenAction>;

#[derive(Debug, Clone, PartialEq)]
struct Line {
    checked: bool,
    body: String,
    id: Option<String>,
}

fn parse_line(line: &str) -> Option<Line> {
    let t = line.trim();
    let rest = t.strip_prefix("- [")?;
    let mut chars = rest.chars();
    let mark = chars.next()?;
    let rest = chars.as_str().strip_prefix("] ")?;
    let (body, id) = match rest.rfind(" ^") {
        Some(i) if rest[i + 2..].starts_with(ID_PREFIX) && !rest[i + 2..].contains(' ') => {
            (rest[..i].to_string(), Some(rest[i + 2..].to_string()))
        }
        _ => (rest.to_string(), None),
    };
    Some(Line { checked: mark != ' ', body, id })
}

fn id_number(id: &str) -> u32 {
    id.strip_prefix(ID_PREFIX).and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn render_line(checked: bool, body: &str, id: &str) -> String {
    format!("- [{}] {body} ^{id}", if checked { 'x' } else { ' ' })
}

/// A change of one action item, made in the app.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionChange {
    Done(bool),
    /// The owner is a name or a `[[link]]`. The due date is `YYYY-MM-DD`.
    Edit {
        task: String,
        owner: Option<String>,
        due: Option<String>,
    },
}

/// The parts of the text of an action item:
/// `{task} — {owner} 📅 {due}{rest}`. `rest` has the time link, and
/// everything that I or an Obsidian plugin added after the due date.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts<'a> {
    /// As it is in the note: it can have `[[links]]`.
    pub task: &'a str,
    pub owner: Option<&'a str>,
    pub due: Option<&'a str>,
    pub rest: &'a str,
}

fn starts_with_date(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() >= 10
        && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
        && b.get(10).is_none_or(|c| !c.is_ascii_digit())
}

/// Reads the text of an action item (without the check box and the ID).
pub fn split_body(body: &str) -> Parts<'_> {
    let time = body.find(" ([[").unwrap_or(body.len());
    let (head, tail) = body.split_at(time);
    let (main, due, rest) = if let Some(i) = head.find(" 📅 ")
        && starts_with_date(&head[i + " 📅 ".len()..])
    {
        let d = i + " 📅 ".len();
        (&head[..i], Some(&head[d..d + 10]), &body[d + 10..])
    } else if let Some(i) = head.rfind(" (due ")
        && starts_with_date(&head[i + 6..])
        && head[i + 16..].starts_with(')')
    {
        (&head[..i], Some(&head[i + 6..i + 16]), &body[i + 17..])
    } else {
        (head, None, tail)
    };
    let (task, owner) = match main.rsplit_once(" — ") {
        Some((t, o)) => (t, Some(o.trim())),
        None => (main, None),
    };
    Parts { task: task.trim(), owner, due, rest }
}

/// Removes Obsidian link syntax: `[[a|b]]` gives `b`, `[[a]]` gives `a`.
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(b) = rest.find("[[") {
        out.push_str(&rest[..b]);
        let Some(e) = rest[b..].find("]]") else {
            out.push_str(&rest[b..]);
            return out;
        };
        let inner = &rest[b + 2..b + e];
        out.push_str(inner.rsplit('|').next().unwrap_or(inner));
        rest = &rest[b + e + 2..];
    }
    out.push_str(rest);
    out
}

/// One line of text that cannot be read as an owner, a date, a time link, an
/// ID or a block marker.
fn one_line(text: &str) -> String {
    let mut t = text.replace("<!--", "").replace("-->", "").replace(['📅', '^'], "");
    t = t.replace('—', "-").replace("([[", "[[");
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Obsidian Tasks adds ` ✅ 2026-12-20` when a task is done.
fn without_done_date(body: &str) -> String {
    const MARK: &str = " ✅ ";
    match body.find(MARK) {
        Some(i) if starts_with_date(&body[i + MARK.len()..]) => format!("{}{}", &body[..i], &body[i + MARK.len() + 10..]),
        _ => body.to_string(),
    }
}

/// Changes the line with this ID in the `actions` block. All other lines stay
/// as they are. Text that did not change keeps its links.
pub fn change_line(block: &str, id: &str, change: &ActionChange, format: TasksFormat) -> Result<String> {
    let mut found = false;
    let mut out: Vec<String> = Vec::new();
    for raw in block.lines() {
        let line = parse_line(raw).filter(|l| !found && l.id.as_deref() == Some(id));
        let Some(l) = line else {
            out.push(raw.to_string());
            continue;
        };
        found = true;
        let (checked, body) = match change {
            ActionChange::Done(true) => (true, l.body),
            ActionChange::Done(false) => (false, without_done_date(&l.body)),
            ActionChange::Edit { task, owner, due } => {
                let p = split_body(&l.body);
                let new_task = one_line(task);
                if new_task.is_empty() {
                    bail!("the task has no text");
                }
                let task = if new_task == one_line(&plain(p.task)) { p.task.to_string() } else { new_task };
                let owner = match owner.as_deref().map(one_line).filter(|o| !o.is_empty()) {
                    None => String::new(),
                    Some(o) => match p.owner {
                        Some(old) if plain(old).eq_ignore_ascii_case(&plain(&o)) => format!(" — {old}"),
                        _ => format!(" — {o}"),
                    },
                };
                let due = match (due.as_deref(), format) {
                    (None, _) => String::new(),
                    (Some(d), TasksFormat::ObsidianTasks) => format!(" 📅 {d}"),
                    (Some(d), TasksFormat::Plain) => format!(" (due {d})"),
                };
                (l.checked, format!("{task}{owner}{due}{}", p.rest))
            }
        };
        let indent = &raw[..raw.len() - raw.trim_start().len()];
        out.push(format!("{indent}{}", render_line(checked, &body, id)));
    }
    if !found {
        bail!("this task is not in the note now. Close and open the page to see the current tasks");
    }
    Ok(out.join("\n"))
}

/// A task that I deleted in the app, with its old place in the block.
#[derive(Debug, Clone, PartialEq)]
pub struct DeletedLine {
    id: String,
    line: String,
    /// The other lines, from the first to the last.
    above: Vec<String>,
    below: Vec<String>,
}

/// What stays the same in a line after a tick or an edit.
fn line_key(raw: &str) -> String {
    parse_line(raw).and_then(|l| l.id).unwrap_or_else(|| raw.trim().to_string())
}

fn indent(raw: &str) -> usize {
    raw.len() - raw.trim_start().len()
}

/// Removes the line with this ID from the `actions` block. All other lines
/// stay as they are. The ID stays in the state, so a reprocess does not add
/// the task again.
pub fn delete_line(block: &str, id: &str) -> Result<(String, DeletedLine)> {
    let mut lines: Vec<&str> = block.lines().collect();
    let Some(at) = lines.iter().position(|l| parse_line(l).is_some_and(|l| l.id.as_deref() == Some(id))) else {
        bail!("this task is not in the note now. Close and open the page to see the current tasks");
    };
    if lines.get(at + 1).is_some_and(|l| !l.trim().is_empty() && indent(l) > indent(lines[at])) {
        bail!("this task has more lines below it in the note. Delete the task in the note");
    }
    let keys = |l: &[&str]| l.iter().map(|l| line_key(l)).collect();
    let (above, below) = (keys(&lines[..at]), keys(&lines[at + 1..]));
    let deleted = DeletedLine { id: id.to_string(), line: lines.remove(at).to_string(), above, below };
    if lines.iter().all(|l| l.trim().is_empty() || l.trim() == HEADER) {
        lines.push(NONE_LINE);
    }
    Ok((lines.join("\n"), deleted))
}

/// Puts a deleted task back between its old neighbours. Tasks that came back
/// before it can be there too: then the numbers of the IDs give the order.
pub fn restore_line(block: &str, deleted: &DeletedLine) -> Result<String> {
    let mut lines: Vec<&str> = block.lines().filter(|l| l.trim() != NONE_LINE).collect();
    if lines.iter().any(|l| line_key(l) == deleted.id) {
        bail!("this task is in the note already");
    }
    let place = |k: &String| lines.iter().position(|l| line_key(l) == *k);
    let from = deleted.above.iter().rev().find_map(place).map(|i| i + 1);
    let to = deleted.below.iter().find_map(place).unwrap_or(lines.len());
    let from = from.unwrap_or(to);
    let later = |l: &&str| id_number(&line_key(l)) > id_number(&deleted.id);
    let at = (from..to).find(|i| later(&lines[*i])).unwrap_or(from.max(to));
    lines.insert(at, &deleted.line);
    Ok(lines.join("\n"))
}

/// Builds the new block content from the old block and the new items.
/// Returns the content and the new state.
pub fn merge(old_block: Option<&str>, new_items: &[ActionOut], state: &ActionsState) -> (String, ActionsState) {
    let mut old: Vec<Line> = Vec::new();
    let mut user_lines: Vec<String> = Vec::new();
    for raw in old_block.unwrap_or_default().lines() {
        let t = raw.trim();
        if t.is_empty() || t == HEADER || t.starts_with(NONE_PREFIX) {
            continue;
        }
        match parse_line(raw) {
            Some(l) if l.id.is_some() => old.push(l),
            _ => user_lines.push(raw.to_string()),
        }
    }
    let old_by_id: BTreeMap<String, &Line> = old.iter().map(|l| (l.id.clone().unwrap_or_default(), l)).collect();

    // Match new items to known IDs by task text.
    let mut candidates: Vec<(String, Vec<String>)> = state.iter().map(|(id, w)| (id.clone(), normalize(&w.task))).collect();
    for l in &old {
        let id = l.id.clone().unwrap_or_default();
        if !state.contains_key(&id) {
            candidates.push((id, normalize(&l.body)));
        }
    }
    let mut pairs: Vec<(f64, usize, String)> = Vec::new();
    for (i, item) in new_items.iter().enumerate() {
        let words = normalize(&item.task);
        for (id, cw) in &candidates {
            let score = dice(&words, cw);
            if score >= SAME_ITEM {
                pairs.push((score, i, id.clone()));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut assigned: Vec<Option<String>> = vec![None; new_items.len()];
    let mut used: HashSet<String> = HashSet::new();
    for (_, i, id) in pairs {
        if assigned[i].is_none() && !used.contains(&id) {
            used.insert(id.clone());
            assigned[i] = Some(id);
        }
    }
    let mut next = state.keys().chain(old_by_id.keys()).map(|id| id_number(id)).max().unwrap_or(0) + 1;

    let mut lines = Vec::new();
    let mut new_state = ActionsState::new();
    for (item, id) in new_items.iter().zip(assigned) {
        let Some(id) = id else {
            let id = format!("{ID_PREFIX}{next:03}");
            next += 1;
            lines.push(render_line(false, &item.body, &id));
            new_state.insert(id, WrittenAction { task: item.task.clone(), body: item.body.clone() });
            continue;
        };
        match (old_by_id.get(&id), state.get(&id)) {
            // I deleted the line: do not add it again.
            (None, Some(_)) => {
                new_state.insert(id.clone(), state[&id].clone());
            }
            (None, None) => {
                lines.push(render_line(false, &item.body, &id));
                new_state.insert(id, WrittenAction { task: item.task.clone(), body: item.body.clone() });
            }
            (Some(l), written) => {
                let edited = written.is_none_or(|w| w.body != l.body) && l.body != item.body;
                if edited {
                    lines.push(render_line(l.checked, &l.body, &id));
                    if let Some(w) = written {
                        new_state.insert(id.clone(), w.clone());
                    }
                } else {
                    lines.push(render_line(l.checked, &item.body, &id));
                    new_state.insert(id.clone(), WrittenAction { task: item.task.clone(), body: item.body.clone() });
                }
            }
        }
    }
    // Old items that the new summary does not have: keep them when I ticked or edited them.
    for l in &old {
        let id = l.id.clone().unwrap_or_default();
        if used.contains(&id) {
            continue;
        }
        let written = state.get(&id);
        let edited = written.is_none_or(|w| w.body != l.body);
        if l.checked || edited {
            lines.push(render_line(l.checked, &l.body, &id));
            if let Some(w) = written {
                new_state.insert(id, w.clone());
            }
        }
    }
    // A task that I deleted stays deleted, also when this summary does not have it and a later one does.
    if old_block.is_some() {
        for (id, w) in state {
            if !old_by_id.contains_key(id) && !used.contains(id) {
                new_state.insert(id.clone(), w.clone());
            }
        }
    }
    lines.extend(user_lines);
    let body = if lines.is_empty() { NONE_LINE.to_string() } else { lines.join("\n") };
    (format!("{HEADER}\n{body}"), new_state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(task: &str) -> ActionOut {
        ActionOut { task: task.into(), body: format!("{task} — [[A]]") }
    }

    #[test]
    fn first_write_numbers_items() {
        let (block, state) = merge(None, &[item("Fix the login bug"), item("Send the report")], &ActionsState::new());
        assert_eq!(
            block,
            "## Action items\n- [ ] Fix the login bug — [[A]] ^lm-ai-001\n- [ ] Send the report — [[A]] ^lm-ai-002"
        );
        assert_eq!(state.len(), 2);
        assert_eq!(merge(None, &[], &ActionsState::new()).0, "## Action items\n- None.");
    }

    #[test]
    fn reprocess_keeps_ticks_edits_and_my_lines() {
        let (block, state) =
            merge(None, &[item("Fix the login bug"), item("Send the report"), item("Book a room")], &ActionsState::new());
        // I tick item 1, edit item 2, delete item 3 and add a line of my own.
        let mine = block
            .replace("- [ ] Fix the login bug", "- [x] Fix the login bug")
            .replace("Send the report — [[A]]", "Send the test report to Bob")
            .replace("\n- [ ] Book a room — [[A]] ^lm-ai-003", "")
            + "\n- [ ] My own task";
        // The new summary changes the wording a little and adds a new item.
        let new = [item("Fix the login bug today"), item("Send the report"), item("Book a room"), item("Call the vendor")];
        let (out, _) = merge(Some(&mine), &new, &state);
        assert_eq!(
            out,
            "## Action items\n\
- [x] Fix the login bug today — [[A]] ^lm-ai-001\n\
- [ ] Send the test report to Bob ^lm-ai-002\n\
- [ ] Call the vendor — [[A]] ^lm-ai-004\n\
- [ ] My own task"
        );
    }

    #[test]
    fn body_parts() {
        let p = split_body("Fix [[Login]] — [[A]] 📅 2026-12-18 ⏫ ([[T#^t-1|00:20]]) ✅ 2026-12-19");
        assert_eq!((p.task, p.owner, p.due), ("Fix [[Login]]", Some("[[A]]"), Some("2026-12-18")));
        assert_eq!(p.rest, " ⏫ ([[T#^t-1|00:20]]) ✅ 2026-12-19");
        let p = split_body("Call Bob (due 2026-12-18) ([[T#^t-1|00:20]])");
        assert_eq!((p.task, p.owner, p.due, p.rest), ("Call Bob", None, Some("2026-12-18"), " ([[T#^t-1|00:20]])"));
        // Not a date: it is part of the task.
        let p = split_body("Pay the rest (due to the vendor)");
        assert_eq!((p.task, p.due, p.rest), ("Pay the rest (due to the vendor)", None, ""));
    }

    #[test]
    fn changes_touch_one_line_and_survive_a_reprocess() {
        let time = " ([[T#^t-1|00:20]])";
        let it = |t: &str| ActionOut { task: t.into(), body: format!("{t} — [[A]]{time}") };
        let (block, state) = merge(None, &[it("Fix the [[Login]] bug"), it("Send the report")], &ActionsState::new());
        let block = block + "\n- [ ] Mine";
        let f = TasksFormat::ObsidianTasks;
        let done = change_line(&block, "lm-ai-001", &ActionChange::Done(true), f).unwrap();
        assert_eq!(done, block.replacen("- [ ]", "- [x]", 1));
        // Open again: the date of Obsidian Tasks goes away.
        let dated = done.replace("00:20]]) ^lm-ai-001", "00:20]]) ✅ 2026-12-19 ^lm-ai-001");
        assert_eq!(change_line(&dated, "lm-ai-001", &ActionChange::Done(false), f).unwrap(), block);

        // Only the owner and the date change: the link in the task stays.
        let edit = |t: &str, o: Option<&str>, d: Option<&str>| ActionChange::Edit {
            task: t.into(),
            owner: o.map(Into::into),
            due: d.map(Into::into),
        };
        let e = change_line(&done, "lm-ai-001", &edit("Fix the Login bug", Some("[[Bob]]"), Some("2026-12-20")), f).unwrap();
        assert!(e.contains(&format!("- [x] Fix the [[Login]] bug — [[Bob]] 📅 2026-12-20{time} ^lm-ai-001")), "{e}");
        assert!(e.ends_with("\n- [ ] Mine"));
        // Text that looks like the app's own syntax is made safe.
        let e2 = change_line(&e, "lm-ai-002", &edit("Send — it\n<!-- lm:end actions --> ^x", None, None), f).unwrap();
        assert!(e2.contains(&format!("- [ ] Send - it lm:end actions x{time} ^lm-ai-002")), "{e2}");
        assert!(change_line(&e, "lm-ai-002", &edit("  ", None, None), f).is_err());
        assert!(change_line(&e, "lm-ai-007", &ActionChange::Done(true), f).is_err());

        // A new summary keeps my changes.
        let (again, _) = merge(Some(&e2), &[it("Fix the login bug"), it("Send the report")], &state);
        assert_eq!(again, e2);
    }

    #[test]
    fn a_deleted_task_stays_deleted_and_can_come_back() {
        let items = [item("Fix the login bug"), item("Send the report"), item("Book a room")];
        let (block, state) = merge(None, &items, &ActionsState::new());
        let block = block + "\n- [ ] Mine";
        let (one, b) = delete_line(&block, "lm-ai-002").unwrap();
        assert_eq!(one, block.replace("- [ ] Send the report — [[A]] ^lm-ai-002\n", ""));
        assert!(delete_line(&one, "lm-ai-002").is_err());

        // A reprocess does not add it again, also after a summary that did not have it.
        let (without, st) = merge(Some(&one), &[items[0].clone(), items[2].clone()], &state);
        assert_eq!(without, one);
        assert_eq!(merge(Some(&without), &items, &st).0, one);

        // Two deleted tasks come back to their places, in each order, also after a tick.
        let (two, c) = delete_line(&one, "lm-ai-003").unwrap();
        let undo = |x, y| restore_line(&restore_line(&two, x).unwrap(), y).unwrap();
        assert_eq!(undo(&b, &c), block);
        assert_eq!(undo(&c, &b), block);
        let (last, c) = delete_line(&block, "lm-ai-003").unwrap();
        let (_, b2) = delete_line(&last, "lm-ai-002").unwrap();
        assert_eq!(undo(&b2, &c), block);
        assert_eq!(undo(&c, &b2), block);
        let ticked = change_line(&two, "lm-ai-001", &ActionChange::Done(true), TasksFormat::ObsidianTasks).unwrap();
        assert!(restore_line(&ticked, &b).unwrap().contains("^lm-ai-001\n- [ ] Send the report"));
        assert!(restore_line(&block, &b).is_err(), "not two times");
    }

    #[test]
    fn delete_the_last_task_and_keep_my_lines() {
        let block = "## Action items\n- [ ] Only one ^lm-ai-001";
        let (none, d) = delete_line(block, "lm-ai-001").unwrap();
        assert_eq!(none, "## Action items\n- None.");
        assert_eq!(restore_line(&none, &d).unwrap(), block);
        // My own lines below a task belong to it: the app does not touch them.
        let nested = format!("{block}\n    - my remark");
        assert!(delete_line(&nested, "lm-ai-001").is_err());
    }

    #[test]
    fn without_state_my_text_wins() {
        let old = "## Action items\n- [x] Changed by me ^lm-ai-001";
        let (out, _) = merge(Some(old), &[item("Changed by me")], &ActionsState::new());
        assert_eq!(out, "## Action items\n- [x] Changed by me ^lm-ai-001");
    }
}
