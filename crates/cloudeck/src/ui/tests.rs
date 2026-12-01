use cloudeck_core::{
    backend::{BackendError, Identity},
    config::Config,
    profiles::{Profile, ProfileKind},
    resource::{Details, Kind, Scope, Section},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::app::{
    Msg, Options, Response,
    tests::{demo_page, now},
};

fn profiles() -> Vec<Profile> {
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

fn app() -> App {
    let mut app = App::new(Options {
        profiles: profiles(),
        profile_arg: Some("acme-prod".into()),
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

fn key(app: &mut App, code: KeyCode) -> Vec<crate::app::Effect> {
    app.update(Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn keys(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

/// Answers every list and details request, as the runtime would with the demo backend.
fn answer(app: &mut App, effects: Vec<crate::app::Effect>) {
    for effect in effects {
        let crate::app::Effect::Fetch {
            generation,
            view,
            request,
            ..
        } = effect
        else {
            continue;
        };
        let response = match *request {
            crate::app::Request::List { kind, scope, .. } => Response::List {
                kind,
                continued: false,
                result: Ok(demo_page(kind, &scope)),
            },
            crate::app::Request::Describe { kind, scope, item } => Response::Describe {
                result: demo_details(kind, &scope, &item),
                id: item.id,
            },
            _ => continue,
        };
        let next = app.update(Msg::Fetched {
            generation,
            view,
            response: Box::new(response),
        });
        answer(app, next);
    }
}

fn demo_details(
    kind: Kind,
    scope: &Scope,
    item: &cloudeck_core::resource::Item,
) -> Result<Details, BackendError> {
    use cloudeck_core::backend::Backend;
    let target = cloudeck_core::model::Target {
        profile: "acme-prod".into(),
        region: "eu-central-1".into(),
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(
            cloudeck_core::backend::DemoBackend::fixed(now()).describe(&target, kind, scope, item),
        )
}

/// Connected, the start page loaded.
fn connected() -> App {
    let mut app = app();
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(Identity {
            account: "111122223333".into(),
            arn: "arn:aws:sts::111122223333:assumed-role/AWSReservedSSO_Admin_0f1e/demo".into(),
        }),
    });
    answer(&mut app, effects);
    // past the welcome screen
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    app
}

/// Connected, a list open.
fn list(command: &str) -> App {
    let mut app = connected();
    let effects = app.run_command(command).unwrap();
    answer(&mut app, effects);
    app
}

fn draw_sized(app: &mut App, width: u16, height: u16) -> TestBackend {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| render(app, frame)).unwrap();
    terminal.backend().clone()
}

fn draw(app: &mut App) -> TestBackend {
    draw_sized(app, 120, 18)
}

#[test]
fn services() {
    insta::assert_snapshot!(draw_sized(&mut connected(), 120, 36));
}

#[test]
fn services_in_a_narrow_terminal() {
    insta::assert_snapshot!(draw_sized(&mut connected(), 60, 16));
}

#[test]
fn instances_without_the_side_bar() {
    let mut app = list("ec2");
    key(&mut app, KeyCode::Char('b'));
    app.notice = None;
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn the_pane_with_the_keys_has_the_accent_border() {
    let border = |app: &mut App, x: u16| {
        let screen = draw(app);
        screen.buffer()[(x, 2)].fg
    };
    let mut app = connected();
    let theme = app.theme;
    assert_eq!(
        border(&mut app, 0),
        theme.accent,
        "the side bar on the start page"
    );
    assert_eq!(border(&mut app, 34), theme.border, "not the preview");
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    assert_eq!(
        border(&mut app, 0),
        theme.border,
        "the side bar beside a list"
    );
    assert_eq!(border(&mut app, 34), theme.accent, "the list");
    // a list the side bar has no row for: no row marked, and still not the keys
    let mut app = list("tag Project=acme-shop");
    assert_eq!(border(&mut app, 0), theme.border);
    assert!(!draw(&mut app).to_string().contains("› EC2"));
}

#[test]
fn a_click_in_the_side_bar_opens_that_list() {
    let mut app = list("s3");
    draw(&mut app);
    let area = app.areas.sidebar;
    assert!(!area.is_empty());
    // the first line is the group, the second EC2 Instances
    let effects = app.update(Msg::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: area.x + 2,
        row: area.y + 1,
        modifiers: KeyModifiers::NONE,
    }));
    answer(&mut app, effects);
    assert_eq!(app.views.len(), 2);
    let View::List(list) = app.view() else {
        panic!("a list");
    };
    assert_eq!(list.kind, Kind::Ec2Instances);
}

#[test]
fn welcome_once_connected() {
    let mut app = app();
    app.update(Msg::Identity {
        generation: 1,
        result: Ok(Identity {
            account: "111122223333".into(),
            arn: "arn:aws:sts::111122223333:assumed-role/AWSReservedSSO_Admin_0f1e/demo".into(),
        }),
    });
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn welcome_while_connecting() {
    insta::assert_snapshot!(draw(&mut app()));
}

#[test]
fn instances() {
    insta::assert_snapshot!(draw(&mut list("ec2")));
}

#[test]
fn instances_in_a_narrow_terminal() {
    insta::assert_snapshot!(draw_sized(&mut list("ec2"), 80, 12));
}

#[test]
fn instances_filtered_and_sorted() {
    let mut app = list("ec2");
    keys(&mut app, "/web");
    key(&mut app, KeyCode::Enter);
    keys(&mut app, "O");
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn drilled_down_to_rules() {
    let mut app = list("ec2");
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn objects_of_a_folder() {
    let mut app = list("s3");
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    keys(&mut app, "j");
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn list_loading_and_failed() {
    let mut app = connected();
    app.run_command("eip").unwrap();
    insta::assert_snapshot!("list_loading", draw_sized(&mut app, 100, 8));
    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::List {
            kind: Kind::Ec2Addresses,
            continued: false,
            result: Err(BackendError::Other(
                "UnauthorizedOperation: You are not authorized to perform this operation.".into(),
            )),
        }),
    });
    insta::assert_snapshot!("list_failed", draw_sized(&mut app, 100, 8));
}

#[test]
fn details() {
    let mut app = list("ec2");
    keys(&mut app, "d");
    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::Describe {
            id: "i-0a1b2c3d4e5f60001".into(),
            result: Ok(Details {
                sections: vec![
                    Section::new("Instance")
                        .field("ID", "i-0a1b2c3d4e5f60001")
                        .field("State", "running")
                        .field("Type", "t4g.small"),
                    Section::new("Network")
                        .field("Public IP", "203.0.113.10")
                        .field(
                            "Security groups",
                            "shop-web (sg-0web00000000001), ssm-only (sg-0ssm00000000003)",
                        ),
                ],
            }),
        }),
    });
    insta::assert_snapshot!("details", draw_sized(&mut app, 100, 16));
    keys(&mut app, "J");
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::Raw(Ok("{\n    \"Reservations\": [\n        {\n            \"InstanceId\": \"i-0a1b2c3d4e5f60001\",\n            \"CoreCount\": 2\n        }\n    ]\n}".into()))),
    });
    insta::assert_snapshot!("details_json", draw_sized(&mut app, 100, 16));
}

