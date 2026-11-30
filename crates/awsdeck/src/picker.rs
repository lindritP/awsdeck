//! A list to choose one item from, with a filter: the profile and region pickers.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerItem {
    /// What choosing the item returns.
    pub value: String,
    pub label: String,
    pub detail: String,
    /// Shown in the danger colour, e.g. `protected`.
    pub tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Chosen(String),
    Closed,
    /// A key the picker has no use for, e.g. `l` to log in with the highlighted profile.
    Unhandled(char),
}

#[derive(Debug)]
pub struct Picker {
    pub title: &'static str,
    items: Vec<PickerItem>,
    pub filter: String,
    pub filtering: bool,
    /// Indices into `items` that match the filter.
    visible: Vec<usize>,
    pub state: ListState,
}

const PAGE: isize = 10;

impl Picker {
    pub fn new(title: &'static str, items: Vec<PickerItem>, current: Option<&str>) -> Self {
        let selected = current
            .and_then(|value| items.iter().position(|item| item.value == value))
            .unwrap_or(0);
        let visible = (0..items.len()).collect();
        let state = ListState::default().with_selected((!items.is_empty()).then_some(selected));
        Self {
            title,
            items,
            filter: String::new(),
            filtering: false,
            visible,
            state,
        }
    }

    pub fn visible(&self) -> impl Iterator<Item = &PickerItem> {
        self.visible.iter().map(|&index| &self.items[index])
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }

