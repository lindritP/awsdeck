//! Draws the app. Reads the state, changes nothing but `App::areas` (for the mouse) and the scroll position of lists.

mod compare;
mod details;
mod format;
mod list;
mod logs;
mod services;
mod text;

use cloudeck_core::{catalog, guard::Confirmation, regions, resource::Scope};
use ratatui::{
    Frame,
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span, Text},
    widgets::{
        Block, BorderType, Clear, HighlightSpacing, List, ListItem, Padding, Paragraph, Wrap,
    },
};

use crate::{
    app::{ActionMenu, App, CommandLine, Confirm, Form, NoticeKind, Output, Overlay, Status, View},
    picker::Picker,
    theme::Theme,
};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const LABEL_WIDTH: usize = 10;

pub fn render(app: &mut App, frame: &mut Frame) {
    let [header, crumbs, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    render_header(app, frame, header);
    render_crumbs(app, frame, crumbs);
    app.areas.rows = Rect::default();
    app.areas.sidebar = Rect::default();
    app.areas.columns.clear();
    let status = app.session.as_ref().map(|s| &s.status);
    if app.welcome() {
        render_welcome(app, frame, body);
    } else if matches!(
        status,
        Some(Status::Connected(_) | Status::Checking | Status::LoggingIn)
    ) {
        // the list opened from the start page, marked in the side bar
        let current = match app.views.get(1) {
            Some(View::List(list)) if list.scope == Scope::Region => Some(list.kind),
            _ => None,
        };
        // taken out while drawing: lists keep their scroll position, and `app.areas` changes
        let mut view = app.views.pop().expect("the service list is always there");
        let mut main = body;
        if app.sidebar
            && let Some((sidebar, rest)) = services::split(body)
            && let Some(View::Services(_)) = app.views.first()
        {
            let View::Services(mut root) = app.views.remove(0) else {
                unreachable!("checked above");
            };
            services::render_sidebar(
                app,
                &mut root,
                services::Beside::View(current),
                frame,
                sidebar,
            );
            app.views.insert(0, View::Services(root));
            main = rest;
        }
        match &mut view {
            View::Services(services) => services::render(app, services, frame, body),
            View::List(list) => list::render(app, list, frame, main),
            View::Details(details) => details::render(app, details, frame, main),
            View::Logs(logs) => logs::render(app, logs, frame, main),
            View::Compare(compare) => compare::render(app, compare, frame, main),
        }
        app.views.push(view);
    } else {
        render_session(app, frame, body);
    }
    render_footer(app, frame, footer);

    app.areas.overlay = Rect::default();
    app.areas.list = Rect::default();
    let area = frame.area();
    let mut overlay = app.overlay.take();
    match &mut overlay {
        Some(Overlay::Profiles(picker) | Overlay::Regions(picker)) => {
            render_picker(app, picker, frame, area)
        }
        Some(Overlay::Help(scroll)) => render_help(app, scroll, frame, area),
        Some(Overlay::Login) => render_login(app, frame, area),
        Some(Overlay::Confirm(confirm)) => render_confirm(app, confirm, frame, area),
        Some(Overlay::Command(command)) => render_command(app, command, frame, area),
        Some(Overlay::Actions(menu)) => render_menu(app, menu, frame, area),
        Some(Overlay::Form(form)) => render_form(app, form, frame, area),
        Some(Overlay::Output(output)) => render_output(app, output, frame, area),
        None => {}
    }
    app.overlay = overlay;
}

pub(super) fn tone(theme: &Theme, tone: cloudeck_core::resource::Tone) -> Color {
    use cloudeck_core::resource::Tone;
    match tone {
        Tone::Normal => theme.text,
        Tone::Muted => theme.muted,
        Tone::Good => theme.success,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.danger,
        Tone::Accent => theme.accent,
    }
}

/// A bar across the top: the logo, profile, region and account; red for a protected profile.
fn render_header(app: &mut App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let protected = app
        .session
        .as_ref()
        .is_some_and(|s| app.is_protected(&s.profile));
    let (background, foreground) = if protected {
        (theme.danger, theme.on_accent)
    } else {
        (theme.surface, theme.on_surface)
    };
    frame.render_widget(
        Block::new().style(Style::new().bg(background).fg(foreground)),
        area,
    );
    let plain = Style::new().fg(foreground);
    let strong = plain.add_modifier(Modifier::BOLD);

    let mut badges = Vec::new();
    if protected {
        badges.extend([
            Span::raw(" "),
            Span::styled(
                " PROTECTED ",
                Style::new().fg(theme.danger).bg(theme.on_accent).bold(),
            ),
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
        Span::styled(" ◆ cloudeck ", theme.badge(theme.accent)),
        Span::raw("  "),
    ];
    app.areas.profile = Rect::default();
    app.areas.region = Rect::default();
    let separator = || Span::styled("  ·  ", plain);

    if let Some(session) = &app.session {
        let x = area.x + width(&spans);
        let profile = [Span::styled(session.profile.clone(), strong)];
        app.areas.profile = Rect::new(x, area.y, width(&profile), 1);
        spans.extend(profile);
        spans.push(separator());

        let x = area.x + width(&spans);
        let mut region = vec![Span::styled(session.region.clone(), strong)];
        if let Some(name) = regions::name(&session.region) {
            region.push(Span::styled(format!(" {name}"), plain));
        }
        app.areas.region = Rect::new(x, area.y, width(&region), 1);
        spans.extend(region);
        spans.push(separator());

        match &session.status {
            Status::Connected(identity) => {
                spans.push(Span::styled(account(&identity.account), plain))
            }
            Status::Checking | Status::LoggingIn => {
                spans.push(Span::styled(SPINNER[app.spinner() % SPINNER.len()], strong))
            }
            Status::LoginRequired => spans.push(Span::styled("● login required", strong)),
            Status::Failed(_) => spans.push(Span::styled("● no credentials", strong)),
        }
    } else {
        spans.push(Span::styled("no profile", plain));
    }
    frame.render_widget(Line::from(spans), area);
}

/// While the credentials are checked: the logo and where it connects to.
fn render_welcome(app: &App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let mut lines = logo(&theme, usize::from(area.width.saturating_sub(2)));
    lines.push(Line::default());
    if let Some(session) = &app.session {
        let mut status = match &session.status {
            Status::Connected(_) => vec![
                Span::styled("✓ ", Style::new().fg(theme.success).bold()),
                Span::styled("connected to ", Style::new().fg(theme.muted)),
            ],
            other => vec![
                Span::styled(
                    format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
                    Style::new().fg(theme.accent),
                ),
                Span::styled(
                    if matches!(other, Status::LoggingIn) {
                        "logging in to "
                    } else {
                        "connecting to "
                    },
                    Style::new().fg(theme.muted),
                ),
            ],
        };
        status.extend([
            Span::styled(session.profile.clone(), Style::new().fg(theme.text).bold()),
            Span::styled(" · ", Style::new().fg(theme.muted)),
            Span::styled(session.region.clone(), Style::new().fg(theme.text)),
        ]);
        if let Some(name) = regions::name(&session.region) {
            status.push(Span::styled(
                format!(" {name}"),
                Style::new().fg(theme.muted),
            ));
        }
        if let Status::Connected(identity) = &session.status {
            status.push(Span::styled(" · ", Style::new().fg(theme.muted)));
            status.push(Span::styled(
                account(&identity.account),
                Style::new().fg(theme.text),
            ));
        }
        lines.push(Line::from(status));
    }
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled("press ", Style::new().fg(theme.muted)),
        Span::styled(" enter ", theme.badge(theme.accent)),
        Span::styled(" to start", Style::new().fg(theme.muted)),
    ]));
    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled(":", Style::new().fg(theme.accent).bold()),
        Span::styled(" jumps to any list   ", Style::new().fg(theme.muted)),
        Span::styled("?", Style::new().fg(theme.accent).bold()),
        Span::styled(" shows every key", Style::new().fg(theme.muted)),
    ]));
    let [area] = Layout::vertical([Constraint::Length(lines.len() as u16)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).centered(), area);
}

