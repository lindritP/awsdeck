//! The state of the app and how it changes: `update` takes a message (a key, a mouse click, a result from AWS) and
//! returns the effects for the runtime to carry out. Nothing in here waits for AWS or draws.

mod confirm;
mod dashboard;
mod deploy;
mod logs;

use awsdeck_core::{
    audit,
    backend::{BackendError, Identity},
    config::Config,
    host,
    model::{
        BackupJob, CommandRun, Deployment, Health, Host, LogLine, Release, Server, StoredObject,
        Target,
    },
    profiles::Profile,
    project::{Deploy, InstanceSelector, Project},
    regions,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use jiff::{Timestamp, tz::TimeZone};
use ratatui::layout::{Position, Rect};

pub use self::{
    confirm::{Confirm, Pending},
    dashboard::{Dashboard, Section, Tile},
    deploy::{DeployRun, DeployView},
    logs::LogsView,
};
use crate::{
    picker::{Outcome, Picker, PickerItem},
    theme::{self, Theme},
};

const FALLBACK_REGION: &str = "us-east-1";
/// How long a notice stays in the footer, in ticks of the runtime.
const NOTICE_TICKS: u16 = 50;

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Tick {
        now: Timestamp,
    },
    Identity {
        generation: u64,
        result: Result<Identity, BackendError>,
    },
    LoginFinished {
        profile: String,
        result: Result<(), String>,
    },
    Fetched {
        generation: u64,
        response: Response,
    },
    ShellFinished {
        result: Result<(), String>,
    },
    ActionLogFailed(String),
}

/// What the dashboard asks of the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Server {
        selector: InstanceSelector,
    },
    Host {
        instance_id: String,
        compose_project: Option<String>,
    },
    Health {
        url: String,
        expect: Option<String>,
    },
    Releases {
        deploy: Deploy,
    },
    Deployments {
        deploy: Deploy,
    },
    S3Backup {
        bucket: String,
        prefix: String,
    },
    BackupJobs {
        vault: String,
    },
    Logs {
        instance_id: String,
        container: String,
        since: Option<Timestamp>,
    },
    StartDeploy {
        instance_id: String,
        deploy: Deploy,
        release: String,
    },
    CommandRun {
        instance_id: String,
        command_id: String,
    },
}

/// The backend's answer to a [`Request`].
#[derive(Debug)]
pub enum Response {
    Server(Result<Server, BackendError>),
    Host(Result<Host, BackendError>),
    Health(Health),
    Releases(Result<Vec<Release>, BackendError>),
    Deployments(Result<Vec<Deployment>, BackendError>),
    S3Backup(Result<Option<StoredObject>, BackendError>),
    BackupJobs(Result<Vec<BackupJob>, BackendError>),
    Logs {
        container: String,
        result: Result<Vec<LogLine>, BackendError>,
    },
    DeployStarted {
        release: String,
        result: Result<String, BackendError>,
    },
    CommandRun {
        command_id: String,
        result: Result<CommandRun, BackendError>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    CheckIdentity {
        /// Results of earlier checks (of another profile or region) are ignored.
        generation: u64,
        profile: String,
        region: String,
    },
    Login {
        profile: String,
    },
    Fetch {
        generation: u64,
        target: Target,
        request: Request,
    },
    /// A shell on the server, running `command` if given.
    Shell {
        target: Target,
        instance_id: String,
        command: Option<String>,
    },
    /// Write to the action log.
    Record(audit::Entry),
}

/// Everything the app starts with, gathered by `main` from the command line, the settings and the environment.
#[derive(Debug, Default)]
pub struct Options {
    pub profiles: Vec<Profile>,
    pub config: Config,
    pub project: Option<Project>,
    pub profile_arg: Option<String>,
    pub region_arg: Option<String>,
    /// `AWS_PROFILE`
    pub env_profile: Option<String>,
    /// `AWS_REGION` or `AWS_DEFAULT_REGION`
    pub env_region: Option<String>,
    pub read_only: bool,
    pub demo: bool,
    pub theme: Option<Theme>,
    pub now: Timestamp,
    /// For times on screen; UTC if unset.
    pub time_zone: Option<TimeZone>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Checking,
    Connected(Identity),
    LoginRequired,
    LoggingIn,
    Failed(String),
}

#[derive(Debug)]
pub struct Session {
    pub profile: String,
    pub region: String,
    pub status: Status,
}

#[derive(Debug)]
pub enum Overlay {
    Profiles(Picker),
    Regions(Picker),
    Help,
    /// Asks to log in after the check found an expired SSO session.
    Login,
    Confirm(Confirm),
}

#[derive(Debug)]
pub enum View {
    Dashboard,
    Logs(LogsView),
    Deploy(DeployView),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Error,
}

#[derive(Debug)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
    ticks_left: u16,
}

