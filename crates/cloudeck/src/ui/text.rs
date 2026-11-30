//! Longer text in a window or the details: wrapped to the width with its indentation kept, JSON in colours.

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use crate::theme::Theme;

/// `text` as lines of at most `width` characters. JSON is coloured; other text gets `style`.
pub(super) fn lines(theme: &Theme, text: &str, width: usize, style: Style) -> Vec<Line<'static>> {
    let json = is_json(text);
    text.lines()
        .flat_map(|line| {
            let line = line.replace('\t', "    ");
            let spans = if json {
                json_line(theme, &line)
            } else {
                vec![Span::styled(line, style)]
            };
            wrap_spans(spans, width)
        })
        .collect()
}

/// Pretty-printed JSON, as the backends and the AWS CLI give it.
fn is_json(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with('{') && text.ends_with('}')) || (text.starts_with('[') && text.ends_with(']'))
}

/// Colours one line of pretty-printed JSON: keys, strings, numbers and the brackets; `Deny` stands out.
pub(super) fn json_line(theme: &Theme, line: &str) -> Vec<Span<'static>> {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    let mut spans = vec![Span::raw(line[..indent].to_owned())];
    let mut key = "";
    let value = if rest.starts_with('"')
        && let Some(end) = rest[1..].find("\":").map(|end| end + 2)
    {
        key = &rest[..end];
        spans.push(Span::styled(key.to_owned(), Style::new().fg(theme.accent)));
        spans.push(Span::styled(":".to_owned(), Style::new().fg(theme.muted)));
        &rest[end + 1..]
    } else {
        rest
    };
    let trimmed = value.trim().trim_end_matches(',');
    let color = if key == "\"Effect\"" && trimmed == "\"Deny\"" {
        theme.danger
    } else if trimmed.starts_with('"') {
        theme.success
    } else if matches!(trimmed, "{" | "}" | "[" | "]" | "{}" | "[]" | "") {
        theme.muted
    } else {
        theme.warning
    };
    // the comma after a value belongs to the brackets
    let (value, comma) = match value.strip_suffix(',') {
        Some(value) => (value, ","),
        None => (value, ""),
    };
    spans.push(Span::styled(value.to_owned(), Style::new().fg(color)));
    if !comma.is_empty() {
        spans.push(Span::styled(comma.to_owned(), Style::new().fg(theme.muted)));
    }
    spans
}

/// Breaks a styled line at spaces where possible, anywhere in long words like ARNs. Continued lines start two
/// characters further in than the line itself.
pub(super) fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let chars: Vec<(char, Style)> = spans
        .iter()
        .flat_map(|span| span.content.chars().map(move |c| (c, span.style)))
        .collect();
    let indent = chars.iter().take_while(|(c, _)| *c == ' ').count();
    let mut rest = &chars[indent..];
    let mut lines = Vec::new();
    let mut lead = indent;
    loop {
        // deep indentation in a narrow window: rather too wide than a few characters per line
        let room = width.saturating_sub(lead).max(10);
        if rest.len() <= room {
            lines.push(styled_line(lead, rest));
            return lines;
        }
        let cut = rest[..=room]
            .iter()
            .rposition(|(c, _)| *c == ' ')
            .filter(|&at| at > 0)
            .unwrap_or(room);
        lines.push(styled_line(lead, &rest[..cut]));
        rest = &rest[cut..];
        if rest.first().is_some_and(|(c, _)| *c == ' ') {
            rest = &rest[1..];
        }
        lead = indent + 2;
    }
}

fn styled_line(indent: usize, chars: &[(char, Style)]) -> Line<'static> {
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    let mut text = String::new();
    let mut style = chars.first().map(|(_, style)| *style).unwrap_or_default();
    for (c, next) in chars {
        if *next != style && !text.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut text), style));
        }
        style = *next;
        text.push(*c);
    }
    if !text.is_empty() {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(spans: &[Span]) -> Vec<String> {
        spans.iter().map(|span| span.content.to_string()).collect()
    }

    fn plain(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    #[test]
    fn json_lines_are_split_into_key_value_and_comma() {
        let theme = crate::theme::TERMINAL;
        assert_eq!(
            texts(&json_line(&theme, r#"    "InstanceId": "i-0abc","#)),
            ["    ", r#""InstanceId""#, ":", r#" "i-0abc""#, ","]
        );
        assert_eq!(texts(&json_line(&theme, "  ]")), ["  ", "]"]);
        assert_eq!(
            texts(&json_line(&theme, r#""a:b": 3"#)),
            ["", r#""a:b""#, ":", " 3"],
            "a colon inside the key"
        );
        let deny = json_line(&theme, r#"  "Effect": "Deny","#);
        assert_eq!(deny[3].style.fg, Some(theme.danger));
    }

    #[test]
    fn indentation_is_kept_and_long_lines_continue_further_in() {
        let theme = crate::theme::TERMINAL;
        let json = "{\n  \"Statement\": [\n    {\n      \"Resource\": \"arn:aws:iam::111122223333:role/a-very-long-role-name\"\n    }\n  ]\n}";
        let lines = plain(&lines(&theme, json, 40, Style::new()));
        assert_eq!(lines[1], "  \"Statement\": [");
        assert_eq!(lines[3], "      \"Resource\":");
        assert!(lines[4].starts_with("        \"arn:aws:iam::"));
        assert!(lines.iter().all(|line| line.chars().count() <= 40));
    }

    #[test]
    fn plain_text_wraps_at_spaces() {
        let theme = crate::theme::TERMINAL;
        assert_eq!(
            plain(&lines(&theme, "  one two three four", 14, Style::new())),
            ["  one two", "    three four"]
        );
        assert_eq!(
            plain(&lines(&theme, "", 12, Style::new())),
            Vec::<String>::new()
        );
    }
}
