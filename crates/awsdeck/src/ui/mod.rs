//! Draws the app. Reads the state, changes nothing but `App::areas` (for the mouse) and the scroll state of lists.

mod dashboard;
mod deploy;
mod format;
mod logs;

use awsdeck_core::{guard::Confirmation, regions};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{
        Block, BorderType, Clear, HighlightSpacing, List, ListItem, Padding, Paragraph, Wrap,
    },
};

use crate::{
    app::{App, Confirm, NoticeKind, Overlay, Status, View},
    picker::Picker,
};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const LABEL_WIDTH: usize = 10;

pub fn render(app: &mut App, frame: &mut Frame) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    render_header(app, frame, header);
    app.areas.tiles.clear();
    app.areas.rows = Rect::default();
    // taken out while drawing: views keep scroll state that drawing updates
    let mut view = std::mem::replace(&mut app.view, View::Dashboard);
    match &mut view {
        View::Dashboard if app.shows_dashboard() => dashboard::render(app, frame, body),
        View::Dashboard => render_session(app, frame, body),
        View::Logs(logs) => logs::render(app, logs, frame, body),
        View::Deploy(deploy) => deploy::render(app, deploy, frame, body),
    }
    app.view = view;
    render_footer(app, frame, footer);

    app.areas.overlay = Rect::default();
    app.areas.list = Rect::default();
    let area = frame.area();
    let mut overlay = app.overlay.take();
    match &mut overlay {
        Some(Overlay::Profiles(picker) | Overlay::Regions(picker)) => {
            render_picker(app, picker, frame, area)
        }
        Some(Overlay::Help) => render_help(app, frame, area),
        Some(Overlay::Login) => render_login(app, frame, area),
        Some(Overlay::Confirm(confirm)) => render_confirm(app, confirm, frame, area),
        None => {}
    }
    app.overlay = overlay;
}

fn render_header(app: &mut App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let mut badges = Vec::new();
    if app
        .session
        .as_ref()
        .is_some_and(|s| app.is_protected(&s.profile))
    {
        badges.extend([
            Span::raw(" "),
            Span::styled(" PROTECTED ", theme.badge(theme.danger)),
        ]);
    }
    if app.read_only {
        badges.extend([
            Span::raw(" "),
            Span::styled(" READ-ONLY ", theme.badge(theme.warning)),
        ]);
    }
    if app.demo {
        badges.extend([
            Span::raw(" "),
            Span::styled(" DEMO ", theme.badge(theme.accent)),
        ]);
    }
    let [area, badges_area] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(width(&badges) + 1)])
            .areas(area);
    frame.render_widget(Line::from(badges), badges_area);

    let mut spans = vec![
        Span::styled(" awsdeck ", theme.badge(theme.accent)),
        Span::raw(" "),
    ];
    if let Some(project) = &app.project {
        spans.push(Span::styled(
            project.project.name.clone(),
            Style::new().fg(theme.text).bold(),
        ));
        spans.push(Span::raw("  "));
    }
    app.areas.profile = Rect::default();
    app.areas.region = Rect::default();

    if let Some(session) = &app.session {
        let protected = app.is_protected(&session.profile);
        let profile_style = if protected {
            Style::new().fg(theme.danger).bold()
        } else {
            Style::new().fg(theme.text).bold()
        };
        let x = area.x + width(&spans);
        let profile = [
            Span::styled("profile ", Style::new().fg(theme.muted)),
            Span::styled(session.profile.clone(), profile_style),
        ];
        app.areas.profile = Rect::new(x, area.y, width(&profile), 1);
        spans.extend(profile);
        spans.push(Span::raw("  "));

        let x = area.x + width(&spans);
        let region = [
            Span::styled("region ", Style::new().fg(theme.muted)),
            Span::styled(session.region.clone(), Style::new().fg(theme.text)),
        ];
        app.areas.region = Rect::new(x, area.y, width(&region), 1);
        spans.extend(region);
        spans.push(Span::raw("  "));

        match &session.status {
            Status::Connected(identity) => {
                spans.push(Span::styled("account ", Style::new().fg(theme.muted)));
                spans.push(Span::styled(
                    account(&identity.account),
                    Style::new().fg(theme.text),
                ));
            }
            Status::Checking | Status::LoggingIn => spans.push(Span::styled(
                SPINNER[app.spinner() % SPINNER.len()],
                Style::new().fg(theme.accent),
            )),
            Status::LoginRequired => spans.push(Span::styled(
                "● login required",
                Style::new().fg(theme.warning),
            )),
            Status::Failed(_) => spans.push(Span::styled(
                "● no credentials",
                Style::new().fg(theme.danger),
            )),
        }
    } else {
        spans.push(Span::styled("no profile", Style::new().fg(theme.muted)));
    }
    frame.render_widget(Line::from(spans), area);
}