/// Where the last frame drew the clickable parts, for the mouse.
#[derive(Debug, Default)]
pub struct Areas {
    pub profile: Rect,
    pub region: Rect,
    pub overlay: Rect,
    pub list: Rect,
    pub tiles: Vec<(Tile, Rect)>,
    /// The rows of the container table or the release list.
    pub rows: Rect,
}

#[derive(Debug)]
pub struct App {
    pub theme: Theme,
    pub read_only: bool,
    pub demo: bool,
    pub config: Config,
    pub profiles: Vec<Profile>,
    pub project: Option<Project>,
    pub session: Option<Session>,
    pub dashboard: Dashboard,
    pub view: View,
    pub overlay: Option<Overlay>,
    pub notice: Option<Notice>,
    pub should_quit: bool,
    pub areas: Areas,
    pub now: Timestamp,
    pub time_zone: TimeZone,
    tick: u64,
    region_arg: Option<String>,
    env_region: Option<String>,
    generation: u64,
}

impl App {
    pub fn new(options: Options) -> Self {
        let project_profile = options
            .project
            .as_ref()
            .and_then(|p| p.project.profile.clone());
        let profile = options
            .profile_arg
            .clone()
            .or(project_profile)
            .or_else(|| options.config.default_profile.clone())
            .or_else(|| options.env_profile.clone())
            .or_else(|| {
                let default = options.profiles.iter().find(|p| p.name == "default");
                let only = (options.profiles.len() == 1).then(|| &options.profiles[0]);
                default.or(only).map(|p| p.name.clone())
            });
        let mut app = Self {
            theme: options.theme.unwrap_or(theme::TERMINAL),
            read_only: options.read_only,
            demo: options.demo,
            config: options.config,
            profiles: options.profiles,
            project: options.project,
            session: None,
            dashboard: Dashboard::default(),
            view: View::Dashboard,
            overlay: None,
            notice: None,
            should_quit: false,
            areas: Areas::default(),
            now: options.now,
            time_zone: options.time_zone.unwrap_or(TimeZone::UTC),
            tick: 0,
            region_arg: options.region_arg,
            env_region: options.env_region,
            generation: 0,
        };
        match profile {
            Some(profile) => {
                let project_region = app.project.as_ref().and_then(|p| p.project.region.clone());
                let region = app
                    .region_arg
                    .clone()
                    .or(project_region)
                    .unwrap_or_else(|| app.region_for(&profile, None));
                app.session = Some(Session {
                    profile,
                    region,
                    status: Status::Checking,
                });
            }
            None if !app.profiles.is_empty() => {
                app.overlay = Some(Overlay::Profiles(app.profile_picker()))
            }
            None => {}
        }
        app
    }

    /// The effects to run before the first message.
    pub fn start(&mut self) -> Vec<Effect> {
        self.check()
    }

    pub fn is_protected(&self, profile: &str) -> bool {
        self.config.is_protected(profile)
    }

