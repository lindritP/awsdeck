//! Actions on a resource: the menu, the form for their input, the confirmation, and what happens afterwards.

use cloudeck_core::{
    audit,
    backend::BackendError,
    catalog, guard, host,
    model::{LogSource, Outcome, Shell},
    resource::{Action, ActionSpec, Effect as Carry, Item, Kind, Scope},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use super::{App, Confirm, Effect, LogsView, NoticeKind, Output, Overlay, Request, View};

/// An action on its way: chosen, maybe with input, maybe confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub kind: Kind,
    pub scope: Scope,
    pub item: Item,
    pub spec: ActionSpec,
    /// One per field of the spec.
    pub inputs: Vec<String>,
    /// The view it was started from; it is read again afterwards.
    pub view: u64,
}

#[derive(Debug)]
pub struct ActionMenu {
    pub kind: Kind,
    pub scope: Scope,
    pub item: Item,
    pub view: u64,
    pub specs: Vec<ActionSpec>,
    pub selected: usize,
}

#[derive(Debug)]
pub struct Form {
    pub pending: Pending,
    pub focus: usize,
}

impl App {
    /// The item the view on top is about: the selected one in a list, the one of the details.
    fn current_item(&self) -> Option<(u64, Kind, Scope, Item)> {
        match self.view() {
            View::List(list) => list
                .selected_item()
                .map(|item| (list.id, list.kind, list.scope.clone(), item.clone())),
            View::Details(details) => Some((
                details.id,
                details.kind,
                details.scope.clone(),
                details.item.clone(),
            )),
            _ => None,
        }
    }

    pub(super) fn open_menu(&mut self) -> Vec<Effect> {
        if let Some((view, kind, scope, item)) = self.current_item() {
            let specs = catalog::actions(kind, &scope, &item);
            self.overlay = Some(Overlay::Actions(ActionMenu {
                kind,
                scope,
                item,
                view,
                specs,
                selected: 0,
            }));
        }
        vec![]
    }

    /// Runs `action` on the current item, if the item has it.
    pub(super) fn run_action(&mut self, action: Action) -> Vec<Effect> {
        let Some((view, kind, scope, item)) = self.current_item() else {
            return vec![];
        };
        match catalog::actions(kind, &scope, &item)
            .into_iter()
            .find(|spec| spec.action == action)
        {
            Some(spec) => self.begin(Pending {
                inputs: spec
                    .fields
                    .iter()
                    .map(|field| field.default.clone())
                    .collect(),
                kind,
                scope,
                item,
                spec,
                view,
            }),
            None => self.open_details_of_current(),
        }
    }

    fn open_details_of_current(&mut self) -> Vec<Effect> {
        let Some((_, kind, scope, item)) = self.current_item() else {
            return vec![];
        };
        let id = self.new_view_id();
        self.push(View::Details(Box::new(super::DetailsView::new(
            id, kind, scope, item,
        ))))
    }

    /// A key that starts an action without the menu.
    pub(super) fn shortcut(&mut self, key: char) -> Vec<Effect> {
        let Some((view, kind, scope, item)) = self.current_item() else {
            return vec![];
        };
        match catalog::actions(kind, &scope, &item)
            .into_iter()
            .find(|spec| spec.key == Some(key))
        {
            Some(spec) => self.begin(Pending {
                inputs: spec
                    .fields
                    .iter()
                    .map(|field| field.default.clone())
                    .collect(),
                kind,
                scope,
                item,
                spec,
                view,
            }),
            None => vec![],
        }
    }

