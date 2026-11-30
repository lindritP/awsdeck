//! The project dashboard: what it knows, when it asks again, and its keys.

use awsdeck_core::{
    audit,
    model::{BackupJob, Container, Deployment, Health, Host, Release, Server, StoredObject},
    warnings::{self, Facts},
};
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use super::{
    App, DeployRun, Effect, LogsView, NoticeKind, Request, Response, View, deploy::DEPLOY_EVERY,
};

/// How often each part is asked again, in ticks of 100 ms.
const SERVER_EVERY: u64 = 300;
/// Each status check is a command on the server, visible in the SSM command history.
const HOST_EVERY: u64 = 600;
const HEALTH_EVERY: u64 = 300;
/// ECR, deployments and backups change rarely.
const SLOW_EVERY: u64 = 3000;

/// One part of the dashboard: its last value, the last error, and when to ask again.
#[derive(Debug)]
pub struct Section<T> {
    pub value: Option<T>,
    pub error: Option<String>,
    pub loading: bool,
    next_due: u64,
}

impl<T> Default for Section<T> {
    fn default() -> Self {
        Self {
            value: None,
            error: None,
            loading: false,
            next_due: 0,
        }
    }
}

impl<T> Section<T> {
    fn due(&self, tick: u64) -> bool {
        !self.loading && tick >= self.next_due
    }

    /// Ask again at the next chance, e.g. after a deployment.
    fn refresh_soon(&mut self) {
        self.next_due = 0;
    }

    fn reschedule(&mut self) {
        self.loading = false;
        self.next_due = 0;
    }

