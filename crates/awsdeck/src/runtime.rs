//! The event loop: draws, waits for the next message, lets the app update, and carries out the effects.

use std::{io, sync::Arc, time::Duration};

use awsdeck_core::{
    audit::ActionLog,
    backend::{Backend, Handover},
};
use color_eyre::Result;
use crossterm::event::{Event, KeyEventKind};
use jiff::Timestamp;
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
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
                target,
                request,
            } => {
                let backend = Arc::clone(&self.backend);
                let sender = sender.clone();
                tokio::spawn(async move {
                    let response = fetch(backend.as_ref(), &target, request).await;
                    let _ = sender.send(Msg::Fetched {
                        generation,
                        response,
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
            Effect::Shell {
                target,
                instance_id,
                command,
            } => {
                let handover = self
                    .backend
                    .shell(&target, &instance_id, command.as_deref());
                let result = self.hand_over(tui, handover).await?;
                let _ = sender.send(Msg::ShellFinished { result });
            }
            Effect::Record(entry) => {
                if let Some(log) = &self.action_log
                    && let Err(error) = log.record(&entry)
                {
                    let _ = sender.send(Msg::ActionLogFailed(format!(
                        "{}: {error}",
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

async fn fetch(
    backend: &dyn Backend,
    target: &awsdeck_core::model::Target,
    request: Request,
) -> Response {
    match request {
        Request::Server { selector } => Response::Server(backend.server(target, &selector).await),
        Request::Host {
            instance_id,
            compose_project,
        } => Response::Host(
            backend
                .host(target, &instance_id, compose_project.as_deref())
                .await,
        ),
        Request::Health { url, expect } => {
            Response::Health(backend.health(&url, expect.as_deref()).await)
        }
        Request::Releases { deploy } => Response::Releases(backend.releases(target, &deploy).await),
        Request::Deployments { deploy } => {
            Response::Deployments(backend.deployments(target, &deploy).await)
        }
        Request::S3Backup { bucket, prefix } => {
            Response::S3Backup(backend.newest_object(target, &bucket, &prefix).await)
        }
        Request::BackupJobs { vault } => {
            Response::BackupJobs(backend.backup_jobs(target, &vault).await)
        }
        Request::Logs {
            instance_id,
            container,
            since,
        } => {
            let result = backend.logs(target, &instance_id, &container, since).await;
            Response::Logs { container, result }
        }
        Request::StartDeploy {
            instance_id,
            deploy,
            release,
        } => {
            let result = backend
                .start_deploy(target, &instance_id, &deploy, &release)
                .await;
            Response::DeployStarted { release, result }
        }
        Request::CommandRun {
            instance_id,
            command_id,
        } => {
            let result = backend.command_run(target, &command_id, &instance_id).await;
            Response::CommandRun { command_id, result }
        }
    }
}
