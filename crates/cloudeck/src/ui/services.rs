//! The start page: the kinds of resources in groups with how many there are, and the first page of the selected one.

use cloudeck_core::{catalog, resource::Kind};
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
/// Narrower than this, the side bar is only on the start page, and takes its whole width.
const BESIDE_FROM: u16 = 90;

/// The side bar and the rest, if there is room for both.
pub(super) fn split(area: Rect) -> Option<(Rect, Rect)> {
    (area.width >= BESIDE_FROM).then(|| {
        let [sidebar, rest] =
            Layout::horizontal([Constraint::Length(SIDEBAR), Constraint::Fill(1)]).areas(area);
        (sidebar, rest)
    })
}

pub(super) fn render(app: &mut App, services: &mut ServicesView, frame: &mut Frame, area: Rect) {
    let Some((sidebar, preview)) = split(area) else {
        render_sidebar(app, services, Beside::StartPage, frame, area);
        return;
    };
    render_sidebar(app, services, Beside::StartPage, frame, sidebar);
    if let Some(row) = services.rows.get(services.selected) {
        list::preview(app, row, frame, preview);
    }
}

/// The side bar: on the start page with the selected row, beside another view with the kind open there (`current`).
/// Where the side bar is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Beside {
    /// On the start page: it has the keys and its selected row.
    StartPage,
    /// Beside another view, which has the keys; the kind that view lists, if the side bar has it.
    View(Option<Kind>),
}

pub(super) fn render_sidebar(
    app: &mut App,
    services: &mut ServicesView,
    beside: Beside,
    frame: &mut Frame,
    area: Rect,
) {
    let focused = beside == Beside::StartPage;
    let highlighted = match beside {
        Beside::StartPage => Some(services.selected),
        Beside::View(kind) => {
            kind.and_then(|kind| services.rows.iter().position(|row| row.kind == kind))
        }
    };
    let theme = app.theme;
    // the border in the accent colour where the keys go: here on the start page, else the view beside it
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { theme.accent } else { theme.border }))
        .title(Line::from(" Services ").fg(theme.text).bold())
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.areas.sidebar = inner;

    let lines = services.lines();
    let height = usize::from(inner.height).max(1);
    let selected = highlighted
        .and_then(|row| lines.iter().position(|line| *line == SidebarLine::Row(row)))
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
                highlighted == Some(index),
                focused,
                width,
            ),
        })
        .collect();
    frame.render_widget(Paragraph::new(text), inner);
}

/// `› EC2 Instances      4`: the service muted, the count on the right. The selected row is highlighted while the
/// side bar has the keys, else only marked.
fn row_line(
    app: &App,
    row: &ServiceRow,
    selected: bool,
    focused: bool,
    width: usize,
) -> Line<'static> {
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
    match (selected, focused) {
        (true, true) => line.patch_style(theme.selection.add_modifier(Modifier::BOLD)),
        (true, false) => line.patch_style(Style::new().add_modifier(Modifier::BOLD)),
        _ => line,
    }
}
