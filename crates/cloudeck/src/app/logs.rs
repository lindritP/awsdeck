//! Log lines: of a Docker container on an instance, of a CloudWatch log group or stream, or a Live Tail session.

use cloudeck_core::model::{LogLine, LogSource};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use jiff::Timestamp;

use super::{App, Effect, View};

/// Each read of a container is a command on the instance, so not more often than every 5 s.
const LOGS_EVERY: u64 = 50;
const MAX_LINES: usize = 5000;
const PAGE: isize = 20;
/// How far back the first read of a CloudWatch log goes, in minutes; `h` steps through them.
pub const RANGES: [i64; 5] = [30, 60 * 3, 60 * 24, 60 * 24 * 7, 60 * 24 * 30];

#[derive(Debug)]
pub struct LogsView {
    pub id: u64,
    pub source: LogSource,
    pub label: String,
    pub lines: Vec<LogLine>,
    /// How many lines are hidden below the screen; 0 follows new lines.
    pub scroll: usize,
    pub wrap: bool,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    /// CloudWatch Live Tail: events arrive as they come instead of being read.
    pub live: bool,
    /// A CloudWatch filter pattern; for containers a text the shown lines contain.
    pub pattern: String,
    /// The pattern is being typed.
    pub editing: bool,
    /// Index into [`RANGES`].
    pub range: usize,
    next_due: u64,
}

impl LogsView {
    pub fn new(id: u64, source: LogSource, label: String) -> Self {
        Self {
            id,
            source,
            label,
            lines: Vec::new(),
            scroll: 0,
            wrap: true,
            loading: false,
            loaded: false,
            error: None,
            live: false,
            pattern: String::new(),
            editing: false,
            range: 0,
            next_due: 0,
        }
    }

    pub fn live_tail(id: u64, group: String) -> Self {
        Self {
            live: true,
            loaded: true,
            ..Self::new(
                id,
                LogSource::CloudWatch {
                    group: group.clone(),
                    stream: None,
                },
                group,
            )
        }
    }

    pub fn is_cloudwatch(&self) -> bool {
        matches!(self.source, LogSource::CloudWatch { .. })
    }

    pub fn following(&self) -> bool {
        self.scroll == 0
    }

    pub fn minutes(&self) -> i64 {
        RANGES[self.range]
    }

    /// The lines to show: for containers only those with the pattern, CloudWatch filtered them already.
    pub fn shown(&self) -> Vec<&LogLine> {
        let needle = self.pattern.to_lowercase();
        self.lines
            .iter()
            .filter(|line| {
                self.is_cloudwatch()
                    || needle.is_empty()
                    || line.text.to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub(super) fn due(&self, tick: u64) -> bool {
        !self.live && !self.loading && tick >= self.next_due
    }

    pub(super) fn reschedule(&mut self) {
        self.loading = false;
        self.next_due = 0;
    }

    /// Everything again from the start, e.g. with another pattern.
    fn reload(&mut self) {
        self.lines.clear();
        self.scroll = 0;
        self.loaded = false;
        self.reschedule();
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
    pub(super) fn on_logs_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let View::Logs(logs) = self.view_mut() else {
            return vec![];
        };
        if logs.editing {
            match key.code {
                KeyCode::Enter => {
                    logs.editing = false;
                    if logs.is_cloudwatch() && !logs.live {
                        logs.reload();
                    }
                }
                KeyCode::Esc => {
                    logs.editing = false;
                    logs.pattern.clear();
                    if logs.is_cloudwatch() && !logs.live {
                        logs.reload();
                    }
                }
                KeyCode::Backspace => {
                    logs.pattern.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    logs.pattern.clear()
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    logs.pattern.push(c)
                }
                _ => {}
            }
            return self.poll();
        }
        match key.code {
            KeyCode::Char('k') | KeyCode::Up => logs.scroll_by(1),
            KeyCode::Char('j') | KeyCode::Down => logs.scroll_by(-1),
            KeyCode::PageUp => logs.scroll_by(PAGE),
            KeyCode::PageDown => logs.scroll_by(-PAGE),
            KeyCode::Char('g') | KeyCode::Home => logs.scroll = logs.lines.len().saturating_sub(1),
            KeyCode::Char('G' | 'f') | KeyCode::End => logs.scroll = 0,
            KeyCode::Char('w') => logs.wrap = !logs.wrap,
            KeyCode::Char('/') => logs.editing = true,
            KeyCode::Char('h') if logs.is_cloudwatch() && !logs.live => {
                logs.range = (logs.range + 1) % RANGES.len();
                logs.reload();
                return self.poll();
            }
            _ => {}
        }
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

    fn logs() -> LogsView {
        LogsView::new(
            1,
            LogSource::Container {
                instance: "i-1".into(),
                container: "c".into(),
            },
            "c".into(),
        )
    }

    #[test]
    fn new_lines_do_not_move_what_is_read() {
        let mut logs = logs();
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
        let mut logs = logs();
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
        let mut logs = logs();
        logs.finish(
            Ok((0..MAX_LINES + 10).map(|n| line(&n.to_string())).collect()),
            0,
        );
        assert_eq!(logs.lines.len(), MAX_LINES);
        assert_eq!(logs.lines[0].text, "10");
    }

    #[test]
    fn errors_keep_the_lines() {
        let mut logs = logs();
        logs.finish(Ok(vec![line("a")]), 0);
        logs.finish(Err("timeout".into()), 1);
        assert_eq!(logs.lines.len(), 1);
        assert_eq!(logs.error.as_deref(), Some("timeout"));
        assert!(logs.due(1 + LOGS_EVERY));
    }

    #[test]
    fn container_lines_are_filtered_here() {
        let mut logs = logs();
        logs.finish(
            Ok(vec![
                line("GET /a 200"),
                line("ERROR boom"),
                line("GET /b 500"),
            ]),
            0,
        );
        logs.pattern = "get".into();
        assert_eq!(logs.shown().len(), 2);
    }

    #[test]
    fn a_live_tail_is_never_read() {
        let logs = LogsView::live_tail(1, "/aws/lambda/x".into());
        assert!(!logs.due(1000));
    }
}