    pub fn selected(&self) -> Option<&PickerItem> {
        let index = *self.visible.get(self.state.selected()?)?;
        Some(&self.items[index])
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-PAGE),
            KeyCode::PageDown => self.move_by(PAGE),
            KeyCode::Enter => return self.choose(),
            KeyCode::Esc if self.filtering => self.set_filter(String::new(), false),
            KeyCode::Esc => return Outcome::Closed,
            KeyCode::Char('u') if ctrl && self.filtering => self.set_filter(String::new(), true),
            KeyCode::Backspace if self.filtering => {
                let mut filter = self.filter.clone();
                let still_filtering = filter.pop().is_some();
                self.set_filter(filter, still_filtering);
            }
            KeyCode::Char(c) if self.filtering && !ctrl => {
                let filter = format!("{}{c}", self.filter);
                self.set_filter(filter, true);
            }
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Char('j') => self.move_by(1),
            KeyCode::Home | KeyCode::Char('g') => self.select_visible(0),
            KeyCode::End | KeyCode::Char('G') => {
                self.select_visible(self.visible.len().saturating_sub(1))
            }
            KeyCode::Char('q') => return Outcome::Closed,
            KeyCode::Char(c) if !ctrl => return Outcome::Unhandled(c),
            _ => {}
        }
        Outcome::None
    }

    /// A click on the `row`-th visible line of the list: selects the item, or chooses it if it was selected already.
    pub fn click(&mut self, row: usize) -> Outcome {
        let index = self.state.offset() + row;
        if index >= self.visible.len() {
            return Outcome::None;
        }
        if self.state.selected() == Some(index) {
            return self.choose();
        }
        self.select_visible(index);
        Outcome::None
    }

    pub fn move_by(&mut self, delta: isize) {
        if self.visible.is_empty() {
            return;
        }
        let current = self.state.selected().unwrap_or(0) as isize;
        let last = self.visible.len() as isize - 1;
        self.select_visible((current + delta).clamp(0, last) as usize);
    }

    fn choose(&self) -> Outcome {
        self.selected()
            .map_or(Outcome::None, |item| Outcome::Chosen(item.value.clone()))
    }

    fn select_visible(&mut self, index: usize) {
        self.state
            .select((!self.visible.is_empty()).then_some(index));
    }

    fn set_filter(&mut self, filter: String, filtering: bool) {
        let previous = self.selected().map(|item| item.value.clone());
        let needle = filter.to_lowercase();
        self.visible = (0..self.items.len())
            .filter(|&index| {
                let item = &self.items[index];
                item.label.to_lowercase().contains(&needle)
                    || item.detail.to_lowercase().contains(&needle)
            })
            .collect();
        self.filter = filter;
        self.filtering = filtering;
        // keep the highlighted item if it still matches
        let keep = previous.and_then(|value| self.visible().position(|item| item.value == value));
        *self.state.offset_mut() = 0;
        self.select_visible(keep.unwrap_or(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Picker {
        let item = |value: &str, detail: &str| PickerItem {
            value: value.into(),
            label: value.into(),
            detail: detail.into(),
            tag: None,
        };
        Picker::new(
            "Regions",
            vec![
                item("eu-central-1", "Frankfurt"),
                item("eu-west-1", "Ireland"),
                item("us-east-1", "N. Virginia"),
            ],
            Some("eu-west-1"),
        )
    }

    fn press(picker: &mut Picker, code: KeyCode) -> Outcome {
        picker.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(picker: &mut Picker, text: &str) {
        for c in text.chars() {
            press(picker, KeyCode::Char(c));
        }
    }

    fn visible(picker: &Picker) -> Vec<&str> {
        picker.visible().map(|item| item.value.as_str()).collect()
    }

    #[test]
    fn starts_on_the_current_item() {
        assert_eq!(picker().selected().unwrap().value, "eu-west-1");
    }

    #[test]
    fn moves_within_bounds() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('j'));
        press(&mut picker, KeyCode::Down);
        assert_eq!(picker.selected().unwrap().value, "us-east-1");
        press(&mut picker, KeyCode::Char('g'));
        press(&mut picker, KeyCode::Up);
        assert_eq!(picker.selected().unwrap().value, "eu-central-1");
    }

    #[test]
    fn filters_by_label_and_detail() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('/'));
        type_text(&mut picker, "frank");
        assert_eq!(visible(&picker), ["eu-central-1"]);
        assert_eq!(
            press(&mut picker, KeyCode::Enter),
            Outcome::Chosen("eu-central-1".into())
        );
    }

    #[test]
    fn keeps_the_selection_while_it_matches() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('/'));
        type_text(&mut picker, "eu");
        assert_eq!(visible(&picker), ["eu-central-1", "eu-west-1"]);
        assert_eq!(picker.selected().unwrap().value, "eu-west-1");
    }

    #[test]
    fn letters_are_typed_while_filtering_and_commands_otherwise() {
        let mut picker = picker();
        assert_eq!(
            press(&mut picker, KeyCode::Char('l')),
            Outcome::Unhandled('l')
        );
        press(&mut picker, KeyCode::Char('/'));
        assert_eq!(press(&mut picker, KeyCode::Char('q')), Outcome::None);
        assert_eq!(picker.filter, "q");
    }

    #[test]
    fn escape_clears_the_filter_first_then_closes() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('/'));
        type_text(&mut picker, "us");
        assert_eq!(press(&mut picker, KeyCode::Esc), Outcome::None);
        assert_eq!(visible(&picker).len(), 3);
        assert!(!picker.filtering);
        assert_eq!(press(&mut picker, KeyCode::Esc), Outcome::Closed);
    }

    #[test]
    fn backspace_on_an_empty_filter_stops_filtering() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('/'));
        type_text(&mut picker, "x");
        assert!(picker.is_empty());
        press(&mut picker, KeyCode::Backspace);
        assert!(picker.filtering);
        press(&mut picker, KeyCode::Backspace);
        assert!(!picker.filtering);
    }

    #[test]
    fn enter_without_matches_chooses_nothing() {
        let mut picker = picker();
        press(&mut picker, KeyCode::Char('/'));
        type_text(&mut picker, "mars");
        assert_eq!(press(&mut picker, KeyCode::Enter), Outcome::None);
    }

    #[test]
    fn first_click_selects_second_click_chooses() {
        let mut picker = picker();
        assert_eq!(picker.click(2), Outcome::None);
        assert_eq!(picker.selected().unwrap().value, "us-east-1");
        assert_eq!(picker.click(2), Outcome::Chosen("us-east-1".into()));
        assert_eq!(picker.click(7), Outcome::None);
    }
}