    pub(super) fn on_menu_key(&mut self, mut menu: ActionMenu, key: KeyEvent) -> Vec<Effect> {
        let last = menu.specs.len().saturating_sub(1);
        let chosen = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return vec![],
            KeyCode::Char('j') | KeyCode::Down => {
                menu.selected = (menu.selected + 1).min(last);
                None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                menu.selected = menu.selected.saturating_sub(1);
                None
            }
            KeyCode::Enter => Some(menu.selected),
            KeyCode::Char(c) => menu.specs.iter().position(|spec| spec.key == Some(c)),
            _ => None,
        };
        match chosen {
            Some(index) => self.choose(menu, index),
            None => {
                self.overlay = Some(Overlay::Actions(menu));
                vec![]
            }
        }
    }

    pub(super) fn on_menu_mouse(&mut self, mut menu: ActionMenu, mouse: MouseEvent) -> Vec<Effect> {
        let position = Position::new(mouse.column, mouse.row);
        if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
            if self.areas.list.contains(position) {
                let row = usize::from(position.y - self.areas.list.y);
                if row < menu.specs.len() {
                    if row == menu.selected {
                        return self.choose(menu, row);
                    }
                    menu.selected = row;
                }
            } else if !self.areas.overlay.contains(position) {
                return vec![];
            }
        }
        self.overlay = Some(Overlay::Actions(menu));
        vec![]
    }

    fn choose(&mut self, menu: ActionMenu, index: usize) -> Vec<Effect> {
        let spec = menu.specs[index].clone();
        self.begin(Pending {
            inputs: spec
                .fields
                .iter()
                .map(|field| field.default.clone())
                .collect(),
            kind: menu.kind,
            scope: menu.scope,
            item: menu.item,
            spec,
            view: menu.view,
        })
    }

    fn begin(&mut self, pending: Pending) -> Vec<Effect> {
        let item = &pending.item;
        match (pending.spec.effect, pending.spec.action) {
            (Carry::Local, _) => {
                let id = item.id.clone();
                self.notify(NoticeKind::Info, format!("Copied {id}"));
                vec![Effect::Copy(id)]
            }
            (Carry::View, Action::Containers) => {
                let title = format!("{} › Containers", item.name);
                self.open_list(
                    Kind::Ec2Containers,
                    Scope::Instance(item.id.clone()),
                    Some(title),
                )
            }
            (Carry::View, Action::ContainerLogs) => {
                let Scope::Instance(instance) = &pending.scope else {
                    return vec![];
                };
                let source = LogSource::Container {
                    instance: instance.clone(),
                    container: item.id.clone(),
                };
                let id = self.new_view_id();
                let logs = LogsView::new(id, source, item.name.clone());
                self.push(View::Logs(logs))
            }
            (Carry::View, Action::Events) => {
                // e.g. a function or a task knows where its logs are
                let source = item.logs.clone().unwrap_or_else(|| match &pending.scope {
                    Scope::LogGroup(group) => LogSource::CloudWatch {
                        group: group.clone(),
                        stream: Some(item.id.clone()),
                    },
                    _ => LogSource::CloudWatch {
                        group: item.id.clone(),
                        stream: None,
                    },
                });
                let id = self.new_view_id();
                let logs = LogsView::new(id, source, item.name.clone());
                self.push(View::Logs(logs))
            }
            (Carry::View, Action::Costs) => {
                // a key: costs per value; a value: costs per service of what carries it
                let (kind, scope, title) = match (pending.kind, &pending.scope) {
                    (Kind::TagKeys, _) => (
                        Kind::CostTagValues,
                        Scope::CostTag(item.id.clone()),
                        format!("costs of {}", item.id),
                    ),
                    (Kind::TagValues, Scope::TagKey(key)) => (
                        Kind::CostServices,
                        Scope::Tag {
                            key: key.clone(),
                            value: Some(item.id.clone()),
                        },
                        format!("costs of {key}={}", item.id),
                    ),
                    (
                        Kind::TaggedResources,
                        Scope::Tag {
                            key,
                            value: Some(value),
                        },
                    ) => (
                        Kind::CostServices,
                        pending.scope.clone(),
                        format!("costs of {key}={value}"),
                    ),
                    (Kind::TaggedResources, Scope::Tag { key, value: None }) => (
                        Kind::CostTagValues,
                        Scope::CostTag(key.clone()),
                        format!("costs of {key}"),
                    ),
                    _ => return vec![],
                };
                self.open_list(kind, scope, Some(title))
            }
            (Carry::View, Action::AccessKeys) => {
                let title = format!("{} › Access Keys", item.name);
                self.open_list(
                    Kind::IamAccessKeys,
                    Scope::IamUser(item.id.clone()),
                    Some(title),
                )
            }
            (Carry::View, Action::LiveTail) => {
                let Some(target) = self.connected_target() else {
                    return vec![];
                };
                let id = self.new_view_id();
                let group = item.id.clone();
                self.views
                    .push(View::Logs(LogsView::live_tail(id, group.clone())));
                self.notify(
                    NoticeKind::Info,
                    "Live Tail is billed per minute after 1,800 free minutes a month; esc ends it"
                        .into(),
                );
                vec![Effect::Tail {
                    generation: self.generation,
                    view: id,
                    target,
                    group,
                }]
            }
            (Carry::Terminal, action) => self.shell(&pending, action),
            (Carry::Api, _) => {
                if self.read_only && pending.spec.risk.is_some() {
                    self.notify(NoticeKind::Error, guard::Blocked.to_string());
                    return vec![];
                }
                if pending.spec.fields.is_empty() {
                    self.confirm_or_run(pending)
                } else {
                    self.overlay = Some(Overlay::Form(Form { pending, focus: 0 }));
                    vec![]
                }
            }
            (Carry::View, action) => {
                self.notify(
                    NoticeKind::Error,
                    format!("{action:?} does not open a view"),
                );
                vec![]
            }
        }
    }

    fn shell(&mut self, pending: &Pending, action: Action) -> Vec<Effect> {
        if self.read_only {
            self.notify(NoticeKind::Error, "Read-only mode: no shells".into());
            return vec![];
        }
        let Some(target) = self.connected_target() else {
            return vec![];
        };
        let shell = match (&pending.item.shell, action, &pending.scope) {
            (Some(shell), ..) => shell.clone(),
            (None, Action::ContainerShell, Scope::Instance(instance)) => {
                if !host::is_safe_name(&pending.item.id) {
                    self.notify(
                        NoticeKind::Error,
                        format!("Unexpected container name {:?}", pending.item.id),
                    );
                    return vec![];
                }
                Shell::Instance {
                    id: instance.clone(),
                    command: Some(format!("sudo docker exec -it {} sh", pending.item.id)),
                }
            }
            _ => Shell::Instance {
                id: pending.item.id.clone(),
                command: None,
            },
        };
        vec![Effect::Shell { target, shell }]
    }

    pub(super) fn on_form_key(&mut self, mut form: Form, key: KeyEvent) -> Vec<Effect> {
        let last = form.pending.inputs.len().saturating_sub(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return vec![],
            KeyCode::Tab | KeyCode::Down => form.focus = (form.focus + 1).min(last),
            KeyCode::BackTab | KeyCode::Up => form.focus = form.focus.saturating_sub(1),
            KeyCode::Enter if form.focus < last => form.focus += 1,
            KeyCode::Enter => return self.confirm_or_run(form.pending),
            KeyCode::Backspace => {
                form.pending.inputs[form.focus].pop();
            }
            KeyCode::Char('u') if ctrl => form.pending.inputs[form.focus].clear(),
            KeyCode::Char(c) if !ctrl => form.pending.inputs[form.focus].push(c),
            _ => {}
        }
        self.overlay = Some(Overlay::Form(form));
        vec![]
    }

    fn confirm_or_run(&mut self, pending: Pending) -> Vec<Effect> {
        let Some(risk) = pending.spec.risk else {
            return self.run(pending);
        };
        let safety = guard::Safety {
            read_only: self.read_only,
            protected: self
                .session
                .as_ref()
                .is_some_and(|s| self.is_protected(&s.profile)),
        };
        match guard::confirmation(risk, &pending.item.name, safety) {
            Ok(confirmation) => {
                let lines = describe(&pending);
                let title = capitalize(pending.spec.label);
                self.overlay = Some(Overlay::Confirm(Confirm::new(
                    &title,
                    lines,
                    confirmation,
                    pending,
                )));
                vec![]
            }
            Err(blocked) => {
                self.notify(NoticeKind::Error, blocked.to_string());
                vec![]
            }
        }
    }

    /// Sends the action to the backend.
    pub(super) fn run(&mut self, pending: Pending) -> Vec<Effect> {
        let Some(target) = self.connected_target() else {
            self.notify(NoticeKind::Error, "Not connected: nothing was done".into());
            return vec![];
        };
        self.notify(
            NoticeKind::Info,
            format!("{} {} …", capitalize(pending.spec.label), pending.item.name),
        );
        vec![Effect::Fetch {
            generation: self.generation,
            view: pending.view,
            target,
            request: Box::new(Request::Act(Box::new(pending))),
        }]
    }

    pub(super) fn on_action_done(
        &mut self,
        view: u64,
        pending: Pending,
        result: Result<Outcome, BackendError>,
    ) -> Vec<Effect> {
        let result = self.outcome(result);
        let mut effects = Vec::new();
        if pending.spec.risk.is_some()
            && let Some(session) = &self.session
        {
            let info = catalog::info(pending.kind);
            let entry = audit::Entry::now(
                &session.profile,
                self.identity().map(|identity| identity.account.as_str()),
                cloudeck_core::catalog::region_of(&pending.scope, &session.region),
                &pending.spec.label.replace(' ', "-"),
                &format!(
                    "{} {} {}",
                    info.service,
                    info.title.to_lowercase(),
                    pending.item.id
                ),
            );
            effects.push(Effect::Record(match &result {
                Ok(outcome) => entry.succeeded_with(&outcome.message),
                Err(error) => entry.failed(error),
            }));
        }
        match result {
            Ok(outcome) => {
                self.notify(NoticeKind::Info, outcome.message);
                if let Some(text) = outcome.clipboard {
                    effects.push(Effect::Copy(text));
                }
                if let Some((title, text)) = outcome.output {
                    self.overlay = Some(Overlay::Output(Output {
                        title,
                        text,
                        scroll: 0,
                    }));
                }
                // what changed shows after the next read
                match self.view_by_id(view) {
                    Some(View::List(list)) if pending.spec.risk.is_some() => {
                        list.loaded = false;
                        list.loading = false;
                    }
                    Some(View::Details(details)) if pending.spec.risk.is_some() => {
                        details.details = None;
                        details.raw = None;
                        details.loading = false;
                    }
                    _ => {}
                }
            }
            Err(error) => self.notify(
                NoticeKind::Error,
                format!("{} failed: {error}", capitalize(pending.spec.label)),
            ),
        }
        effects.extend(self.poll());
        effects
    }
}

/// What the confirmation says about the action.
fn describe(pending: &Pending) -> Vec<String> {
    let info = catalog::info(pending.kind);
    let kind = catalog::singular(info.title);
    let mut lines = vec![format!("{kind} {}", pending.item.name)];
    if pending.item.id != pending.item.name {
        lines.push(format!("ID {}", pending.item.id));
    }
    for (field, value) in pending.spec.fields.iter().zip(&pending.inputs) {
        if !value.trim().is_empty() {
            lines.push(format!("{}: {}", field.label, value.trim()));
        }
    }
    if pending.spec.risk == Some(guard::Risk::Destructive) {
        lines.push("This may not be reversible.".into());
    }
    lines
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
