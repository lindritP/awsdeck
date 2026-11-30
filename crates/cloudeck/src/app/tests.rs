use cloudeck_core::{
    backend::{Backend, DemoBackend},
    guard::Confirmation,
    model::LogSource,
    profiles::ProfileKind,
    resource::Action,
};

use super::*;

pub(crate) fn now() -> Timestamp {
    "2026-11-30T12:00:00Z".parse().unwrap()
}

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
        now: now(),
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

/// The requests among the effects, with the view that asked.
fn requests(effects: &[Effect]) -> Vec<(u64, &Request)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Fetch { view, request, .. } => Some((*view, request.as_ref())),
            _ => None,
        })
        .collect()
}

fn list_requests(effects: &[Effect]) -> Vec<(Kind, Scope, Option<String>)> {
    requests(effects)
        .into_iter()
        .filter_map(|(_, request)| match request {
            Request::List {
                kind, scope, token, ..
            } => Some((*kind, scope.clone(), token.clone())),
            _ => None,
        })
        .collect()
}

/// What the demo backend has for a list, with a fixed clock.
pub(crate) fn demo_page(kind: Kind, scope: &Scope) -> Page {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let target = Target {
                profile: DemoBackend::FIRST_PROFILE.into(),
                region: "eu-central-1".into(),
            };
            DemoBackend::fixed(now())
                .list(&target, kind, scope, None)
                .await
                .unwrap()
        })
}

/// Answers the request of the view on top, as the runtime would.
fn answer(app: &mut App, effects: &[Effect]) -> Vec<Effect> {
    let mut next = Vec::new();
    for (view, request) in requests(effects) {
        let response = match request {
            Request::List {
                kind, scope, token, ..
            } => Response::List {
                kind: *kind,
                continued: token.is_some(),
                result: Ok(demo_page(*kind, scope)),
            },
            _ => continue,
        };
        next.extend(app.update(Msg::Fetched {
            generation: app.generation,
            view,
            response: Box::new(response),
        }));
    }
    next
}

/// Connected with the profile `prod`, the service list loaded.
fn connected(options: Options) -> App {
    let mut app = app(Options {
        profile_arg: Some("prod".into()),
        ..options
    });
    app.start();
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    answer(&mut app, &effects);
    // past the welcome screen
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, &effects);
    app
}

/// Connected, with the EC2 instances open.
fn instances(options: Options) -> App {
    let mut app = connected(options);
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, &effects);
    app
}

fn top_list(app: &App) -> &ListView {
    match app.view() {
        View::List(list) => list,
        other => panic!("not a list: {other:?}"),
    }
}

// ---------- profiles and login ----------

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
    let with_env = app(Options {
        env_region: Some("ap-south-1".into()),
        ..Options::default()
    });
    assert_eq!(session(&with_env).region, "ap-south-1");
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
    key(&mut app, KeyCode::Char('L'));
    app.update(Msg::LoginFinished {
        profile: "default".into(),
        result: Err("aws not found".into()),
    });
    assert_eq!(session(&app).status, Status::LoginRequired);
    assert_eq!(app.notice.as_ref().unwrap().kind, NoticeKind::Error);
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
}

