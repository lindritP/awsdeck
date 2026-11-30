//! Releases, recent deployments and the running deployment.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, HighlightSpacing, List, ListItem, Paragraph},
};

use super::{SPINNER, format, wrap};
use crate::app::{App, DeployView};

pub(super) fn render(app: &mut App, view: &mut DeployView, frame: &mut Frame, area: Rect) {
    let theme = app.theme;
    let [lists, run] =
        Layout::vertical([Constraint::Percentage(55), Constraint::Fill(1)]).areas(area);
    let [releases_area, deployments_area] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(lists);
    let block = |title: &str, focused: bool| {
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(if focused { theme.accent } else { theme.border }))
            .title(Line::from(format!(" {title} ")).fg(theme.text).bold())
            .padding(ratatui::widgets::Padding::horizontal(1))
    };

    // releases
    let running = app.dashboard.running_release().map(ToOwned::to_owned);
    let releases = app.dashboard.releases.value.clone().unwrap_or_default();
    let block_releases = block("Releases", true);
    let inner = block_releases.inner(releases_area);
    frame.render_widget(block_releases, releases_area);
    if releases.is_empty() {
        let text = match &app.dashboard.releases.error {
            Some(error) => format!("✗ {error}"),
            None if app.dashboard.releases.loading => "loading…".into(),
            None => "no releases in ECR".into(),
        };
        frame.render_widget(Paragraph::new(text).fg(theme.muted), inner);
    } else {
        let items: Vec<ListItem> = releases
            .iter()
            .map(|release| {
                let mut spans = vec![
                    Span::styled(format!("{:<12}", release.tag), Style::new().fg(theme.text)),
                    Span::styled(
                        format!("{:<14}", format::ago(release.pushed_at, app.now)),
                        Style::new().fg(theme.muted),
                    ),
                ];
                if running.as_deref() == Some(release.tag.as_str()) {
                    spans.push(Span::styled("running", Style::new().fg(theme.success)));
                } else if !release.complete {
                    spans.push(Span::styled("incomplete", Style::new().fg(theme.danger)));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let list = List::new(items)
            .highlight_style(theme.selection.add_modifier(Modifier::BOLD))
            .highlight_symbol("› ")
            .highlight_spacing(HighlightSpacing::Always);
        app.areas.rows = inner;
        frame.render_stateful_widget(list, inner, &mut view.releases);
    }

    // recent deployments
    let block_deployments = block("Deployments", false);
    let inner = block_deployments.inner(deployments_area);
    frame.render_widget(block_deployments, deployments_area);
    let deployments = app
        .dashboard
        .deployments
        .value
        .as_deref()
        .unwrap_or_default();
    let lines: Vec<Line> = if deployments.is_empty() {
        vec![
            Line::from(match &app.dashboard.deployments.error {
                Some(error) => format!("✗ {error}"),
                None => "no deployments in the last 30 days".into(),
            })
            .fg(theme.muted),
        ]
    } else {
        deployments
            .iter()
            .map(|deployment| {
                let color = match deployment.status.as_str() {
                    "Success" => theme.success,
                    "InProgress" | "Pending" => theme.accent,
                    _ => theme.danger,
                };
                Line::from(vec![
                    Span::styled(
                        format!("{:<13}", format::ago(deployment.requested_at, app.now)),
                        Style::new().fg(theme.muted),
                    ),
                    Span::styled(
                        format!("{:<10}", deployment.release.as_deref().unwrap_or("?")),
                        Style::new().fg(theme.text),
                    ),
                    Span::styled(format!("{:<11}", deployment.status), Style::new().fg(color)),
                    Span::styled(
                        deployment.comment.clone().unwrap_or_default(),
                        Style::new().fg(theme.muted),
                    ),
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(lines), inner);

    // the deployment started here
    let title = match &app.dashboard.deploy_run {
        Some(run) => format!("Deployment of {}", run.release),
        None => "Deployment".to_owned(),
    };
    let block_run = block(&title, false);
    let inner = block_run.inner(run);
    frame.render_widget(block_run, run);
    let width = usize::from(inner.width);
    let mut lines: Vec<Line> = Vec::new();
    match &app.dashboard.deploy_run {
        None => {
            let server = app
                .dashboard
                .server
                .value
                .as_ref()
                .map_or("the server".to_owned(), |s| {
                    s.name.clone().unwrap_or(s.instance_id.clone())
                });
            let document = app
                .project
                .as_ref()
                .and_then(|p| p.deploy.as_ref())
                .map_or("", |d| d.ssm_document.as_str());
            lines.push(Line::from(vec![
                Span::styled("Choose a release and press ", Style::new().fg(theme.muted)),
                Span::styled("enter", Style::new().fg(theme.accent).bold()),
                Span::styled(
                    format!(" to deploy it to {server} with {document}."),
                    Style::new().fg(theme.muted),
                ),
            ]));
        }
        Some(run) => {
            let (symbol, color) = if !run.finished {
                (SPINNER[app.spinner() % SPINNER.len()], theme.accent)
            } else if run.succeeded() {
                ("✓", theme.success)
            } else {
                ("✗", theme.danger)
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{symbol} {}", run.status),
                    Style::new().fg(color).bold(),
                ),
                Span::styled(
                    format!(
                        " · started {}{}",
                        format::ago(run.started_at, app.now),
                        run.command_id
                            .as_ref()
                            .map(|id| format!(" · SSM command {id}"))
                            .unwrap_or_default()
                    ),
                    Style::new().fg(theme.muted),
                ),
            ]));
            if let Some(error) = &run.error {
                lines.push(Line::from(Span::styled(
                    format!("✗ {error}"),
                    Style::new().fg(theme.danger),
                )));
            }
            let output: Vec<Line> = run
                .output
                .lines()
                .flat_map(|line| wrap(line, width))
                .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.text))))
                .collect();
            let room = usize::from(inner.height).saturating_sub(lines.len());
            lines.extend(
                output
                    .into_iter()
                    .rev()
                    .take(room)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev(),
            );
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}
