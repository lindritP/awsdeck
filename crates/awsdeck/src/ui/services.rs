//! The start page: every kind of resource with how many there are.

use awsdeck_core::catalog;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Paragraph, Row, Table, TableState},
};

use super::SPINNER;
use crate::app::{App, ServicesView};

pub(super) fn render(app: &mut App, services: &mut ServicesView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let [table_area, hint_area] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(2)]).areas(area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border))
        .title(Line::from(" Services ").fg(theme.text).bold())
        .padding(ratatui::widgets::Padding::horizontal(1));
    let inner = block.inner(table_area);
    frame.render_widget(block, table_area);

    let spinner = SPINNER[app.spinner() % SPINNER.len()];
    let rows: Vec<Row> = services
        .rows
        .iter()
        .map(|row| {
            let info = catalog::info(row.kind);
            let count = match (&row.count, row.loading) {
                (_, true) => Span::styled(spinner, Style::new().fg(theme.accent)),
                (Some(Ok((count, more))), _) => Span::styled(
                    format!("{count}{}", if *more { "+" } else { "" }),
                    Style::new().fg(if *count == 0 { theme.muted } else { theme.text }),
                ),
                (Some(Err(error)), _) => {
                    Span::styled(format!("✗ {error}"), Style::new().fg(theme.danger))
                }
                (None, false) if info.paid => {
                    Span::styled("on request", Style::new().fg(theme.muted))
                }
                (None, false) => Span::styled("…", Style::new().fg(theme.muted)),
            };
            Row::new([
                Cell::from(Span::styled(info.service, Style::new().fg(theme.muted))),
                Cell::from(Span::styled(info.title, Style::new().fg(theme.text).bold())),
                Cell::from(Line::from(count)),
                Cell::from(Span::styled(
                    format!(":{}", info.aliases[0]),
                    Style::new().fg(theme.muted),
                )),
            ])
        })
        .collect();
    let header = Row::new(["SERVICE", "RESOURCES", "COUNT", "COMMAND"])
        .style(Style::new().fg(theme.muted).add_modifier(Modifier::BOLD));
    let table = Table::new(
        rows,
        [
            Constraint::Length(10),
            Constraint::Length(18),
            Constraint::Length(10),
            Constraint::Fill(1),
        ],
    )
    .header(header)
    .column_spacing(2)
    .row_highlight_style(theme.selection.add_modifier(Modifier::BOLD));
    let mut state = TableState::default().with_selected(Some(services.selected));
    app.areas.rows = Rect {
        y: inner.y + 1,
        height: inner.height.saturating_sub(1),
        ..inner
    };
    frame.render_stateful_widget(table, inner, &mut state);

    let hint = Line::from(vec![
        Span::styled(" Type ", Style::new().fg(theme.muted)),
        Span::styled(":", Style::new().fg(theme.accent).bold()),
        Span::styled(
            " to jump to a list from anywhere, e.g. ",
            Style::new().fg(theme.muted),
        ),
        Span::styled(":ec2", Style::new().fg(theme.accent)),
        Span::styled(" or ", Style::new().fg(theme.muted)),
        Span::styled(":s3", Style::new().fg(theme.accent)),
        Span::styled(
            ". Costs: 1 ¢ per request, kept for 6 hours.",
            Style::new().fg(theme.muted),
        ),
    ]);
    frame.render_widget(Paragraph::new(hint), hint_area);
}