#[test]
fn escape_closes_overlays() {
    let mut app = app(Options::default());
    for open in ['P', 'R', '?', ':'] {
        key(&mut app, KeyCode::Char(open));
        assert!(app.overlay.is_some());
        key(&mut app, KeyCode::Esc);
        assert!(app.overlay.is_none(), "{open}");
    }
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

// ---------- browsing ----------

#[test]
fn the_start_page_counts_every_kind_once_connected() {
    let mut app = app(Options {
        profile_arg: Some("prod".into()),
        ..Options::default()
    });
    app.start();
    assert!(
        tick(&mut app).is_empty(),
        "nothing before the credentials are checked"
    );
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    let kinds: Vec<Kind> = list_requests(&effects)
        .into_iter()
        .map(|(kind, ..)| kind)
        .collect();
    assert_eq!(
        kinds.len(),
        cloudeck_core::catalog::top_level()
            .filter(|info| !info.paid)
            .count(),
        "every list but the paid ones"
    );
    assert!(tick(&mut app).is_empty(), "not twice");
    answer(&mut app, &effects);
    let View::Services(services) = app.view() else {
        panic!("the start page");
    };
    let Some(Ok(page)) = &services.rows[0].page else {
        panic!("the first page of instances");
    };
    assert_eq!((page.items.len(), page.next.is_some()), (4, false));
}

#[test]
fn the_start_page_has_every_kind_once_in_a_group() {
    let kinds: Vec<Kind> = super::views::GROUPS
        .iter()
        .flat_map(|(_, kinds)| kinds.iter().copied())
        .collect();
    for info in cloudeck_core::catalog::top_level() {
        assert_eq!(
            kinds.iter().filter(|kind| **kind == info.kind).count(),
            1,
            "{:?}",
            info.kind
        );
    }
    assert_eq!(kinds.len(), cloudeck_core::catalog::top_level().count());
}

#[test]
fn a_list_from_the_start_page_shows_its_first_page_at_once_and_reads_it_again() {
    let mut app = connected(Options::default());
    let effects = key(&mut app, KeyCode::Enter);
    assert_eq!(top_list(&app).kind, Kind::Ec2Instances);
    assert_eq!(top_list(&app).items.len(), 4, "what the preview showed");
    assert!(top_list(&app).loading);
    let [(Kind::Ec2Instances, Scope::Region, None)] = &list_requests(&effects)[..] else {
        panic!("the first page again");
    };
}

#[test]
fn the_welcome_stays_until_enter_which_opens_nothing_else() {
    let mut app = app(Options {
        profile_arg: Some("prod".into()),
        ..Options::default()
    });
    app.start();
    assert!(app.welcome(), "while connecting");
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    answer(&mut app, &effects);
    assert!(app.welcome(), "also once connected");
    key(&mut app, KeyCode::Enter);
    assert!(!app.welcome());
    assert!(
        matches!(app.view(), View::Services(_)),
        "the start page, no list"
    );
    // another region later: no welcome again
    app.run_command("region eu-west-1").unwrap();
    assert!(!app.welcome());
}

#[test]
fn a_list_to_start_with_skips_the_welcome() {
    let mut app = app(Options {
        profile_arg: Some("prod".into()),
        start: Some("s3".into()),
        ..Options::default()
    });
    app.start();
    app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    assert!(!app.welcome());
    key(&mut app, KeyCode::Esc);
    assert!(!app.welcome(), "not on the way back either");
}

#[test]
fn the_help_scrolls_and_any_other_key_closes_it() {
    let mut app = connected(Options::default());
    key(&mut app, KeyCode::Char('?'));
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('k'));
    assert!(matches!(app.overlay, Some(Overlay::Help(1))));
    key(&mut app, KeyCode::Char('x'));
    assert!(app.overlay.is_none());
}

#[test]
fn b_switches_the_side_bar_beside_other_views() {
    let mut app = instances(Options::default());
    assert!(app.sidebar);
    key(&mut app, KeyCode::Char('b'));
    assert!(!app.sidebar);
    assert_eq!(top_list(&app).kind, Kind::Ec2Instances, "the list stays");
    key(&mut app, KeyCode::Char('b'));
    assert!(app.sidebar);
}

#[test]
fn the_side_bar_counts_when_cloudeck_starts_with_a_list() {
    let mut app = app(Options {
        profile_arg: Some("prod".into()),
        start: Some("s3".into()),
        ..Options::default()
    });
    app.start();
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    assert_eq!(top_list(&app).kind, Kind::S3Buckets);
    let kinds: Vec<Kind> = list_requests(&effects)
        .into_iter()
        .map(|(kind, ..)| kind)
        .collect();
    assert!(kinds.contains(&Kind::Ec2Instances), "the side bar's counts");

    let mut app = app_without_side_bar(Options {
        profile_arg: Some("prod".into()),
        start: Some("s3".into()),
        ..Options::default()
    });
    let effects = app.update(Msg::Identity {
        generation: 1,
        result: Ok(identity()),
    });
    assert_eq!(list_requests(&effects).len(), 1, "only the list");
}

fn app_without_side_bar(options: Options) -> App {
    let mut app = app(options);
    app.sidebar = false;
    app.start();
    app
}

