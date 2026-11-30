use awsdeck_core::{
    backend::DemoBackend,
    guard::Confirmation,
    model::{Container, Usage},
    profiles::ProfileKind,
};
use jiff::SignedDuration;

use super::*;

pub(crate) fn profiles() -> Vec<Profile> {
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

pub(crate) fn now() -> Timestamp {
    "2026-11-30T12:00:00Z".parse().unwrap()
}

pub(crate) fn hours_ago(hours: i64) -> Timestamp {
    now() - SignedDuration::from_hours(hours)
}

fn key(app: &mut App, code: KeyCode) -> Vec<Effect> {
    app.update(Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn keys(app: &mut App, text: &str) -> Vec<Effect> {
    text.chars()
        .flat_map(|c| key(app, KeyCode::Char(c)))
        .collect()
}

fn tick(app: &mut App) -> Vec<Effect> {
    app.update(Msg::Tick { now: now() })
}

fn check(generation: u64, profile: &str, region: &str) -> Effect {
    Effect::CheckIdentity {
        generation,
        profile: profile.into(),
        region: region.into(),
    }
}

pub(crate) fn identity() -> Identity {
    Identity {
        account: "111122223333".into(),
        arn: "arn:aws:sts::111122223333:assumed-role/Admin/me".into(),
    }
}

fn session(app: &App) -> &Session {
    app.session.as_ref().unwrap()
}

fn requests(effects: &[Effect]) -> Vec<&Request> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Fetch { request, .. } => Some(request),
            _ => None,
        })
        .collect()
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
fn the_project_chooses_profile_and_region_unless_the_command_line_does() {
    let mut project = DemoBackend::project();
    project.project.profile = Some("staging".into());
    project.project.region = Some("ap-south-1".into());
    let from_project = app(Options {
        project: Some(project.clone()),
        config: Config {
            default_profile: Some("prod".into()),
            ..Config::default()
        },
        ..Options::default()
    });
    assert_eq!(session(&from_project).profile, "staging");
    assert_eq!(session(&from_project).region, "ap-south-1");

    let from_arguments = app(Options {
        project: Some(project),
        profile_arg: Some("prod".into()),
        region_arg: Some("us-west-2".into()),
        ..Options::default()
    });
    assert_eq!(session(&from_arguments).profile, "prod");
    assert_eq!(session(&from_arguments).region, "us-west-2");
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
        tick(&mut app);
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

// ---------- dashboard ----------

/// The demo project, connected; the first requests are answered with `server`.
fn dashboard_app(protected: bool, read_only: bool) -> App {
    let mut app = App::new(Options {
        profiles: profiles(),
        project: Some(DemoBackend::project()),
        profile_arg: Some("prod".into()),
        config: Config {
            protected_profiles: if protected {
                vec!["prod".into()]
            } else {
                vec![]
            },
            ..Config::default()
        },
        read_only,
        now: now(),
        ..Options::default()
    });
    app.start();
    app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    app
}

pub(crate) fn server() -> Server {
    Server {
        instance_id: "i-0abc".into(),
        name: Some("acme-shop".into()),
        state: "running".into(),
        instance_type: "t4g.small".into(),
        public_ip: Some("203.0.113.10".into()),
        launched_at: Some(hours_ago(24 * 47)),
        ssm_ping: Some("Online".into()),
    }
}

pub(crate) fn container(service: &str, image: &str, status: &str) -> Container {
    Container {
        name: format!("acme-shop-{service}-1"),
        service: Some(service.into()),
        project: Some("acme-shop".into()),
        image: image.into(),
        state: "running".into(),
        status: status.into(),
        health: status.contains("(healthy)").then(|| "healthy".to_owned()),
        cpu: Some("0.52%".into()),
        memory: Some("412.6MiB".into()),
    }
}

pub(crate) fn host() -> Host {
    let ecr = "111122223333.dkr.ecr.eu-central-1.amazonaws.com";
    Host {
        uptime_secs: Some(47 * 86_400),
        load: Some("0.07 0.04 0.01".into()),
        memory: Some(Usage {
            total: 2_000_000_000,
            used: 900_000_000,
            available: 800_000_000,
        }),
        disk: Some(Usage {
            total: 32_000_000_000,
            used: 11_000_000_000,
            available: 21_000_000_000,
        }),
        reboot_required: Some(true),
        containers: vec![
            container(
                "api",
                &format!("{ecr}/shop-api:4f2a9c1e"),
                "Up 2 days (healthy)",
            ),
            container("caddy", "caddy:2.11.7-alpine", "Up 10 days"),
            container("web", &format!("{ecr}/shop-web:4f2a9c1e"), "Up 2 days"),
        ],
    }
}

pub(crate) fn releases() -> Vec<Release> {
    [
        ("b7d3e015", 3, true),
        ("4f2a9c1e", 50, true),
        ("half0001", 60, false),
    ]
    .map(|(tag, hours, complete)| Release {
        tag: tag.into(),
        pushed_at: hours_ago(hours),
        repositories: if complete { 2 } else { 1 },
        complete,
    })
    .into()
}

fn fetched(app: &mut App, response: Response) -> Vec<Effect> {
    let generation = app.generation;
    app.update(Msg::Fetched {
        generation,
        response,
    })
}

/// Answers the first round of requests like the AWS backend would.
fn load(app: &mut App) {
    fetched(app, Response::Server(Ok(server())));
    fetched(app, Response::Host(Ok(host())));
    fetched(app, Response::Releases(Ok(releases())));
    fetched(app, Response::Deployments(Ok(vec![])));
}

#[test]
fn once_connected_the_dashboard_asks_for_everything_but_the_host() {
    let mut app = App::new(Options {
        profiles: profiles(),
        project: Some(DemoBackend::project()),
        profile_arg: Some("prod".into()),
        ..Options::default()
    });
    app.start();
    assert!(
        requests(&tick(&mut app)).is_empty(),
        "nothing before the credentials are checked"
    );
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    let kinds: Vec<&str> = requests(&effects)
        .iter()
        .map(|request| match request {
            Request::Server { .. } => "server",
            Request::Health { .. } => "health",
            Request::Releases { .. } => "releases",
            Request::Deployments { .. } => "deployments",
            Request::S3Backup { .. } => "s3",
            Request::BackupJobs { .. } => "jobs",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["server", "health", "releases", "deployments", "s3", "jobs"]
    );
    assert!(
        requests(&tick(&mut app)).is_empty(),
        "nothing twice while loading"
    );
}

#[test]
fn the_host_is_read_once_the_server_is_known() {
    let mut app = dashboard_app(false, false);
    fetched(&mut app, Response::Server(Ok(server())));
    let effects = tick(&mut app);
    assert_eq!(
        requests(&effects),
        [&Request::Host {
            instance_id: "i-0abc".into(),
            compose_project: Some("acme-shop".into()),
        }]
    );
}

#[test]
fn no_status_script_on_a_server_that_session_manager_cannot_reach() {
    let mut app = dashboard_app(false, false);
    let lost = Server {
        ssm_ping: Some("ConnectionLost".into()),
        ..server()
    };
    fetched(&mut app, Response::Server(Ok(lost)));
    assert!(requests(&tick(&mut app)).is_empty());
}

#[test]
fn asks_again_after_the_interval() {
    let mut app = dashboard_app(false, false);
    fetched(&mut app, Response::Health(Health::default()));
    let health_requests = |effects: &[Effect]| {
        requests(effects)
            .iter()
            .filter(|r| matches!(r, Request::Health { .. }))
            .count()
    };
    let mut asked = 0;
    for _ in 0..300 {
        asked += health_requests(&tick(&mut app));
    }
    assert_eq!(asked, 1);
}

#[test]
fn answers_for_another_profile_are_ignored() {
    let mut app = dashboard_app(false, false);
    app.update(Msg::Fetched {
        generation: app.generation - 1,
        response: Response::Server(Ok(server())),
    });
    assert!(app.dashboard.server.value.is_none());
}

#[test]
fn an_expired_session_during_a_request_asks_to_log_in() {
    let mut app = dashboard_app(false, false);
    fetched(&mut app, Response::Server(Err(BackendError::LoginRequired)));
    assert_eq!(session(&app).status, Status::LoginRequired);
    assert!(matches!(app.overlay, Some(Overlay::Login)));
    assert!(app.dashboard.server.error.is_some());
}

#[test]
fn errors_keep_the_last_value() {
    let mut app = dashboard_app(false, false);
    fetched(&mut app, Response::Server(Ok(server())));
    for _ in 0..300 {
        tick(&mut app);
    }
    fetched(
        &mut app,
        Response::Server(Err(BackendError::Other("throttled".into()))),
    );
    assert_eq!(app.dashboard.server.value, Some(server()));
    assert_eq!(app.dashboard.server.error.as_deref(), Some("throttled"));
}

#[test]
fn tab_moves_the_focus_and_enter_opens_the_logs() {
    let mut app = dashboard_app(false, false);
    load(&mut app);
    assert_eq!(app.dashboard.focus, Tile::Containers);
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.dashboard.focus, Tile::Deployment);
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.dashboard.focus, Tile::Server);
    key(&mut app, KeyCode::BackTab);
    key(&mut app, KeyCode::BackTab);

    key(&mut app, KeyCode::Char('j'));
    let effects = key(&mut app, KeyCode::Enter);
    assert!(matches!(&app.view, View::Logs(logs) if logs.container == "acme-shop-caddy-1"));
    assert_eq!(
        requests(&effects),
        [&Request::Logs {
            instance_id: "i-0abc".into(),
            container: "acme-shop-caddy-1".into(),
            since: None,
        }]
    );

    let line = LogLine::parse("2026-11-30T11:59:00Z started");
    fetched(
        &mut app,
        Response::Logs {
            container: "acme-shop-caddy-1".into(),
            result: Ok(vec![line.clone()]),
        },
    );
    let mut next = Vec::new();
    for _ in 0..50 {
        next.extend(tick(&mut app));
    }
    assert!(
        requests(&next).contains(&&Request::Logs {
            instance_id: "i-0abc".into(),
            container: "acme-shop-caddy-1".into(),
            since: line.at,
        }),
        "the next read continues after the newest line"
    );

    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.view, View::Dashboard));
}

