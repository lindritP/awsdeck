//! A list of resources as a table: sortable, filterable, loading more as it scrolls.

use cloudeck_core::{
    catalog::{self, Column, Width},
    resource::{Item, Scope, SortValue, Tone},
};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Padding, Paragraph, Row, Table, TableState},
};

use super::{SPINNER, format, tone};
use crate::{
    app::{App, ListView, ServiceRow},
    theme::Theme,
};

const SPACING: u16 = 2;
/// Columns that share the rest of the width get at least this much; columns on the right make room for it.
const MIN_FILL: u16 = 16;

/// The columns that fit into `width`, by index; the catalogue lists them by importance, so the last go first.
fn shown_columns(columns: &[Column], width: u16) -> Vec<usize> {
    let mut shown: Vec<usize> = (0..columns.len()).collect();
    while shown.len() > 1 {
        let fixed: u16 = shown
            .iter()
            .map(|&index| match columns[index].width {
                Width::Fixed(width) => width,
                Width::Fill => 0,
            })
            .sum();
        let fills = shown
            .iter()
            .filter(|&&index| columns[index].width == Width::Fill)
            .count() as u16;
        let spacing = SPACING * (shown.len() as u16 - 1);
        if fixed + spacing + fills * MIN_FILL <= width {
            break;
        }
        shown.pop();
    }
    shown
}

pub(super) fn render(app: &mut App, list: &mut ListView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let info = list.info();
    let visible = list.visible();

    let mut title = vec![Span::styled(
        format!(" {} ", list.title),
        Style::new().fg(theme.text).bold(),
    )];
    if list.loaded && !(list.error.is_some() && list.items.is_empty()) {
        let count = if list.filter.is_empty() {
            format!(
                "{}{}",
                list.items.len(),
                if list.next.is_some() { "+" } else { "" }
            )
        } else {
            format!("{} of {}", visible.len(), list.items.len())
        };
        title.push(Span::styled(
            format!("{count} "),
            Style::new().fg(theme.muted),
        ));
    }
    if list.loading {
        title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        ));
    }
    let filter = if list.filtering {
        Line::from(vec![
            Span::styled(" / ", Style::new().fg(theme.accent).bold()),
            Span::styled(list.filter.clone(), Style::new().fg(theme.text)),
            Span::styled("▏ ", Style::new().fg(theme.accent)),
        ])
    } else if !list.filter.is_empty() {
        Line::from(vec![
            Span::styled(" filter ", Style::new().fg(theme.muted)),
            Span::styled(list.filter.clone(), Style::new().fg(theme.accent)),
            Span::styled(" · esc clears ", Style::new().fg(theme.muted)),
        ])
    } else if list.next.is_some() {
        Line::from(Span::styled(
            " more load as you scroll ",
            Style::new().fg(theme.muted),
        ))
    } else {
        Line::default()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if list.filtering {
            theme.accent
        } else {
            theme.border
        }))
        .title(Line::from(title))
        .title_bottom(filter.right_aligned())
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let message = match (&list.error, list.loaded, visible.is_empty()) {
        (Some(error), _, true) => Some(Span::styled(
            format!("✗ {error}"),
            Style::new().fg(theme.danger),
        )),
        (None, false, _) if app.identity().is_none() => Some(Span::styled(
            "waiting for the credentials…",
            Style::new().fg(theme.muted),
        )),
        (None, false, _) => Some(Span::styled("loading…", Style::new().fg(theme.muted))),
        (_, true, true) if !list.filter.is_empty() => Some(Span::styled(
            "nothing matches the filter",
            Style::new().fg(theme.muted),
        )),
        (_, true, true) => Some(Span::styled(
            catalog::nothing_here(list.kind, &list.scope),
            Style::new().fg(theme.muted),
        )),
        _ => None,
    };

    let shown = shown_columns(info.columns, inner.width);
    let widths = widths(info.columns, &shown);
    let header = header(&theme, info.columns, &shown, list.sort);

    // where the header cells are, for clicks: the same layout the table uses
    let columns = Layout::horizontal(widths.clone())
        .flex(Flex::Start)
        .spacing(SPACING)
        .split(inner);
    app.areas.columns = columns
        .iter()
        .zip(&shown)
        .map(|(area, &index)| (index, Rect { height: 1, ..*area }))
        .collect();
    app.areas.rows = Rect {
        y: inner.y + 1,
        height: inner.height.saturating_sub(1),
        ..inner
    };

    if let Some(message) = message {
        let [header_area, body] =
            Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(inner);
        frame.render_widget(
            Table::new(Vec::<Row>::new(), widths)
                .header(header)
                .column_spacing(SPACING),
            header_area,
        );
        frame.render_widget(Paragraph::new(Line::from(message)), body);
        return;
    }

    let rows: Vec<Row> = visible
        .iter()
        .map(|&index| {
            let item = &list.items[index];
            let marked = app
                .marked
                .as_ref()
                .is_some_and(|m| m.kind == list.kind && m.item.id == item.id);
            item_row(app, item, &shown, marked)
        })
        .collect();
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(SPACING)
        .flex(Flex::Start)
        .row_highlight_style(theme.selection.add_modifier(Modifier::BOLD));
    let mut state = TableState::default()
        .with_offset(list.offset)
        .with_selected(Some(list.selected));
    frame.render_stateful_widget(table, inner, &mut state);
    list.offset = state.offset();

    if let Some(error) = &list.error {
        let line = Rect {
            y: area.bottom().saturating_sub(1),
            height: 1,
            x: area.x + 2,
            width: area.width.saturating_sub(4).min(error.len() as u16 + 4),
        };
        frame.render_widget(
            Line::from(Span::styled(
                format!(" ✗ {error} "),
                Style::new().fg(theme.danger),
            )),
            line,
        );
    }
}