#[test]
fn the_side_bar_puts_each_group_above_its_rows() {
    let mut app = connected(Options::default());
    let View::Services(services) = app.view() else {
        panic!("the start page");
    };
    let lines = services.lines();
    assert_eq!(lines[0], SidebarLine::Group("Compute"));
    assert_eq!(lines[1], SidebarLine::Row(0));
    let groups = lines
        .iter()
        .filter(|line| matches!(line, SidebarLine::Group(_)))
        .count();
    assert_eq!(groups, super::views::GROUPS.len());
    assert_eq!(lines.len(), services.rows.len() + groups);
    // the last row
    key(&mut app, KeyCode::Char('G'));
    let View::Services(services) = app.view() else {
        panic!("the start page");
    };
    assert_eq!(services.rows[services.selected].kind, Kind::TagKeys);
}

#[test]
fn enter_drills_down_and_escape_goes_back() {
    let mut app = instances(Options::default());
    assert_eq!(top_list(&app).items.len(), 4);
    // shop-web-1 → its security groups
    let effects = key(&mut app, KeyCode::Enter);
    let [(kind, scope, None)] = &list_requests(&effects)[..] else {
        panic!("one first page");
    };
    let (kind, scope) = (*kind, scope.clone());
    assert_eq!(kind, Kind::Ec2SecurityGroups);
    assert_eq!(
        scope,
        Scope::SecurityGroups(vec![
            "sg-0web00000000001".into(),
            "sg-0ssm00000000003".into()
        ])
    );
    assert_eq!(top_list(&app).title, "shop-web-1 › Security Groups");
    answer(&mut app, &effects);
    assert_eq!(top_list(&app).items.len(), 2);

    key(&mut app, KeyCode::Esc);
    assert_eq!(top_list(&app).kind, Kind::Ec2Instances);
    key(&mut app, KeyCode::Char('q'));
    assert!(matches!(app.view(), View::Services(_)));
    assert!(!app.should_quit);
    key(&mut app, KeyCode::Char('q'));
    assert!(app.should_quit);
}

#[test]
fn the_next_page_loads_at_the_end_of_the_list() {
    let mut app = instances(Options::default());
    let id = app.view().id();
    let mut page = demo_page(Kind::Ec2Instances, &Scope::Region);
    page.next = Some("page-2".into());
    app.update(Msg::Fetched {
        generation: app.generation,
        view: id,
        response: Box::new(Response::List {
            kind: Kind::Ec2Instances,
            continued: false,
            result: Ok(page),
        }),
    });
    assert!(list_requests(&keys(&mut app, "jj")).is_empty());
    let effects = keys(&mut app, "j");
    assert_eq!(
        list_requests(&effects),
        [(Kind::Ec2Instances, Scope::Region, Some("page-2".into()))]
    );
}

#[test]
fn answers_for_a_closed_view_are_dropped() {
    let mut app = instances(Options::default());
    let effects = key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    answer(&mut app, &effects);
    assert_eq!(top_list(&app).kind, Kind::Ec2Instances);
    assert_eq!(top_list(&app).items.len(), 4, "the instances are untouched");
}

#[test]
fn lists_reload_on_their_own() {
    let mut app = instances(Options::default());
    let every = cloudeck_core::catalog::info(Kind::Ec2Instances)
        .refresh_secs
        .unwrap()
        * TICKS_PER_SECOND;
    let mut reloads = 0;
    for _ in 0..every {
        reloads += list_requests(&tick(&mut app)).len();
    }
    assert_eq!(reloads, 1);
}

#[test]
fn commands_jump_to_a_list() {
    let mut app = instances(Options::default());
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char(':'));
    let effects = keys(&mut app, "s");
    assert!(effects.is_empty());
    let effects = key(&mut app, KeyCode::Enter);
    assert_eq!(
        list_requests(&effects)[0].0,
        Kind::Ec2SecurityGroups,
        ":s suggests sg first"
    );
    assert_eq!(app.views.len(), 2, "a new path from the start page");

    key(&mut app, KeyCode::Char(':'));
    keys(&mut app, "nothing");
    key(&mut app, KeyCode::Enter);
    assert!(
        app.notice
            .as_ref()
            .unwrap()
            .text
            .contains("unknown command")
    );
}

