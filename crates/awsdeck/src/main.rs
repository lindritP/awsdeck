mod app;

use clap::Parser;

use crate::app::App;

/// A terminal cockpit for AWS: project dashboard plus resource browser.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {}

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    Cli::parse();

    let mut terminal = ratatui::init();
    let result = App::default().run(&mut terminal);
    ratatui::restore();
    result
}
