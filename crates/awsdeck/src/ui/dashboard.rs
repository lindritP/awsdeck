//! The project dashboard: server, health, backups, containers, deployment and warnings.

use awsdeck_core::{
    model::Usage,
    warnings::{self, Level},
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Paragraph, Row, Table, TableState},
};

use super::{SPINNER, format, wrap};
use crate::{
    app::{App, Section, Tile},
    theme::Theme,
};

pub(super) fn render(app: &mut App, frame: &mut Frame, area: Rect) {
    let containers = app.dashboard.containers().len() as u16;
    let [top, middle, bottom] = Layout::vertical([
        Constraint::Length(7),
        Constraint::Length((containers + 3).clamp(7, 14)),
        Constraint::Min(3),
    ])
    .areas(area);
    let [server, health, backups] = Layout::horizontal([Constraint::Fill(1); 3]).areas(top);
    let [containers_area, deployment] =
        Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)]).areas(middle);
    app.areas.tiles = vec![
        (Tile::Server, server),
        (Tile::Health, health),
        (Tile::Backups, backups),
        (Tile::Containers, containers_area),
        (Tile::Deployment, deployment),
    ];

    let lines = server_lines(app, server.width.saturating_sub(4));
    let loading = app.dashboard.server.loading || app.dashboard.host.loading;
    paragraph(app, frame, server, Tile::Server, "Server", loading, lines);
    let lines = health_lines(app, health.width.saturating_sub(4));
    paragraph(
        app,
        frame,
        health,
        Tile::Health,
        "Health",
        app.dashboard.health.loading,
        lines,
    );
    let lines = backup_lines(app, backups.width.saturating_sub(4));
    let loading = app.dashboard.s3_backup.loading || app.dashboard.backup_jobs.loading;
    paragraph(
        app,
        frame,
        backups,
        Tile::Backups,
        "Backups",
        loading,
        lines,
    );
    render_containers(app, frame, containers_area);
    let lines = deployment_lines(app, deployment.width.saturating_sub(4));
    let loading = app.dashboard.releases.loading || app.dashboard.deployments.loading;
    paragraph(
        app,
        frame,
        deployment,
        Tile::Deployment,
        "Deployment",
        loading,
        lines,
    );
    render_warnings(app, frame, bottom);
}

fn block<'a>(app: &App, tile: Option<Tile>, title: &str, loading: bool) -> Block<'a> {
    let theme = app.theme;
    let focused = tile.is_some_and(|tile| tile == app.dashboard.focus);
    let mut title = vec![Span::styled(
        format!(" {title} "),
        Style::new().fg(theme.text).bold(),
    )];
    if loading {
        title.push(Span::styled(
            format!("{} ", SPINNER[app.spinner() % SPINNER.len()]),
            Style::new().fg(theme.accent),
        ));
    }
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(if focused { theme.accent } else { theme.border }))
        .title(Line::from(title))
        .padding(ratatui::widgets::Padding::horizontal(1))
}

fn paragraph(
    app: &App,
    frame: &mut Frame,
    area: Rect,
    tile: Tile,
    title: &str,
    loading: bool,
    lines: Vec<Line>,
) {
    frame.render_widget(
        Paragraph::new(lines).block(block(app, Some(tile), title, loading)),
        area,
    );
}

fn dot(color: ratatui::style::Color) -> Span<'static> {
    Span::styled("● ", Style::new().fg(color))
}

fn muted(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme.muted))
}

fn text(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme.text))
}

/// The lines of a part that has no value yet: loading, failed, or not set up.
fn placeholder<T>(
    app: &App,
    section: &Section<T>,
    configured: bool,
    setting: &str,
    width: u16,
) -> Vec<Line<'static>> {
    let theme = app.theme;
    if !configured {
        return vec![Line::from(muted(
            &theme,
            format!("not set up: add {setting} to .awsdeck.toml"),
        ))];
    }
    match &section.error {
        Some(error) => wrap(&format!("✗ {error}"), usize::from(width))
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.danger))))
            .collect(),
        None if app.identity().is_none() => {
            vec![Line::from(muted(&theme, "waiting for the credentials…"))]
        }
        None => vec![Line::from(muted(&theme, "loading…"))],
    }
}