#[test]
fn the_filter_takes_every_key() {
    let mut app = instances(Options::default());
    keys(&mut app, "/q");
    assert!(!app.should_quit);
    assert_eq!(top_list(&app).filter, "q");
    key(&mut app, KeyCode::Esc);
    assert_eq!(top_list(&app).filter, "");
    keys(&mut app, "/bast");
    key(&mut app, KeyCode::Enter);
    assert_eq!(top_list(&app).selected_item().unwrap().name, "bastion");
    key(&mut app, KeyCode::Esc);
    assert_eq!(top_list(&app).filter, "", "esc clears a kept filter first");
    assert_eq!(top_list(&app).kind, Kind::Ec2Instances);
}

#[test]
fn details_and_raw_json() {
    let mut app = instances(Options::default());
    let effects = keys(&mut app, "d");
    assert!(matches!(
        requests(&effects)[..],
        [(_, Request::Describe { .. })]
    ));
    let effects = keys(&mut app, "J");
    assert!(matches!(requests(&effects)[..], [(_, Request::Raw { .. })]));
    assert!(keys(&mut app, "JJ").is_empty(), "asked once");
}

// ---------- actions ----------

fn select(app: &mut App, name: &str) {
    let View::List(list) = app.view_mut() else {
        panic!("a list");
    };
    let position = list
        .visible()
        .iter()
        .position(|&index| list.items[index].name == name)
        .unwrap();
    list.selected = position;
}

#[test]
fn stopping_on_a_protected_profile_needs_the_name_typed() {
    let mut app = instances(Options {
        config: Config {
            protected_profiles: vec!["prod".into()],
            ..Config::default()
        },
        ..Options::default()
    });
    key(&mut app, KeyCode::Char('a'));
    let Some(Overlay::Actions(menu)) = &app.overlay else {
        panic!("the menu");
    };
    let stop = menu
        .specs
        .iter()
        .position(|spec| spec.action == Action::Stop)
        .unwrap();
    for _ in 0..stop {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    let Some(Overlay::Confirm(confirm)) = &app.overlay else {
        panic!("asks first");
    };
    assert_eq!(
        confirm.confirmation,
        Confirmation::TypeName("shop-web-1".into())
    );
    assert!(
        confirm
            .lines
            .iter()
            .any(|line| line.contains("i-0a1b2c3d4e5f60001"))
    );

    keys(&mut app, "shop-web-");
    assert!(key(&mut app, KeyCode::Enter).is_empty());
    let effects = keys(&mut app, "1");
    assert!(effects.is_empty());
    let effects = key(&mut app, KeyCode::Enter);
    let [(view, Request::Act(pending))] = requests(&effects)[..] else {
        panic!("runs: {effects:?}");
    };
    assert_eq!(pending.spec.action, Action::Stop);

    let effects = app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Act {
            pending: pending.clone(),
            result: Ok(Outcome::message("Stopping shop-web-1")),
        }),
    });
    let Some(Effect::Record(entry)) = effects.first() else {
        panic!("logged: {effects:?}");
    };
    assert_eq!(entry.action, "stop");
    assert_eq!(entry.target, "EC2 instances i-0a1b2c3d4e5f60001");
    assert_eq!(entry.outcome, "ok: Stopping shop-web-1");
    assert_eq!(list_requests(&effects).len(), 1, "the list is read again");
    assert_eq!(app.notice.as_ref().unwrap().text, "Stopping shop-web-1");
}

#[test]
fn an_open_profile_asks_yes_or_no() {
    let mut app = instances(Options::default());
    let stop = |app: &mut App| {
        key(app, KeyCode::Char('a'));
        let Some(Overlay::Actions(menu)) = &app.overlay else {
            panic!("the menu");
        };
        let index = menu
            .specs
            .iter()
            .position(|spec| spec.action == Action::Reboot)
            .unwrap();
        for _ in 0..index {
            key(app, KeyCode::Down);
        }
        key(app, KeyCode::Enter);
    };
    stop(&mut app);
    let Some(Overlay::Confirm(confirm)) = &app.overlay else {
        panic!("asks first");
    };
    assert_eq!(confirm.confirmation, Confirmation::YesNo);
    assert!(keys(&mut app, "n").is_empty());
    stop(&mut app);
    assert!(matches!(
        requests(&keys(&mut app, "y"))[..],
        [(_, Request::Act(_))]
    ));
}