#[test]
fn action_menu() {
    let mut app = list("ec2");
    keys(&mut app, "a");
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn confirm_with_the_name_typed() {
    let mut app = list("ec2");
    keys(&mut app, "a");
    for _ in 0..3 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    keys(&mut app, "shop-w");
    insta::assert_snapshot!(draw_sized(&mut app, 100, 20));
}

#[test]
fn form() {
    let mut app = list("sg");
    keys(&mut app, "a");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Backspace);
    keys(&mut app, "3");
    insta::assert_snapshot!(draw_sized(&mut app, 100, 26));
}

#[test]
fn command_line() {
    let mut app = connected();
    keys(&mut app, ":e");
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn logs() {
    let mut app = list("ec2");
    let effects = app.run_command("ec2").unwrap();
    answer(&mut app, effects);
    keys(&mut app, "c");
    let effects = Vec::new();
    answer(&mut app, effects);
    let view = app.view().id();
    let page = demo_page(
        Kind::Ec2Containers,
        &Scope::Instance("i-0a1b2c3d4e5f60001".into()),
    );
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::List {
            kind: Kind::Ec2Containers,
            continued: false,
            result: Ok(page),
        }),
    });
    keys(&mut app, "l");
    let view = app.view().id();
    let lines = [
        "2026-11-30T11:58:01Z INFO  GET /api/orders -> 200 (12 ms)",
        "2026-11-30T11:58:40Z WARN  HV000271: Using `@Valid` on a container (java.util.List) is deprecated. You should apply the annotation on the type argument(s).",
        "2026-11-30T11:59:12Z INFO  GET /api/cart -> 200 (8 ms)",
    ]
    .map(cloudeck_core::model::LogLine::parse)
    .into();
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::Logs(Ok(lines))),
    });
    insta::assert_snapshot!(draw_sized(&mut app, 100, 10));
}

