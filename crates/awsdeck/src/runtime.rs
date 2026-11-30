//! The event loop: draws, waits for the next message, lets the app update, and carries out the effects.

use std::{io, sync::Arc, time::Duration};

use awsdeck_core::backend::{Backend, LoginStep};
use color_eyre::Result;
use crossterm::event::{Event, KeyEventKind};
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
    time::{MissedTickBehavior, interval},
};

use crate::{
    app::{App, Effect, Msg},
    tui::Tui,
    ui,
};

const TICK: Duration = Duration::from_millis(100);

pub async fn run(mut app: App, backend: Arc<dyn Backend>, tui: &mut Tui) -> Result<()> {
    let (sender, mut results) = unbounded_channel();
    let mut ticks = interval(TICK);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut effects = app.start();

    loop {
        for effect in effects.drain(..) {
            perform(effect, &backend, tui, &sender).await?;
        }
        if app.should_quit {
            return Ok(());
        }
        tui.draw(|frame| ui::render(&mut app, frame))?;

        let msg = tokio::select! {
            event = tui.next_event() => match event {
                Some(Event::Key(key)) if key.kind == KeyEventKind::Press => Msg::Key(key),
                Some(Event::Mouse(mouse)) => Msg::Mouse(mouse),
                Some(_) => continue,
                None => return Err(io::Error::other("the terminal stopped sending input").into()),
            },
            Some(msg) = results.recv() => msg,
            _ = ticks.tick() => Msg::Tick,
        };
        effects = app.update(msg);
    }
}

async fn perform(
    effect: Effect,
    backend: &Arc<dyn Backend>,
    tui: &mut Tui,
    sender: &UnboundedSender<Msg>,
) -> io::Result<()> {
    match effect {
        Effect::CheckIdentity {
            generation,
            profile,
            region,
        } => {
            let backend = Arc::clone(backend);
            let sender = sender.clone();
            tokio::spawn(async move {
                let result = backend.identity(&profile, &region).await;
                let _ = sender.send(Msg::Identity { generation, result });
            });
        }
        Effect::Login { profile } => {
            let result = match backend.login(&profile) {
                LoginStep::RunInTerminal { program, args } => {
                    match tui.run_in_terminal(&program, &args).await? {
                        Ok(status) if status.success() => Ok(()),
                        Ok(status) => Err(format!("{program} {status}")),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(format!(
                            "`{program}` not found. Install the AWS CLI v2, e.g. `brew install awscli`"
                        )),
                        Err(error) => Err(format!("cannot start {program}: {error}")),
                    }
                }
                LoginStep::Done => Ok(()),
                LoginStep::Unsupported(reason) => Err(reason),
            };
            if result.is_ok() {
                backend.forget_credentials(&profile);
            }
            let _ = sender.send(Msg::LoginFinished { profile, result });
        }
    }
    Ok(())
}