#[test]
fn shells_on_the_server_and_in_containers() {
    let mut app = dashboard_app(false, false);
    load(&mut app);
    let target = Target {
        profile: "prod".into(),
        region: "eu-central-1".into(),
    };
    assert_eq!(
        keys(&mut app, "s"),
        [Effect::Shell {
            target: target.clone(),
            instance_id: "i-0abc".into(),
            command: Some("sudo docker exec -it acme-shop-api-1 sh".into()),
        }]
    );
    app.dashboard.focus = Tile::Server;
    assert_eq!(
        keys(&mut app, "s"),
        [Effect::Shell {
            target,
            instance_id: "i-0abc".into(),
            command: Some("sudo -iu ec2-user".into()),
        }]
    );
}

#[test]
fn read_only_blocks_shells_and_deployments() {
    let mut app = dashboard_app(false, true);
    load(&mut app);
    assert!(keys(&mut app, "s").is_empty());
    assert_eq!(app.notice.as_ref().unwrap().kind, NoticeKind::Error);
    keys(&mut app, "d");
    key(&mut app, KeyCode::Enter);
    assert!(app.overlay.is_none());
    assert!(app.notice.as_ref().unwrap().text.contains("read-only"));
}

#[test]
fn redeploy_on_a_protected_profile_needs_the_tag_typed() {
    let mut app = dashboard_app(true, false);
    load(&mut app);
    keys(&mut app, "d");
    let View::Deploy(view) = &app.view else {
        panic!("the deploy view is open");
    };
    assert_eq!(
        view.releases.selected(),
        Some(1),
        "starts on the running release"
    );
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    let Some(Overlay::Confirm(confirm)) = &app.overlay else {
        panic!("asks first");
    };
    assert_eq!(
        confirm.confirmation,
        Confirmation::TypeName("b7d3e015".into())
    );

    assert!(keys(&mut app, "b7d3e01").is_empty());
    assert!(key(&mut app, KeyCode::Enter).is_empty(), "not yet");
    keys(&mut app, "5");
    let effects = key(&mut app, KeyCode::Enter);
    assert_eq!(
        requests(&effects),
        [&Request::StartDeploy {
            instance_id: "i-0abc".into(),
            deploy: DemoBackend::project().deploy.unwrap(),
            release: "b7d3e015".into(),
        }]
    );
    assert!(app.dashboard.is_deploying());

    let effects = fetched(
        &mut app,
        Response::DeployStarted {
            release: "b7d3e015".into(),
            result: Ok("cmd-1".into()),
        },
    );
    let [Effect::Record(entry)] = effects.as_slice() else {
        panic!("the action is logged: {effects:?}");
    };
    assert_eq!(entry.action, "redeploy");
    assert_eq!(entry.target, "i-0abc release b7d3e015");
    assert_eq!(entry.account.as_deref(), Some("111122223333"));
    assert_eq!(entry.outcome, "ok: SSM command cmd-1");

    let effects = tick(&mut app);
    assert!(requests(&effects).contains(&&Request::CommandRun {
        instance_id: "i-0abc".into(),
        command_id: "cmd-1".into(),
    }));
    fetched(
        &mut app,
        Response::CommandRun {
            command_id: "cmd-1".into(),
            result: Ok(CommandRun {
                status: "Success".into(),
                output: "release b7d3e015 is running\n".into(),
                finished: true,
            }),
        },
    );
    assert!(app.dashboard.deploy_run.as_ref().unwrap().succeeded());
    assert_eq!(
        app.notice.as_ref().unwrap().text,
        "Release b7d3e015 is deployed"
    );
    let effects = tick(&mut app);
    assert!(
        requests(&effects)
            .iter()
            .any(|r| matches!(r, Request::Host { .. })),
        "the server is read again"
    );
}

