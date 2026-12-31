//! Meeting titles. Models like to answer "Meeting Minutes - 2026-12-16": such
//! a title does not help to find a meeting. This module removes the general
//! words and the dates, and refuses a title that has nothing else.

/// Longest title (characters). A longer one is cut at a word.
const MAX_CHARS: usize = 80;

/// General openings. They go away when a separator or the end follows.
const OPENINGS: &[&str] = &[
    "minutes of the meeting",
    "minutes of meeting",
    "summary of the meeting",
    "meeting minutes",
    "meeting notes",
    "meeting summary",
    "meeting recap",
    "meeting title",
    "meeting",
    "minutes",
    "title",
];

/// A title with only these words says nothing about the subject.
const GENERAL: &[&str] = &[
    "a",
    "an",
    "and",
    "about",
    "call",
    "chat",
    "conversation",
    "daily",
    "discussion",
    "for",
    "general",
    "in",
    "json",
    "meeting",
    "minutes",
    "monthly",
    "notes",
    "of",
    "on",
    "overview",
    "part",
    "recap",
    "recording",
    "summary",
    "team",
    "the",
    "title",
    "topic",
    "topics",
    "transcript",
    "unknown",
    "untitled",
    "various",
    "weekly",
];

const MONTHS: &[&str] = &["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn bare(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// `2026-12-16`, `16/12/2026`, `16.12.2026`.
fn is_numeric_date(word: &str) -> bool {
    let w = bare(word);
    let parts: Vec<&str> = w.split(['-', '/', '.']).collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 4 && p.chars().all(|c| c.is_ascii_digit()))
        && parts.iter().any(|p| p.len() == 4)
}

fn is_month(word: &str) -> bool {
    let w = bare(word);
    const FULL: &[&str] = &[
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
        "sept",
    ];
    MONTHS.contains(&w.as_str()) || FULL.contains(&w.as_str())
}

/// `16`, `16th`, `2026`.
fn is_day_or_year(word: &str) -> bool {
    let w = bare(word);
    let digits = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
        && matches!(&w[digits.len()..], "" | "st" | "nd" | "rd" | "th")
        && digits.parse::<u32>().is_ok_and(|n| (1..=31).contains(&n) || (2000..=2100).contains(&n))
}

/// Number of words at the start of `words` that are a date.
fn date_len(words: &[&str]) -> usize {
    if words.first().is_some_and(|w| is_numeric_date(w)) {
        return 1;
    }
    for n in [3, 2] {
        if let Some(w) = words.get(..n)
            && w.iter().filter(|x| is_month(x)).count() == 1
            && w.iter().filter(|x| is_day_or_year(x)).count() == n - 1
        {
            return n;
        }
    }
    0
}

fn is_separator(word: &str) -> bool {
    !word.chars().any(char::is_alphanumeric)
}

/// Removes the dates at the start and at the end, and the separators there.
fn without_dates(title: &str) -> String {
    let mut words: Vec<&str> = title.split_whitespace().collect();
    loop {
        let before = words.len();
        while words.first().is_some_and(|w| is_separator(w)) {
            words.remove(0);
        }
        while words.last().is_some_and(|w| is_separator(w)) {
            words.pop();
        }
        words.drain(..date_len(&words));
        for n in [3, 2, 1] {
            if words.len() >= n && date_len(&words[words.len() - n..]) == n {
                words.truncate(words.len() - n);
                // "Release plan on 16 December": the "on" goes too.
                if words.last().is_some_and(|w| matches!(bare(w).as_str(), "on" | "of" | "from")) {
                    words.pop();
                }
                break;
            }
        }
        if words.len() == before {
            break;
        }
    }
    words.join(" ")
}

/// "Meeting Minutes - Release plan" gives "Release plan". "Meeting room
/// booking" stays as it is: no separator follows the opening.
fn without_opening(title: &str) -> String {
    let lower = title.to_lowercase();
    for o in OPENINGS {
        // The lower-case text can have other byte positions: check the cut.
        let Some(rest) = lower.strip_prefix(o).and_then(|_| title.get(o.len()..)) else { continue };
        let trimmed = rest.trim_start();
        for sep in [":", "-", "–", "—", "|", "about ", "on "] {
            if let Some(r) = trimmed.strip_prefix(sep) {
                return r.trim().to_string();
            }
        }
        if trimmed.is_empty() {
            return String::new();
        }
    }
    title.to_string()
}

/// The title without general words and dates, or `None` when nothing about
/// the subject is left.
pub fn clean(title: &str) -> Option<String> {
    let mut t = title.lines().next().unwrap_or_default().trim_matches(['"', '\'', '*', '#', '`', ' ']).to_string();
    loop {
        let next = without_dates(&without_opening(&t));
        if next == t {
            break;
        }
        t = next;
    }
    let t = t.trim_end_matches(['.', ',', ':', ';', '-']).trim();
    let subject = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).any(|w| {
        let w = w.to_lowercase();
        w.chars().any(char::is_alphabetic) && !GENERAL.contains(&w.as_str())
    });
    if !subject || t.chars().count() < 3 {
        return None;
    }
    let mut out = String::new();
    for w in t.split_whitespace() {
        if !out.is_empty() && out.chars().count() + 1 + w.chars().count() > MAX_CHARS {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    let out: String = out.chars().take(MAX_CHARS).collect();
    let mut chars = out.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn general_titles_are_refused() {
        for t in [
            "Meeting Minutes - 2026-12-16",
            "Meeting Minutes",
            "Minutes of the Meeting: December 16, 2026",
            "Team Meeting (2026-12-16)",
            "Weekly call",
            "Meeting on 16th December 2026",
            "Untitled",
            "2026-12-16",
            "Part 2",
            "",
        ] {
            assert_eq!(clean(t), None, "{t}");
        }
    }

    #[test]
    fn the_subject_stays() {
        for (t, want) in [
            ("Meeting Minutes - Search and Export for the New Website", "Search and Export for the New Website"),
            ("Website Launch and Budget Discussion", "Website Launch and Budget Discussion"),
            ("\"Meeting notes: release plan – 2026-12-16\"", "Release plan"),
            ("Release plan on 16 December 2026", "Release plan"),
            ("2026-12-16 Budget review.", "Budget review"),
            ("Meeting room booking", "Meeting room booking"),
            ("Plan for May", "Plan for May"),
            ("Q4 2027 roadmap", "Q4 2027 roadmap"),
            ("Réunion sur l'été", "Réunion sur l'été"),
        ] {
            assert_eq!(clean(t).as_deref(), Some(want), "{t}");
        }
        let long = clean(&"word ".repeat(40)).unwrap();
        assert!(long.chars().count() <= 80 && long.ends_with("ord"), "{long}");
    }
}