    pub fn profile(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    pub fn spinner(&self) -> usize {
        self.tick as usize
    }

    pub fn identity(&self) -> Option<&Identity> {
        match &self.session.as_ref()?.status {
            Status::Connected(identity) => Some(identity),
            _ => None,
        }
    }

    /// Where requests go, once the credentials work.
    pub fn connected_target(&self) -> Option<Target> {
        let session = self.session.as_ref()?;
        matches!(session.status, Status::Connected(_)).then(|| Target {
            profile: session.profile.clone(),
            region: session.region.clone(),
        })
    }

    /// Whether the dashboard has something to show: with a project, once connected or once data arrived.
    pub fn shows_dashboard(&self) -> bool {
        self.project.is_some()
            && (self.identity().is_some() || self.dashboard.server.value.is_some())
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Tick { now } => {
                self.tick += 1;
                self.now = now;
                if let Some(notice) = &mut self.notice {
                    notice.ticks_left = notice.ticks_left.saturating_sub(1);
                    if notice.ticks_left == 0 {
                        self.notice = None;
                    }
                }
                self.poll()
            }
            Msg::Key(key)
                if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') =>
            {
                self.should_quit = true;
                vec![]
            }
            Msg::Key(key) => match self.overlay.take() {
                Some(overlay) => self.on_overlay_key(overlay, key),
                None => self.on_view_key(key),
            },
            Msg::Mouse(mouse) => self.on_mouse(mouse),
            Msg::Identity { generation, result } => self.on_identity(generation, result),
            Msg::LoginFinished { profile, result } => {
                let current = self.session.as_ref().is_some_and(|s| s.profile == profile);
                match result {
                    Ok(()) => {
                        self.notify(NoticeKind::Info, format!("Logged in: {profile}"));
                        if current {
                            return self.check();
                        }
                    }
                    Err(error) => {
                        self.notify(NoticeKind::Error, format!("Login failed: {error}"));
                        if let (true, Some(session)) = (current, &mut self.session) {
                            session.status = Status::LoginRequired;
                        }
                    }
                }
                vec![]
            }
            Msg::Fetched {
                generation,
                response,
            } if generation == self.generation => self.on_response(response),
            Msg::Fetched { .. } => vec![],
            Msg::ShellFinished { result } => {
                if let Err(error) = result {
                    self.notify(NoticeKind::Error, error);
                }
                vec![]
            }
            Msg::ActionLogFailed(error) => {
                self.notify(
                    NoticeKind::Error,
                    format!("Cannot write the action log: {error}"),
                );
                vec![]
            }
        }
    }

    fn on_identity(
        &mut self,
        generation: u64,
        result: Result<Identity, BackendError>,
    ) -> Vec<Effect> {
        if generation != self.generation {
            return vec![];
        }
        let Some(session) = &mut self.session else {
            return vec![];
        };
        match result {
            Ok(identity) => {
                session.status = Status::Connected(identity);
                self.dashboard.reschedule();
                return self.poll();
            }
            Err(BackendError::LoginRequired) => {
                session.status = Status::LoginRequired;
                if self.overlay.is_none() {
                    self.overlay = Some(Overlay::Login);
                }
            }
            Err(error) => session.status = Status::Failed(error.to_string()),
        }
        vec![]
    }