fn widths(columns: &[Column], shown: &[usize]) -> Vec<Constraint> {
    shown
        .iter()
        .map(|&index| match columns[index].width {
            Width::Fixed(width) => Constraint::Length(width),
            Width::Fill => Constraint::Fill(1),
        })
        .collect()
}

fn header(
    theme: &Theme,
    columns: &[Column],
    shown: &[usize],
    sort: Option<(usize, bool)>,
) -> Row<'static> {
    let cells = shown.iter().map(|&index| {
        let arrow = match sort {
            Some((sorted, false)) if sorted == index => " ▲",
            Some((sorted, true)) if sorted == index => " ▼",
            _ => "",
        };
        Cell::from(format!("{}{arrow}", columns[index].title))
    });
    Row::new(cells).style(Style::new().fg(theme.muted).add_modifier(Modifier::BOLD))
}

/// An item's cells in the columns shown; the marked one (for comparing) starts with a diamond.
fn item_row(app: &App, item: &Item, shown: &[usize], marked: bool) -> Row<'static> {
    let theme = app.theme;
    Row::new(
        shown
            .iter()
            .filter_map(|&column| item.cells.get(column))
            .enumerate()
            .map(|(position, cell)| {
                if marked && position == 0 {
                    return Cell::from(Span::styled(
                        format!("◆ {}", cell.text),
                        Style::new().fg(theme.warning).bold(),
                    ));
                }
                let text = match &cell.sort {
                    SortValue::Time(at) => format::ago(*at, app.now),
                    _ => cell.text.clone(),
                };
                let color = tone(&theme, cell.tone);
                let style = if cell.tone == Tone::Accent {
                    Style::new().fg(color).bold()
                } else {
                    Style::new().fg(color)
                };
                Cell::from(Span::styled(text, style))
            })
            .collect::<Vec<_>>(),
    )
}

/// The first page of a kind on the start page, to look at: no selection, no sorting.
pub(super) fn preview(app: &App, row: &ServiceRow, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let info = catalog::info(row.kind);
    let mut title = vec![Span::styled(
        format!(" {} {} ", info.service, info.title),
        Style::new().fg(theme.text).bold(),
    )];
    match (&row.page, row.loading) {
        (_, true) => title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        )),
        (Some(Ok(page)), _) => title.push(Span::styled(
            format!(
                "{}{} ",
                page.items.len(),
                if page.next.is_some() { "+" } else { "" }
            ),
            Style::new().fg(theme.muted),
        )),
        _ => {}
    }
    let hint = Line::from(vec![
        Span::styled(" enter", Style::new().fg(theme.accent).bold()),
        Span::styled(
            if info.paid {
                " reads the costs "
            } else {
                " opens the list "
            },
            Style::new().fg(theme.muted),
        ),
    ]);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border))
        .title(Line::from(title))
        .title_bottom(hint.right_aligned())
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let muted =
        |text: &str| Line::from(Span::styled(text.to_owned(), Style::new().fg(theme.muted)));
    let message: Option<Vec<Line>> = match (&row.page, row.loading) {
        (None, _) if info.paid => Some(vec![
            muted("Cost Explorer charges 1 cent for every request, so costs are read only when"),
            muted("you open them. Answers are kept for 6 hours; r in the list reads them again."),
        ]),
        (Some(Err(error)), false) => Some(vec![Line::from(Span::styled(
            format!("✗ {error}"),
            Style::new().fg(theme.danger),
        ))]),
        (Some(Ok(page)), _) if page.items.is_empty() => Some(vec![muted(&catalog::nothing_here(
            row.kind,
            &Scope::Region,
        ))]),
        (Some(Ok(_)), _) => None,
        _ => Some(vec![muted("loading…")]),
    };
    let shown = shown_columns(info.columns, inner.width);
    let widths = widths(info.columns, &shown);
    let header = header(&theme, info.columns, &shown, None);
    match (message, &row.page) {
        (None, Some(Ok(page))) => {
            let rows: Vec<Row> = page
                .items
                .iter()
                .map(|item| item_row(app, item, &shown, false))
                .collect();
            frame.render_widget(
                Table::new(rows, widths)
                    .header(header)
                    .column_spacing(SPACING)
                    .flex(Flex::Start),
                inner,
            );
        }
        (message, _) => {
            let [header_area, body] =
                Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(inner);
            if !info.paid {
                frame.render_widget(
                    Table::new(Vec::<Row>::new(), widths)
                        .header(header)
                        .column_spacing(SPACING),
                    header_area,
                );
            }
            let area = if info.paid { inner } else { body };
            frame.render_widget(Paragraph::new(message.unwrap_or_default()), area);
        }
    }
}

#[cfg(test)]
mod tests {
    use cloudeck_core::{catalog, resource::Kind};

    use super::*;

    #[test]
    fn columns_on_the_right_make_room() {
        let columns = catalog::info(Kind::Ec2Instances).columns;
        assert_eq!(shown_columns(columns, 200).len(), columns.len());
        let narrow = shown_columns(columns, 90);
        assert!(narrow.len() < columns.len());
        assert_eq!(narrow[..3], [0, 1, 2], "name, ID and state stay");
        assert_eq!(shown_columns(columns, 10), [0]);
    }
}