/// A placeholder for one of several parts in a tile, e.g. `snapshot loading…`.
fn labelled_placeholder<T>(
    app: &App,
    section: &Section<T>,
    label: &str,
    width: u16,
) -> Vec<Line<'static>> {
    let theme = app.theme;
    match &section.error {
        Some(error) => wrap(&format!("✗ {label}: {error}"), usize::from(width))
            .into_iter()
            .take(2)
            .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.danger))))
            .collect(),
        None => vec![Line::from(vec![
            text(&theme, format!("{label} ")),
            muted(&theme, "loading…"),
        ])],
    }
}

/// A last line saying the newest refresh failed, while the older value is still shown.
fn stale<T>(app: &App, section: &Section<T>, lines: &mut Vec<Line<'static>>) {
    if section.value.is_some()
        && let Some(error) = &section.error
    {
        lines.push(Line::from(Span::styled(
            format!("⚠ refresh failed: {error}"),
            Style::new().fg(app.theme.warning),
        )));
    }
}

fn usage_span(
    theme: &Theme,
    label: &str,
    usage: Option<Usage>,
    used_percent: Option<u64>,
) -> Vec<Span<'static>> {
    let Some(percent) = used_percent.or_else(|| usage.map(|u| u64::from(u.percent_used()))) else {
        return vec![muted(theme, format!("{label} ?"))];
    };
    let color = if percent >= 85 {
        theme.warning
    } else {
        theme.text
    };
    vec![
        muted(theme, format!("{label} ")),
        Span::styled(format!("{percent} %"), Style::new().fg(color)),
    ]
}

fn server_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let theme = app.theme;
    let configured = app.project.as_ref().is_some_and(|p| p.server.is_some());
    let Some(server) = &app.dashboard.server.value else {
        return placeholder(app, &app.dashboard.server, configured, "[server]", width);
    };
    let state_color = if server.is_running() {
        theme.success
    } else {
        theme.danger
    };
    let mut lines = vec![
        Line::from(vec![
            dot(state_color),
            text(&theme, server.state.clone()),
            muted(&theme, format!(" · {}", server.instance_type)),
        ]),
        Line::from(muted(
            &theme,
            match &server.name {
                Some(name) => format!("{name} · {}", server.instance_id),
                None => server.instance_id.clone(),
            },
        )),
    ];
    let ssm = server.ssm_ping.as_deref().unwrap_or("not registered");
    let mut ssm_line = vec![
        muted(&theme, "SSM "),
        Span::styled(
            ssm.to_lowercase(),
            Style::new().fg(if server.ssm_online() {
                theme.text
            } else {
                theme.danger
            }),
        ),
    ];
    match (&app.dashboard.host.value, &app.dashboard.host.error) {
        (Some(host), _) => {
            if let Some(uptime) = host.uptime_secs {
                ssm_line.push(muted(&theme, format!(" · up {}", format::duration(uptime))));
            }
            lines.push(Line::from(ssm_line));
            let memory = host
                .memory
                .map(|m| format::percent(m.total.saturating_sub(m.available), m.total));
            let mut usage = usage_span(&theme, "mem", host.memory, memory);
            usage.push(muted(&theme, " · "));
            usage.extend(usage_span(&theme, "disk", host.disk, None));
            lines.push(Line::from(usage));
            match host.reboot_required {
                Some(true) => lines.push(Line::from(Span::styled(
                    "▲ reboot required",
                    Style::new().fg(theme.warning),
                ))),
                _ => {
                    if let Some(load) = &host.load {
                        lines.push(Line::from(muted(&theme, format!("load {load}"))));
                    }
                }
            }
        }
        (None, Some(error)) => {
            lines.push(Line::from(ssm_line));
            lines.extend(
                wrap(&format!("✗ {error}"), usize::from(width))
                    .into_iter()
                    .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.danger)))),
            );
        }
        (None, None) => {
            lines.push(Line::from(ssm_line));
            if server.is_running() && server.ssm_online() {
                lines.push(Line::from(muted(&theme, "reading the server…")));
            }
        }
    }
    stale(app, &app.dashboard.server, &mut lines);
    lines
}

