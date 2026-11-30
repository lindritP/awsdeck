//! Log lines: of a container, a CloudWatch log group or stream, or a Live Tail session.

use cloudeck_core::model::LogSource;
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph},
};

use super::{SPINNER, format, wrap_indented};
use crate::app::{App, LogsView};

/// `14:10:36 ` in front of every line.
const TIME_WIDTH: usize = 9;

/// `30 min`, `3 h`, `7 days`.
fn range(minutes: i64) -> String {
    match minutes {
        ..120 => format!("{minutes} min"),
        120..2880 => format!("{} h", minutes / 60),
        _ => format!("{} days", minutes / 1440),
    }
}

pub(super) fn render(app: &App, logs: &LogsView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let kind = if logs.live { " Live Tail " } else { " Logs " };
    let mut title = vec![
        Span::styled(
            kind,
            Style::new()
                .fg(if logs.live { theme.warning } else { theme.text })
                .bold(),
        ),
        Span::styled(format!("· {} ", logs.label), Style::new().fg(theme.muted)),
    ];
    if logs.is_cloudwatch() && !logs.live {
        title.push(Span::styled(
            format!("· last {} ", range(logs.minutes())),
            Style::new().fg(theme.muted),
        ));
    }
    if logs.loading {
        title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        ));
    }
    let mut bottom = Vec::new();
    if logs.editing || !logs.pattern.is_empty() {
        let what = if logs.is_cloudwatch() && !logs.live {
            " filter pattern "
        } else {
            " filter "
        };
        bottom.push(Span::styled(what, Style::new().fg(theme.muted)));
        bottom.push(Span::styled(
            logs.pattern.clone(),
            Style::new().fg(theme.accent),
        ));
        bottom.push(Span::styled(
            if logs.editing {
                "▏ "
            } else {
                " · esc clears "
            },
            Style::new().fg(theme.accent),
        ));
    }
    if logs.live {
        bottom.push(Span::styled(
            " billed per minute · esc ends it ",
            Style::new().fg(theme.warning),
        ));
    } else if logs.following() {
        bottom.push(Span::styled(
            " following new lines ",
            Style::new().fg(theme.success),
        ));
    } else {
        bottom.push(Span::styled(
            format!(" {} newer lines below · G to follow ", logs.scroll),
            Style::new().fg(theme.warning),
        ));
    }
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if logs.editing {
            theme.accent
        } else {
            theme.border
        }))
        .title(Line::from(title))
        .title_bottom(Line::from(bottom).right_aligned())
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let height = usize::from(inner.height);
    let text_width = usize::from(inner.width).saturating_sub(TIME_WIDTH).max(1);
    let shown = logs.shown();
    let mut rows: Vec<Line> = Vec::new();
    if let Some(error) = &logs.error {
        rows.push(Line::from(Span::styled(
            format!("✗ {error}"),
            Style::new().fg(theme.danger),
        )));
    }
    if !logs.loaded {
        let what = match &logs.source {
            LogSource::Container { container, .. } => {
                format!("reading the log of {container} on the instance…")
            }
            LogSource::CloudWatch { group, .. } => format!("reading {group}…"),
        };
        rows.push(Line::from(Span::styled(what, Style::new().fg(theme.muted))));
    } else if shown.is_empty() {
        let what = match (logs.live, logs.pattern.is_empty(), logs.is_cloudwatch()) {
            (true, _, _) => "waiting for events…".to_owned(),
            (false, false, _) => "nothing matches the filter".to_owned(),
            (false, true, true) => format!(
                "no events in the last {}: h reads further back",
                range(logs.minutes())
            ),
            (false, true, false) => "the log is empty".to_owned(),
        };
        rows.push(Line::from(Span::styled(what, Style::new().fg(theme.muted))));
    }

    let shown = &shown[..shown.len().saturating_sub(logs.scroll)];
    let mut lines: Vec<Line> = Vec::new();
    // from the newest backwards, until the screen is full
    for line in shown.iter().rev() {
        let time = line.at.map_or_else(
            || " ".repeat(TIME_WIDTH),
            |at| format!("{} ", format::clock(at, &app.time_zone)),
        );
        let parts = if logs.wrap {
            wrap_indented(&line.text.replace('\t', "    "), text_width)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(range(30), "30 min");
        assert_eq!(range(180), "3 h");
        assert_eq!(range(1440), "24 h");
        assert_eq!(range(10_080), "7 days");
    }
}
