//! YAML frontmatter: read with `serde_yaml_ng`, write by line surgery.
//!
//! Only the lines of owned keys change. Every other line (user keys, comments,
//! quoting style, key order) stays byte for byte as it was (section 9.4 rule 2).

use anyhow::{Context, Result};
use serde_yaml_ng::{Mapping, Value};

/// A frontmatter value that the app writes.
#[derive(Debug, Clone, PartialEq)]
pub enum FmValue {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<String>),
}

impl From<&str> for FmValue {
    fn from(s: &str) -> Self {
        Self::Str(s.into())
    }
}
impl From<String> for FmValue {
    fn from(s: String) -> Self {
        Self::Str(s)
    }
}

/// Splits a note into `(frontmatter text, body)`. The frontmatter text has no
/// `---` lines. A note without frontmatter gives `None`.
pub fn split(text: &str) -> (Option<&str>, &str) {
    let rest = if let Some(r) = text.strip_prefix("---\n") {
        r
    } else if let Some(r) = text.strip_prefix("---\r\n") {
        r
    } else {
        return (None, text);
    };
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        let t = line.trim_end_matches(['\n', '\r']);
        if t == "---" || t == "..." {
            return (Some(&rest[..pos]), &rest[pos + line.len()..]);
        }
        pos += line.len();
    }
    (None, text)
}

/// Parses the frontmatter of a note. No frontmatter gives an empty mapping.
pub fn parse(text: &str) -> Result<Mapping> {
    match split(text).0 {
        None => Ok(Mapping::new()),
        Some(fm) if fm.trim().is_empty() => Ok(Mapping::new()),
        Some(fm) => {
            let v: Value = serde_yaml_ng::from_str(fm).context("invalid YAML frontmatter")?;
            Ok(match v {
                Value::Mapping(m) => m,
                _ => Mapping::new(),
            })
        }
    }
}

