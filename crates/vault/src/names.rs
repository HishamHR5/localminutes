//! Note file names (section 9.2).

use std::collections::HashSet;

const FORBIDDEN: &[char] = &['*', '"', '\\', '/', '<', '>', ':', '|', '?', '#', '^', '[', ']'];
const MAX_CHARS: usize = 120;

/// Removes `* " \ / < > : | ? # ^ [ ]`, joins whitespace, trims to 120 characters.
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !FORBIDDEN.contains(c) && !c.is_control()).collect();
    let joined = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed: String = joined.chars().take(MAX_CHARS).collect();
    let out = trimmed.trim().trim_start_matches('.').trim().to_string();
    if out.is_empty() { "Untitled".into() } else { out }
}

/// `stem`, or `stem (2)`, `stem (3)` ... when the name is taken.
/// `taken` holds lower-case note names (Obsidian links ignore case).
pub fn unique(stem: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(&stem.to_lowercase()) {
        return stem.to_string();
    }
    (2..).map(|n| format!("{stem} ({n})")).find(|c| !taken.contains(&c.to_lowercase())).unwrap_or_default()
}

/// `true` when `name` is `stem`, or `stem (2)`, `stem (3)` ... (see [`unique`]).
pub fn is_unique_form(name: &str, stem: &str) -> bool {
    match name.strip_prefix(stem) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix(" (")
            .and_then(|r| r.strip_suffix(')'))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())),
        None => false,
    }
}

/// Fills `{date}` and `{title}` in the note name template.
pub fn from_template(template: &str, date: &str, title: &str) -> String {
    sanitize(&template.replace("{date}", date).replace("{title}", title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_and_unique() {
        assert_eq!(sanitize(" Q4: plan / [draft]?  #1 "), "Q4 plan draft 1");
        assert_eq!(sanitize("..."), "Untitled");
        assert_eq!(sanitize(&"x".repeat(200)).len(), 120);
        let taken: HashSet<String> = ["a", "a (2)"].iter().map(|s| s.to_string()).collect();
        assert_eq!(unique("A", &taken), "A (3)");
        assert_eq!(unique("b", &taken), "b");
        assert_eq!(from_template("{date} {title}", "2026-12-15", "Team: sync"), "2026-12-15 Team sync");
    }
}
