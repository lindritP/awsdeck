//! The log of one container.

use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph},
};

use super::{SPINNER, format, wrap};
use crate::app::{App, LogsView};

/// `14:10:36 ` in front of every line.
const TIME_WIDTH: usize = 9;

pub(super) fn render(app: &App, logs: &LogsView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let mut title = vec![
        Span::styled(" Logs ", Style::new().fg(theme.text).bold()),
        Span::styled(format!("· {} ", logs.label), Style::new().fg(theme.muted)),
    ];
    if logs.loading {
        title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        ));
    }
    let status = if logs.following() {
        Span::styled(" following new lines ", Style::new().fg(theme.success))
    } else {
        Span::styled(
            format!(" {} newer lines below · G to follow ", logs.scroll),
            Style::new().fg(theme.warning),
        )
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border))
        .title(Line::from(title))
        .title_bottom(Line::from(status).right_aligned())
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let height = usize::from(inner.height);
    let text_width = usize::from(inner.width).saturating_sub(TIME_WIDTH).max(1);
    let mut rows: Vec<Line> = Vec::new();
    if let Some(error) = &logs.error {
        rows.push(Line::from(Span::styled(
            format!("✗ {error}"),
            Style::new().fg(theme.danger),
        )));
    }
    if !logs.loaded {
        rows.push(Line::from(Span::styled(
            format!("reading the log of {} on the server…", logs.container),
            Style::new().fg(theme.muted),
        )));
    } else if logs.lines.is_empty() {
        rows.push(Line::from(Span::styled(
            "the log is empty",
            Style::new().fg(theme.muted),
        )));
    }

    let shown = &logs.lines[..logs.lines.len().saturating_sub(logs.scroll)];
    let mut lines: Vec<Line> = Vec::new();
    // from the newest backwards, until the screen is full
    for line in shown.iter().rev() {
        let time = line.at.map_or_else(
            || " ".repeat(TIME_WIDTH),
            |at| format!("{} ", format::clock(at, &app.time_zone)),
        );
        let parts = if logs.wrap {
            wrap(&line.text, text_width)
        } else {
            vec![line.text.chars().take(text_width).collect()]
        };
        for (index, part) in parts.into_iter().enumerate().rev() {
            let prefix = if index == 0 {
                time.clone()
            } else {
                " ".repeat(TIME_WIDTH)
            };
            lines.push(Line::from(vec![
                Span::styled(prefix, Style::new().fg(theme.muted)),
                Span::styled(part, Style::new().fg(theme.text)),
            ]));
        }
        if lines.len() + rows.len() >= height {
            break;
        }
    }
    lines.reverse();
    let skip = (lines.len() + rows.len()).saturating_sub(height);
    rows.extend(lines.into_iter().skip(skip));
    frame.render_widget(Paragraph::new(rows), inner);
}
