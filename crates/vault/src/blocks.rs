//! Managed blocks: `<!-- lm:begin X -->` ... `<!-- lm:end X -->` (section 9.4).

pub fn begin_marker(name: &str) -> String {
    format!("<!-- lm:begin {name} -->")
}

pub fn end_marker(name: &str) -> String {
    format!("<!-- lm:end {name} -->")
}

/// A complete block with markers, ready to put into a new note.
pub fn wrap(name: &str, content: &str) -> String {
    format!("{}\n{}\n{}\n", begin_marker(name), content.trim_end_matches('\n'), end_marker(name))
}

/// Byte range of the block content (between the marker lines).
fn content_range(text: &str, name: &str) -> Option<(usize, usize)> {
    let b = begin_marker(name);
    let start = text.find(&b)? + b.len();
    let start = start + text[start..].find('\n').map_or(text.len() - start, |i| i + 1);
    let end = start + text[start..].find(&end_marker(name))?;
    Some((start, end))
}

/// The block content, or `None` when the block is missing.
pub fn get<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    content_range(text, name).map(|(s, e)| text[s..e].trim_end_matches('\n'))
}

/// Replaces the block content. A missing block is not added again (rule 3):
/// the result is `None`.
pub fn replace(text: &str, name: &str, content: &str) -> Option<String> {
    let (s, e) = content_range(text, name)?;
    let mut out = String::with_capacity(text.len() + content.len());
    out.push_str(&text[..s]);
    out.push_str(content.trim_end_matches('\n'));
    out.push('\n');
    out.push_str(&text[e..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_keeps_outside_text() {
        let note = format!("# T\nmine above\n{}\n## My notes\nmine below\n", wrap("summary", "old\ntext"));
        assert_eq!(get(&note, "summary"), Some("old\ntext"));
        let out = replace(&note, "summary", "new").unwrap();
        assert_eq!(out, "# T\nmine above\n<!-- lm:begin summary -->\nnew\n<!-- lm:end summary -->\n\n## My notes\nmine below\n");
        assert_eq!(replace(&out, "actions", "x"), None);
        let empty = wrap("actions", "");
        assert_eq!(get(&empty, "actions"), Some(""));
    }
}