    /// Keys that work everywhere; `None` if the key is not one of them.
    fn on_global_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        match key.code {
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Char('P') => self.overlay = Some(Overlay::Profiles(self.profile_picker())),
            KeyCode::Char('R') => self.overlay = Some(Overlay::Regions(self.region_picker())),
            KeyCode::Char('r') => return Some(self.check()),
            KeyCode::Char('l') => {
                let profile = self.session.as_ref()?.profile.clone();
                return Some(self.login(profile));
            }
            KeyCode::Char('T') => {
                self.theme = theme::next(&self.theme);
                self.notify(NoticeKind::Info, format!("Theme: {}", self.theme.name));
            }
            _ => return None,
        }
        Some(vec![])
    }

    fn on_view_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match std::mem::replace(&mut self.view, View::Dashboard) {
            View::Dashboard => self.on_dashboard_key(key),
            View::Logs(logs) => self.on_logs_key(logs, key),
            View::Deploy(deploy) => self.on_deploy_key(deploy, key),
        }
    }

    /// The overlay has been taken out of `self.overlay`; put it back unless the key closes it.
    fn on_overlay_key(&mut self, overlay: Overlay, key: KeyEvent) -> Vec<Effect> {
        match overlay {
            Overlay::Help => vec![],
            Overlay::Login => match key.code {
                KeyCode::Enter | KeyCode::Char('l') => match self.session.as_ref() {
                    Some(session) => self.login(session.profile.clone()),
                    None => vec![],
                },
                KeyCode::Char('P') => {
                    self.overlay = Some(Overlay::Profiles(self.profile_picker()));
                    vec![]
                }
                KeyCode::Esc | KeyCode::Char('q') => vec![],
                _ => {
                    self.overlay = Some(Overlay::Login);
                    vec![]
                }
            },
            Overlay::Confirm(mut confirm) => match confirm.on_key(key) {
                confirm::Outcome::Accepted => self.accept(confirm.action),
                confirm::Outcome::Cancelled => vec![],
                confirm::Outcome::Open => {
                    self.overlay = Some(Overlay::Confirm(confirm));
                    vec![]
                }
            },
            Overlay::Profiles(mut picker) => {
                let outcome = picker.on_key(key);
                self.on_picker_outcome(Overlay::Profiles(picker), outcome)
            }
            Overlay::Regions(mut picker) => {
                let outcome = picker.on_key(key);
                self.on_picker_outcome(Overlay::Regions(picker), outcome)
            }
        }
    }

    fn accept(&mut self, action: Pending) -> Vec<Effect> {
        match action {
            Pending::Deploy { release } => self.redeploy(release),
        }
    }

    fn on_picker_outcome(&mut self, overlay: Overlay, outcome: Outcome) -> Vec<Effect> {
        match (overlay, outcome) {
            (Overlay::Profiles(_), Outcome::Chosen(profile)) => self.switch_profile(profile),
            (Overlay::Regions(_), Outcome::Chosen(region)) => self.switch_region(region),
            (_, Outcome::Closed) => vec![],
            (Overlay::Profiles(picker), Outcome::Unhandled('l')) => {
                let profile = picker.selected().map(|item| item.value.clone());
                self.overlay = Some(Overlay::Profiles(picker));
                profile
                    .map(|profile| self.login(profile))
                    .unwrap_or_default()
            }
            (overlay, _) => {
                self.overlay = Some(overlay);
                vec![]
            }
        }
    }

    fn on_mouse(&mut self, mouse: MouseEvent) -> Vec<Effect> {
        let position = Position::new(mouse.column, mouse.row);
        let click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        match self.overlay.take() {
            Some(Overlay::Profiles(mut picker)) => {
                let outcome = self.on_picker_mouse(&mut picker, mouse);
                self.on_picker_outcome(Overlay::Profiles(picker), outcome)
            }
            Some(Overlay::Regions(mut picker)) => {
                let outcome = self.on_picker_mouse(&mut picker, mouse);
                self.on_picker_outcome(Overlay::Regions(picker), outcome)
            }
            Some(overlay) => {
                if !(click && !self.areas.overlay.contains(position)) {
                    self.overlay = Some(overlay);
                }
                vec![]
            }
            None if click && self.areas.profile.contains(position) => {
                self.overlay = Some(Overlay::Profiles(self.profile_picker()));
                vec![]
            }
            None if click && self.areas.region.contains(position) && self.session.is_some() => {
                self.overlay = Some(Overlay::Regions(self.region_picker()));
                vec![]
            }
            None => match std::mem::replace(&mut self.view, View::Dashboard) {
                View::Dashboard => self.on_dashboard_mouse(mouse),
                View::Logs(mut logs) => {
                    match mouse.kind {
                        MouseEventKind::ScrollUp => logs.scroll_by(3),
                        MouseEventKind::ScrollDown => logs.scroll_by(-3),
                        _ => {}
                    }
                    self.view = View::Logs(logs);
                    vec![]
                }
                View::Deploy(deploy) => self.on_deploy_mouse(deploy, mouse),
            },
        }
    }

    fn on_picker_mouse(&self, picker: &mut Picker, mouse: MouseEvent) -> Outcome {
        let position = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => picker.move_by(-1),
            MouseEventKind::ScrollDown => picker.move_by(1),
            MouseEventKind::Down(MouseButton::Left) if self.areas.list.contains(position) => {
                return picker.click(usize::from(position.y - self.areas.list.y));
            }
            MouseEventKind::Down(MouseButton::Left) if !self.areas.overlay.contains(position) => {
                return Outcome::Closed;
            }
            _ => {}
        }
        Outcome::None
    }

    fn switch_profile(&mut self, profile: String) -> Vec<Effect> {
        let current_region = self.session.as_ref().map(|s| s.region.clone());
        let region = self.region_for(&profile, current_region);
        self.session = Some(Session {
            profile,
            region,
            status: Status::Checking,
        });
        self.reset_dashboard();
        self.check()
    }

    fn switch_region(&mut self, region: String) -> Vec<Effect> {
        match &mut self.session {
            Some(session) => {
                session.region = region;
                self.reset_dashboard();
                self.check()
            }
            None => vec![],
        }
    }

    /// Another account or region: nothing of the old dashboard is true any more.
    fn reset_dashboard(&mut self) {
        let focus = self.dashboard.focus;
        self.dashboard = Dashboard {
            focus,
            ..Dashboard::default()
        };
        self.view = View::Dashboard;
    }

    /// The profile's own region, else the configured one, else the one in use (or the environment's).
    fn region_for(&self, profile: &str, current: Option<String>) -> String {
        self.profile(profile)
            .and_then(|p| p.region.clone())
            .or_else(|| self.config.default_region.clone())
            .or(current)
            .or_else(|| self.env_region.clone())
            .unwrap_or_else(|| FALLBACK_REGION.to_owned())
    }

    fn check(&mut self) -> Vec<Effect> {
        let Some(session) = &mut self.session else {
            return vec![];
        };
        self.generation += 1;
        session.status = Status::Checking;
        // answers to the old generation are ignored, so nothing is loading any more
        self.dashboard.reschedule();
        vec![Effect::CheckIdentity {
            generation: self.generation,
            profile: session.profile.clone(),
            region: session.region.clone(),
        }]
    }

    fn login(&mut self, profile: String) -> Vec<Effect> {
        if let Some(session) = self.session.as_mut().filter(|s| s.profile == profile) {
            session.status = Status::LoggingIn;
        }
        vec![Effect::Login { profile }]
    }

    /// Unpacks a backend result; an expired session asks for a login.
    fn outcome<T>(&mut self, result: Result<T, BackendError>) -> Result<T, String> {
        match result {
            Ok(value) => Ok(value),
            Err(BackendError::LoginRequired) => {
                if let Some(session) = &mut self.session {
                    session.status = Status::LoginRequired;
                }
                if self.overlay.is_none() {
                    self.overlay = Some(Overlay::Login);
                }
                Err(BackendError::LoginRequired.to_string())
            }
            Err(error) => Err(error.to_string()),
        }
    }

    /// A shell on the server, or in `container` on it.
    fn open_shell(&mut self, container: Option<&str>) -> Vec<Effect> {
        if self.read_only {
            self.notify(
                NoticeKind::Error,
                "Read-only mode: no shell on the server".into(),
            );
            return vec![];
        }
        let (Some(target), Some(server)) = (
            self.connected_target(),
            self.dashboard.server.value.as_ref(),
        ) else {
            self.notify(NoticeKind::Error, "The server is not known yet".into());
            return vec![];
        };
        let instance_id = server.instance_id.clone();
        let run_as = self
            .project
            .as_ref()
            .and_then(|p| p.server.as_ref()?.run_as.clone());
        let command = match (container, run_as) {
            (Some(name), _) if host::is_safe_name(name) => {
                Some(format!("sudo docker exec -it {name} sh"))
            }
            (Some(name), _) => {
                self.notify(
                    NoticeKind::Error,
                    format!("Unexpected container name {name:?}"),
                );
                return vec![];
            }
            (None, Some(user)) if host::is_safe_name(&user) => Some(format!("sudo -iu {user}")),
            (None, _) => None,
        };
        vec![Effect::Shell {
            target,
            instance_id,
            command,
        }]
    }

    fn notify(&mut self, kind: NoticeKind, text: String) {
        self.notice = Some(Notice {
            kind,
            text,
            ticks_left: NOTICE_TICKS,
        });
    }

    fn profile_picker(&self) -> Picker {
        let items = self
            .profiles
            .iter()
            .map(|profile| PickerItem {
                value: profile.name.clone(),
                label: profile.name.clone(),
                detail: match &profile.region {
                    Some(region) => format!("{} · {region}", profile.kind.label()),
                    None => profile.kind.label().to_owned(),
                },
                tag: self
                    .is_protected(&profile.name)
                    .then(|| "protected".to_owned()),
            })
            .collect();
        Picker::new(
            "Profiles",
            items,
            self.session.as_ref().map(|s| s.profile.as_str()),
        )
    }

    fn region_picker(&self) -> Picker {
        let items = regions::REGIONS
            .iter()
            .map(|(code, name)| PickerItem {
                value: (*code).to_owned(),
                label: (*code).to_owned(),
                detail: (*name).to_owned(),
                tag: None,
            })
            .collect();
        Picker::new(
            "Regions",
            items,
            self.session.as_ref().map(|s| s.region.as_str()),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests;