fn health_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let theme = app.theme;
    let config = app.project.as_ref().and_then(|p| p.health.as_ref());
    let Some(health) = &app.dashboard.health.value else {
        return placeholder(
            app,
            &app.dashboard.health,
            config.is_some(),
            "[health]",
            width,
        );
    };
    let Some(config) = config else {
        return vec![];
    };
    let mut lines = Vec::new();
    if let Some(error) = &health.error {
        lines.extend(
            wrap(&format!("✗ {error}"), usize::from(width))
                .into_iter()
                .take(2)
                .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.danger)))),
        );
    } else if let Some(status) = health.status {
        let color = if (200..400).contains(&status) {
            theme.success
        } else {
            theme.danger
        };
        lines.push(Line::from(vec![
            dot(color),
            text(&theme, format!("HTTP {status}")),
            muted(&theme, format!(" · {} ms", health.elapsed_ms)),
        ]));
    }
    match (health.body_ok, &config.expect) {
        (Some(true), Some(expect)) => lines.push(Line::from(muted(
            &theme,
            format!("body contains {expect:?}"),
        ))),
        (Some(false), Some(expect)) => lines.push(Line::from(Span::styled(
            format!("✗ body lacks {expect:?}"),
            Style::new().fg(theme.danger),
        ))),
        _ => {}
    }
    if let Some(expires) = health.certificate_expires {
        let days = format::days_until(expires, app.now);
        let color = if days < 14 { theme.danger } else { theme.text };
        lines.push(Line::from(vec![
            muted(&theme, "TLS until "),
            Span::styled(
                format::date(expires, &app.time_zone),
                Style::new().fg(color),
            ),
            muted(&theme, format!(" · {days} days")),
        ]));
    }
    if config.check_dns && health.error.is_none() {
        let server_ip = app
            .dashboard
            .server
            .value
            .as_ref()
            .and_then(|s| s.public_ip.clone());
        let addresses: Vec<String> = health.addresses.iter().map(ToString::to_string).collect();
        let matches = server_ip.as_ref().is_some_and(|ip| addresses.contains(ip));
        let mut line = vec![muted(&theme, "DNS → "), text(&theme, addresses.join(", "))];
        if server_ip.is_some() {
            line.push(if matches {
                Span::styled(" ✓ server", Style::new().fg(theme.success))
            } else {
                Span::styled(" ✗ not the server", Style::new().fg(theme.danger))
            });
        }
        lines.push(Line::from(line));
    }
    let host = config
        .url
        .split("://")
        .nth(1)
        .unwrap_or(&config.url)
        .to_owned();
    lines.push(Line::from(muted(&theme, host)));
    lines
}

fn backup_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let theme = app.theme;
    let Some(project) = &app.project else {
        return vec![];
    };
    let mut lines = Vec::new();
    if let Some(config) = &project.backups.s3 {
        match &app.dashboard.s3_backup.value {
            Some(Some(object)) => {
                let hours = app.now.duration_since(object.last_modified).as_hours();
                let color = if hours > i64::from(config.max_age_hours) {
                    theme.danger
                } else {
                    theme.success
                };
                lines.push(Line::from(vec![
                    dot(color),
                    text(&theme, "database "),
                    muted(
                        &theme,
                        format!(
                            "{} · {}",
                            format::ago(object.last_modified, app.now),
                            format::bytes(object.size)
                        ),
                    ),
                ]));
                let name = object.key.rsplit('/').next().unwrap_or(&object.key);
                lines.push(Line::from(muted(&theme, format!("  {name}"))));
            }
            Some(None) => lines.push(Line::from(vec![
                dot(theme.danger),
                text(&theme, "database "),
                Span::styled("no backup", Style::new().fg(theme.danger)),
            ])),
            None => lines.extend(labelled_placeholder(
                app,
                &app.dashboard.s3_backup,
                "database",
                width,
            )),
        }
    }
    if project.backups.aws_backup_vault.is_some() {
        match &app.dashboard.backup_jobs.value {
            Some(jobs) => match jobs.first() {
                Some(job) => {
                    let color = match job.state.as_str() {
                        "COMPLETED" => theme.success,
                        "RUNNING" | "CREATED" | "PENDING" => theme.accent,
                        _ => theme.danger,
                    };
                    lines.push(Line::from(vec![
                        dot(color),
                        text(&theme, "snapshot "),
                        muted(
                            &theme,
                            format!(
                                "{} · {}",
                                job.state.to_lowercase(),
                                format::ago(job.created_at, app.now)
                            ),
                        ),
                    ]));
                    let completed = jobs.iter().filter(|job| job.state == "COMPLETED").count();
                    lines.push(Line::from(muted(
                        &theme,
                        format!("  {completed} of {} jobs ok in 3 days", jobs.len()),
                    )));
                }
                None => lines.push(Line::from(vec![
                    dot(theme.danger),
                    text(&theme, "snapshot "),
                    Span::styled("none in 3 days", Style::new().fg(theme.danger)),
                ])),
            },
            None => lines.extend(labelled_placeholder(
                app,
                &app.dashboard.backup_jobs,
                "snapshot",
                width,
            )),
        }
    }
    if lines.is_empty() {
        lines.push(Line::from(muted(
            &theme,
            "not set up: add [backups] to .awsdeck.toml",
        )));
    }
    lines
}

