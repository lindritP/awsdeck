//! The question before an action changes something in AWS.

use cloudeck_core::guard::Confirmation;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::Pending;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Open,
    Accepted,
    Cancelled,
}

#[derive(Debug)]
pub struct Confirm {
    pub title: String,
    /// What exactly will happen.
    pub lines: Vec<String>,
    pub confirmation: Confirmation,
    /// What the user typed so far, for [`Confirmation::TypeName`].
    pub input: String,
    pub pending: Pending,
}

impl Confirm {
    pub fn new(
        title: &str,
        lines: Vec<String>,
        confirmation: Confirmation,
        pending: Pending,
    ) -> Self {
        Self {
            title: title.to_owned(),
            lines,
            confirmation,
            input: String::new(),
            pending,
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Outcome {
        if key.code == KeyCode::Esc {
            return Outcome::Cancelled;
        }
        match &self.confirmation {
            Confirmation::YesNo => match key.code {
                KeyCode::Char('y') | KeyCode::Enter => Outcome::Accepted,
                KeyCode::Char('n' | 'q') => Outcome::Cancelled,
                _ => Outcome::Open,
            },
            Confirmation::TypeName(name) => match key.code {
                KeyCode::Enter if self.input == *name => Outcome::Accepted,
                KeyCode::Backspace => {
                    self.input.pop();
                    Outcome::Open
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.input.push(c);
                    Outcome::Open
                }
                _ => Outcome::Open,
            },
        }
    }

    /// Whether Enter would confirm now.
    pub fn ready(&self) -> bool {
        match &self.confirmation {
            Confirmation::YesNo => true,
            Confirmation::TypeName(name) => self.input == *name,
        }
    }
}

#[cfg(test)]
mod tests {
    use cloudeck_core::resource::{Action, ActionSpec, Effect, Item, Kind, Scope};

    use super::*;

    fn press(confirm: &mut Confirm, code: KeyCode) -> Outcome {
        confirm.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn confirm(confirmation: Confirmation) -> Confirm {
        let pending = Pending {
            kind: Kind::Ec2Instances,
            scope: Scope::Region,
            item: Item::new("i-1", "abc", vec![]),
            spec: ActionSpec::new(Action::Stop, "stop", Effect::Api),
            inputs: vec![],
            view: 1,
        };
        Confirm::new("Stop", vec![], confirmation, pending)
    }

    #[test]
    fn yes_or_no() {
        assert_eq!(
            press(&mut confirm(Confirmation::YesNo), KeyCode::Char('y')),
            Outcome::Accepted
        );
        assert_eq!(
            press(&mut confirm(Confirmation::YesNo), KeyCode::Enter),
            Outcome::Accepted
        );
        assert_eq!(
            press(&mut confirm(Confirmation::YesNo), KeyCode::Char('n')),
            Outcome::Cancelled
        );
        assert_eq!(
            press(&mut confirm(Confirmation::YesNo), KeyCode::Char('x')),
            Outcome::Open
        );
    }

    #[test]
    fn the_name_must_be_typed_exactly() {
        let mut confirm = confirm(Confirmation::TypeName("abc".into()));
        assert_eq!(press(&mut confirm, KeyCode::Enter), Outcome::Open);
        for c in "abd".chars() {
            press(&mut confirm, KeyCode::Char(c));
        }
        assert!(!confirm.ready());
        assert_eq!(press(&mut confirm, KeyCode::Enter), Outcome::Open);
        press(&mut confirm, KeyCode::Backspace);
        press(&mut confirm, KeyCode::Char('c'));
        assert!(confirm.ready());
        assert_eq!(press(&mut confirm, KeyCode::Enter), Outcome::Accepted);
    }

    #[test]
    fn escape_always_cancels() {
        let mut confirm = confirm(Confirmation::TypeName("abc".into()));
        press(&mut confirm, KeyCode::Char('a'));
        assert_eq!(press(&mut confirm, KeyCode::Esc), Outcome::Cancelled);
    }
}