fn render_session(app: &App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let card_width = area.width.saturating_sub(4).min(100);
    // borders and padding
    let value_width = usize::from(card_width.saturating_sub(6)).saturating_sub(LABEL_WIDTH);
    let label = |text: &str| {
        Span::styled(
            format!("{text:<LABEL_WIDTH$}"),
            Style::new().fg(theme.muted),
        )
    };
    let value = |text: String| Span::styled(text, Style::new().fg(theme.text));
    // a long value continues below itself, not below the label
    let wrapped = |name: &str, text: &str, style: Style| -> Vec<Line<'static>> {
        wrap(text, value_width)
            .into_iter()
            .enumerate()
            .map(|(index, part)| {
                let label = if index == 0 { label(name) } else { label("") };
                Line::from(vec![label, Span::styled(part, style)])
            })
            .collect()
    };

    let mut lines: Vec<Line> = Vec::new();
    match &app.session {
        None if app.profiles.is_empty() => {
            lines.push(Line::from("No AWS profiles found in ~/.aws/config.").fg(theme.text));
            lines.push(
                Line::from("Set one up with `aws configure sso`, then start awsdeck again.")
                    .fg(theme.muted),
            );
        }
        None => {
            lines.push(Line::from("No profile chosen.").fg(theme.text));
            lines.push(Line::from(vec![
                "Press ".fg(theme.muted),
                "P".fg(theme.accent).bold(),
                " to choose one.".fg(theme.muted),
            ]));
        }
        Some(session) => {
            let profile = app.profile(&session.profile);
            let mut profile_line = vec![label("Profile"), value(session.profile.clone())];
            if let Some(profile) = profile {
                profile_line.push(Span::styled(
                    format!(" · {}", profile.kind.label()),
                    Style::new().fg(theme.muted),
                ));
            }
            if app.is_protected(&session.profile) {
                profile_line.push(Span::styled(" · protected", Style::new().fg(theme.danger)));
            }
            lines.push(Line::from(profile_line));

            let mut region_line = vec![label("Region"), value(session.region.clone())];
            if let Some(name) = regions::name(&session.region) {
                region_line.push(Span::styled(
                    format!(" · {name}"),
                    Style::new().fg(theme.muted),
                ));
            }
            lines.push(Line::from(region_line));

            let (account_text, arn) = match &session.status {
                Status::Connected(identity) => (account(&identity.account), identity.arn.clone()),
                _ => ("—".to_owned(), "—".to_owned()),
            };
            lines.push(Line::from(vec![label("Account"), value(account_text)]));
            lines.extend(wrapped("Identity", &arn, Style::new().fg(theme.text)));

            let spinner = SPINNER[app.spinner() % SPINNER.len()];
            match &session.status {
                Status::Checking => lines.push(Line::from(vec![
                    label("Status"),
                    Span::styled(
                        format!("{spinner} checking credentials…"),
                        Style::new().fg(theme.accent),
                    ),
                ])),
                Status::LoggingIn => lines.push(Line::from(vec![
                    label("Status"),
                    Span::styled(
                        format!("{spinner} logging in…"),
                        Style::new().fg(theme.accent),
                    ),
                ])),
                Status::Connected(_) => lines.push(Line::from(vec![
                    label("Status"),
                    Span::styled("● connected", Style::new().fg(theme.success)),
                ])),
                Status::LoginRequired => lines.push(Line::from(vec![
                    label("Status"),
                    Span::styled("● login required", Style::new().fg(theme.warning)),
                    Span::styled(" · press ", Style::new().fg(theme.muted)),
                    Span::styled("l", Style::new().fg(theme.accent).bold()),
                    Span::styled(" to log in", Style::new().fg(theme.muted)),
                ])),
                Status::Failed(error) => {
                    lines.extend(wrapped(
                        "Status",
                        &format!("● {error}"),
                        Style::new().fg(theme.danger),
                    ));
                }
            }
            lines.push(Line::default());
            match &app.project {
                Some(project) => lines.extend(wrapped(
                    "Project",
                    &format!("{}: the dashboard opens once the credentials work.", project.project.name),
                    Style::new().fg(theme.muted),
                )),
                None => lines.extend(wrapped(
                    "Project",
                    "none: put a .awsdeck.toml into the project's folder for a dashboard (see the README).",
                    Style::new().fg(theme.muted),
                )),
            }
        }
    }

    let height = (lines.len() as u16 + 4).min(area.height);
    let [card] = Layout::horizontal([Constraint::Length(card_width)])
        .flex(Flex::Center)
        .areas(area);
    let [card] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(card);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.border))
        .title(Line::from(" Session ").fg(theme.text).bold())
        .padding(Padding::new(2, 2, 1, 0));
    // no wrapping here: the values are wrapped already, below their column
    frame.render_widget(Paragraph::new(lines).block(block), card);
}

