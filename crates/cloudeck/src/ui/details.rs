//! The details of one resource, or its raw JSON.

use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Padding, Paragraph},
};

use super::{SPINNER, text, wrap};
use crate::app::{App, DetailsView};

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
        // it has the keys
        .border_style(Style::new().fg(theme.accent))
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
            Some(Ok(json)) => text::lines(
                &theme,
                json,
                usize::from(inner.width),
                Style::new().fg(theme.text),
            ),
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
                        let parts =
                            text::lines(&theme, value, value_width, Style::new().fg(theme.text));
                        for (index, part) in parts.into_iter().enumerate() {
                            let label = if index == 0 { label.as_str() } else { "" };
                            let mut spans = vec![Span::styled(
                                format!("{label:<label_width$}"),
                                Style::new().fg(theme.muted),
                            )];
                            spans.extend(part.spans);
                            lines.push(Line::from(spans));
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