pub fn get_str(m: &Mapping, key: &str) -> Option<String> {
    match m.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub fn get_bool(m: &Mapping, key: &str) -> bool {
    matches!(m.get(key), Some(Value::Bool(true))) || get_str(m, key).is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

pub fn get_list(m: &Mapping, key: &str) -> Vec<String> {
    match m.get(key) {
        Some(Value::Sequence(s)) => s
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

/// A YAML scalar: plain when that is safe, else a double-quoted (JSON) string.
fn scalar(s: &str) -> String {
    let plain_ok = !s.is_empty()
        && s.trim() == s
        && s.chars().all(|c| c.is_alphanumeric() || " -_./".contains(c))
        && !s.starts_with(['-', '.', ' '])
        && !matches!(s.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~")
        && s.parse::<f64>().is_err();
    if plain_ok { s.to_string() } else { serde_json::to_string(s).unwrap_or_default() }
}

pub fn render_value(v: &FmValue) -> String {
    match v {
        FmValue::Str(s) => scalar(s),
        FmValue::Int(i) => i.to_string(),
        FmValue::Bool(b) => b.to_string(),
        FmValue::List(items) => {
            format!("[{}]", items.iter().map(|s| serde_json::to_string(s).unwrap_or_default()).collect::<Vec<_>>().join(", "))
        }
    }
}

/// Renders a new frontmatter block (with `---` lines).
pub fn render(entries: &[(&str, FmValue)]) -> String {
    let mut out = String::from("---\n");
    for (k, v) in entries {
        out.push_str(&format!("{k}: {}\n", render_value(v)));
    }
    out.push_str("---\n");
    out
}

/// The top-level key of a frontmatter line, if the line starts an entry.
fn line_key(line: &str) -> Option<String> {
    if line.starts_with([' ', '\t', '-', '#']) || line.trim().is_empty() {
        return None;
    }
    let colon = line.find(':')?;
    let key = line[..colon].trim().trim_matches(['"', '\'']);
    (!key.is_empty()).then(|| key.to_string())
}

/// Sets owned keys in the frontmatter of `text`. Other lines stay unchanged.
/// New keys go at the end. A note without frontmatter gets one.
pub fn set_keys(text: &str, updates: &[(&str, FmValue)]) -> String {
    let (fm, body) = split(text);
    let Some(fm) = fm else {
        return format!("{}{}", render(updates), text);
    };
    let lines: Vec<&str> = fm.split_inclusive('\n').collect();
    let mut out = String::new();
    let mut done = vec![false; updates.len()];
    let mut i = 0;
    while i < lines.len() {
        let key = line_key(lines[i]);
        // The entry continues over indented lines and block-sequence items.
        let mut j = i + 1;
        if key.is_some() {
            while j < lines.len() && lines[j].starts_with([' ', '\t', '-']) {
                j += 1;
            }
        }
        match key.and_then(|k| updates.iter().position(|(u, _)| *u == k)) {
            Some(idx) => {
                if !done[idx] {
                    out.push_str(&format!("{}: {}\n", updates[idx].0, render_value(&updates[idx].1)));
                    done[idx] = true;
                }
            }
            None => {
                for l in &lines[i..j] {
                    out.push_str(l);
                }
            }
        }
        i = j;
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (idx, (k, v)) in updates.iter().enumerate() {
        if !done[idx] {
            out.push_str(&format!("{k}: {}\n", render_value(v)));
        }
    }
    format!("---\n{out}---\n{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\ntype: meeting\n# my comment\nstatus: processing\nmy_key: 'keep  this'\ntags:\n  - meeting\n  - x\nspeakers:\n- \"[[A]]\"\n---\n# Title\nbody\n";

    #[test]
    fn split_and_parse() {
        let (fm, body) = split(NOTE);
        assert!(fm.unwrap().contains("my_key"));
        assert_eq!(body, "# Title\nbody\n");
        let m = parse(NOTE).unwrap();
        assert_eq!(get_str(&m, "status").as_deref(), Some("processing"));
        assert_eq!(get_list(&m, "tags"), vec!["meeting", "x"]);
        assert_eq!(split("# no fm").0, None);
    }

    #[test]
    fn set_keys_changes_only_owned_lines() {
        let out = set_keys(
            NOTE,
            &[
                ("status", "processed".into()),
                ("speakers", FmValue::List(vec!["[[A]]".into(), "[[B]]".into()])),
                ("duration_min", FmValue::Int(42)),
            ],
        );
        assert!(out.contains("# my comment\n"));
        assert!(out.contains("my_key: 'keep  this'\n"));
        assert!(out.contains("tags:\n  - meeting\n  - x\n"));
        assert!(out.contains("status: processed\n"));
        assert!(out.contains("speakers: [\"[[A]]\", \"[[B]]\"]\n"));
        assert!(!out.contains("- \"[[A]]\""));
        assert!(out.ends_with("duration_min: 42\n---\n# Title\nbody\n"));
        let m = parse(&out).unwrap();
        assert_eq!(get_list(&m, "speakers"), vec!["[[A]]", "[[B]]"]);
    }

    #[test]
    fn scalars_quote_when_needed() {
        assert_eq!(render_value(&"teams".into()), "teams");
        assert_eq!(render_value(&"2026-12-15".into()), "2026-12-15");
        assert_eq!(render_value(&"18:30".into()), "\"18:30\"");
        assert_eq!(render_value(&"true".into()), "\"true\"");
        assert_eq!(render_value(&"[[X]]".into()), "\"[[X]]\"");
        assert_eq!(render_value(&"".into()), "\"\"");
        let fm = render(&[("start", "18:30".into()), ("same_as", "".into())]);
        let m = parse(&fm).unwrap();
        assert_eq!(get_str(&m, "start").as_deref(), Some("18:30"));
        assert_eq!(get_str(&m, "same_as").as_deref(), Some(""));
    }
}
