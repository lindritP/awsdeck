//! Two resources of a kind side by side: `space` marks one, `=` compares it with the selected one.

use cloudeck_core::{
    catalog,
    resource::{Details, Item, Kind, Scope},
};
use crossterm::event::{KeyCode, KeyEvent};

use super::{App, Effect, NoticeKind, View};

const PAGE: u16 = 20;

/// The resource marked with `space`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marked {
    pub kind: Kind,
    pub scope: Scope,
    pub item: Item,
}

#[derive(Debug)]
pub struct Side {
    pub scope: Scope,
    pub item: Item,
    pub details: Option<Result<Details, String>>,
    pub loading: bool,
}

impl Side {
    fn new(scope: Scope, item: Item) -> Self {
        Self {
            scope,
            item,
            details: None,
            loading: false,
        }
    }
}

#[derive(Debug)]
pub struct CompareView {
    pub id: u64,
    pub kind: Kind,
    /// The marked one on the left, the selected one on the right.
    pub sides: [Side; 2],
    pub only_differences: bool,
    pub scroll: u16,
}

/// One line of the comparison: a section title, or a field with its value on either side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Section(String),
    Field {
        label: String,
        left: Option<String>,
        right: Option<String>,
    },
}

impl Row {
    pub fn differs(&self) -> bool {
        matches!(self, Self::Field { left, right, .. } if left != right)
    }
}

/// The sections and fields of both, in the order of the left one; what only the right one has comes after.
pub fn rows(left: &Details, right: &Details, only_differences: bool) -> Vec<Row> {
    let mut titles: Vec<&str> = left.sections.iter().map(|s| s.title.as_str()).collect();
    for section in &right.sections {
        if !titles.contains(&section.title.as_str()) {
            titles.push(&section.title);
        }
    }
    let fields = |details: &Details, title: &str| -> Vec<(String, String)> {
        details
            .sections
            .iter()
            .filter(|section| section.title == title)
            .flat_map(|section| section.fields.clone())
            .collect()
    };
    let mut rows = Vec::new();
    for title in titles {
        let (left, right) = (fields(left, title), fields(right, title));
        let mut labels: Vec<&str> = left.iter().map(|(label, _)| label.as_str()).collect();
        for (label, _) in &right {
            if !labels.contains(&label.as_str()) {
                labels.push(label);
            }
        }
        let value = |fields: &[(String, String)], label: &str| {
            fields
                .iter()
                .find(|(l, _)| l == label)
                .map(|(_, v)| v.clone())
        };
        let section: Vec<Row> = labels
            .into_iter()
            .map(|label| Row::Field {
                label: label.to_owned(),
                left: value(&left, label),
                right: value(&right, label),
            })
            .filter(|row| !only_differences || row.differs())
            .collect();
        if !section.is_empty() {
            rows.push(Row::Section(title.to_owned()));
            rows.extend(section);
        }
    }
    rows
}

impl App {
    /// Marks the selected item, or unmarks it if it is the marked one.
    pub(super) fn toggle_mark(&mut self) -> Vec<Effect> {
        let View::List(list) = self.view() else {
            return vec![];
        };
        let Some(item) = list.selected_item().cloned() else {
            return vec![];
        };
        let marked = Marked {
            kind: list.kind,
            scope: list.scope.clone(),
            item,
        };
        if self
            .marked
            .as_ref()
            .is_some_and(|m| m.kind == marked.kind && m.item.id == marked.item.id)
        {
            self.marked = None;
            self.notify(NoticeKind::Info, "Mark removed".into());
        } else {
            self.notify(
                NoticeKind::Info,
                format!(
                    "Marked {}: select another one and press = to compare",
                    marked.item.name
                ),
            );
            self.marked = Some(marked);
        }
        vec![]
    }

    /// Compares the marked item with the selected one.
    pub(super) fn compare(&mut self) -> Vec<Effect> {
        let View::List(list) = self.view() else {
            return vec![];
        };
        let Some(item) = list.selected_item().cloned() else {
            return vec![];
        };
        let (kind, scope) = (list.kind, list.scope.clone());
        let error = match &self.marked {
            None => Some("Mark one with space first, then select another and press =".into()),
            Some(marked) if marked.kind != kind => Some(format!(
                "{} is marked: compare it with another of its kind ({})",
                marked.item.name,
                catalog::info(marked.kind).title.to_lowercase()
            )),
            Some(marked) if marked.item.id == item.id => {
                Some("Select another one to compare with the marked one".into())
            }
            Some(_) => None,
        };
        if let Some(error) = error {
            self.notify(NoticeKind::Error, error);
            return vec![];
        }
        let marked = self.marked.clone().expect("checked above");
        let id = self.new_view_id();
        self.push(View::Compare(Box::new(CompareView {
            id,
            kind,
            sides: [Side::new(marked.scope, marked.item), Side::new(scope, item)],
            only_differences: false,
            scroll: 0,
        })))
    }

    pub(super) fn on_compare_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let View::Compare(compare) = self.view_mut() else {
            return vec![];
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => compare.scroll = compare.scroll.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => compare.scroll = compare.scroll.saturating_sub(1),
            KeyCode::PageDown => compare.scroll = compare.scroll.saturating_add(PAGE),
            KeyCode::PageUp => compare.scroll = compare.scroll.saturating_sub(PAGE),
            KeyCode::Char('g') | KeyCode::Home => compare.scroll = 0,
            KeyCode::Char('D') => {
                compare.only_differences = !compare.only_differences;
                compare.scroll = 0;
            }
            _ => {}
        }
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use cloudeck_core::resource::Section;

    use super::*;

    fn details(fields: &[(&str, &str)]) -> Details {
        Details {
            sections: vec![Section {
                title: "Instance".into(),
                fields: fields
                    .iter()
                    .map(|(l, v)| ((*l).to_owned(), (*v).to_owned()))
                    .collect(),
            }],
        }
    }

    #[test]
    fn fields_of_both_sides_in_order() {
        let left = details(&[("Name", "web-1"), ("Type", "t4g.small")]);
        let right = details(&[("Name", "web-2"), ("Type", "t4g.small"), ("Public IP", "1")]);
        let rows = rows(&left, &right, false);
        assert_eq!(rows[0], Row::Section("Instance".into()));
        assert_eq!(rows.len(), 4);
        assert!(rows[1].differs());
        assert!(!rows[2].differs());
        assert_eq!(
            rows[3],
            Row::Field {
                label: "Public IP".into(),
                left: None,
                right: Some("1".into())
            }
        );
        let only = super::rows(&left, &right, true);
        assert_eq!(only.len(), 3, "the section and two differences");
        assert!(super::rows(&left, &left, true).is_empty());
    }
}