    /// Keeps the old value on an error, so the dashboard still shows something.
    fn finish(&mut self, result: Result<T, String>, tick: u64, every: u64) {
        self.loading = false;
        self.next_due = tick + every;
        match result {
            Ok(value) => {
                self.value = Some(value);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Nothing to show yet: neither a value nor an error.
    pub fn is_pending(&self) -> bool {
        self.value.is_none() && self.error.is_none()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tile {
    Server,
    Health,
    Backups,
    #[default]
    Containers,
    Deployment,
}

impl Tile {
    const ORDER: [Self; 5] = [
        Self::Server,
        Self::Health,
        Self::Backups,
        Self::Containers,
        Self::Deployment,
    ];

    fn step(self, delta: isize) -> Self {
        let index = Self::ORDER
            .iter()
            .position(|tile| *tile == self)
            .unwrap_or(0) as isize;
        Self::ORDER[(index + delta).rem_euclid(Self::ORDER.len() as isize) as usize]
    }
}

#[derive(Debug, Default)]
pub struct Dashboard {
    pub server: Section<Server>,
    pub host: Section<Host>,
    pub health: Section<Health>,
    pub releases: Section<Vec<Release>>,
    pub deployments: Section<Vec<Deployment>>,
    pub s3_backup: Section<Option<StoredObject>>,
    pub backup_jobs: Section<Vec<BackupJob>>,
    pub focus: Tile,
    /// The selected row of the container table.
    pub container: usize,
    /// The deployment started from awsdeck, while it runs and after.
    pub deploy_run: Option<DeployRun>,
}

impl Dashboard {
    pub fn reschedule(&mut self) {
        self.server.reschedule();
        self.host.reschedule();
        self.health.reschedule();
        self.releases.reschedule();
        self.deployments.reschedule();
        self.s3_backup.reschedule();
        self.backup_jobs.reschedule();
        if let Some(run) = &mut self.deploy_run {
            run.reschedule();
        }
    }

    pub fn facts(&self) -> Facts<'_> {
        Facts {
            server: self.server.value.as_ref(),
            host: self.host.value.as_ref(),
            health: self.health.value.as_ref(),
            releases: self.releases.value.as_deref(),
            deployments: self.deployments.value.as_deref(),
            s3_backup: self.s3_backup.value.as_ref().map(Option::as_ref),
            backup_jobs: self.backup_jobs.value.as_deref(),
        }
    }

    pub fn running_release(&self) -> Option<&str> {
        warnings::running_release(self.host.value.as_ref()?)
    }

    pub fn containers(&self) -> &[Container] {
        self.host
            .value
            .as_ref()
            .map_or(&[], |host| &host.containers)
    }

    pub fn selected_container(&self) -> Option<&Container> {
        self.containers().get(self.container)
    }

    pub fn instance_id(&self) -> Option<&str> {
        self.server
            .value
            .as_ref()
            .map(|server| server.instance_id.as_str())
    }

    pub fn is_deploying(&self) -> bool {
        self.deploy_run.as_ref().is_some_and(|run| !run.finished)
    }
}

impl App {
    /// The requests that are due now.
    pub(super) fn poll(&mut self) -> Vec<Effect> {
        let (Some(project), Some(target)) = (&self.project, self.connected_target()) else {
            return vec![];
        };
        let tick = self.tick;
        let dashboard = &mut self.dashboard;
        let mut requests = Vec::new();

        if let Some(config) = &project.server {
            if dashboard.server.due(tick) {
                dashboard.server.loading = true;
                requests.push(Request::Server {
                    selector: config.instance.clone(),
                });
            }
            // the status script needs a running server that Session Manager reaches
            if let Some(server) = dashboard
                .server
                .value
                .as_ref()
                .filter(|s| s.is_running() && s.ssm_online())
                && dashboard.host.due(tick)
            {
                dashboard.host.loading = true;
                requests.push(Request::Host {
                    instance_id: server.instance_id.clone(),
                    compose_project: config.compose_project.clone(),
                });
            }
        }
        if let Some(config) = &project.health
            && dashboard.health.due(tick)
        {
            dashboard.health.loading = true;
            requests.push(Request::Health {
                url: config.url.clone(),
                expect: config.expect.clone(),
            });
        }
        if let Some(deploy) = &project.deploy {
            if dashboard.releases.due(tick) {
                dashboard.releases.loading = true;
                requests.push(Request::Releases {
                    deploy: deploy.clone(),
                });
            }
            if dashboard.deployments.due(tick) {
                dashboard.deployments.loading = true;
                requests.push(Request::Deployments {
                    deploy: deploy.clone(),
                });
            }
        }
        if let Some(s3) = &project.backups.s3
            && dashboard.s3_backup.due(tick)
        {
            dashboard.s3_backup.loading = true;
            requests.push(Request::S3Backup {
                bucket: s3.bucket.clone(),
                prefix: s3.prefix.clone(),
            });
        }
        if let Some(vault) = &project.backups.aws_backup_vault
            && dashboard.backup_jobs.due(tick)
        {
            dashboard.backup_jobs.loading = true;
            requests.push(Request::BackupJobs {
                vault: vault.clone(),
            });
        }

        let instance_id = dashboard.instance_id().map(ToOwned::to_owned);
        if let (View::Logs(logs), Some(instance_id)) = (&mut self.view, &instance_id)
            && logs.due(tick)
        {
            logs.loading = true;
            requests.push(Request::Logs {
                instance_id: instance_id.clone(),
                container: logs.container.clone(),
                since: logs.last_at(),
            });
        }
        if let (Some(run), Some(instance_id)) = (&mut dashboard.deploy_run, &instance_id)
            && let Some(command_id) = run.command_id.clone()
            && !run.finished
            && run.due(tick)
        {
            run.loading = true;
            requests.push(Request::CommandRun {
                instance_id: instance_id.clone(),
                command_id,
            });
        }

        let generation = self.generation;
        requests
            .into_iter()
            .map(|request| Effect::Fetch {
                generation,
                target: target.clone(),
                request,
            })
            .collect()
    }

    pub(super) fn on_response(&mut self, response: Response) -> Vec<Effect> {
        let tick = self.tick;
        match response {
            Response::Server(result) => {
                let result = self.outcome(result);
                self.dashboard.server.finish(result, tick, SERVER_EVERY);
            }
            Response::Host(result) => {
                let result = self.outcome(result);
                self.dashboard.host.finish(result, tick, HOST_EVERY);
                let count = self.dashboard.containers().len();
                self.dashboard.container = self.dashboard.container.min(count.saturating_sub(1));
            }
            Response::Health(health) => {
                self.dashboard.health.finish(Ok(health), tick, HEALTH_EVERY)
            }
            Response::Releases(result) => {
                let result = self.outcome(result);
                self.dashboard.releases.finish(result, tick, SLOW_EVERY);
            }
            Response::Deployments(result) => {
                let result = self.outcome(result);
                self.dashboard.deployments.finish(result, tick, SLOW_EVERY);
            }
            Response::S3Backup(result) => {
                let result = self.outcome(result);
                self.dashboard.s3_backup.finish(result, tick, SLOW_EVERY);
            }
            Response::BackupJobs(result) => {
                let result = self.outcome(result);
                self.dashboard.backup_jobs.finish(result, tick, SLOW_EVERY);
            }
            Response::Logs { container, result } => {
                let result = self.outcome(result);
                if let View::Logs(logs) = &mut self.view
                    && logs.container == container
                {
                    logs.finish(result, tick);
                }
            }
            Response::DeployStarted { release, result } => {
                return self.on_deploy_started(release, result);
            }
            Response::CommandRun { command_id, result } => {
                let result = self.outcome(result);
                let Some(run) = self
                    .dashboard
                    .deploy_run
                    .as_mut()
                    .filter(|run| run.command_id.as_deref() == Some(command_id.as_str()))
                else {
                    return vec![];
                };
                run.loading = false;
                run.next_due = tick + DEPLOY_EVERY;
                match result {
                    Ok(state) => {
                        run.status = state.status.clone();
                        run.output = state.output;
                        run.finished = state.finished;
                        run.error = None;
                        if state.finished {
                            let release = run.release.clone();
                            if state.status == "Success" {
                                self.notify(
                                    NoticeKind::Info,
                                    format!("Release {release} is deployed"),
                                );
                            } else {
                                self.notify(
                                    NoticeKind::Error,
                                    format!("Deployment of {release} ended with {}", state.status),
                                );
                            }
                            self.dashboard.host.refresh_soon();
                            self.dashboard.deployments.refresh_soon();
                        }
                    }
                    Err(error) => run.error = Some(error),
                }
            }
        }
        vec![]
    }

    fn on_deploy_started(
        &mut self,
        release: String,
        result: Result<String, awsdeck_core::backend::BackendError>,
    ) -> Vec<Effect> {
        let result = self.outcome(result);
        let (Some(session), Some(run)) = (&self.session, &mut self.dashboard.deploy_run) else {
            return vec![];
        };
        let instance_id = self
            .dashboard
            .server
            .value
            .as_ref()
            .map_or("?", |s| s.instance_id.as_str());
        let account = match &session.status {
            super::Status::Connected(identity) => Some(identity.account.as_str()),
            _ => None,
        };
        let entry = audit::Entry::now(
            &session.profile,
            account,
            &session.region,
            "redeploy",
            &format!("{instance_id} release {release}"),
        );
        match result {
            Ok(command_id) => {
                run.command_id = Some(command_id.clone());
                run.status = "Pending".into();
                self.dashboard.deployments.refresh_soon();
                vec![Effect::Record(
                    entry.succeeded_with(&format!("SSM command {command_id}")),
                )]
            }
            Err(error) => {
                run.finished = true;
                run.status = "not started".into();
                run.error = Some(error.clone());
                let effects = vec![Effect::Record(entry.failed(&error))];
                self.notify(
                    NoticeKind::Error,
                    format!("Deployment not started: {error}"),
                );
                effects
            }
        }
    }

    pub(super) fn on_dashboard_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if let KeyCode::Char('q') = key.code {
            self.should_quit = true;
            return vec![];
        }
        if let Some(effects) = self.on_global_key(key) {
            return effects;
        }
        if !self.shows_dashboard() {
            return vec![];
        }
        let dashboard = &mut self.dashboard;
        match key.code {
            KeyCode::Tab => dashboard.focus = dashboard.focus.step(1),
            KeyCode::BackTab => dashboard.focus = dashboard.focus.step(-1),
            KeyCode::Char('j') | KeyCode::Down if dashboard.focus == Tile::Containers => {
                let last = dashboard.containers().len().saturating_sub(1);
                dashboard.container = (dashboard.container + 1).min(last);
            }
            KeyCode::Char('k') | KeyCode::Up if dashboard.focus == Tile::Containers => {
                dashboard.container = dashboard.container.saturating_sub(1);
            }
            KeyCode::Enter => return self.open_focused(),
            KeyCode::Char('s') => {
                let container = (self.dashboard.focus == Tile::Containers)
                    .then(|| self.dashboard.selected_container().map(|c| c.name.clone()))
                    .flatten();
                return self.open_shell(container.as_deref());
            }
            KeyCode::Char('d') => return self.open_deploy(),
            _ => {}
        }
        vec![]
    }

    fn open_focused(&mut self) -> Vec<Effect> {
        match self.dashboard.focus {
            Tile::Containers => {
                if let Some(container) = self.dashboard.selected_container() {
                    self.view = View::Logs(LogsView::new(
                        container.name.clone(),
                        container.label().to_owned(),
                    ));
                    return self.poll();
                }
                vec![]
            }
            Tile::Deployment => self.open_deploy(),
            _ => vec![],
        }
    }

    pub(super) fn on_dashboard_mouse(&mut self, mouse: MouseEvent) -> Vec<Effect> {
        let position = Position::new(mouse.column, mouse.row);
        let MouseEventKind::Down(MouseButton::Left) = mouse.kind else {
            return vec![];
        };
        let Some(tile) = self
            .areas
            .tiles
            .iter()
            .find(|(_, area)| area.contains(position))
            .map(|(tile, _)| *tile)
        else {
            return vec![];
        };
        self.dashboard.focus = tile;
        if tile == Tile::Containers && self.areas.rows.contains(position) {
            let row = usize::from(position.y - self.areas.rows.y);
            if row < self.dashboard.containers().len() {
                if row == self.dashboard.container {
                    return self.open_focused();
                }
                self.dashboard.container = row;
            }
        }
        vec![]
    }
}