/// `Services › EC2 Instances › shop-web-1 › Security Groups`, each part clickable.
fn render_crumbs(app: &mut App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    app.areas.crumbs.clear();
    let mut spans = vec![Span::raw(" ")];
    let last = app.views.len() - 1;
    for (depth, view) in app.views.iter().enumerate() {
        if depth > 0 {
            spans.push(Span::styled(" › ", Style::new().fg(theme.muted)));
        }
        let style = if depth == last {
            Style::new().fg(theme.accent).bold()
        } else {
            Style::new().fg(theme.text)
        };
        let title = view.title();
        let x = area.x + width(&spans);
        let span = Span::styled(title, style);
        app.areas
            .crumbs
            .push((depth, Rect::new(x, area.y, span.width() as u16, 1)));
        spans.push(span);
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
                Line::from("Set one up with `aws configure sso`, then start cloudeck again.")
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
            let mut profile_line = vec![label("Profile"), value(session.profile.clone())];
            if let Some(profile) = app.profile(&session.profile) {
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
            match &session.status {
                Status::LoginRequired => lines.push(Line::from(vec![
                    label("Status"),
                    Span::styled("● login required", Style::new().fg(theme.warning)),
                    Span::styled(" · press ", Style::new().fg(theme.muted)),
                    Span::styled("L", Style::new().fg(theme.accent).bold()),
                    Span::styled(" to log in", Style::new().fg(theme.muted)),
                ])),
                Status::Failed(error) => {
                    lines.extend(wrapped(
                        "Status",
                        &format!("● {error}"),
                        Style::new().fg(theme.danger),
                    ));
                    lines.push(Line::default());
                    lines.push(Line::from(vec![
                        Span::styled("Press ", Style::new().fg(theme.muted)),
                        Span::styled("P", Style::new().fg(theme.accent).bold()),
                        Span::styled(" for another profile, ", Style::new().fg(theme.muted)),
                        Span::styled("r", Style::new().fg(theme.accent).bold()),
                        Span::styled(" to try again.", Style::new().fg(theme.muted)),
                    ]));
                }
                _ => {}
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
    let mut hints: Vec<(String, String)> = Vec::new();
    let mut add = |key: &str, action: &str| hints.push((key.to_owned(), action.to_owned()));
    match (&app.overlay, app.view()) {
        (Some(Overlay::Profiles(picker) | Overlay::Regions(picker)), _) if picker.filtering => {
            add("type", "filter");
            add("↑↓", "move");
            add("enter", "choose");
            add("esc", "clear");
        }
        (Some(Overlay::Profiles(_)), _) => {
            add("j/k", "move");
            add("/", "filter");
            add("enter", "choose");
            add("l", "log in");
            add("esc", "close");
        }
        (Some(Overlay::Regions(_)), _) => {
            add("j/k", "move");
            add("/", "filter");
            add("enter", "choose");
            add("esc", "close");
        }
        (Some(Overlay::Login), _) => {
            add("enter", "log in");
            add("P", "other profile");
            add("esc", "close");
        }
        (Some(Overlay::Help(_)), _) => {
            add("j/k", "scroll");
            add("any other key", "close");
        }
        (Some(Overlay::Command(_)), _) => {
            add("enter", "open");
            add("tab", "complete");
            add("↑↓", "choose");
            add("esc", "close");
        }
        (Some(Overlay::Actions(_)), _) => {
            add("enter", "run");
            add("j/k", "choose");
            add("esc", "close");
        }
        (Some(Overlay::Output(_)), _) => {
            add("j/k", "scroll");
            add("y", "copy");
            add("esc", "close");
        }
        (Some(Overlay::Form(_)), _) => {
            add("tab", "next field");
            add("enter", "next / run");
            add("esc", "cancel");
        }
        (Some(Overlay::Confirm(confirm)), _) => match confirm.confirmation {
            Confirmation::YesNo => {
                add("y", "confirm");
                add("n/esc", "cancel");
            }
            Confirmation::TypeName(_) => {
                add("type", "the name");
                add("enter", "confirm");
                add("esc", "cancel");
            }
        },
        (None, _) if app.welcome() => {
            add("enter", "start");
            add(":", "jump");
            add("P", "profile");
            add("R", "region");
            add("?", "help");
            add("q", "quit");
        }
        (None, View::Services(_)) => {
            if app.identity().is_some() {
                add("enter", "open");
                add(":", "jump");
            }
            add("P", "profile");
            add("R", "region");
            add("?", "help");
            add("q", "quit");
        }
        (None, View::List(list)) if list.filtering => {
            add("type", "filter");
            add("enter", "keep");
            add("esc", "clear");
        }
        (None, View::List(list)) => {
            if let Some(item) = list.selected_item() {
                if item.open.is_some() {
                    add("enter", "open");
                }
                add("d", "details");
                add("a", "actions");
                for spec in catalog::actions(list.kind, &list.scope, item) {
                    if let Some(key) = spec.key
                        && key != 'y'
                    {
                        add(&key.to_string(), spec.label);
                    }
                }
            }
            match &app.marked {
                Some(marked) if marked.kind == list.kind => add("=", "compare with the marked one"),
                _ => add("space", "mark"),
            }
            add("/", "filter");
            add("o", "sort");
            add("esc", "back");
        }
        (None, View::Compare(_)) => {
            add("j/k", "scroll");
            add("D", "only what differs / all");
            add("esc", "back");
        }
        (None, View::Details(_)) => {
            add("j/k", "scroll");
            add("J", "JSON");
            add("a", "actions");
            add("esc", "back");
        }
        (None, View::Logs(logs)) if logs.editing => {
            add(
                "type",
                if logs.is_cloudwatch() && !logs.live {
                    "a filter pattern"
                } else {
                    "a filter"
                },
            );
            add("enter", "apply");
            add("esc", "clear");
        }
        (None, View::Logs(logs)) => {
            add("j/k", "scroll");
            add("G", "follow");
            add("/", "filter");
            if logs.is_cloudwatch() && !logs.live {
                add("h", "further back");
            }
            add("w", "wrap");
            add("esc", if logs.live { "end" } else { "back" });
        }
    }
    let mut spans = vec![Span::raw(" ")];
    for (key, action) in hints {
        spans.push(Span::styled(key, Style::new().fg(theme.accent).bold()));
        spans.push(Span::styled(
            format!(" {action}  "),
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

/// The logo that fits into `width`, centred.
fn logo(theme: &Theme, width: usize) -> Vec<Line<'static>> {
    use crate::logo::Part;
    crate::logo::fitting(width)
        .into_iter()
        .map(|runs| {
            let spans: Vec<Span> = runs
                .into_iter()
                .map(|(part, text)| {
                    let style = match part {
                        Part::Cloud => Style::new().fg(theme.text).bold(),
                        Part::Deck => Style::new().fg(theme.accent).bold(),
                        Part::Shadow => Style::new().fg(theme.muted),
                        Part::Space => Style::new(),
                    };
                    Span::styled(text, style)
                })
                .collect();
            Line::from(spans).centered()
        })
        .collect()
}

fn render_help(app: &mut App, scroll: &mut u16, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    const WIDTH: u16 = 72;
    let rows: &[(&str, &str)] = &[
        ("Moving around", ""),
        (":", "jump to a list: :ec2, :sg, :s3 … (tab completes)"),
        (
            ":tag",
            ":tag Project=shop: everything with a tag, in every service",
        ),
        ("enter", "open: the list below a resource, else its details"),
        ("d", "details of the resource; J there shows AWS's JSON"),
        ("esc", "back (or click a part of the path)"),
        ("Lists", ""),
        ("j/k ↑↓", "move, g/G to the top/bottom, mouse wheel too"),
        ("/", "filter; esc clears it"),
        ("o / O", "sort by the next column / the other way round"),
        ("a", "all actions of the resource; some have their own key"),
        ("y", "copy the ID"),
        ("space / =", "mark one, compare it with the selected one"),
        ("r", "read again; for costs a new request (1 ¢)"),
        ("Logs", ""),
        (
            "/",
            "filter: a CloudWatch filter pattern, or text in container logs",
        ),
        ("h", "read further back (CloudWatch)"),
        ("G / w", "follow new lines / wrap long lines"),
        ("r", "read again"),
        ("Anywhere", ""),
        ("P / R", "profile / region (or click them in the header)"),
        ("L", "log in (SSO profiles, runs aws sso login)"),
        ("b", "side bar beside every view, on / off"),
        ("T", "next theme"),
        ("q", "back; quits on the start page (Ctrl+C anywhere)"),
    ];
    let mut lines = logo(&theme, usize::from(WIDTH - 2));
    lines.push(Line::default());
    lines.push(
        Line::from(vec![
            Span::styled(
                format!("cloudeck {}", env!("CARGO_PKG_VERSION")),
                Style::new().fg(theme.text),
            ),
            Span::styled(
                format!(
                    " · {}",
                    env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://")
                ),
                Style::new().fg(theme.muted),
            ),
        ])
        .centered(),
    );
    lines.push(Line::default());
    lines.extend(rows.iter().map(|(key, action)| {
        if action.is_empty() {
            Line::from(Span::styled(
                format!(" {key}"),
                Style::new().fg(theme.text).bold(),
            ))
        } else {
            Line::from(vec![
                Span::styled(format!("   {key:<9}"), Style::new().fg(theme.accent).bold()),
                Span::styled(*action, Style::new().fg(theme.text)),
            ])
        }
    }));
    let popup = centered(area, WIDTH, lines.len() as u16 + 4);
    // borders and padding
    let max_scroll = (lines.len() as u16).saturating_sub(popup.height.saturating_sub(4));
    *scroll = (*scroll).min(max_scroll);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines).scroll((*scroll, 0)).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.accent))
                .title(Line::from(" Keys ").fg(theme.text).bold())
                .title_bottom(
                    Line::from(Span::styled(
                        if max_scroll > 0 { " j/k scroll " } else { "" },
                        Style::new().fg(theme.muted),
                    ))
                    .right_aligned(),
                )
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
                Span::styled("Type ", Style::new().fg(theme.muted)),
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

fn render_command(app: &mut App, command: &CommandLine, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let suggestions = command.suggestions();
    let shown = suggestions.len().min(10);
    let width = 60u16.min(area.width);
    let height = (shown as u16 + 3 + u16::from(shown > 0)).min(area.height);
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + 2,
        width,
        height,
    }
    .intersection(area);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.accent));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let mut lines = vec![Line::from(vec![
        Span::styled(" : ", Style::new().fg(theme.accent).bold()),
        Span::styled(command.input.clone(), Style::new().fg(theme.text)),
        Span::styled("▏", Style::new().fg(theme.accent)),
    ])];
    if shown > 0 {
        lines.push(Line::default());
    }
    for (index, info) in suggestions.iter().take(shown).enumerate() {
        let selected = index == command.selected;
        let style = if selected {
            theme.selection
        } else {
            Style::new()
        };
        lines.push(
            Line::from(vec![
                Span::styled(
                    if selected { " › " } else { "   " },
                    Style::new().fg(theme.accent),
                ),
                Span::styled(
                    format!("{:<22}", format!("{} {}", info.service, info.title)),
                    Style::new().fg(theme.text),
                ),
                Span::styled(info.aliases.join(", "), Style::new().fg(theme.muted)),
            ])
            .style(style),
        );
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_menu(app: &mut App, menu: &ActionMenu, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let popup = centered(area, 52, menu.specs.len() as u16 + 4);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.accent))
        .title(
            Line::from(format!(" Actions · {} ", menu.item.name))
                .fg(theme.text)
                .bold(),
        )
        .padding(Padding::vertical(1));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let items: Vec<ListItem> = menu
        .specs
        .iter()
        .map(|spec| {
            let color = match spec.risk {
                Some(cloudeck_core::guard::Risk::Destructive) => theme.danger,
                Some(cloudeck_core::guard::Risk::Change) => theme.warning,
                None => theme.text,
            };
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!(" {} ", spec.key.unwrap_or(' ')),
                    Style::new().fg(theme.accent).bold(),
                ),
                Span::styled(format!(" {}", spec.label), Style::new().fg(color)),
            ]))
        })
        .collect();
    let mut state = ratatui::widgets::ListState::default().with_selected(Some(menu.selected));
    app.areas.list = inner;
    frame.render_stateful_widget(
        List::new(items).highlight_style(theme.selection.add_modifier(Modifier::BOLD)),
        inner,
        &mut state,
    );
}