#[test]
fn a_failed_action_is_logged_and_shown() {
    let mut app = instances(Options::default());
    select(&mut app, "shop-worker");
    let item = top_list(&app).selected_item().unwrap().clone();
    let spec = cloudeck_core::catalog::actions(Kind::Ec2Instances, &Scope::Region, &item)
        .into_iter()
        .find(|spec| spec.action == Action::Start)
        .unwrap();
    let pending = Pending {
        kind: Kind::Ec2Instances,
        scope: Scope::Region,
        item,
        spec,
        inputs: vec![],
        view: app.view().id(),
    };
    let effects = app.update(Msg::Fetched {
        generation: app.generation,
        view: pending.view,
        response: Box::new(Response::Act {
            pending: Box::new(pending),
            result: Err(BackendError::Other("UnauthorizedOperation: no".into())),
        }),
    });
    let Some(Effect::Record(entry)) = effects.first() else {
        panic!("logged");
    };
    assert_eq!(entry.outcome, "failed: UnauthorizedOperation: no");
    assert_eq!(app.notice.as_ref().unwrap().kind, NoticeKind::Error);
}

#[test]
fn forms_ask_before_the_action_runs() {
    let mut app = connected(Options::default());
    let effects = app.run_command("s3").unwrap();
    answer(&mut app, &effects);
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, &effects);
    select(&mut app, "index.html");
    keys(&mut app, "D");
    let Some(Overlay::Form(form)) = &app.overlay else {
        panic!("asks where to save");
    };
    assert_eq!(form.pending.inputs, ["~/Downloads/index.html"]);
    key(&mut app, KeyCode::Backspace);
    keys(&mut app, "x");
    let effects = key(&mut app, KeyCode::Enter);
    let [(_, Request::Act(pending))] = requests(&effects)[..] else {
        panic!("a download needs no confirmation: {effects:?}");
    };
    assert_eq!(pending.inputs, ["~/Downloads/index.htmx"]);
}

#[test]
fn read_only_blocks_changes_and_shells_but_not_reading() {
    let mut app = instances(Options {
        read_only: true,
        ..Options::default()
    });
    assert!(keys(&mut app, "s").is_empty(), "no shell");
    key(&mut app, KeyCode::Char('a'));
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Enter);
    assert!(app.overlay.is_none());
    assert!(app.notice.as_ref().unwrap().text.contains("read-only"));
    // copying the ID changes nothing in AWS
    assert_eq!(
        keys(&mut app, "y"),
        [Effect::Copy("i-0a1b2c3d4e5f60001".into())]
    );
}

#[test]
fn shells_and_containers() {
    let mut app = instances(Options::default());
    let target = Target {
        profile: "prod".into(),
        region: "eu-central-1".into(),
    };
    assert_eq!(
        keys(&mut app, "s"),
        [Effect::Shell {
            target: target.clone(),
            shell: Shell::Instance {
                id: "i-0a1b2c3d4e5f60001".into(),
                command: None,
            },
        }]
    );
    let effects = keys(&mut app, "c");
    assert_eq!(
        list_requests(&effects),
        [(
            Kind::Ec2Containers,
            Scope::Instance("i-0a1b2c3d4e5f60001".into()),
            None
        )]
    );
    answer(&mut app, &effects);
    assert_eq!(
        keys(&mut app, "s"),
        [Effect::Shell {
            target,
            shell: Shell::Instance {
                id: "i-0a1b2c3d4e5f60001".into(),
                command: Some("sudo docker exec -it shop-api-1 sh".into()),
            },
        }]
    );
    let effects = keys(&mut app, "l");
    assert!(matches!(
        &requests(&effects)[..],
        [(_, Request::Logs { source: LogSource::Container { container, .. }, since: None, .. })]
            if container == "shop-api-1"
    ));
}

// ---------- logs ----------

