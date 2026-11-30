mod app;
mod picker;
mod runtime;
mod theme;
mod tui;
mod ui;

use std::{env, path::PathBuf, sync::Arc};

use awsdeck_core::{
    audit::ActionLog,
    backend::{AwsBackend, Backend, DemoBackend},
    config::Config,
};
use clap::Parser;
use color_eyre::{Result, eyre::eyre};
use jiff::{Timestamp, tz::TimeZone};

use crate::{
    app::{App, Options},
    runtime::Runtime,
    tui::Tui,
};

/// A terminal UI for AWS in the style of k9s.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The list to start with instead of the services, e.g. ec2, sg, s3
    #[arg(value_name = "LIST")]
    start: Option<String>,

    /// Show made-up profiles and resources instead of real ones
    #[arg(long)]
    demo: bool,

    /// AWS profile to start with [default: default_profile in the settings, AWS_PROFILE, default]
    #[arg(short, long)]
    profile: Option<String>,

    /// AWS region [default: the profile's region]
    #[arg(short, long)]
    region: Option<String>,

    /// Block every action that would change something in AWS (also AWSDECK_READ_ONLY=1)
    #[arg(long)]
    read_only: bool,

    /// Colour theme: terminal, catppuccin, nord, gruvbox, dracula
    #[arg(short, long)]
    theme: Option<String>,

    /// Settings file [default: ~/.config/awsdeck/config.toml]
    #[arg(short, long, env = "AWSDECK_CONFIG")]
    config: Option<PathBuf>,
}

fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();

    let mut config = match cli.config.clone().or_else(Config::default_path) {
        Some(path) => Config::load(&path)?,
        None => Config::default(),
    };
    let theme =
        match cli.theme.as_deref().or(config.theme.as_deref()) {
            Some(name) => Some(theme::by_name(name).ok_or_else(|| {
                eyre!("unknown theme {name:?}, choose one of: {}", theme::names())
            })?),
            None => None,
        };

    let (backend, action_log): (Arc<dyn Backend>, _) = if cli.demo {
        config
            .protected_profiles
            .push(DemoBackend::PROTECTED.into());
        // the demo changes nothing, so it logs nothing
        (Arc::new(DemoBackend::default()), None)
    } else {
        (
            Arc::new(AwsBackend::new()),
            ActionLog::default_path().map(ActionLog::new),
        )
    };
    let env_var = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
    let options = Options {
        profiles: backend.profiles(),
        read_only: cli.read_only
            || config.read_only
            || env_var("AWSDECK_READ_ONLY")
                .is_some_and(|value| !matches!(value.as_str(), "0" | "false" | "no")),
        profile_arg: cli
            .profile
            .or_else(|| cli.demo.then(|| DemoBackend::FIRST_PROFILE.to_owned())),
        region_arg: cli.region,
        env_profile: if cli.demo {
            None
        } else {
            env_var("AWS_PROFILE")
        },
        env_region: env_var("AWS_REGION").or_else(|| env_var("AWS_DEFAULT_REGION")),
        start: cli.start,
        demo: cli.demo,
        theme,
        config,
        now: Timestamp::now(),
        time_zone: Some(TimeZone::system()),
    };
    let app = App::new(options);
    let runtime = Runtime {
        backend,
        action_log,
        tails: Default::default(),
    };

    tokio::runtime::Runtime::new()?.block_on(async {
        // Ctrl+C reaches awsdeck as a key; as a signal it only comes while a program like `aws sso login` has the
        // terminal, and then it is meant for that program alone
        tokio::spawn(async { while tokio::signal::ctrl_c().await.is_ok() {} });
        let mut tui = Tui::start()?;
        let result = runtime.run(app, &mut tui).await;
        tui.stop()?;
        result
    })
}
