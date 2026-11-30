//! The releases in ECR, the recent deployments, and redeploying a release.

use awsdeck_core::guard::{self, Risk, Safety};
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use jiff::Timestamp;
use ratatui::{layout::Position, widgets::ListState};

use super::{App, Confirm, Effect, NoticeKind, Overlay, Pending, Request, View};

/// While a deployment runs, its state is read every 3 s.
pub(super) const DEPLOY_EVERY: u64 = 30;

#[derive(Debug)]
pub struct DeployView {
    pub releases: ListState,
}

/// A deployment started from awsdeck.
#[derive(Debug)]
pub struct DeployRun {
    pub release: String,
    pub command_id: Option<String>,
    pub started_at: Timestamp,
    /// SSM's status, e.g. `InProgress`.
    pub status: String,
    pub output: String,
    pub finished: bool,
    pub error: Option<String>,
    pub(super) loading: bool,
    pub(super) next_due: u64,
}

impl DeployRun {
    fn new(release: String, started_at: Timestamp) -> Self {
        Self {
            release,
            command_id: None,
            started_at,
            status: "starting".into(),
            output: String::new(),
            finished: false,
            error: None,
            loading: false,
            next_due: 0,
        }
    }

    pub(super) fn due(&self, tick: u64) -> bool {
        !self.loading && tick >= self.next_due
    }

    pub(super) fn reschedule(&mut self) {
        self.loading = false;
        self.next_due = 0;
    }

    pub fn succeeded(&self) -> bool {
        self.finished && self.status == "Success"
    }
}

impl App {
    pub(super) fn open_deploy(&mut self) -> Vec<Effect> {
        if self
            .project
            .as_ref()
            .and_then(|p| p.deploy.as_ref())
            .is_none()
        {
            self.notify(
                NoticeKind::Error,
                "No [deploy] in .awsdeck.toml: awsdeck does not know how to deploy".into(),
            );
            return vec![];
        }
        let running = self.dashboard.running_release();
        let selected = self
            .dashboard
            .releases
            .value
            .as_deref()
            .unwrap_or_default()
            .iter()
            .position(|release| Some(release.tag.as_str()) == running)
            .unwrap_or(0);
        self.view = View::Deploy(DeployView {
            releases: ListState::default().with_selected(Some(selected)),
        });
        vec![]
    }

    pub(super) fn on_deploy_key(&mut self, mut view: DeployView, key: KeyEvent) -> Vec<Effect> {
        let count = self.dashboard.releases.value.as_ref().map_or(0, Vec::len);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return vec![],
            KeyCode::Char('j') | KeyCode::Down => {
                let next = view.releases.selected().map_or(0, |i| i + 1);
                view.releases
                    .select(Some(next.min(count.saturating_sub(1))));
            }
            KeyCode::Char('k') | KeyCode::Up => {
                let previous = view.releases.selected().unwrap_or(0).saturating_sub(1);
                view.releases.select(Some(previous));
            }
            KeyCode::Enter => {
                let selected = view.releases.selected();
                self.view = View::Deploy(view);
                if let Some(index) = selected {
                    self.ask_redeploy(index);
                }
                return vec![];
            }
            _ => {
                self.view = View::Deploy(view);
                return self.on_global_key(key).unwrap_or_default();
            }
        }
        self.view = View::Deploy(view);
        vec![]
    }

    pub(super) fn on_deploy_mouse(
        &mut self,
        mut view: DeployView,
        mouse: MouseEvent,
    ) -> Vec<Effect> {
        let count = self.dashboard.releases.value.as_ref().map_or(0, Vec::len);
        let position = Position::new(mouse.column, mouse.row);
        let mut ask = None;
        match mouse.kind {
            MouseEventKind::ScrollUp => view.releases.select_previous(),
            MouseEventKind::ScrollDown
                if view.releases.selected().is_some_and(|i| i + 1 < count) =>
            {
                view.releases.select_next();
            }
            MouseEventKind::Down(MouseButton::Left) if self.areas.rows.contains(position) => {
                let index = view.releases.offset() + usize::from(position.y - self.areas.rows.y);
                if index < count {
                    if view.releases.selected() == Some(index) {
                        ask = Some(index);
                    }
                    view.releases.select(Some(index));
                }
            }
            _ => {}
        }
        self.view = View::Deploy(view);
        if let Some(index) = ask {
            self.ask_redeploy(index);
        }
        vec![]
    }

    /// Opens the confirmation for the release at `index`, if it may be deployed.
    fn ask_redeploy(&mut self, index: usize) {
        let Some(release) = self
            .dashboard
            .releases
            .value
            .as_ref()
            .and_then(|r| r.get(index))
            .cloned()
        else {
            return;
        };
        if !release.complete {
            self.notify(
                NoticeKind::Error,
                format!(
                    "Release {} is missing in some of the ECR repositories",
                    release.tag
                ),
            );
            return;
        }
        if self.dashboard.is_deploying() {
            self.notify(NoticeKind::Error, "A deployment is running already".into());
            return;
        }
        let (Some(server), Some(session), Some(deploy)) = (
            self.dashboard.server.value.as_ref(),
            self.session.as_ref(),
            self.project.as_ref().and_then(|p| p.deploy.as_ref()),
        ) else {
            self.notify(NoticeKind::Error, "The server is not known yet".into());
            return;
        };
        let safety = Safety {
            read_only: self.read_only,
            protected: self.config.is_protected(&session.profile),
        };
        let confirmation = match guard::confirmation(Risk::Change, &release.tag, safety) {
            Ok(confirmation) => confirmation,
            Err(blocked) => {
                self.notify(NoticeKind::Error, blocked.to_string());
                return;
            }
        };
        let server_name = server.name.as_deref().unwrap_or(&server.instance_id);
        let mut lines = vec![
            format!(
                "Deploy release {} to {server_name} ({}),",
                release.tag, server.instance_id
            ),
            format!("with the SSM document {}.", deploy.ssm_document),
            "The containers restart: expect a short interruption.".to_owned(),
        ];
        if self.dashboard.running_release() == Some(release.tag.as_str()) {
            lines.push(
                "This release is running already; deploying it again applies changed settings."
                    .into(),
            );
        }
        self.overlay = Some(Overlay::Confirm(Confirm::new(
            "Redeploy",
            lines,
            confirmation,
            Pending::Deploy {
                release: release.tag,
            },
        )));
    }

    pub(super) fn redeploy(&mut self, release: String) -> Vec<Effect> {
        let (Some(target), Some(instance_id), Some(deploy)) = (
            self.connected_target(),
            self.dashboard.instance_id().map(ToOwned::to_owned),
            self.project.as_ref().and_then(|p| p.deploy.clone()),
        ) else {
            self.notify(
                NoticeKind::Error,
                "Not connected: the deployment was not started".into(),
            );
            return vec![];
        };
        self.dashboard.deploy_run = Some(DeployRun::new(release.clone(), self.now));
        vec![Effect::Fetch {
            generation: self.generation,
            target,
            request: Request::StartDeploy {
                instance_id,
                deploy,
                release,
            },
        }]
    }
}
