//! The `:` command line with suggestions.

use cloudeck_core::catalog::{self, KindInfo};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{App, Effect, Overlay};

/// Commands that take an argument and are no kinds.
const COMMANDS: [&str; 5] = ["profile", "region", "theme", "q", "quit"];

#[derive(Debug, Default)]
pub struct CommandLine {
    pub input: String,
    pub selected: usize,
}

impl CommandLine {
    /// The kinds that match what was typed; none once it is one of the other commands.
    pub fn suggestions(&self) -> Vec<&'static KindInfo> {
        let word = self.input.split(' ').next().unwrap_or_default();
        if self.input.contains(' ') || COMMANDS.contains(&word) {
            return Vec::new();
        }
        catalog::suggestions(word)
    }

    /// What Enter runs: the highlighted suggestion, or the text as typed.
    fn command(&self) -> String {
        match self.suggestions().get(self.selected) {
            Some(info) if !self.input.is_empty() => info.aliases[0].to_owned(),
            _ => self.input.clone(),
        }
    }
}

impl App {
    pub(super) fn on_command_key(
        &mut self,
        mut command: CommandLine,
        key: KeyEvent,
    ) -> Vec<Effect> {
        let count = command.suggestions().len();
        match key.code {
            KeyCode::Esc => return vec![],
            KeyCode::Enter => {
                let text = command.command();
                if text.trim().is_empty() {
                    return vec![];
                }
                return match self.run_command(&text) {
                    Ok(effects) => effects,
                    Err(error) => {
                        self.notice_error(error);
                        vec![]
                    }
                };
            }
            KeyCode::Tab => {
                if let Some(info) = command.suggestions().get(command.selected) {
                    command.input = info.aliases[0].to_owned();
                    command.selected = 0;
                }
            }
            KeyCode::Down => command.selected = (command.selected + 1).min(count.saturating_sub(1)),
            KeyCode::Up => command.selected = command.selected.saturating_sub(1),
            KeyCode::Backspace => {
                if command.input.pop().is_none() {
                    return vec![];
                }
                command.selected = 0;
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                command.input.clear()
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                command.input.push(c);
                command.selected = 0;
            }
            _ => {}
        }
        self.overlay = Some(Overlay::Command(command));
        vec![]
    }
}
