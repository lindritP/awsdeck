//! The state of the app and how it changes: `update` takes a message (a key, a mouse click, a result from AWS) and
//! returns the effects for the runtime to carry out. Nothing in here waits for AWS or draws.
//!
//! The screen is a stack of views: the list of services at the bottom, then lists, details or logs on top. Esc goes
//! back down.

mod actions;
mod command;
mod compare;
mod confirm;
mod logs;
mod views;

use cloudeck_core::{
    audit,
    backend::{BackendError, Identity},
    config::Config,
    model::{LogLine, LogSource, Outcome, Shell, Target},
    profiles::Profile,
    regions,
    resource::{Details, Item, Kind, Page, Scope},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use jiff::{Timestamp, tz::TimeZone};
use ratatui::layout::{Position, Rect};

pub use self::{
    actions::{ActionMenu, Form, Pending},
    command::CommandLine,
    compare::{CompareView, Marked, Row as CompareRow, rows as compare_rows},
    confirm::Confirm,
    logs::LogsView,
    views::{DetailsView, ListView, ServiceRow, ServicesView, SidebarLine, View},
};
use crate::{
    picker::{Outcome as PickerOutcome, Picker, PickerItem},
    theme::{self, Theme},
};

const FALLBACK_REGION: &str = "us-east-1";
/// How long a notice stays in the footer, in ticks of the runtime.
const NOTICE_TICKS: u16 = 50;
/// Ticks of the runtime per second.
pub const TICKS_PER_SECOND: u64 = 10;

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
        view: u64,
        response: Box<Response>,
    },
    /// A shell or another program that had the terminal has ended.
    Finished {
        result: Result<(), String>,
    },
    /// Something the runtime could not do, e.g. write the action log.
    Failed(String),
}

/// What a view asks of the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// A page of a list; without a token the first one.
    List {
        kind: Kind,
        scope: Scope,
        token: Option<String>,
        /// Asks AWS even if the list is kept on disk (Cost Explorer).
        fresh: bool,
    },
    Describe {
        kind: Kind,
        scope: Scope,
        item: Item,
    },
    Raw {
        kind: Kind,
        scope: Scope,
        item: Item,
    },
    Act(Box<Pending>),
    Logs {
        source: LogSource,
        since: Option<Timestamp>,
        /// Where the first read of CloudWatch starts.
        start: Timestamp,
        /// A CloudWatch filter pattern.
        pattern: Option<String>,
    },
}

/// The backend's answer to a [`Request`].
#[derive(Debug)]
pub enum Response {
    List {
        kind: Kind,
        /// Whether this page continues the list or replaces it.
        continued: bool,
        result: Result<Page, BackendError>,
    },
    /// The details of the item with this ID.
    Describe {
        id: String,
        result: Result<Details, BackendError>,
    },
    Raw(Result<String, BackendError>),
    Act {
        pending: Box<Pending>,
        result: Result<Outcome, BackendError>,
    },
    Logs(Result<Vec<LogLine>, BackendError>),
    /// Events of a Live Tail session, as they come.
    Tail(Result<Vec<LogLine>, BackendError>),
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
        /// The view that asked; its answer goes there.
        view: u64,
        target: Target,
        request: Box<Request>,
    },
    /// A shell on an instance or in a container.
    Shell {
        target: Target,
        shell: Shell,
    },
    /// Starts a Live Tail session; its events come as [`Response::Tail`].
    Tail {
        generation: u64,
        view: u64,
        target: Target,
        group: String,
    },
    /// Ends the Live Tail session of a view: it is billed by the minute.
    StopTail {
        view: u64,
    },
    /// Into the clipboard.
    Copy(String),
    /// Into the action log.
    Record(audit::Entry),
}

