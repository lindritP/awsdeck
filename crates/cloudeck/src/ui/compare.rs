//! Two resources side by side; what differs stands out.

use cloudeck_core::catalog;
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Padding, Paragraph},
};

use super::{SPINNER, text};
use crate::app::{App, CompareRow, CompareView};

const LABEL_MAX: usize = 24;
const SEPARATOR: &str = " │ ";

pub(super) fn render(app: &mut App, compare: &mut CompareView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let loading = compare.sides.iter().any(|side| side.loading);
    let mut title = vec![Span::styled(
        format!(
            " Compare · {} {} ",
            catalog::info(compare.kind).service,
            catalog::info(compare.kind).title
        ),
        Style::new().fg(theme.text).bold(),
    )];
    if loading {
        title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        ));
    }
    let toggle = if compare.only_differences {
        " D all fields "
    } else {
        " D only what differs "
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

    let [left, right] = &compare.sides;
    let (left_details, right_details) = match (&left.details, &right.details) {
        (Some(Ok(l)), Some(Ok(r))) => (l, r),
        (Some(Err(error)), _) | (_, Some(Err(error))) => {
            let line = Line::from(Span::styled(
                format!("✗ {error}"),
                Style::new().fg(theme.danger),
            ));
            frame.render_widget(Paragraph::new(line), inner);
            return;
        }
        _ => {
            let line = Line::from(Span::styled("loading…", Style::new().fg(theme.muted)));
            frame.render_widget(Paragraph::new(line), inner);
            return;
        }
    };
    let rows = crate::app::compare_rows(left_details, right_details, compare.only_differences);
    let label_width = rows
        .iter()
        .filter_map(|row| match row {
            CompareRow::Field { label, .. } => Some(label.chars().count()),
            CompareRow::Section(_) => None,
        })
        .max()
        .unwrap_or(0)
        .min(LABEL_MAX)
        + 2;
    let column = usize::from(inner.width).saturating_sub(label_width + SEPARATOR.len()) / 2;
    let column = column.max(10);

    let name = |name: &str| {
        let name: String = name.chars().take(column).collect();
        Span::styled(name, Style::new().fg(theme.accent).bold())
    };
    let mut header = vec![Span::raw(" ".repeat(label_width))];
    header.extend(padded(vec![name(&left.item.name)], column));
    header.push(Span::styled(SEPARATOR, Style::new().fg(theme.border)));
    header.push(name(&right.item.name));
    let mut lines = vec![Line::from(header)];
    if rows.is_empty() {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            "no differences",
            Style::new().fg(theme.success),
        )));
    }
    for row in &rows {
        match row {
            CompareRow::Section(title) => {
                lines.push(Line::default());
                lines.push(Line::from(Span::styled(
                    title.clone(),
                    Style::new().fg(theme.accent).bold(),
                )));
            }
            CompareRow::Field {
                label,
                left: left_value,
                right: right_value,
            } => {
                let differs = row.differs();
                let style = Style::new().fg(if differs { theme.warning } else { theme.text });
                let side = |value: &Option<String>| match value {
                    Some(value) => text::lines(&theme, value, column, style),
                    None => vec![Line::from(Span::styled("—", Style::new().fg(theme.muted)))],
                };
                let (left_lines, right_lines) = (side(left_value), side(right_value));
                let height = left_lines.len().max(right_lines.len());
                let label: String = label.chars().take(LABEL_MAX).collect();
                for index in 0..height {
                    let label_span = if index > 0 {
                        Span::raw(" ".repeat(label_width))
                    } else if differs {
                        Span::styled(
                            format!("{label:<label_width$}"),
                            Style::new().fg(theme.warning).bold(),
                        )
                    } else {
                        Span::styled(
                            format!("{label:<label_width$}"),
                            Style::new().fg(theme.muted),
                        )
                    };
                    let part = |lines: &[Line<'static>]| {
                        lines
                            .get(index)
                            .map(|line| line.spans.clone())
                            .unwrap_or_default()
                    };
                    let mut spans = vec![label_span];
                    spans.extend(padded(part(&left_lines), column));
                    spans.push(Span::styled(SEPARATOR, Style::new().fg(theme.border)));
                    spans.extend(part(&right_lines));
                    lines.push(Line::from(spans));
                }
            }
        }
    }
    let max_scroll = (lines.len() as u16).saturating_sub(inner.height);
    compare.scroll = compare.scroll.min(max_scroll);
    frame.render_widget(Paragraph::new(lines).scroll((compare.scroll, 0)), inner);
}

/// The spans, filled with spaces to `width`.
fn padded(mut spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
    spans
}
