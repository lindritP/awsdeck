//! The log of one container, read again every few seconds.

use awsdeck_core::model::LogLine;
use crossterm::event::{KeyCode, KeyEvent};
use jiff::Timestamp;

use super::{App, Effect, View};

/// Each read is a command on the server, so not more often than every 5 s.
const LOGS_EVERY: u64 = 50;
const MAX_LINES: usize = 5000;
const PAGE: isize = 20;

#[derive(Debug)]
pub struct LogsView {
    /// The container's name on the server, e.g. `fliesen-office-backend-1`.
    pub container: String,
    /// What the dashboard calls it, e.g. `backend`.
    pub label: String,
    pub lines: Vec<LogLine>,
    /// How many lines are hidden below the screen; 0 follows new lines.
    pub scroll: usize,
    pub wrap: bool,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    next_due: u64,
}

impl LogsView {
    pub fn new(container: String, label: String) -> Self {
        Self {
            container,
            label,
            lines: Vec::new(),
            scroll: 0,
            wrap: true,
            loading: false,
            loaded: false,
            error: None,
            next_due: 0,
        }
    }

    pub fn following(&self) -> bool {
        self.scroll == 0
    }

    pub(super) fn due(&self, tick: u64) -> bool {
        !self.loading && tick >= self.next_due
    }

    pub(super) fn last_at(&self) -> Option<Timestamp> {
        self.lines.iter().rev().find_map(|line| line.at)
    }

    pub(super) fn finish(&mut self, result: Result<Vec<LogLine>, String>, tick: u64) {
        self.loading = false;
        self.loaded = true;
        self.next_due = tick + LOGS_EVERY;
        match result {
            Ok(lines) => {
                self.error = None;
                self.append(lines);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn append(&mut self, lines: Vec<LogLine>) {
        // whoever reads older lines keeps seeing the same ones
        if !self.following() {
            self.scroll += lines.len();
        }
        self.lines.extend(lines);
        if self.lines.len() > MAX_LINES {
            self.lines.drain(..self.lines.len() - MAX_LINES);
        }
        self.scroll = self.scroll.min(self.lines.len().saturating_sub(1));
    }

    /// Positive goes back to older lines.
    pub fn scroll_by(&mut self, delta: isize) {
        let last = self.lines.len().saturating_sub(1) as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, last.max(0)) as usize;
    }
}

impl App {
    pub(super) fn on_logs_key(&mut self, mut logs: LogsView, key: KeyEvent) -> Vec<Effect> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return vec![],
            KeyCode::Char('k') | KeyCode::Up => logs.scroll_by(1),
            KeyCode::Char('j') | KeyCode::Down => logs.scroll_by(-1),
            KeyCode::PageUp => logs.scroll_by(PAGE),
            KeyCode::PageDown => logs.scroll_by(-PAGE),
            KeyCode::Char('g') | KeyCode::Home => logs.scroll = logs.lines.len().saturating_sub(1),
            KeyCode::Char('G' | 'f') | KeyCode::End => logs.scroll = 0,
            KeyCode::Char('w') => logs.wrap = !logs.wrap,
            KeyCode::Char('s') => {
                let container = logs.container.clone();
                self.view = View::Logs(logs);
                return self.open_shell(Some(&container));
            }
            _ => {
                self.view = View::Logs(logs);
                return self.on_global_key(key).unwrap_or_default();
            }
        }
        self.view = View::Logs(logs);
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> LogLine {
        LogLine {
            at: None,
            text: text.into(),
        }
    }

    #[test]
    fn new_lines_do_not_move_what_is_read() {
        let mut logs = LogsView::new("c".into(), "c".into());
        logs.finish(Ok((0..10).map(|n| line(&n.to_string())).collect()), 0);
        logs.scroll_by(3);
        logs.finish(Ok(vec![line("10"), line("11")]), 1);
        assert_eq!(logs.scroll, 5);
        logs.scroll = 0;
        logs.finish(Ok(vec![line("12")]), 2);
        assert!(logs.following());
    }

    #[test]
    fn scrolling_stays_within_the_lines() {
        let mut logs = LogsView::new("c".into(), "c".into());
        logs.scroll_by(5);
        assert_eq!(logs.scroll, 0);
        logs.finish(Ok((0..4).map(|n| line(&n.to_string())).collect()), 0);
        logs.scroll_by(10);
        assert_eq!(logs.scroll, 3);
        logs.scroll_by(-10);
        assert_eq!(logs.scroll, 0);
    }

    #[test]
    fn keeps_at_most_the_newest_lines() {
        let mut logs = LogsView::new("c".into(), "c".into());
        logs.finish(
            Ok((0..MAX_LINES + 10).map(|n| line(&n.to_string())).collect()),
            0,
        );
        assert_eq!(logs.lines.len(), MAX_LINES);
        assert_eq!(logs.lines[0].text, "10");
    }

    #[test]
    fn errors_keep_the_lines() {
        let mut logs = LogsView::new("c".into(), "c".into());
        logs.finish(Ok(vec![line("a")]), 0);
        logs.finish(Err("timeout".into()), 1);
        assert_eq!(logs.lines.len(), 1);
        assert_eq!(logs.error.as_deref(), Some("timeout"));
        assert!(logs.due(1 + LOGS_EVERY));
    }
}