#[test]
fn login_required() {
    let mut app = app();
    app.update(Msg::Identity {
        generation: 1,
        result: Err(BackendError::LoginRequired),
    });
    insta::assert_snapshot!(draw_sized(&mut app, 100, 18));
}

#[test]
fn no_credentials() {
    let mut app = app();
    app.read_only = true;
    app.update(Msg::Identity {
        generation: 1,
        result: Err(BackendError::NoCredentials(
            "AWS rejects the credentials of this profile (InvalidClientTokenId)".into(),
        )),
    });
    insta::assert_snapshot!(draw_sized(&mut app, 100, 14));
}

#[test]
fn profile_picker() {
    let mut app = connected();
    keys(&mut app, "P");
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn help() {
    let mut app = connected();
    keys(&mut app, "?");
    // the same length, so the line stays centred: a new version changes nothing
    let version = env!("CARGO_PKG_VERSION");
    let screen = draw_sized(&mut app, 100, 26)
        .to_string()
        .replace(version, &"x".repeat(version.len()));
    insta::assert_snapshot!(screen);
}

#[test]
fn no_profiles() {
    let mut app = App::new(Options::default());
    insta::assert_snapshot!(draw_sized(&mut app, 90, 10));
}

#[test]
fn records_where_the_header_and_the_path_are_clickable() {
    let mut app = list("ec2");
    draw(&mut app);
    assert_eq!(app.areas.profile, Rect::new(14, 0, 9, 1));
    assert_eq!(app.areas.region, Rect::new(28, 0, 22, 1));
    assert_eq!(app.areas.crumbs.len(), 2);
    assert_eq!(app.areas.crumbs[0], (0, Rect::new(1, 1, 8, 1)));
    assert!(!app.areas.columns.is_empty());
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
    let mut apps = vec![connected(), list("ec2"), list("s3"), app()];
    let mut with_menu = list("ec2");
    keys(&mut with_menu, "a");
    apps.push(with_menu);
    let mut with_details = list("ec2");
    keys(&mut with_details, "d");
    apps.push(with_details);
    for app in &mut apps {
        for (width, height) in [(1, 1), (10, 3), (30, 8), (60, 15)] {
            draw_sized(app, width, height);
        }
    }
}

#[test]
fn wrapping_keeps_the_indentation() {
    assert_eq!(
        wrap_indented("    one two three", 14),
        ["    one two", "    three"]
    );
    assert_eq!(wrap_indented("  \"ok\": true", 40), ["  \"ok\": true"]);
}

#[test]
fn account_ids_are_grouped() {
    assert_eq!(account("111122223333"), "1111-2222-3333");
    assert_eq!(account("unknown"), "unknown");
}

// ---------- 0.4: Lambda, CloudWatch Logs, ECR, SSM ----------

#[test]
fn lambda_functions() {
    insta::assert_snapshot!(draw(&mut list("lambda")));
}

#[test]
fn log_groups() {
    insta::assert_snapshot!(draw(&mut list("logs")));
}

#[test]
fn ecr_images() {
    let mut app = list("ecr");
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, effects);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn ssm_parameters() {
    insta::assert_snapshot!(draw(&mut list("ssm")));
}

#[test]
fn run_command_history() {
    insta::assert_snapshot!(draw(&mut list("commands")));
}

fn log_lines() -> Vec<cloudeck_core::model::LogLine> {
    [
        "2026-11-30T11:58:01Z START RequestId: 5f1c Version: $LATEST",
        "2026-11-30T11:58:01Z ERROR could not resize image.png: unsupported format",
        "2026-11-30T11:58:02Z END RequestId: 5f1c",
    ]
    .map(cloudeck_core::model::LogLine::parse)
    .into()
}

#[test]
fn cloudwatch_events_with_a_pattern() {
    let mut app = list("logs");
    keys(&mut app, "l");
    keys(&mut app, "/ERROR");
    key(&mut app, KeyCode::Enter);
    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::Logs(Ok(log_lines()[1..2].to_vec()))),
    });
    insta::assert_snapshot!(draw_sized(&mut app, 100, 8));
}

#[test]
fn live_tail() {
    let mut app = list("logs");
    keys(&mut app, "t");
    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::Tail(Ok(log_lines()))),
    });
    insta::assert_snapshot!(draw_sized(&mut app, 100, 9));
}