fn render_containers(app: &mut App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let block = block(
        app,
        Some(Tile::Containers),
        "Containers",
        app.dashboard.host.loading,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(host) = &app.dashboard.host.value else {
        let configured = app.project.as_ref().is_some_and(|p| p.server.is_some());
        let lines = placeholder(
            app,
            &app.dashboard.host,
            configured,
            "[server]",
            inner.width,
        );
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    };
    if host.containers.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(muted(&theme, "no containers"))),
            inner,
        );
        return;
    }
    // the dot, the name, one space
    let name_width = host
        .containers
        .iter()
        .map(|c| c.label().len())
        .max()
        .unwrap_or(0) as u16
        + 3;
    let rows: Vec<Row> = host
        .containers
        .iter()
        .map(|container| {
            let color = if container.is_ok() {
                if container.health.as_deref() == Some("healthy") {
                    theme.success
                } else {
                    theme.text
                }
            } else {
                theme.danger
            };
            Row::new([
                Cell::from(Line::from(vec![
                    dot(color),
                    text(&theme, container.label().to_owned()),
                ])),
                Cell::from(text(&theme, container.status.clone())),
                Cell::from(muted(&theme, container.cpu.clone().unwrap_or_default())),
                Cell::from(muted(&theme, container.memory.clone().unwrap_or_default())),
                Cell::from(muted(
                    &theme,
                    container.image_tag().unwrap_or_default().to_owned(),
                )),
            ])
        })
        .collect();
    let header = Row::new(["  NAME", "STATUS", "CPU", "MEMORY", "TAG"])
        .style(Style::new().fg(theme.muted).add_modifier(Modifier::BOLD));
    let focused = app.dashboard.focus == Tile::Containers;
    let table = Table::new(
        rows,
        [
            Constraint::Length(name_width),
            Constraint::Fill(1),
            Constraint::Length(6),
            Constraint::Length(9),
            Constraint::Length(14),
        ],
    )
    .header(header)
    .row_highlight_style(if focused {
        theme.selection
    } else {
        Style::new()
    });
    let mut state = TableState::default().with_selected(Some(app.dashboard.container));
    app.areas.rows = Rect {
        y: inner.y + 1,
        height: inner.height.saturating_sub(1),
        ..inner
    };
    frame.render_stateful_widget(table, inner, &mut state);
}