/// Connected, the log groups open.
fn log_groups() -> App {
    let mut app = connected(Options::default());
    let effects = app.run_command("logs").unwrap();
    answer(&mut app, &effects);
    app
}

fn top_logs(app: &App) -> &LogsView {
    match app.view() {
        View::Logs(logs) => logs,
        other => panic!("not a log: {other:?}"),
    }
}

#[test]
fn enter_on_a_stream_shows_its_events() {
    let mut app = log_groups();
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, &effects);
    let effects = key(&mut app, KeyCode::Enter);
    let [
        (
            _,
            Request::Logs {
                source,
                since: None,
                start,
                pattern: None,
            },
        ),
    ] = &requests(&effects)[..]
    else {
        panic!("reads the events: {effects:?}");
    };
    assert_eq!(
        *source,
        LogSource::CloudWatch {
            group: "/aws/lambda/shop-image-resize".into(),
            stream: Some(top_list_item_before(&app)),
        }
    );
    assert_eq!(*start, now() - jiff::SignedDuration::from_mins(30));
}

/// The stream the events view was opened for: the first of the list below it.
fn top_list_item_before(app: &App) -> String {
    match &app.views[app.views.len() - 2] {
        View::List(list) => list.items[0].id.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_function_shows_the_events_of_its_log_group() {
    let mut app = connected(Options::default());
    let effects = app.run_command("lambda").unwrap();
    answer(&mut app, &effects);
    let effects = keys(&mut app, "l");
    assert!(matches!(
        &requests(&effects)[..],
        [(_, Request::Logs { source: LogSource::CloudWatch { group, stream: None }, .. })]
            if group == "/aws/lambda/shop-image-resize"
    ));
}

#[test]
fn a_task_has_its_own_log_stream_and_a_shell_through_ecs_exec() {
    let mut app = connected(Options::default());
    let effects = app.run_command("ecs").unwrap();
    let effects = answer(&mut app, &effects);
    assert!(effects.is_empty());
    // cluster → services → tasks
    let effects = key(&mut app, KeyCode::Enter);
    answer(&mut app, &effects);
    let effects = key(&mut app, KeyCode::Enter);
    assert_eq!(
        list_requests(&effects),
        [(
            Kind::EcsTasks,
            Scope::Service {
                cluster: "arn:aws:ecs:eu-central-1:111122223333:cluster/shop".into(),
                service: "shop-api".into(),
            },
            None
        )]
    );
    answer(&mut app, &effects);
    let effects = keys(&mut app, "l");
    assert!(matches!(
        &requests(&effects)[..],
        [(_, Request::Logs { source: LogSource::CloudWatch { group, stream: Some(stream) }, .. })]
            if group == "/ecs/shop-api" && stream.starts_with("ecs/api/")
    ));
    key(&mut app, KeyCode::Esc);
    assert!(matches!(
        &keys(&mut app, "s")[..],
        [Effect::Shell { shell: Shell::Task { container, .. }, .. }] if container == "api"
    ));
}

#[test]
fn a_user_leads_to_its_access_keys() {
    let mut app = connected(Options::default());
    let effects = app.run_command("iam").unwrap();
    answer(&mut app, &effects);
    let effects = keys(&mut app, "K");
    assert_eq!(
        list_requests(&effects),
        [(Kind::IamAccessKeys, Scope::IamUser("alice".into()), None)]
    );
}

#[test]
fn costs_are_read_only_when_opened_and_again_only_on_request() {
    let mut app = connected(Options::default());
    let View::Services(services) = app.view() else {
        panic!("the service list first");
    };
    for row in &services.rows {
        let paid = cloudeck_core::catalog::info(row.kind).paid;
        assert_eq!(row.loading || row.page.is_some(), !paid, "{:?}", row.kind);
    }
    let fresh = |effects: &[Effect]| {
        requests(effects)
            .into_iter()
            .filter_map(|(_, request)| match request {
                Request::List { fresh, .. } => Some(*fresh),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let effects = app.run_command("costs").unwrap();
    assert_eq!(fresh(&effects), [false]);
    answer(&mut app, &effects);
    // no reload on its own
    for _ in 0..(10 * 60 * TICKS_PER_SECOND) {
        assert!(tick(&mut app).is_empty());
    }
    assert_eq!(fresh(&keys(&mut app, "r")), [true]);
}

#[test]
fn a_pattern_and_a_longer_range_read_again() {
    let mut app = log_groups();
    keys(&mut app, "l");
    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Logs(Ok(vec![LogLine::parse(
            "2026-11-30T11:59:00Z hello",
        )]))),
    });
    keys(&mut app, "/ERROR");
    assert_eq!(top_logs(&app).pattern, "ERROR");
    let effects = key(&mut app, KeyCode::Enter);
    let [
        (
            _,
            Request::Logs {
                since: None,
                pattern,
                ..
            },
        ),
    ] = &requests(&effects)[..]
    else {
        panic!("from the start, with the pattern: {effects:?}");
    };
    assert_eq!(pattern.as_deref(), Some("ERROR"));
    assert!(top_logs(&app).lines.is_empty());

    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Logs(Ok(vec![]))),
    });
    let effects = keys(&mut app, "h");
    let [(_, Request::Logs { start, .. })] = &requests(&effects)[..] else {
        panic!("further back: {effects:?}");
    };
    assert_eq!(*start, now() - jiff::SignedDuration::from_hours(3));
    // esc clears the pattern before it closes the view
    app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Logs(Ok(vec![]))),
    });
    key(&mut app, KeyCode::Esc);
    assert!(top_logs(&app).pattern.is_empty());
    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.view(), View::List(_)));
}