#[test]
fn output_window() {
    let mut app = list("lambda");
    app.overlay = Some(crate::app::Overlay::Output(crate::app::Output {
        title: "Invoked shop-image-resize".into(),
        text: "Status    200\nVersion   $LATEST\n\nResponse\n{\n  \"ok\": true\n}".into(),
        scroll: 0,
    }));
    insta::assert_snapshot!(draw_sized(&mut app, 100, 16));
}

#[test]
fn secret_form() {
    let mut app = list("ssm");
    keys(&mut app, "a");
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    keys(&mut app, "hunter2");
    insta::assert_snapshot!(draw_sized(&mut app, 100, 14));
}

// ---------- 0.5: IAM, RDS, ECS, Route 53, AWS Backup, Cost Explorer ----------

/// Enter on the selected item, answered.
fn drill(app: &mut App) {
    let effects = key(app, KeyCode::Enter);
    answer(app, effects);
}

#[test]
fn services_with_costs_on_request() {
    let mut app = connected();
    key(&mut app, KeyCode::Char('G'));
    key(&mut app, KeyCode::Char('k'));
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn iam_policies_of_a_role() {
    let mut app = list("roles");
    key(&mut app, KeyCode::Char('j'));
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn policy_document_keeps_its_indentation() {
    let mut app = list("policies");
    key(&mut app, KeyCode::Char('d'));
    let view = app.view().id();
    let crate::app::View::Details(details) = app.view() else {
        panic!("details");
    };
    let (kind, scope, item) = (details.kind, details.scope.clone(), details.item.clone());
    let target = cloudeck_core::model::Target {
        profile: "acme-prod".into(),
        region: "eu-central-1".into(),
    };
    let described = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            use cloudeck_core::backend::Backend;
            cloudeck_core::backend::DemoBackend::fixed(now())
                .describe(&target, kind, &scope, &item)
                .await
        });
    app.update(Msg::Fetched {
        generation: 1,
        view,
        response: Box::new(Response::Describe {
            id: item.id.clone(),
            result: described,
        }),
    });
    insta::assert_snapshot!(draw_sized(&mut app, 100, 34));
}

#[test]
fn rds_databases() {
    insta::assert_snapshot!(draw(&mut list("rds")));
}

#[test]
fn ecs_services() {
    let mut app = list("ecs");
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn ecs_tasks() {
    let mut app = list("ecs");
    drill(&mut app);
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn route53_records() {
    let mut app = list("dns");
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn backup_jobs() {
    insta::assert_snapshot!(draw(&mut list("backup-jobs")));
}

#[test]
fn cost_months() {
    insta::assert_snapshot!(draw(&mut list("costs")));
}

#[test]
fn costs_of_a_month_by_service() {
    let mut app = list("costs");
    key(&mut app, KeyCode::Char('j'));
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

// ---------- 0.6: tags across services, compare ----------

#[test]
fn everything_with_a_tag() {
    let mut app = connected();
    let effects = app.run_command("tag Project=acme-shop").unwrap();
    answer(&mut app, effects);
    insta::assert_snapshot!(draw_sized(&mut app, 120, 24));
}

#[test]
fn a_marked_resource_and_the_comparison() {
    let mut app = list("ec2");
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Char('j'));
    insta::assert_snapshot!("marked", draw(&mut app));
    let effects = key(&mut app, KeyCode::Char('='));
    answer(&mut app, effects);
    insta::assert_snapshot!("compare", draw_sized(&mut app, 120, 20));
    key(&mut app, KeyCode::Char('D'));
    insta::assert_snapshot!("compare_differences", draw_sized(&mut app, 120, 14));
}

#[test]
fn sqs_queues() {
    insta::assert_snapshot!(draw(&mut list("sqs")));
}

#[test]
fn dynamodb_items() {
    let mut app = list("dynamodb");
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn sns_subscriptions() {
    let mut app = list("sns");
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn eks_node_groups() {
    let mut app = list("eks");
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn targets_of_a_load_balancer() {
    let mut app = list("elb");
    drill(&mut app);
    key(&mut app, KeyCode::Char('j'));
    drill(&mut app);
    insta::assert_snapshot!(draw(&mut app));
}

#[test]
fn secrets() {
    insta::assert_snapshot!(draw(&mut list("secrets")));
}

#[test]
fn cloudfront_distributions() {
    insta::assert_snapshot!(draw(&mut list("cloudfront")));
}