fn render_footer(app: &App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    if let Some(notice) = &app.notice {
        let color = match notice.kind {
            NoticeKind::Info => theme.success,
            NoticeKind::Error => theme.danger,
        };
        frame.render_widget(Line::from(format!(" {}", notice.text)).fg(color), area);
        return;
    }
    let hints: &[(&str, &str)] = match (&app.overlay, &app.view) {
        (Some(Overlay::Profiles(picker) | Overlay::Regions(picker)), _) if picker.filtering => &[
            ("type", "filter"),
            ("↑↓", "move"),
            ("enter", "choose"),
            ("esc", "clear"),
        ],
        (Some(Overlay::Profiles(_)), _) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("enter", "choose"),
            ("l", "log in"),
            ("esc", "close"),
        ],
        (Some(Overlay::Regions(_)), _) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("enter", "choose"),
            ("esc", "close"),
        ],
        (Some(Overlay::Login), _) => &[
            ("enter", "log in"),
            ("P", "other profile"),
            ("esc", "close"),
        ],
        (Some(Overlay::Help), _) => &[("any key", "close")],
        (Some(Overlay::Confirm(confirm)), _) => match confirm.confirmation {
            Confirmation::YesNo => &[("y", "confirm"), ("n/esc", "cancel")],
            Confirmation::TypeName(_) => &[
                ("type", "the name"),
                ("enter", "confirm"),
                ("esc", "cancel"),
            ],
        },
        (None, View::Logs(_)) => &[
            ("j/k", "scroll"),
            ("G", "follow"),
            ("w", "wrap"),
            ("s", "shell"),
            ("esc", "back"),
        ],
        (None, View::Deploy(_)) => &[("j/k", "choose"), ("enter", "redeploy"), ("esc", "back")],
        (None, View::Dashboard) if app.shows_dashboard() => &[
            ("tab", "focus"),
            ("j/k", "select"),
            ("enter", "logs"),
            ("s", "shell"),
            ("d", "deploy"),
            ("r", "refresh"),
            ("P", "profile"),
            ("?", "help"),
            ("q", "quit"),
        ],
        (None, View::Dashboard) => &[
            ("P", "profile"),
            ("R", "region"),
            ("r", "refresh"),
            ("l", "log in"),
            ("?", "help"),
            ("q", "quit"),
        ],
    };
    let mut spans = vec![Span::raw(" ")];
    for (key, action) in hints {
        spans.push(Span::styled(*key, Style::new().fg(theme.accent).bold()));
        spans.push(Span::styled(
            format!(" {action}   "),
            Style::new().fg(theme.muted),
        ));
    }
    frame.render_widget(Line::from(spans), area);
}

