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
        println!("cloudeck: running {program} {}\n", args.join(" "));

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

    /// Puts `text` into the clipboard: with the system's tool if there is one, else with the terminal (OSC 52), which
    /// also works over SSH in most terminals.
    pub fn copy(&mut self, text: &str) -> io::Result<()> {
        let tools: &[(&str, &[&str])] = &[
            ("pbcopy", &[]),
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ];
        for (program, args) in tools {
            let Ok(mut child) = std::process::Command::new(program)
                .args(*args)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            else {
                continue;
            };
            if let Some(mut stdin) = child.stdin.take() {
                std::io::Write::write_all(&mut stdin, text.as_bytes())?;
            }
            if child.wait()?.success() {
                return Ok(());
            }
        }
        let mut out = stdout();
        std::io::Write::write_all(
            &mut out,
            format!("\x1b]52;c;{}\x07", base64(text.as_bytes())).as_bytes(),
        )?;
        std::io::Write::flush(&mut out)
    }

    pub fn stop(self) -> io::Result<()> {
        execute!(stdout(), DisableMouseCapture)?;
        ratatui::try_restore()
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                encoded.push(ALPHABET[(n >> shift & 63) as usize] as char);
            } else {
                encoded.push('=');
            }
        }
    }
    encoded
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

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn base64_with_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"https://a/b?x=1"), "aHR0cHM6Ly9hL2I/eD0x");
    }
}