fn render_form(app: &mut App, form: &Form, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let pending = &form.pending;
    let width = 72u16;
    // border, padding, the marker and the cursor
    let room = usize::from(width) - 9;
    let mut lines = Vec::new();
    for (index, (field, value)) in pending.spec.fields.iter().zip(&pending.inputs).enumerate() {
        let focused = index == form.focus;
        // a long value shows its end, where the typing happens
        let value = if field.secret {
            "•".repeat(value.chars().count())
        } else {
            value.clone()
        };
        let count = value.chars().count();
        let value = if count > room {
            format!(
                "…{}",
                value.chars().skip(count - room + 1).collect::<String>()
            )
        } else {
            value
        };
        lines.push(Line::from(Span::styled(
            field.label,
            Style::new()
                .fg(if focused { theme.accent } else { theme.muted })
                .bold(),
        )));
        lines.push(Line::from(vec![
            Span::styled(
                if focused { "› " } else { "  " },
                Style::new().fg(theme.accent),
            ),
            Span::styled(value, Style::new().fg(theme.text)),
            Span::styled(
                if focused { "▏" } else { "" },
                Style::new().fg(theme.accent),
            ),
        ]));
        if !field.hint.is_empty() {
            lines.push(Line::from(Span::styled(
                format!("  {}", field.hint),
                Style::new().fg(theme.muted),
            )));
        }
        lines.push(Line::default());
    }
    let popup = centered(area, width, lines.len() as u16 + 3);
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    let title = format!(" {} · {} ", pending.spec.label, pending.item.name);
    frame.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(theme.accent))
                .title(Line::from(title).fg(theme.text).bold())
                .padding(Padding::new(2, 2, 1, 0)),
        ),
        popup,
    );
}