/// Everything the app starts with, gathered by `main` from the command line, the settings and the environment.
#[derive(Debug, Default)]
pub struct Options {
    pub profiles: Vec<Profile>,
    pub config: Config,
    pub profile_arg: Option<String>,
    pub region_arg: Option<String>,
    /// `AWS_PROFILE`
    pub env_profile: Option<String>,
    /// `AWS_REGION` or `AWS_DEFAULT_REGION`
    pub env_region: Option<String>,
    /// A command to start with instead of the service list, e.g. `ec2`.
    pub start: Option<String>,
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
    /// All keys; the number is how far it is scrolled.
    Help(u16),
    /// Asks to log in after the check found an expired SSO session.
    Login,
    Command(CommandLine),
    Actions(ActionMenu),
    Form(Form),
    Confirm(Confirm),
    /// What an action returned, e.g. the response of a Lambda function.
    Output(Output),
}

#[derive(Debug)]
pub struct Output {
    pub title: String,
    pub text: String,
    pub scroll: u16,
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
    /// The list of an overlay (a picker, the action menu).
    pub list: Rect,
    /// The rows of the table in the view.
    pub rows: Rect,
    /// The rows of the side bar.
    pub sidebar: Rect,
    /// The header cells of the table, by column.
    pub columns: Vec<(usize, Rect)>,
    /// The parts of the breadcrumbs, by depth in the stack.
    pub crumbs: Vec<(usize, Rect)>,
}

#[derive(Debug)]
pub struct App {
    pub theme: Theme,
    pub read_only: bool,
    pub demo: bool,
    pub config: Config,
    pub profiles: Vec<Profile>,
    pub session: Option<Session>,
    /// Never empty: the service list is at the bottom.
    pub views: Vec<View>,
    pub overlay: Option<Overlay>,
    /// Marked with `space`, to compare with another one.
    pub marked: Option<Marked>,
    pub notice: Option<Notice>,
    /// The start page's side bar beside the other views too; `b` switches it.
    pub sidebar: bool,
    /// The welcome screen with the logo, at the start until `enter`.
    welcome: bool,
    pub should_quit: bool,
    pub areas: Areas,
    pub now: Timestamp,
    pub time_zone: TimeZone,
    tick: u64,
    region_arg: Option<String>,
    env_region: Option<String>,
    generation: u64,
    next_view: u64,
}

