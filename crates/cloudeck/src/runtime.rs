//! The event loop: draws, waits for the next message, lets the app update, and carries out the effects.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use cloudeck_core::{
    audit::ActionLog,
    backend::{Backend, Handover},
    model::Target,
};
use color_eyre::Result;
use crossterm::event::{Event, KeyEventKind};
use jiff::Timestamp;
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
    task::AbortHandle,
    time::{MissedTickBehavior, interval},
};

use crate::{
    app::{App, Effect, Msg, Request, Response},
    tui::Tui,
    ui,
};

const TICK: Duration = Duration::from_millis(100);

pub struct Runtime {
    pub backend: Arc<dyn Backend>,
    pub action_log: Option<ActionLog>,
    /// The running Live Tail sessions, by view.
    pub tails: Mutex<HashMap<u64, AbortHandle>>,
}

impl Runtime {
    pub async fn run(&self, mut app: App, tui: &mut Tui) -> Result<()> {
        let (sender, mut results) = unbounded_channel();
        let mut ticks = interval(TICK);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut effects = app.start();

        loop {
            for effect in effects.drain(..) {
                self.perform(effect, tui, &sender).await?;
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
                _ = ticks.tick() => Msg::Tick { now: Timestamp::now() },
            };
            effects = app.update(msg);
        }
    }

    async fn perform(
        &self,
        effect: Effect,
        tui: &mut Tui,
        sender: &UnboundedSender<Msg>,
    ) -> io::Result<()> {
        match effect {
            Effect::CheckIdentity {
                generation,
                profile,
                region,
            } => {
                let backend = Arc::clone(&self.backend);
                let sender = sender.clone();
                tokio::spawn(async move {
                    let result = backend.identity(&profile, &region).await;
                    let _ = sender.send(Msg::Identity { generation, result });
                });
            }
            Effect::Fetch {
                generation,
                view,
                target,
                request,
            } => {
                let backend = Arc::clone(&self.backend);
                let sender = sender.clone();
                tokio::spawn(async move {
                    let response = fetch(backend.as_ref(), &target, *request).await;
                    let _ = sender.send(Msg::Fetched {
                        generation,
                        view,
                        response: Box::new(response),
                    });
                });
            }
            Effect::Login { profile } => {
                let result = self.hand_over(tui, self.backend.login(&profile)).await?;
                if result.is_ok() {
                    self.backend.forget_credentials(&profile);
                }
                let _ = sender.send(Msg::LoginFinished { profile, result });
            }
            Effect::Shell { target, shell } => {
                let handover = self.backend.shell(&target, &shell);
                let result = self.hand_over(tui, handover).await?;
                let _ = sender.send(Msg::Finished { result });
            }
            Effect::Tail {
                generation,
                view,
                target,
                group,
            } => {
                let backend = Arc::clone(&self.backend);
                let sender = sender.clone();
                let task = tokio::spawn(async move {
                    let send = |result| {
                        sender.send(Msg::Fetched {
                            generation,
                            view,
                            response: Box::new(Response::Tail(result)),
                        })
                    };
                    match backend.live_tail(&target, &group).await {
                        Ok(mut events) => {
                            while let Some(batch) = events.recv().await {
                                if send(batch).is_err() {
                                    return;
                                }
                            }
                        }
                        Err(error) => {
                            let _ = send(Err(error));
                        }
                    }
                });
                self.tails
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(view, task.abort_handle());
            }
            // dropping the receiver in the aborted task ends the session at AWS
            Effect::StopTail { view } => {
                if let Some(task) = self
                    .tails
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&view)
                {
                    task.abort();
                }
            }
            Effect::Copy(text) => {
                if let Err(error) = tui.copy(&text) {
                    let _ = sender.send(Msg::Failed(format!(
                        "Cannot copy: {error}. The text: {text}"
                    )));
                }
            }
            Effect::Record(entry) => {
                if let Some(log) = &self.action_log
                    && let Err(error) = log.record(&entry)
                {
                    let _ = sender.send(Msg::Failed(format!(
                        "Cannot write the action log {}: {error}",
                        log.path().display()
                    )));
                }
            }
        }
        Ok(())
    }

    /// Runs a program that needs the terminal. The outer error is about the terminal, the inner one about the
    /// program.
    async fn hand_over(&self, tui: &mut Tui, handover: Handover) -> io::Result<Result<(), String>> {
        Ok(match handover {
            Handover::Run { program, args } => match tui.run_in_terminal(&program, &args).await? {
                Ok(status) if status.success() => Ok(()),
                Ok(status) => Err(format!("{program} {status}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Err(format!(
                    "`{program}` not found. Install the AWS CLI v2, e.g. `brew install awscli`"
                )),
                Err(error) => Err(format!("cannot start {program}: {error}")),
            },
            Handover::Done => Ok(()),
            Handover::Unsupported(reason) => Err(reason),
        })
    }
}

async fn fetch(backend: &dyn Backend, target: &Target, request: Request) -> Response {
    match request {
        Request::List {
            kind,
            scope,
            token,
            fresh,
        } => {
            if fresh {
                backend.forget_cached(target, kind, &scope);
            }
            let continued = token.is_some();
            let result = backend.list(target, kind, &scope, token).await;
            Response::List {
                kind,
                continued,
                result,
            }
        }
        Request::Describe { kind, scope, item } => Response::Describe {
            result: backend.describe(target, kind, &scope, &item).await,
            id: item.id,
        },
        Request::Raw { kind, scope, item } => {
            Response::Raw(backend.raw(target, kind, &scope, &item).await)
        }
        Request::Act(pending) => {
            let result = backend
                .act(
                    target,
                    pending.kind,
                    &pending.scope,
                    &pending.item,
                    pending.spec.action,
                    &pending.inputs,
                )
                .await;
            Response::Act { pending, result }
        }
        Request::Logs {
            source,
            since,
            start,
            pattern,
        } => Response::Logs(
            backend
                .logs(target, &source, since, start, pattern.as_deref())
                .await,
        ),
    }
}
