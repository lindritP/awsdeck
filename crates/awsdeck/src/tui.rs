//! The terminal: raw mode, alternate screen, mouse, and reading input on its own thread.

use std::{
    io::{self, stdout},
    panic,
    process::ExitStatus,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event},
    execute,
    terminal::{Clear, ClearType, EnterAlternateScreen, enable_raw_mode},
};
use ratatui::{DefaultTerminal, Frame, widgets};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

pub struct Tui {
    terminal: DefaultTerminal,
    input: Input,
}

impl Tui {
    pub fn start() -> io::Result<Self> {
        let terminal = ratatui::try_init()?;
        execute!(stdout(), EnableMouseCapture)?;
        // ratatui's hook restores the screen after a panic, but leaves the mouse captured
        let restore = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            let _ = execute!(stdout(), DisableMouseCapture);
            restore(info);
        }));
        Ok(Self {
            terminal,
            input: Input::spawn(),
        })
    }

    pub fn draw(&mut self, render: impl FnOnce(&mut Frame)) -> io::Result<()> {
        self.terminal.draw(render).map(|_| ())
    }

    pub async fn next_event(&mut self) -> Option<Event> {
        self.input.events.recv().await
    }

    /// Hands the terminal to `program` until it exits, e.g. `aws sso login`. The outer error means
    /// the terminal could not be handed over or taken back, the inner one that the program could
    /// not be started.
    pub async fn run_in_terminal(
        &mut self,
        program: &str,
        args: &[String],
    ) -> io::Result<io::Result<ExitStatus>> {
        // the input thread must not read what the user types for the program
        self.input.pause().await;
        execute!(stdout(), DisableMouseCapture)?;
        ratatui::try_restore()?;
        println!("awsdeck: running {program} {}\n", args.join(" "));

        let status = tokio::process::Command::new(program)
            .args(args)
            .status()
            .await;

        enable_raw_mode()?;
        execute!(
            stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            Clear(ClearType::All)
        )?;
        // ratatui still believes the old frame is on screen and would only draw what changed.
        // `Terminal::clear` would fix that, but asks the terminal for the cursor position, which
        // not every terminal answers in time. An empty frame does the same without asking.
        self.terminal
            .draw(|frame| frame.render_widget(widgets::Clear, frame.area()))?;
        self.input.resume();
        Ok(status)
    }

    pub fn stop(self) -> io::Result<()> {
        execute!(stdout(), DisableMouseCapture)?;
        ratatui::try_restore()
    }
}

/// Reads terminal events on a thread and sends them to the event loop. Can pause, so that a program running in the
/// terminal gets the user's input instead.
struct Input {
    events: UnboundedReceiver<Event>,
    pause_requested: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

const POLL: Duration = Duration::from_millis(50);

impl Input {
    fn spawn() -> Self {
        let (sender, events) = unbounded_channel();
        let pause_requested = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let (requested, acknowledged) = (Arc::clone(&pause_requested), Arc::clone(&paused));
        thread::spawn(move || {
            loop {
                if requested.load(Ordering::SeqCst) {
                    acknowledged.store(true, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                match event::poll(POLL) {
                    Ok(true) => {
                        let Ok(event) = event::read() else { return };
                        if sender.send(event).is_err() {
                            return;
                        }
                    }
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        });
        Self {
            events,
            pause_requested,
            paused,
        }
    }

    /// Returns once the thread has stopped reading.
    async fn pause(&self) {
        self.pause_requested.store(true, Ordering::SeqCst);
        while !self.paused.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn resume(&self) {
        // reset the acknowledgement first: the next pause has to wait for a new one
        self.paused.store(false, Ordering::SeqCst);
        self.pause_requested.store(false, Ordering::SeqCst);
    }
}