fn render_picker(app: &mut App, picker: &mut Picker, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let rows = picker.visible().count().max(1) as u16;
    let popup = centered(area, 64, rows + 4);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);

    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.accent))
        .title(
            Line::from(format!(" {} ", picker.title))
                .fg(theme.text)
                .bold(),
        );
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let [filter_area, list_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Fill(1)]).areas(inner);
    let filter_line = if picker.filtering || !picker.filter.is_empty() {
        Line::from(vec![
            Span::styled(" / ", Style::new().fg(theme.accent).bold()),
            Span::styled(picker.filter.clone(), Style::new().fg(theme.text)),
            Span::styled(
                if picker.filtering { "▏" } else { "" },
                Style::new().fg(theme.accent),
            ),
        ])
    } else {
        Line::from(" press / to filter").fg(theme.muted)
    };
    frame.render_widget(filter_line, filter_area);

    if picker.is_empty() {
        frame.render_widget(Line::from(" nothing matches").fg(theme.muted), list_area);
        return;
    }
    let label_width = picker
        .visible()
        .map(|item| item.label.chars().count())
        .max()
        .unwrap_or(0);
    let items: Vec<ListItem> = picker
        .visible()
        .map(|item| {
            let mut spans = vec![
                Span::styled(
                    format!("{:<label_width$}  ", item.label),
                    Style::new().fg(theme.text),
                ),
                Span::styled(item.detail.clone(), Style::new().fg(theme.muted)),
            ];
            if let Some(tag) = &item.tag {
                spans.push(Span::styled(
                    format!("  {tag}"),
                    Style::new().fg(theme.danger),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let list = List::new(items)
        .highlight_style(theme.selection.add_modifier(Modifier::BOLD))
        .highlight_symbol("› ")
        .highlight_spacing(HighlightSpacing::Always);
    app.areas.list = list_area;
    frame.render_stateful_widget(list, list_area, &mut picker.state);
}

fn render_help(app: &mut App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let rows: &[(&str, &str)] = &[
        ("Dashboard", ""),
        ("tab", "move the focus between the tiles (or click one)"),
        ("j/k ↑↓", "choose a container"),
        ("enter", "logs of the container, or open the focused tile"),
        ("s", "shell in the container, or on the server"),
        ("d", "releases and redeploy"),
        ("r", "check the credentials and read everything again"),
        ("", ""),
        ("Everywhere", ""),
        (
            "P / R",
            "choose a profile / region (or click it in the header)",
        ),
        ("l", "log in (SSO profiles, runs aws sso login)"),
        ("T", "next theme"),
        ("esc", "back, close, cancel"),
        ("q", "quit (Ctrl+C anywhere)"),
        ("", ""),
        ("Lists", ""),
        ("j/k ↑↓", "move, mouse wheel too"),
        ("/", "filter, Esc clears the filter"),
        ("enter", "choose, or click an item twice"),
    ];
    let lines: Vec<Line> = rows
        .iter()
        .map(|(key, action)| {
            if action.is_empty() {
                Line::from(Span::styled(
                    format!(" {key}"),
                    Style::new().fg(theme.text).bold(),
                ))
            } else {
                Line::from(vec![
                    Span::styled(
                        format!("   {key:<10}"),
                        Style::new().fg(theme.accent).bold(),
                    ),
                    Span::styled(*action, Style::new().fg(theme.text)),
                ])
            }
        })
        .collect();
    let popup = centered(area, 70, lines.len() as u16 + 4);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.accent))
                .title(Line::from(" Keys ").fg(theme.text).bold())
                .padding(Padding::vertical(1)),
        ),
        popup,
    );
}