#[test]
fn redeploy_on_an_open_profile_asks_yes_or_no() {
    let mut app = dashboard_app(false, false);
    load(&mut app);
    keys(&mut app, "d");
    key(&mut app, KeyCode::Enter);
    let Some(Overlay::Confirm(confirm)) = &app.overlay else {
        panic!("asks first");
    };
    assert_eq!(confirm.confirmation, Confirmation::YesNo);
    assert!(
        confirm
            .lines
            .iter()
            .any(|line| line.contains("running already"))
    );
    key(&mut app, KeyCode::Char('n'));
    assert!(app.overlay.is_none());
    assert!(app.dashboard.deploy_run.is_none());
}

#[test]
fn incomplete_releases_cannot_be_deployed() {
    let mut app = dashboard_app(false, false);
    load(&mut app);
    keys(&mut app, "d");
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(app.overlay.is_none());
    assert!(app.notice.as_ref().unwrap().text.contains("missing"));
}

#[test]
fn a_failed_start_is_logged_and_shown() {
    let mut app = dashboard_app(false, false);
    load(&mut app);
    app.redeploy("b7d3e015".into());
    let effects = fetched(
        &mut app,
        Response::DeployStarted {
            release: "b7d3e015".into(),
            result: Err(BackendError::Other("AccessDeniedException: no".into())),
        },
    );
    let [Effect::Record(entry)] = effects.as_slice() else {
        panic!("logged");
    };
    assert_eq!(entry.outcome, "failed: AccessDeniedException: no");
    assert!(!app.dashboard.is_deploying());
}

#[test]
fn switching_the_profile_forgets_the_dashboard() {
    let mut app = dashboard_app(false, false);
    load(&mut app);
    keys(&mut app, "d");
    key(&mut app, KeyCode::Char('P'));
    keys(&mut app, "/stag");
    key(&mut app, KeyCode::Enter);
    assert!(app.dashboard.server.value.is_none());
    assert!(matches!(app.view, View::Dashboard));
}