#[test]
fn a_live_tail_ends_with_its_view() {
    let mut app = log_groups();
    let effects = keys(&mut app, "t");
    let [Effect::Tail { view, group, .. }] = &effects[..] else {
        panic!("starts a session: {effects:?}");
    };
    assert_eq!(group, "/aws/lambda/shop-image-resize");
    let view = *view;
    assert!(top_logs(&app).live);
    assert!(
        app.notice
            .as_ref()
            .unwrap()
            .text
            .contains("billed per minute")
    );
    assert!(tick(&mut app).is_empty(), "a live tail is not read");

    app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Tail(Ok(vec![LogLine::parse(
            "2026-11-30T12:00:00Z START",
        )]))),
    });
    assert_eq!(top_logs(&app).lines.len(), 1);

    assert_eq!(key(&mut app, KeyCode::Esc), [Effect::StopTail { view }]);
    // events that were on their way when the view closed end the session too
    let effects = app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Tail(Ok(vec![]))),
    });
    assert_eq!(effects, [Effect::StopTail { view }]);
}

#[test]
fn switching_the_profile_ends_a_live_tail() {
    let mut app = log_groups();
    let effects = keys(&mut app, "t");
    let [Effect::Tail { view, .. }] = effects[..] else {
        panic!("starts a session");
    };
    key(&mut app, KeyCode::Char('P'));
    keys(&mut app, "/stag");
    let effects = key(&mut app, KeyCode::Enter);
    assert!(effects.contains(&Effect::StopTail { view }));
}

#[test]
fn what_an_action_returns_opens_in_a_window() {
    let mut app = connected(Options::default());
    let effects = app.run_command("lambda").unwrap();
    answer(&mut app, &effects);
    let item = top_list(&app).selected_item().unwrap().clone();
    let spec = cloudeck_core::catalog::actions(Kind::LambdaFunctions, &Scope::Region, &item)
        .into_iter()
        .find(|spec| spec.action == Action::Invoke)
        .unwrap();
    let view = app.view().id();
    app.update(Msg::Fetched {
        generation: app.generation,
        view,
        response: Box::new(Response::Act {
            pending: Box::new(Pending {
                kind: Kind::LambdaFunctions,
                scope: Scope::Region,
                item,
                spec,
                inputs: vec!["{}".into()],
                view,
            }),
            result: Ok(Outcome {
                message: "ran".into(),
                output: Some(("Invoked x".into(), "Status 200".into())),
                ..Outcome::default()
            }),
        }),
    });
    let Some(Overlay::Output(output)) = &app.overlay else {
        panic!("a window");
    };
    assert_eq!(output.text, "Status 200");
    assert_eq!(keys(&mut app, "y"), [Effect::Copy("Status 200".into())]);
    key(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none());
}