fn render_login(app: &mut App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let profile = app
        .session
        .as_ref()
        .map(|s| s.profile.as_str())
        .unwrap_or_default();
    let key = |text: &'static str| {
        Span::styled(format!("{text:<7}"), Style::new().fg(theme.accent).bold())
    };
    let text = Text::from(vec![
        Line::from(vec![
            Span::styled("The SSO session of ", Style::new().fg(theme.text)),
            Span::styled(profile.to_owned(), Style::new().fg(theme.text).bold()),
            Span::styled(
                " has expired or was never started.",
                Style::new().fg(theme.text),
            ),
        ]),
        Line::default(),
        Line::from(vec![
            key("enter"),
            "log in with the AWS CLI (opens your browser)".fg(theme.text),
        ]),
        Line::from(vec![key("P"), "choose another profile".fg(theme.text)]),
        Line::from(vec![key("esc"), "not now".fg(theme.text)]),
    ]);
    let popup = centered(area, 72, 9);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(text).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.warning))
                .title(Line::from(" Login required ").fg(theme.text).bold())
                .padding(Padding::new(2, 2, 1, 0)),
        ),
        popup,
    );
}

fn render_confirm(app: &mut App, confirm: &Confirm, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let width = 72u16;
    let text_width = usize::from(width - 6);
    let mut lines: Vec<Line> = confirm
        .lines
        .iter()
        .flat_map(|line| wrap(line, text_width))
        .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.text))))
        .collect();
    lines.push(Line::default());
    match &confirm.confirmation {
        Confirmation::YesNo => lines.push(Line::from(vec![
            Span::styled("y", Style::new().fg(theme.accent).bold()),
            Span::styled(" confirm   ", Style::new().fg(theme.muted)),
            Span::styled("n", Style::new().fg(theme.accent).bold()),
            Span::styled(" cancel", Style::new().fg(theme.muted)),
        ])),
        Confirmation::TypeName(name) => {
            lines.push(Line::from(vec![
                Span::styled("Protected profile. Type ", Style::new().fg(theme.muted)),
                Span::styled(name.clone(), Style::new().fg(theme.danger).bold()),
                Span::styled(" to confirm:", Style::new().fg(theme.muted)),
            ]));
            let color = if confirm.ready() {
                theme.success
            } else {
                theme.text
            };
            lines.push(Line::from(vec![
                Span::styled("› ", Style::new().fg(theme.accent)),
                Span::styled(confirm.input.clone(), Style::new().fg(color).bold()),
                Span::styled("▏", Style::new().fg(theme.accent)),
            ]));
        }
    }
    let popup = centered(area, width, lines.len() as u16 + 3);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.warning))
                .title(
                    Line::from(format!(" {} ", confirm.title))
                        .fg(theme.text)
                        .bold(),
                )
                .padding(Padding::new(2, 2, 1, 0)),
        ),
        popup,
    );
}

/// A rectangle of at most `width` × `height` in the middle of `area`.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [area] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(area);
    let [area] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    area
}

/// Breaks `text` into lines of at most `width` characters, at spaces where possible.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        let current = lines.last_mut().expect("starts with one line");
        let used = current.chars().count();
        if used > 0 && used + 1 + word.len() <= width {
            current.push(' ');
        } else if used > 0 {
            lines.push(String::new());
        }
        // longer than a line on its own, e.g. an ARN: break anywhere
        while word.len() > width {
            let rest = word.split_off(width);
            let current = lines.last_mut().expect("starts with one line");
            current.extend(word);
            lines.push(String::new());
            word = rest;
        }
        lines.last_mut().expect("starts with one line").extend(word);
    }
    lines
}

fn width(spans: &[Span]) -> u16 {
    spans.iter().map(|span| span.width() as u16).sum()
}

/// `111122223333` → `1111-2222-3333`, as in the AWS console.
fn account(id: &str) -> String {
    if id.len() == 12 && id.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &id[..4], &id[4..8], &id[8..])
    } else {
        id.to_owned()
    }
}

#[cfg(test)]
mod tests;