fn render_output(app: &mut App, output: &mut Output, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let popup = centered(
        area,
        area.width.saturating_sub(8).min(110),
        area.height.saturating_sub(4),
    );
    app.areas.overlay = popup;
    frame.render_widget(Clear, popup);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme.accent))
        .title(
            Line::from(format!(" {} ", output.title))
                .fg(theme.text)
                .bold(),
        )
        .title_bottom(
            Line::from(Span::styled(" y copies it ", Style::new().fg(theme.muted))).right_aligned(),
        )
        .padding(Padding::new(2, 2, 1, 0));
    let inner = block.inner(popup);
    let lines = text::lines(
        &theme,
        &output.text,
        usize::from(inner.width),
        Style::new().fg(theme.text),
    );
    output.scroll = output
        .scroll
        .min((lines.len() as u16).saturating_sub(inner.height));
    frame.render_widget(
        Paragraph::new(lines)
            .scroll((output.scroll, 0))
            .block(block),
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

/// Like [`wrap`], but keeps the indentation of `text` on every line, e.g. for stack traces in logs.
fn wrap_indented(text: &str, width: usize) -> Vec<String> {
    let body = text.trim_start();
    let indent = &text[..text.len() - body.len()];
    let room = width.saturating_sub(indent.chars().count()).max(10);
    wrap(body, room)
        .into_iter()
        .map(|line| format!("{indent}{line}"))
        .collect()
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