#[test]
fn secret_values_are_typed_hidden() {
    let mut app = connected(Options::default());
    let effects = app.run_command("ssm").unwrap();
    answer(&mut app, &effects);
    select(&mut app, "/acme-shop/prod/DB_PASSWORD");
    key(&mut app, KeyCode::Char('a'));
    let Some(Overlay::Actions(menu)) = &app.overlay else {
        panic!("the menu");
    };
    let put = menu
        .specs
        .iter()
        .position(|spec| spec.action == Action::PutValue)
        .unwrap();
    for _ in 0..put {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    let Some(Overlay::Form(form)) = &app.overlay else {
        panic!("a form");
    };
    assert!(form.pending.spec.fields[0].secret);
}

#[test]
fn another_region_keeps_the_list_but_not_its_items() {
    let mut app = instances(Options::default());
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('R'));
    keys(&mut app, "/ireland");
    let effects = key(&mut app, KeyCode::Enter);
    assert_eq!(effects, [check(2, "prod", "eu-west-1")]);
    assert_eq!(app.views.len(), 2);
    assert_eq!(top_list(&app).kind, Kind::Ec2Instances);
    assert!(top_list(&app).items.is_empty());
}

#[test]
fn a_tag_shows_a_whole_project_and_leads_to_each_resource() {
    let mut app = connected(Options::default());
    let effects = app.run_command("tag Project=acme-shop").unwrap();
    assert_eq!(
        list_requests(&effects),
        [(
            Kind::TaggedResources,
            Scope::Tag {
                key: "Project".into(),
                value: Some("acme-shop".into())
            },
            None
        )]
    );
    answer(&mut app, &effects);
    assert!(
        top_list(&app).items.len() > 10,
        "resources of every service"
    );
    // the first one is an instance: its own list opens, filtered to it
    let effects = key(&mut app, KeyCode::Enter);
    assert_eq!(
        list_requests(&effects),
        [(Kind::Ec2Instances, Scope::Region, None)]
    );
    assert_eq!(top_list(&app).filter, "i-0a1b2c3d4e5f60001");

    let effects = app.run_command("tag Project").unwrap();
    assert_eq!(
        list_requests(&effects),
        [(Kind::TagValues, Scope::TagKey("Project".into()), None)]
    );
    assert!(app.run_command("tag =x").is_err());
}

#[test]
fn the_costs_of_a_tag_value_per_service() {
    let mut app = connected(Options::default());
    let effects = app.run_command("tag Project").unwrap();
    answer(&mut app, &effects);
    let effects = keys(&mut app, "$");
    assert_eq!(
        list_requests(&effects),
        [(
            Kind::CostServices,
            Scope::Tag {
                key: "Project".into(),
                value: Some("acme-shop".into())
            },
            None
        )]
    );
}

#[test]
fn marking_and_comparing() {
    let mut app = instances(Options::default());
    assert!(keys(&mut app, "=").is_empty());
    assert!(app.notice.as_ref().unwrap().text.contains("Mark one"));
    keys(&mut app, " ");
    assert_eq!(
        app.marked.as_ref().map(|m| m.item.id.as_str()),
        Some("i-0a1b2c3d4e5f60001")
    );
    assert!(keys(&mut app, "=").is_empty(), "not with itself");
    key(&mut app, KeyCode::Char('j'));
    let effects = keys(&mut app, "=");
    let ids: Vec<String> = requests(&effects)
        .into_iter()
        .filter_map(|(_, request)| match request {
            Request::Describe { item, .. } => Some(item.id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["i-0a1b2c3d4e5f60001", "i-0a1b2c3d4e5f60002"]);
    assert!(matches!(app.view(), View::Compare(_)));
    // another kind cannot be compared with the marked instance
    key(&mut app, KeyCode::Esc);
    let effects = app.run_command("s3").unwrap();
    answer(&mut app, &effects);
    assert!(keys(&mut app, "=").is_empty());
    assert!(app.notice.as_ref().unwrap().text.contains("is marked"));
    // a new account forgets the mark
    app.run_command("profile staging").unwrap();
    assert_eq!(app.marked, None);
}
