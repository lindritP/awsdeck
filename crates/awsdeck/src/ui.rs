//! Draws the app. Reads the state, changes nothing but `App::areas`, which the mouse handling needs.

use awsdeck_core::regions;
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Clear, HighlightSpacing, List, ListItem, Paragraph, Wrap},
};

use crate::{
    app::{App, NoticeKind, Overlay, Status},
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
    render_session(app, frame, body);
    render_footer(app, frame, footer);

    app.areas.overlay = Rect::default();
    app.areas.list = Rect::default();
    let area = frame.area();
    // taken out while drawing: the picker's list state changes, and so do `app.areas`
    let mut overlay = app.overlay.take();
    match &mut overlay {
        Some(Overlay::Profiles(picker) | Overlay::Regions(picker)) => {
            render_picker(app, picker, frame, area)
        }
        Some(Overlay::Help) => render_help(app, frame, area),
        Some(Overlay::Login) => render_login(app, frame, area),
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

        if let Status::Connected(identity) = &session.status {
            spans.push(Span::raw("  "));
            spans.push(Span::styled("account ", Style::new().fg(theme.muted)));
            spans.push(Span::styled(
                account(&identity.account),
                Style::new().fg(theme.text),
            ));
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

            let spinner = SPINNER[app.spinner % SPINNER.len()];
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
            lines.push(Line::from("The project dashboard arrives with v0.2.").fg(theme.muted));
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
        .padding(ratatui::widgets::Padding::new(2, 2, 1, 0));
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
    let hints: &[(&str, &str)] = match &app.overlay {
        Some(Overlay::Profiles(picker) | Overlay::Regions(picker)) if picker.filtering => &[
            ("type", "filter"),
            ("↑↓", "move"),
            ("enter", "choose"),
            ("esc", "clear"),
        ],
        Some(Overlay::Profiles(_)) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("enter", "choose"),
            ("l", "log in"),
            ("esc", "close"),
        ],
        Some(Overlay::Regions(_)) => &[
            ("j/k", "move"),
            ("/", "filter"),
            ("enter", "choose"),
            ("esc", "close"),
        ],
        Some(Overlay::Login) => &[
            ("enter", "log in"),
            ("P", "other profile"),
            ("esc", "close"),
        ],
        Some(Overlay::Help) => &[("any key", "close")],
        None => &[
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
        ("P", "choose a profile (or click it in the header)"),
        ("R", "choose a region (or click it in the header)"),
        ("r", "check the credentials again"),
        ("l", "log in (SSO profiles, runs aws sso login)"),
        ("T", "next theme"),
        ("?", "this help"),
        ("q", "quit (Ctrl+C anywhere)"),
        ("", ""),
        ("j/k ↑↓", "move in lists, mouse wheel too"),
        ("/", "filter a list, Esc clears the filter"),
        ("enter", "choose, or click an item twice"),
    ];
    let lines: Vec<Line> = rows
        .iter()
        .map(|(key, action)| {
            Line::from(vec![
                Span::styled(format!(" {key:<8}"), Style::new().fg(theme.accent).bold()),
                Span::styled(*action, Style::new().fg(theme.text)),
            ])
        })
        .collect();
    let popup = centered(area, 60, lines.len() as u16 + 4);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.accent))
                .title(Line::from(" Keys ").fg(theme.text).bold())
                .padding(ratatui::widgets::Padding::vertical(1)),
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
                .padding(ratatui::widgets::Padding::new(2, 2, 1, 0)),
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
mod tests {
    use awsdeck_core::{
        backend::{BackendError, Identity},
        config::Config,
        profiles::{Profile, ProfileKind},
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::app::{Msg, Options};

    fn demo_app() -> App {
        let profile = |name: &str, kind, region: &str| Profile {
            name: name.into(),
            kind,
            region: Some(region.into()),
        };
        let mut app = App::new(Options {
            profiles: vec![
                profile("acme-prod", ProfileKind::Sso, "eu-central-1"),
                profile("acme-staging", ProfileKind::Sso, "eu-central-1"),
                profile("sandbox", ProfileKind::Static, "us-east-1"),
            ],
            profile_arg: Some("acme-prod".into()),
            config: Config {
                protected_profiles: vec!["*prod*".into()],
                ..Config::default()
            },
            demo: true,
            ..Options::default()
        });
        app.start();
        app
    }

    fn connect(app: &mut App) {
        app.update(Msg::Identity {
            generation: 1,
            result: Ok(Identity {
                account: "111122223333".into(),
                arn: "arn:aws:sts::111122223333:assumed-role/AWSReservedSSO_Admin_0f1e/demo".into(),
            }),
        });
    }

    fn key(app: &mut App, code: KeyCode) {
        app.update(Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn draw(app: &mut App) -> TestBackend {
        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal.draw(|frame| render(app, frame)).unwrap();
        terminal.backend().clone()
    }

    #[test]
    fn checking() {
        insta::assert_snapshot!(draw(&mut demo_app()));
    }

    #[test]
    fn connected() {
        let mut app = demo_app();
        connect(&mut app);
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn login_required() {
        let mut app = demo_app();
        app.update(Msg::Identity {
            generation: 1,
            result: Err(BackendError::LoginRequired),
        });
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn failed() {
        let mut app = demo_app();
        app.read_only = true;
        app.update(Msg::Identity {
            generation: 1,
            result: Err(BackendError::NoCredentials(
                "AWS rejects the credentials of this profile (InvalidClientTokenId)".into(),
            )),
        });
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn profile_picker() {
        let mut app = demo_app();
        connect(&mut app);
        key(&mut app, KeyCode::Char('P'));
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn region_picker_filtered() {
        let mut app = demo_app();
        connect(&mut app);
        key(&mut app, KeyCode::Char('R'));
        for c in "/eu-".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn help() {
        let mut app = demo_app();
        connect(&mut app);
        key(&mut app, KeyCode::Char('?'));
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn no_profiles() {
        let mut app = App::new(Options::default());
        insta::assert_snapshot!(draw(&mut app));
    }

    #[test]
    fn records_where_the_header_is_clickable() {
        let mut app = demo_app();
        draw(&mut app);
        assert_eq!(app.areas.profile, Rect::new(10, 0, 17, 1));
        assert_eq!(app.areas.region, Rect::new(29, 0, 19, 1));
    }

    #[test]
    fn wraps_at_spaces_and_breaks_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("ab cdefghij", 4), ["ab", "cdef", "ghij"]);
        assert_eq!(wrap("", 4), [""]);
    }

    #[test]
    fn narrow_terminal_does_not_panic() {
        let mut app = demo_app();
        connect(&mut app);
        key(&mut app, KeyCode::Char('P'));
        for (width, height) in [(1, 1), (10, 3), (30, 8)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| render(&mut app, frame)).unwrap();
        }
    }

    #[test]
    fn account_ids_are_grouped() {
        assert_eq!(account("111122223333"), "1111-2222-3333");
        assert_eq!(account("unknown"), "unknown");
    }
}