fn deployment_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let theme = app.theme;
    let configured = app.project.as_ref().is_some_and(|p| p.deploy.is_some());
    let dashboard = &app.dashboard;
    if !configured || (dashboard.releases.value.is_none() && dashboard.deployments.value.is_none())
    {
        return placeholder(app, &dashboard.releases, configured, "[deploy]", width);
    }
    let releases = dashboard.releases.value.as_deref().unwrap_or_default();
    let deployments = dashboard.deployments.value.as_deref().unwrap_or_default();
    let mut lines = Vec::new();

    let running = dashboard.running_release();
    let mut running_line = vec![muted(&theme, "running  ")];
    match running {
        Some(tag) => {
            running_line.push(text(&theme, tag.to_owned()).bold());
            let since = deployments
                .iter()
                .find(|d| d.release.as_deref() == Some(tag) && d.status == "Success")
                .map(|d| d.requested_at)
                .or_else(|| releases.iter().find(|r| r.tag == tag).map(|r| r.pushed_at));
            if let Some(since) = since {
                running_line.push(muted(&theme, format!(" · {}", format::ago(since, app.now))));
            }
        }
        None => running_line.push(muted(&theme, "?")),
    }
    lines.push(Line::from(running_line));

    if let Some(newest) = releases.iter().find(|r| r.complete) {
        let newer = running.map_or(0, |tag| warnings::newer_releases(releases, tag).len());
        let mut line = vec![muted(&theme, "newest   "), text(&theme, newest.tag.clone())];
        if running == Some(newest.tag.as_str()) {
            line.push(Span::styled(
                " ✓ up to date",
                Style::new().fg(theme.success),
            ));
        } else if newer > 0 {
            line.push(Span::styled(
                format!(
                    " · {newer} newer, {}",
                    format::ago(newest.pushed_at, app.now)
                ),
                Style::new().fg(theme.warning),
            ));
        }
        lines.push(Line::from(line));
    }

    if let Some(run) = &dashboard.deploy_run {
        let (symbol, color) = if !run.finished {
            (SPINNER[app.spinner() % SPINNER.len()], theme.accent)
        } else if run.succeeded() {
            ("✓", theme.success)
        } else {
            ("✗", theme.danger)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{symbol} "), Style::new().fg(color)),
            text(&theme, format!("deploy {} ", run.release)),
            muted(&theme, format!("· {}", run.status)),
        ]));
    } else if let Some(last) = deployments.first() {
        let color = match last.status.as_str() {
            "Success" => theme.success,
            "InProgress" | "Pending" => theme.accent,
            _ => theme.danger,
        };
        lines.push(Line::from(vec![
            muted(&theme, "last     "),
            Span::styled(last.status.clone(), Style::new().fg(color)),
            muted(
                &theme,
                format!(
                    " · {} · {}",
                    last.release.as_deref().unwrap_or("?"),
                    format::ago(last.requested_at, app.now)
                ),
            ),
        ]));
        if let Some(comment) = &last.comment {
            lines.push(Line::from(muted(&theme, format!("         {comment}"))));
        }
    }
    stale(app, &dashboard.releases, &mut lines);
    stale(app, &dashboard.deployments, &mut lines);
    lines.push(Line::from(vec![
        Span::styled("d", Style::new().fg(theme.accent).bold()),
        muted(&theme, " releases & redeploy"),
    ]));
    lines
}

fn render_warnings(app: &App, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let Some(project) = &app.project else {
        return;
    };
    let found = warnings::warnings(project, &app.dashboard.facts(), app.now);
    let title = if found.is_empty() {
        "Warnings".to_owned()
    } else {
        format!("Warnings · {}", found.len())
    };
    let dashboard = &app.dashboard;
    let complete = [
        dashboard.server.is_pending(),
        dashboard.host.is_pending() && project.server.is_some(),
        dashboard.health.is_pending() && project.health.is_some(),
    ]
    .iter()
    .all(|pending| !pending);
    let lines: Vec<Line> = if found.is_empty() {
        vec![if complete {
            Line::from(Span::styled(
                "✓ nothing needs attention",
                Style::new().fg(theme.success),
            ))
        } else {
            Line::from(muted(&theme, "checking…"))
        }]
    } else {
        found
            .into_iter()
            .map(|warning| {
                let (symbol, color) = match warning.level {
                    Level::Danger => ("●", theme.danger),
                    Level::Warning => ("▲", theme.warning),
                };
                Line::from(vec![
                    Span::styled(format!("{symbol} "), Style::new().fg(color)),
                    text(&theme, warning.text),
                ])
            })
            .collect()
    };
    frame.render_widget(
        Paragraph::new(lines).block(block(app, None, &title, false)),
        area,
    );
}
