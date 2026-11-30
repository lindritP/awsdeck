use awsdeck_core::{
    backend::{BackendError, DemoBackend, Identity},
    config::Config,
    model::{BackupJob, CommandRun, Deployment, Health, LogLine, StoredObject},
    profiles::{Profile, ProfileKind},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::app::{
    Msg, Options, Response,
    tests::{host, hours_ago, now, releases, server},
};

fn demo_profiles() -> Vec<Profile> {
    let profile = |name: &str, kind, region: &str| Profile {
        name: name.into(),
        kind,
        region: Some(region.into()),
    };
    vec![
        profile("acme-prod", ProfileKind::Sso, "eu-central-1"),
        profile("acme-staging", ProfileKind::Sso, "eu-central-1"),
        profile("sandbox", ProfileKind::Static, "us-east-1"),
    ]
}

fn app_with(project: bool) -> App {
    let mut app = App::new(Options {
        profiles: demo_profiles(),
        profile_arg: Some("acme-prod".into()),
        project: project.then(DemoBackend::project),
        config: Config {
            protected_profiles: vec!["*prod*".into()],
            ..Config::default()
        },
        demo: true,
        now: now(),
        ..Options::default()
    });
    app.start();
    app
}

fn demo_app() -> App {
    app_with(false)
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

fn fetched(app: &mut App, response: Response) {
    app.update(Msg::Fetched {
        generation: 1,
        response,
    });
}

/// The demo project with everything loaded.
fn dashboard() -> App {
    let mut app = app_with(true);
    connect(&mut app);
    fetched(&mut app, Response::Server(Ok(server())));
    fetched(&mut app, Response::Host(Ok(host())));
    fetched(
        &mut app,
        Response::Health(Health {
            status: Some(200),
            elapsed_ms: 87,
            body_ok: Some(true),
            certificate_expires: Some(hours_ago(-24 * 52)),
            addresses: vec!["203.0.113.10".parse().unwrap()],
            error: None,
        }),
    );
    fetched(&mut app, Response::Releases(Ok(releases())));
    fetched(
        &mut app,
        Response::Deployments(Ok(vec![Deployment {
            command_id: "c-1".into(),
            requested_at: hours_ago(49),
            status: "Success".into(),
            release: Some("4f2a9c1e".into()),
            comment: Some("pipeline 4711".into()),
        }])),
    );
    fetched(
        &mut app,
        Response::S3Backup(Ok(Some(StoredObject {
            key: "backups/db/daily/shop-2026-11-30T013709Z.dump".into(),
            last_modified: hours_ago(10),
            size: 2_431_118,
        }))),
    );
    fetched(
        &mut app,
        Response::BackupJobs(Ok(vec![BackupJob {
            state: "COMPLETED".into(),
            created_at: hours_ago(8),
            completed_at: Some(hours_ago(6)),
            resource_type: Some("EC2".into()),
        }])),
    );
    app
}

fn key(app: &mut App, code: KeyCode) {
    app.update(Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

fn draw_sized(app: &mut App, width: u16, height: u16) -> TestBackend {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| render(app, frame)).unwrap();
    terminal.backend().clone()
}

fn draw(app: &mut App) -> TestBackend {
    draw_sized(app, 90, 20)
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
    let mut app = dashboard();
    key(&mut app, KeyCode::Char('?'));
    insta::assert_snapshot!(draw_sized(&mut app, 100, 30));
}

#[test]
fn no_profiles() {
    let mut app = App::new(Options::default());
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn dashboard_while_loading() {
    let mut app = app_with(true);
    connect(&mut app);
    fetched(&mut app, Response::Server(Ok(server())));
    insta::assert_snapshot!(draw_sized(&mut app, 120, 30));
}

#[test]
fn dashboard_loaded() {
    insta::assert_snapshot!(draw_sized(&mut dashboard(), 120, 30));
}

#[test]
fn dashboard_with_errors() {
    let mut app = app_with(true);
    connect(&mut app);
    fetched(&mut app, Response::Server(Ok(server())));
    fetched(
        &mut app,
        Response::Host(Err(BackendError::Other(
            "AccessDeniedException: User is not authorized to perform ssm:SendCommand".into(),
        ))),
    );
    fetched(
        &mut app,
        Response::Health(Health {
            error: Some("dns error: failed to lookup address information".into()),
            ..Health::default()
        }),
    );
    fetched(&mut app, Response::S3Backup(Ok(None)));
    insta::assert_snapshot!(draw_sized(&mut app, 120, 30));
}

#[test]
fn logs() {
    let mut app = dashboard();
    key(&mut app, KeyCode::Enter);
    let lines = [
        "2026-11-30T11:58:01Z INFO  GET /api/orders -> 200 (12 ms)",
        "2026-11-30T11:58:40Z WARN  HV000271: Using `@Valid` on a container (java.util.List) is deprecated. You should apply the annotation on the type argument(s).",
        "2026-11-30T11:59:12Z INFO  GET /api/cart -> 200 (8 ms)",
    ]
    .map(LogLine::parse)
    .into();
    fetched(
        &mut app,
        Response::Logs {
            container: "acme-shop-api-1".into(),
            result: Ok(lines),
        },
    );
    insta::assert_snapshot!(draw_sized(&mut app, 100, 12));
}

#[test]
fn deploy_view_with_confirmation() {
    let mut app = dashboard();
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    for c in "b7d3".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    insta::assert_snapshot!(draw_sized(&mut app, 110, 26));
}

#[test]
fn deploy_running() {
    let mut app = dashboard();
    key(&mut app, KeyCode::Char('d'));
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    for c in "b7d3e015".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    fetched(
        &mut app,
        Response::DeployStarted {
            release: "b7d3e015".into(),
            result: Ok("0b1c-cmd".into()),
        },
    );
    fetched(
        &mut app,
        Response::CommandRun {
            command_id: "0b1c-cmd".into(),
            result: Ok(CommandRun {
                status: "InProgress".into(),
                output: "settings from /acme-shop/prod: 9 parameters, no changes\npulling images for release b7d3e015\n"
                    .into(),
                finished: false,
            }),
        },
    );
    insta::assert_snapshot!(draw_sized(&mut app, 110, 22));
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
fn small_terminals_do_not_panic() {
    let mut apps = vec![dashboard(), demo_app()];
    let mut logs = dashboard();
    key(&mut logs, KeyCode::Enter);
    apps.push(logs);
    let mut deploy = dashboard();
    key(&mut deploy, KeyCode::Char('d'));
    key(&mut deploy, KeyCode::Enter);
    apps.push(deploy);
    for app in &mut apps {
        for (width, height) in [(1, 1), (10, 3), (30, 8), (60, 15)] {
            draw_sized(app, width, height);
        }
    }
}

#[test]
fn account_ids_are_grouped() {
    assert_eq!(account("111122223333"), "1111-2222-3333");
    assert_eq!(account("unknown"), "unknown");
}
