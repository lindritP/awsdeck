//! The state of the app and how it changes: `update` takes a message (a key, a mouse click, a result from AWS) and
//! returns the effects for the runtime to carry out. Nothing in here waits for AWS or draws.

use awsdeck_core::{
    backend::{BackendError, Identity},
    config::Config,
    profiles::Profile,
    regions,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::{
    picker::{Outcome, Picker, PickerItem},
    theme::{self, Theme},
};

const FALLBACK_REGION: &str = "us-east-1";
/// How long a notice stays in the footer, in ticks of the runtime.
const NOTICE_TICKS: u16 = 40;

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Tick,
    Identity {
        generation: u64,
        result: Result<Identity, BackendError>,
    },
    LoginFinished {
        profile: String,
        result: Result<(), String>,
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
    pub read_only: bool,
    pub demo: bool,
    pub theme: Option<Theme>,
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
}

#[derive(Debug)]
pub struct App {
    pub theme: Theme,
    pub read_only: bool,
    pub demo: bool,
    pub config: Config,
    pub profiles: Vec<Profile>,
    pub session: Option<Session>,
    pub overlay: Option<Overlay>,
    pub notice: Option<Notice>,
    pub spinner: usize,
    pub should_quit: bool,
    pub areas: Areas,
    region_arg: Option<String>,
    env_region: Option<String>,
    generation: u64,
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
            config: options.config,
            profiles: options.profiles,
            session: None,
            overlay: None,
            notice: None,
            spinner: 0,
            should_quit: false,
            areas: Areas::default(),
            region_arg: options.region_arg,
            env_region: options.env_region,
            generation: 0,
        };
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

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Tick => {
                self.spinner = self.spinner.wrapping_add(1);
                if let Some(notice) = &mut self.notice {
                    notice.ticks_left = notice.ticks_left.saturating_sub(1);
                    if notice.ticks_left == 0 {
                        self.notice = None;
                    }
                }
                vec![]
            }
            Msg::Key(key)
                if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') =>
            {
                self.should_quit = true;
                vec![]
            }
            Msg::Key(key) => match self.overlay.take() {
                Some(overlay) => self.on_overlay_key(overlay, key),
                None => self.on_key(key),
            },
            Msg::Mouse(mouse) => self.on_mouse(mouse),
            Msg::Identity { generation, result } => {
                if generation != self.generation {
                    return vec![];
                }
                let Some(session) = &mut self.session else {
                    return vec![];
                };
                session.status = match result {
                    Ok(identity) => Status::Connected(identity),
                    Err(BackendError::LoginRequired) => {
                        if self.overlay.is_none() {
                            self.overlay = Some(Overlay::Login);
                        }
                        Status::LoginRequired
                    }
                    Err(error) => Status::Failed(error.to_string()),
                };
                vec![]
            }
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
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Char('P') => self.overlay = Some(Overlay::Profiles(self.profile_picker())),
            KeyCode::Char('R') => self.overlay = Some(Overlay::Regions(self.region_picker())),
            KeyCode::Char('r') => return self.check(),
            KeyCode::Char('l') => {
                if let Some(profile) = self.session.as_ref().map(|s| s.profile.clone()) {
                    return self.login(profile);
                }
            }
            KeyCode::Char('T') => {
                self.theme = theme::next(&self.theme);
                self.notify(NoticeKind::Info, format!("Theme: {}", self.theme.name));
            }
            _ => {}
        }
        vec![]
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
            None => vec![],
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
        self.check()
    }

    fn switch_region(&mut self, region: String) -> Vec<Effect> {
        match &mut self.session {
            Some(session) => {
                session.region = region;
                self.check()
            }
            None => vec![],
        }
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
mod tests {
    use awsdeck_core::profiles::ProfileKind;

    use super::*;

    fn profiles() -> Vec<Profile> {
        let profile = |name: &str, kind, region: Option<&str>| Profile {
            name: name.into(),
            kind,
            region: region.map(Into::into),
        };
        vec![
            profile("default", ProfileKind::Static, None),
            profile("prod", ProfileKind::Sso, Some("eu-central-1")),
            profile("staging", ProfileKind::Sso, Some("eu-west-1")),
        ]
    }

    fn app(options: Options) -> App {
        App::new(Options {
            profiles: profiles(),
            ..options
        })
    }

    fn key(app: &mut App, code: KeyCode) -> Vec<Effect> {
        app.update(Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    fn keys(app: &mut App, text: &str) -> Vec<Effect> {
        text.chars()
            .flat_map(|c| key(app, KeyCode::Char(c)))
            .collect()
    }

    fn check(generation: u64, profile: &str, region: &str) -> Effect {
        Effect::CheckIdentity {
            generation,
            profile: profile.into(),
            region: region.into(),
        }
    }

    fn identity() -> Identity {
        Identity {
            account: "111122223333".into(),
            arn: "arn:aws:sts::111122223333:assumed-role/Admin/me".into(),
        }
    }

    fn session(app: &App) -> &Session {
        app.session.as_ref().unwrap()
    }

    #[test]
    fn starts_with_the_profile_from_the_command_line_first() {
        let mut app = app(Options {
            profile_arg: Some("staging".into()),
            config: Config {
                default_profile: Some("prod".into()),
                ..Config::default()
            },
            env_profile: Some("default".into()),
            ..Options::default()
        });
        assert_eq!(app.start(), [check(1, "staging", "eu-west-1")]);
    }

    #[test]
    fn then_the_settings_then_aws_profile_then_default() {
        let from_config = app(Options {
            config: Config {
                default_profile: Some("prod".into()),
                ..Config::default()
            },
            env_profile: Some("staging".into()),
            ..Options::default()
        });
        assert_eq!(session(&from_config).profile, "prod");

        let from_env = app(Options {
            env_profile: Some("staging".into()),
            ..Options::default()
        });
        assert_eq!(session(&from_env).profile, "staging");

        assert_eq!(session(&app(Options::default())).profile, "default");
    }

    #[test]
    fn region_from_the_command_line_beats_the_profile() {
        let app = app(Options {
            profile_arg: Some("prod".into()),
            region_arg: Some("us-west-2".into()),
            ..Options::default()
        });
        assert_eq!(session(&app).region, "us-west-2");
    }

    #[test]
    fn profile_without_region_falls_back() {
        let app_with_env = app(Options {
            env_region: Some("ap-south-1".into()),
            ..Options::default()
        });
        assert_eq!(session(&app_with_env).region, "ap-south-1");
        assert_eq!(session(&app(Options::default())).region, FALLBACK_REGION);
    }

    #[test]
    fn without_a_usable_profile_the_picker_opens() {
        let app = App::new(Options {
            profiles: profiles()[1..].to_vec(),
            ..Options::default()
        });
        assert!(app.session.is_none());
        assert!(matches!(app.overlay, Some(Overlay::Profiles(_))));
    }

    #[test]
    fn shows_the_identity_of_the_latest_check_only() {
        let mut app = app(Options::default());
        app.start();
        key(&mut app, KeyCode::Char('r'));
        app.update(Msg::Identity {
            generation: 1,
            result: Err(BackendError::Other("stale".into())),
        });
        assert_eq!(session(&app).status, Status::Checking);
        app.update(Msg::Identity {
            generation: 2,
            result: Ok(identity()),
        });
        assert_eq!(session(&app).status, Status::Connected(identity()));
    }

    #[test]
    fn expired_sso_asks_to_log_in_and_checks_again_afterwards() {
        let mut app = app(Options {
            profile_arg: Some("prod".into()),
            ..Options::default()
        });
        app.start();
        app.update(Msg::Identity {
            generation: 1,
            result: Err(BackendError::LoginRequired),
        });
        assert!(matches!(app.overlay, Some(Overlay::Login)));

        let effects = key(&mut app, KeyCode::Enter);
        assert_eq!(
            effects,
            [Effect::Login {
                profile: "prod".into()
            }]
        );
        assert!(app.overlay.is_none());
        assert_eq!(session(&app).status, Status::LoggingIn);

        let effects = app.update(Msg::LoginFinished {
            profile: "prod".into(),
            result: Ok(()),
        });
        assert_eq!(effects, [check(2, "prod", "eu-central-1")]);
    }

    #[test]
    fn failed_login_leaves_the_session_waiting_for_a_login() {
        let mut app = app(Options::default());
        app.start();
        key(&mut app, KeyCode::Char('l'));
        app.update(Msg::LoginFinished {
            profile: "default".into(),
            result: Err("aws not found".into()),
        });
        assert_eq!(session(&app).status, Status::LoginRequired);
        assert_eq!(app.notice.as_ref().unwrap().kind, NoticeKind::Error);
    }

    #[test]
    fn choosing_a_profile_switches_to_its_region() {
        let mut app = app(Options::default());
        app.start();
        key(&mut app, KeyCode::Char('P'));
        let effects = keys(&mut app, "/stag");
        assert!(effects.is_empty());
        let effects = key(&mut app, KeyCode::Enter);
        assert_eq!(effects, [check(2, "staging", "eu-west-1")]);
        assert!(app.overlay.is_none());
    }

    #[test]
    fn l_in_the_profile_picker_logs_in_with_the_highlighted_profile() {
        let mut app = app(Options::default());
        app.start();
        key(&mut app, KeyCode::Char('P'));
        key(&mut app, KeyCode::Down);
        let effects = key(&mut app, KeyCode::Char('l'));
        assert_eq!(
            effects,
            [Effect::Login {
                profile: "prod".into()
            }]
        );
        assert!(matches!(app.overlay, Some(Overlay::Profiles(_))));
        // the current session is not the one logging in
        assert_eq!(session(&app).status, Status::Checking);
    }

    #[test]
    fn choosing_a_region_checks_again() {
        let mut app = app(Options::default());
        app.start();
        key(&mut app, KeyCode::Char('R'));
        keys(&mut app, "/frankfurt");
        let effects = key(&mut app, KeyCode::Enter);
        assert_eq!(effects, [check(2, "default", "eu-central-1")]);
    }

    #[test]
    fn escape_closes_overlays() {
        let mut app = app(Options::default());
        for open in ['P', 'R', '?'] {
            key(&mut app, KeyCode::Char(open));
            assert!(app.overlay.is_some());
            key(&mut app, KeyCode::Esc);
            assert!(app.overlay.is_none(), "{open}");
        }
    }

    #[test]
    fn q_quits_but_not_inside_a_filter() {
        let mut app = app(Options::default());
        key(&mut app, KeyCode::Char('P'));
        keys(&mut app, "/q");
        assert!(!app.should_quit);
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn ctrl_c_always_quits() {
        let mut app = app(Options::default());
        key(&mut app, KeyCode::Char('P'));
        keys(&mut app, "/");
        app.update(Msg::Key(KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
        )));
        assert!(app.should_quit);
    }

    #[test]
    fn notices_disappear_after_a_while() {
        let mut app = app(Options::default());
        key(&mut app, KeyCode::Char('T'));
        assert_eq!(app.theme.name, "catppuccin");
        assert!(app.notice.is_some());
        for _ in 0..NOTICE_TICKS {
            app.update(Msg::Tick);
        }
        assert!(app.notice.is_none());
    }

    #[test]
    fn clicks_on_the_header_open_the_pickers() {
        let mut app = app(Options::default());
        app.areas.profile = Rect::new(10, 0, 8, 1);
        app.areas.region = Rect::new(20, 0, 12, 1);
        let click = |column| {
            Msg::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row: 0,
                modifiers: KeyModifiers::NONE,
            })
        };
        app.update(click(12));
        assert!(matches!(app.overlay, Some(Overlay::Profiles(_))));
        app.areas.overlay = Rect::new(30, 5, 20, 10);
        app.update(click(0));
        assert!(app.overlay.is_none());
        app.update(click(25));
        assert!(matches!(app.overlay, Some(Overlay::Regions(_))));
    }
}
