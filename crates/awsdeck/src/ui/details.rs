//! The details of one resource, or its raw JSON.

use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Padding, Paragraph},
};

use super::{SPINNER, wrap};
use crate::{
    app::{App, DetailsView},
    theme::Theme,
};

pub(super) fn render(app: &mut App, details: &mut DetailsView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let mut title = vec![Span::styled(
        format!(
            " {} · {} ",
            if details.show_raw { "JSON" } else { "Details" },
            details.item.name
        ),
        Style::new().fg(theme.text).bold(),
    )];
    if details.loading || details.raw_loading {
        title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        ));
    }
    let toggle = if details.show_raw {
        " J structured view "
    } else {
        " J AWS's JSON "
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border))
        .title(Line::from(title))
        .title_bottom(
            Line::from(Span::styled(toggle, Style::new().fg(theme.muted))).right_aligned(),
        )
        .padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let lines = if details.show_raw {
        match &details.raw {
            None => vec![Line::from(Span::styled(
                "asking the AWS CLI…",
                Style::new().fg(theme.muted),
            ))],
            Some(Err(error)) => wrap(&format!("✗ {error}"), usize::from(inner.width))
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.danger))))
                .collect(),
            Some(Ok(json)) => json.lines().map(|line| highlight(&theme, line)).collect(),
        }
    } else {
        match (&details.details, &details.error) {
            (_, Some(error)) => vec![Line::from(Span::styled(
                format!("✗ {error}"),
                Style::new().fg(theme.danger),
            ))],
            (None, None) => vec![Line::from(Span::styled(
                "loading…",
                Style::new().fg(theme.muted),
            ))],
            (Some(value), None) => {
                let mut lines = Vec::new();
                for section in &value.sections {
                    if section.fields.is_empty() {
                        continue;
                    }
                    if !lines.is_empty() {
                        lines.push(Line::default());
                    }
                    lines.push(Line::from(Span::styled(
                        section.title.clone(),
                        Style::new().fg(theme.accent).bold(),
                    )));
                    let label_width = section
                        .fields
                        .iter()
                        .map(|(label, _)| label.chars().count())
                        .max()
                        .unwrap_or(0)
                        + 2;
                    let value_width = usize::from(inner.width).saturating_sub(label_width).max(10);
                    for (label, value) in &section.fields {
                        for (index, part) in value
                            .lines()
                            .flat_map(|line| wrap(line, value_width))
                            .enumerate()
                        {
                            let label = if index == 0 { label.as_str() } else { "" };
                            lines.push(Line::from(vec![
                                Span::styled(
                                    format!("{label:<label_width$}"),
                                    Style::new().fg(theme.muted),
                                ),
                                Span::styled(part, Style::new().fg(theme.text)),
                            ]));
                        }
                    }
                }
                lines
            }
        }
    };
    let max_scroll = (lines.len() as u16).saturating_sub(inner.height);
    details.scroll = details.scroll.min(max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((details.scroll, 0)), inner);
}

/// Colours one line of pretty-printed JSON: keys, strings, and everything else.
fn highlight(theme: &Theme, line: &str) -> Line<'static> {
    let indent = line.len() - line.trim_start().len();
    let rest = line.trim_start();
    let mut spans = vec![Span::raw(line[..indent].to_owned())];
    let value = if rest.starts_with('"')
        && let Some(end) = rest[1..].find("\":").map(|end| end + 2)
    {
        spans.push(Span::styled(
            rest[..end].to_owned(),
            Style::new().fg(theme.accent),
        ));
        spans.push(Span::styled(":".to_owned(), Style::new().fg(theme.muted)));
        &rest[end + 1..]
    } else {
        rest
    };
    let trimmed = value.trim_start().trim_end_matches(',');
    let color = if trimmed.starts_with('"') {
        theme.success
    } else if matches!(trimmed, "{" | "}" | "[" | "]" | "{}" | "[]" | "") {
        theme.muted
    } else {
        theme.warning
    };
    spans.push(Span::styled(value.to_owned(), Style::new().fg(color)));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(line: &Line) -> Vec<String> {
        line.spans
            .iter()
            .map(|span| span.content.to_string())
            .collect()
    }

    #[test]
    fn json_lines_are_split_into_key_and_value() {
        let theme = crate::theme::TERMINAL;
        assert_eq!(
            texts(&highlight(&theme, r#"    "InstanceId": "i-0abc","#)),
            ["    ", r#""InstanceId""#, ":", r#" "i-0abc","#]
        );
        assert_eq!(texts(&highlight(&theme, "  ]")), ["  ", "]"]);
        assert_eq!(
            texts(&highlight(&theme, r#""a:b": 3"#)),
            ["", r#""a:b""#, ":", " 3"],
            "a colon inside the key"
        );
    }
}