impl App {
    pub fn new(options: Options) -> Self {
        let profile = options
            .profile_arg
            .clone()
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
            sidebar: true,
            welcome: true,
            config: options.config,
            profiles: options.profiles,
            session: None,
            views: Vec::new(),
            overlay: None,
            marked: None,
            notice: None,
            should_quit: false,
            areas: Areas::default(),
            now: options.now,
            time_zone: options.time_zone.unwrap_or(TimeZone::UTC),
            tick: 0,
            region_arg: options.region_arg,
            env_region: options.env_region,
            generation: 0,
            next_view: 0,
        };
        app.views.push(View::Services(ServicesView::new(0)));
        if let Some(start) = &options.start
            && let Err(error) = app.run_command(start)
        {
            app.notify(NoticeKind::Error, error);
        }
        match profile {
            Some(profile) => {
                let region = app
                    .region_arg
                    .clone()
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

    /// Whether the welcome screen shows: at the start, while connecting or connected, until `enter`.
    pub fn welcome(&self) -> bool {
        self.welcome
            && self.views.len() == 1
            && matches!(
                self.session.as_ref().map(|s| &s.status),
                Some(Status::Checking | Status::LoggingIn | Status::Connected(_))
            )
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

    pub fn view(&self) -> &View {
        self.views.last().expect("the service list is always there")
    }

    fn view_mut(&mut self) -> &mut View {
        self.views
            .last_mut()
            .expect("the service list is always there")
    }

    fn view_by_id(&mut self, id: u64) -> Option<&mut View> {
        self.views.iter_mut().find(|view| view.id() == id)
    }

    fn new_view_id(&mut self) -> u64 {
        self.next_view += 1;
        self.next_view
    }

    fn push(&mut self, view: View) -> Vec<Effect> {
        // a list opened another way (`:`, or the one to start with) ends the welcome too
        self.welcome = false;
        self.views.push(view);
        self.poll()
    }

    /// Removes the views above the first `len`; the service list stays. Live Tail sessions among them end.
    fn truncate_views(&mut self, len: usize) -> Vec<Effect> {
        let mut effects = Vec::new();
        while self.views.len() > len.max(1) {
            if let Some(View::Logs(logs)) = self.views.pop()
                && logs.live
            {
                effects.push(Effect::StopTail { view: logs.id });
            }
        }
        effects
    }

    /// Back to the previous view.
    fn pop(&mut self) -> Vec<Effect> {
        let len = self.views.len().saturating_sub(1);
        self.truncate_views(len)
    }

    /// Only a new service list: another account or region.
    fn reset_views(&mut self) -> Vec<Effect> {
        let effects = self.truncate_views(1);
        let id = self.new_view_id();
        self.views[0] = View::Services(ServicesView::new(id));
        // it belongs to another account or region
        self.marked = None;
        effects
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
                view,
                response,
            } if generation == self.generation => self.on_response(view, *response),
            // a Live Tail of another profile or region: nobody needs it
            Msg::Fetched { view, response, .. } if matches!(*response, Response::Tail(_)) => {
                vec![Effect::StopTail { view }]
            }
            Msg::Fetched { .. } => vec![],
            Msg::Finished { result } => {
                if let Err(error) = result {
                    self.notify(NoticeKind::Error, error);
                }
                vec![]
            }
            Msg::Failed(error) => {
                self.notify(NoticeKind::Error, error);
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

    /// Keys that work in every view; `None` if the key is not one of them.
    fn on_global_key(&mut self, key: KeyEvent) -> Option<Vec<Effect>> {
        match key.code {
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help(0)),
            KeyCode::Char(':') => self.overlay = Some(Overlay::Command(CommandLine::default())),
            KeyCode::Char('P') => self.overlay = Some(Overlay::Profiles(self.profile_picker())),
            KeyCode::Char('R') => self.overlay = Some(Overlay::Regions(self.region_picker())),
            KeyCode::Char('L') => {
                let profile = self.session.as_ref()?.profile.clone();
                return Some(self.login(profile));
            }
            KeyCode::Char('T') => {
                self.theme = theme::next(&self.theme);
                self.notify(NoticeKind::Info, format!("Theme: {}", self.theme.name));
            }
            KeyCode::Char('b') => {
                self.sidebar = !self.sidebar;
                let text = if self.sidebar {
                    "Side bar shown beside every view"
                } else {
                    "Side bar only on the start page"
                };
                self.notify(NoticeKind::Info, text.into());
                return Some(self.poll());
            }
            _ => return None,
        }
        Some(vec![])
    }

    /// The overlay has been taken out of `self.overlay`; put it back unless the key closes it.
    fn on_overlay_key(&mut self, overlay: Overlay, key: KeyEvent) -> Vec<Effect> {
        match overlay {
            Overlay::Help(scroll) => {
                // scrolling keeps it open, any other key closes it
                let scroll = match key.code {
                    KeyCode::Char('j') | KeyCode::Down => scroll.saturating_add(1),
                    KeyCode::Char('k') | KeyCode::Up => scroll.saturating_sub(1),
                    KeyCode::PageDown | KeyCode::Char(' ') => scroll.saturating_add(10),
                    KeyCode::PageUp => scroll.saturating_sub(10),
                    _ => return vec![],
                };
                self.overlay = Some(Overlay::Help(scroll));
                vec![]
            }
            Overlay::Login => match key.code {
                KeyCode::Enter | KeyCode::Char('l' | 'L') => match self.session.as_ref() {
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
            Overlay::Command(command) => self.on_command_key(command, key),
            Overlay::Output(mut output) => {
                match key.code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => return vec![],
                    KeyCode::Char('j') | KeyCode::Down => {
                        output.scroll = output.scroll.saturating_add(1)
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        output.scroll = output.scroll.saturating_sub(1)
                    }
                    KeyCode::PageDown => output.scroll = output.scroll.saturating_add(20),
                    KeyCode::PageUp => output.scroll = output.scroll.saturating_sub(20),
                    KeyCode::Char('y') => {
                        let text = output.text.clone();
                        self.overlay = Some(Overlay::Output(output));
                        self.notify(NoticeKind::Info, "Copied".into());
                        return vec![Effect::Copy(text)];
                    }
                    _ => {}
                }
                self.overlay = Some(Overlay::Output(output));
                vec![]
            }
            Overlay::Actions(menu) => self.on_menu_key(menu, key),
            Overlay::Form(form) => self.on_form_key(form, key),
            Overlay::Confirm(mut confirm) => match confirm.on_key(key) {
                confirm::Outcome::Accepted => self.run(confirm.pending),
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

    fn on_picker_outcome(&mut self, overlay: Overlay, outcome: PickerOutcome) -> Vec<Effect> {
        match (overlay, outcome) {
            (Overlay::Profiles(_), PickerOutcome::Chosen(profile)) => self.switch_profile(profile),
            (Overlay::Regions(_), PickerOutcome::Chosen(region)) => self.switch_region(region),
            (_, PickerOutcome::Closed) => vec![],
            (Overlay::Profiles(picker), PickerOutcome::Unhandled('l')) => {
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
            Some(Overlay::Actions(menu)) => self.on_menu_mouse(menu, mouse),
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
            None => {
                if click
                    && let Some(depth) = self
                        .areas
                        .crumbs
                        .iter()
                        .find(|(_, area)| area.contains(position))
                        .map(|(depth, _)| *depth)
                {
                    let mut effects = self.truncate_views(depth + 1);
                    effects.extend(self.poll());
                    return effects;
                }
                self.on_view_mouse(mouse)
            }
        }
    }

    fn on_picker_mouse(&self, picker: &mut Picker, mouse: MouseEvent) -> PickerOutcome {
        let position = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollUp => picker.move_by(-1),
            MouseEventKind::ScrollDown => picker.move_by(1),
            MouseEventKind::Down(MouseButton::Left) if self.areas.list.contains(position) => {
                return picker.click(usize::from(position.y - self.areas.list.y));
            }
            MouseEventKind::Down(MouseButton::Left) if !self.areas.overlay.contains(position) => {
                return PickerOutcome::Closed;
            }
            _ => {}
        }
        PickerOutcome::None
    }

    fn switch_profile(&mut self, profile: String) -> Vec<Effect> {
        let current_region = self.session.as_ref().map(|s| s.region.clone());
        let region = self.region_for(&profile, current_region);
        self.session = Some(Session {
            profile,
            region,
            status: Status::Checking,
        });
        let mut effects = self.reset_lists();
        effects.extend(self.check());
        effects
    }

    fn switch_region(&mut self, region: String) -> Vec<Effect> {
        match &mut self.session {
            Some(session) => {
                session.region = region;
                let mut effects = self.reset_lists();
                effects.extend(self.check());
                effects
            }
            None => vec![],
        }
    }

    /// Another account or region: the open lists show something else now. Keeps the last list of the whole region on
    /// the path (e.g. the instances, not the security groups of one of them), emptied.
    fn reset_lists(&mut self) -> Vec<Effect> {
        let top = self.views.iter().rev().find_map(|view| match view {
            View::List(list) if list.scope == Scope::Region => Some(list.kind),
            _ => None,
        });
        let effects = self.reset_views();
        if let Some(kind) = top {
            let id = self.new_view_id();
            self.views
                .push(View::List(ListView::new(id, kind, Scope::Region, None)));
        }
        effects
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
        for view in &mut self.views {
            view.reschedule();
        }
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
