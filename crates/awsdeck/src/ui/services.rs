//! The start page: the kinds of resources in groups with how many there are, and the first page of the selected one.

use awsdeck_core::catalog;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Padding, Paragraph},
};

use super::{SPINNER, list};
use crate::app::{App, ServiceRow, ServicesView, SidebarLine};

/// Room for `CloudWatch Log Groups` and a count.
const SIDEBAR: u16 = 34;
/// Narrower than this, the side bar takes the whole width.
const PREVIEW_FROM: u16 = 90;

pub(super) fn render(app: &mut App, services: &mut ServicesView, frame: &mut Frame, area: Rect) {
    let (sidebar, preview) = if area.width >= PREVIEW_FROM {
        let [sidebar, preview] =
            Layout::horizontal([Constraint::Length(SIDEBAR), Constraint::Fill(1)]).areas(area);
        (sidebar, Some(preview))
    } else {
        (area, None)
    };
    render_sidebar(app, services, frame, sidebar);
    if let Some(preview) = preview
        && let Some(row) = services.rows.get(services.selected)
    {
        list::preview(app, row, frame, preview);
    }
}

fn render_sidebar(app: &mut App, services: &mut ServicesView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border))
        .title(Line::from(" Services ").fg(theme.text).bold())
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.areas.rows = inner;

    let lines = services.lines();
    let height = usize::from(inner.height).max(1);
    let selected = lines
        .iter()
        .position(|line| *line == SidebarLine::Row(services.selected))
        .unwrap_or(0);
    // a group's title stays in sight above its first row
    let top = match selected.checked_sub(1).map(|above| lines[above]) {
        Some(SidebarLine::Group(_)) => selected - 1,
        _ => selected,
    };
    if top < services.offset {
        services.offset = top;
    } else if selected >= services.offset + height {
        services.offset = selected + 1 - height;
    }

    let width = usize::from(inner.width);
    let text: Vec<Line> = lines
        .iter()
        .skip(services.offset)
        .take(height)
        .map(|line| match *line {
            SidebarLine::Group(group) => Line::from(Span::styled(
                group.to_uppercase(),
                Style::new().fg(theme.accent).add_modifier(Modifier::BOLD),
            )),
            SidebarLine::Row(index) => row_line(
                app,
                &services.rows[index],
                index == services.selected,
                width,
            ),
        })
        .collect();
    frame.render_widget(Paragraph::new(text), inner);
}

/// `› EC2 Instances      4`: the service muted, the count on the right.
fn row_line(app: &App, row: &ServiceRow, selected: bool, width: usize) -> Line<'static> {
    let theme = app.theme;
    let info = catalog::info(row.kind);
    let count = match (&row.page, row.loading) {
        (_, true) => Span::styled(
            SPINNER[app.spinner() % SPINNER.len()],
            Style::new().fg(theme.accent),
        ),
        (Some(Ok(page)), _) => Span::styled(
            format!(
                "{}{}",
                page.items.len(),
                if page.next.is_some() { "+" } else { "" }
            ),
            Style::new().fg(if page.items.is_empty() {
                theme.muted
            } else {
                theme.text
            }),
        ),
        (Some(Err(_)), _) => Span::styled("✗", Style::new().fg(theme.danger)),
        (None, false) if info.paid => Span::styled("$", Style::new().fg(theme.muted)),
        (None, false) => Span::styled("…", Style::new().fg(theme.muted)),
    };
    let marker = if selected { "› " } else { "  " };
    let label = format!("{} {}", info.service, info.title);
    let used = marker.chars().count() + label.chars().count() + count.width();
    let gap = " ".repeat(width.saturating_sub(used).max(1));
    let line = Line::from(vec![
        Span::styled(marker, Style::new().fg(theme.accent).bold()),
        Span::styled(format!("{} ", info.service), Style::new().fg(theme.muted)),
        Span::styled(info.title, Style::new().fg(theme.text)),
        Span::raw(gap),
        count,
    ]);
    if selected {
        line.patch_style(theme.selection.add_modifier(Modifier::BOLD))
    } else {
        line
    }
}
