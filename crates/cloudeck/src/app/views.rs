//! The views on the stack: the service list, resource lists and details. What they ask for, and their keys.

use std::cmp::Ordering;

use cloudeck_core::{
    catalog::{self, KindInfo},
    resource::{Details, Item, Kind, Page, Scope, SortValue},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use super::{App, CompareView, Effect, LogsView, NoticeKind, Request, Response, TICKS_PER_SECOND};

const PAGE: usize = 20;

#[derive(Debug)]
pub enum View {
    Services(ServicesView),
    List(ListView),
    Details(Box<DetailsView>),
    Logs(LogsView),
    Compare(Box<CompareView>),
}

impl View {
    pub fn id(&self) -> u64 {
        match self {
            Self::Services(view) => view.id,
            Self::List(view) => view.id,
            Self::Details(view) => view.id,
            Self::Logs(view) => view.id,
            Self::Compare(view) => view.id,
        }
    }

    /// What the breadcrumbs call this view.
    pub fn title(&self) -> String {
        match self {
            Self::Services(_) => "Services".into(),
            Self::List(list) => list.title.clone(),
            Self::Details(details) => details.item.name.clone(),
            Self::Logs(logs) if logs.live => format!("Live Tail · {}", logs.label),
            Self::Logs(logs) => format!("logs of {}", logs.label),
            Self::Compare(compare) => format!(
                "{} = {}",
                compare.sides[0].item.name, compare.sides[1].item.name
            ),
        }
    }

    /// Forget what is loading: the answers will not come (another profile or a new check).
    pub(super) fn reschedule(&mut self) {
        match self {
            Self::Services(view) => {
                for row in &mut view.rows {
                    row.loading = false;
                }
            }
            Self::List(view) => {
                view.loading = false;
                view.next_due = 0;
            }
            Self::Details(view) => {
                view.loading = false;
                view.raw_loading = false;
            }
            Self::Logs(view) => view.reschedule(),
            Self::Compare(view) => {
                for side in &mut view.sides {
                    side.loading = false;
                }
            }
        }
    }
}

/// The start page in groups, each with its kinds in order.
pub const GROUPS: [(&str, &[Kind]); 7] = [
    (
        "Compute",
        &[
            Kind::Ec2Instances,
            Kind::LambdaFunctions,
            Kind::EcsClusters,
            Kind::EksClusters,
            Kind::EcrRepositories,
        ],
    ),
    (
        "Storage & Data",
        &[
            Kind::S3Buckets,
            Kind::Ec2Volumes,
            Kind::RdsInstances,
            Kind::DynamoTables,
            Kind::BackupVaults,
            Kind::BackupJobs,
        ],
    ),
    (
        "Network",
        &[
            Kind::LoadBalancers,
            Kind::Distributions,
            Kind::Route53Zones,
            Kind::Ec2SecurityGroups,
            Kind::Ec2Addresses,
        ],
    ),
    ("Messaging", &[Kind::SqsQueues, Kind::SnsTopics]),
    (
        "Operations",
        &[
            Kind::LogGroups,
            Kind::SsmParameters,
            Kind::SsmDocuments,
            Kind::SsmCommands,
        ],
    ),
    (
        "Security",
        &[
            Kind::IamUsers,
            Kind::IamRoles,
            Kind::IamPolicies,
            Kind::Secrets,
        ],
    ),
    (
        "Account",
        &[
            Kind::CostMonths,
            Kind::CostServices,
            Kind::CostTags,
            Kind::TagKeys,
        ],
    ),
];

#[derive(Debug)]
pub struct ServiceRow {
    pub group: &'static str,
    pub kind: Kind,
    /// The first page: how many there are, and what the preview shows.
    pub page: Option<Result<Page, String>>,
    pub loading: bool,
}

#[derive(Debug)]
pub struct ServicesView {
    pub id: u64,
    pub rows: Vec<ServiceRow>,
    pub selected: usize,
    /// The first line of the side bar on screen, kept while drawing.
    pub offset: usize,
}

impl ServicesView {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            rows: GROUPS
                .iter()
                .flat_map(|(group, kinds)| {
                    kinds.iter().map(|&kind| ServiceRow {
                        group,
                        kind,
                        page: None,
                        loading: false,
                    })
                })
                .collect(),
            selected: 0,
            offset: 0,
        }
    }

    /// The first page of every kind not read yet; paid lists are read only when opened.
    fn count(&mut self) -> Vec<Request> {
        self.rows
            .iter_mut()
            .filter(|row| row.page.is_none() && !row.loading && !catalog::info(row.kind).paid)
            .map(|row| {
                row.loading = true;
                Request::List {
                    kind: row.kind,
                    scope: Scope::Region,
                    token: None,
                    fresh: false,
                }
            })
            .collect()
    }

    /// The lines of the side bar: each group's title, then its rows.
    pub fn lines(&self) -> Vec<SidebarLine> {
        let mut lines = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            if index == 0 || self.rows[index - 1].group != row.group {
                lines.push(SidebarLine::Group(row.group));
            }
            lines.push(SidebarLine::Row(index));
        }
        lines
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarLine {
    Group(&'static str),
    /// Index into [`ServicesView::rows`].
    Row(usize),
}

#[derive(Debug)]
pub struct ListView {
    pub id: u64,
    pub kind: Kind,
    pub scope: Scope,
    /// What the breadcrumbs call it: the kind's title, or the resource it belongs to.
    pub title: String,
    pub items: Vec<Item>,
    /// Continues the list on the next page.
    pub next: Option<String>,
    pub loading: bool,
    pub loaded: bool,
    /// The next read asks AWS even if the list is kept on disk.
    pub fresh: bool,
    pub error: Option<String>,
    pub filter: String,
    pub filtering: bool,
    /// Column and whether descending.
    pub sort: Option<(usize, bool)>,
    /// Index into [`ListView::visible`].
    pub selected: usize,
    /// The first row on screen, kept by the table while drawing.
    pub offset: usize,
    pub(super) next_due: u64,
}

impl ListView {
    pub fn new(id: u64, kind: Kind, scope: Scope, title: Option<String>) -> Self {
        let info = catalog::info(kind);
        Self {
            id,
            kind,
            scope,
            title: title.unwrap_or_else(|| format!("{} {}", info.service, info.title)),
            items: Vec::new(),
            next: None,
            loading: false,
            loaded: false,
            fresh: false,
            error: None,
            filter: String::new(),
            filtering: false,
            sort: None,
            selected: 0,
            offset: 0,
            next_due: 0,
        }
    }

    pub fn info(&self) -> &'static KindInfo {
        catalog::info(self.kind)
    }

    /// Indices into `items`: filtered, then sorted.
    pub fn visible(&self) -> Vec<usize> {
        let needle = self.filter.to_lowercase();
        let mut visible: Vec<usize> = (0..self.items.len())
            .filter(|&index| {
                needle.is_empty()
                    || self.items[index]
                        .cells
                        .iter()
                        .any(|cell| cell.text.to_lowercase().contains(&needle))
            })
            .collect();
        if let Some((column, descending)) = self.sort {
            let key = |index: &usize| self.items[*index].cells.get(column).map(|cell| &cell.sort);
            visible.sort_by(|a, b| {
                let order = match (key(a), key(b)) {
                    // empty cells last, whatever the direction
                    (Some(SortValue::None), Some(SortValue::None)) => Ordering::Equal,
                    (Some(SortValue::None), _) => return Ordering::Greater,
                    (_, Some(SortValue::None)) => return Ordering::Less,
                    (a, b) => a.cmp(&b),
                };
                if descending { order.reverse() } else { order }
            });
        }
        visible
    }

    pub fn selected_item(&self) -> Option<&Item> {
        let index = *self.visible().get(self.selected)?;
        self.items.get(index)
    }

    fn select(&mut self, index: usize) {
        let count = self.visible().len();
        self.selected = index.min(count.saturating_sub(1));
    }

    fn move_by(&mut self, delta: isize) {
        let next = (self.selected as isize + delta).max(0) as usize;
        self.select(next);
    }

    /// Keeps the same item selected after the items or their order changed.
    fn keep_selection(&mut self, id: Option<String>) {
        if let Some(id) = id
            && let Some(position) = self
                .visible()
                .iter()
                .position(|&index| self.items[index].id == id)
        {
            self.selected = position;
            return;
        }
        let selected = self.selected;
        self.select(selected);
    }

    fn set_sort(&mut self, sort: Option<(usize, bool)>) {
        let id = self.selected_item().map(|item| item.id.clone());
        self.sort = sort;
        self.keep_selection(id);
    }

    fn set_filter(&mut self, filter: String) {
        let id = self.selected_item().map(|item| item.id.clone());
        self.filter = filter;
        self.keep_selection(id);
    }

    /// Next sort column; the first click on a column sorts ascending, the next descending, then by the list order.
    fn sort_by(&mut self, column: usize) {
        let sort = match self.sort {
            Some((current, false)) if current == column => Some((column, true)),
            Some((current, true)) if current == column => None,
            _ => Some((column, false)),
        };
        self.set_sort(sort);
    }

    fn finish(&mut self, continued: bool, result: Result<Page, String>, tick: u64) {
        let id = self.selected_item().map(|item| item.id.clone());
        self.loading = false;
        self.loaded = true;
        self.next_due = self
            .info()
            .refresh_secs
            .map_or(u64::MAX, |secs| tick + secs * TICKS_PER_SECOND);
        match result {
            Ok(page) => {
                self.error = None;
                if continued {
                    self.items.extend(page.items);
                } else {
                    self.items = page.items;
                }
                self.next = page.next;
                self.keep_selection(id);
            }
            Err(error) => self.error = Some(error),
        }
    }
}

#[derive(Debug)]
pub struct DetailsView {
    pub id: u64,
    pub kind: Kind,
    pub scope: Scope,
    pub item: Item,
    pub details: Option<Details>,
    pub error: Option<String>,
    pub loading: bool,
    pub raw: Option<Result<String, String>>,
    pub raw_loading: bool,
    pub show_raw: bool,
    pub scroll: u16,
}

impl DetailsView {
    pub fn new(id: u64, kind: Kind, scope: Scope, item: Item) -> Self {
        Self {
            id,
            kind,
            scope,
            item,
            details: None,
            error: None,
            loading: false,
            raw: None,
            raw_loading: false,
            show_raw: false,
            scroll: 0,
        }
    }
}

impl App {
    /// The requests the view on top needs now.
    pub(super) fn poll(&mut self) -> Vec<Effect> {
        let Some(target) = self.connected_target() else {
            return vec![];
        };
        let tick = self.tick;
        let generation = self.generation;
        let now = self.now;
        let view = self
            .views
            .last_mut()
            .expect("the service list is always there");
        let id = view.id();
        let mut requests = Vec::new();
        match view {
            View::Services(services) => requests.extend(services.count()),
            View::List(list) => {
                // reload, unless more pages were loaded: they would be lost
                let reload = !list.loaded || (list.next.is_none() && tick >= list.next_due);
                let more = list.loaded
                    && list.next.is_some()
                    && list.filter.is_empty()
                    && list.selected + 1 >= list.visible().len();
                if !list.loading && (reload || more) {
                    list.loading = true;
                    requests.push(Request::List {
                        kind: list.kind,
                        scope: list.scope.clone(),
                        token: if more { list.next.clone() } else { None },
                        fresh: std::mem::take(&mut list.fresh),
                    });
                }
            }
            View::Details(details) => {
                if details.details.is_none() && details.error.is_none() && !details.loading {
                    details.loading = true;
                    requests.push(Request::Describe {
                        kind: details.kind,
                        scope: details.scope.clone(),
                        item: details.item.clone(),
                    });
                }
                if details.show_raw && details.raw.is_none() && !details.raw_loading {
                    details.raw_loading = true;
                    requests.push(Request::Raw {
                        kind: details.kind,
                        scope: details.scope.clone(),
                        item: details.item.clone(),
                    });
                }
            }
            View::Compare(compare) => {
                for side in compare
                    .sides
                    .iter_mut()
                    .filter(|side| side.details.is_none() && !side.loading)
                {
                    side.loading = true;
                    requests.push(Request::Describe {
                        kind: compare.kind,
                        scope: side.scope.clone(),
                        item: side.item.clone(),
                    });
                }
            }
            View::Logs(logs) => {
                if logs.due(tick) && !logs.editing {
                    logs.loading = true;
                    requests.push(Request::Logs {
                        source: logs.source.clone(),
                        since: logs.last_at(),
                        start: now - jiff::SignedDuration::from_mins(logs.minutes()),
                        pattern: (logs.is_cloudwatch() && !logs.pattern.is_empty())
                            .then(|| logs.pattern.clone()),
                    });
                }
            }
        }
        let mut effects: Vec<Effect> = requests
            .into_iter()
            .map(|request| Effect::Fetch {
                generation,
                view: id,
                target: target.clone(),
                request: Box::new(request),
            })
            .collect();
        // the side bar beside another view counts too, e.g. when cloudeck starts with a list
        if self.sidebar
            && self.views.len() > 1
            && let Some(View::Services(services)) = self.views.first_mut()
        {
            let id = services.id;
            effects.extend(services.count().into_iter().map(|request| Effect::Fetch {
                generation,
                view: id,
                target: target.clone(),
                request: Box::new(request),
            }));
        }
        effects
    }

    pub(super) fn on_response(&mut self, view: u64, response: Response) -> Vec<Effect> {
        let tick = self.tick;
        match response {
            Response::Act { pending, result } => {
                return self.on_action_done(view, *pending, result);
            }
            Response::List {
                kind,
                continued,
                result,
            } => {
                let result = self.outcome(result);
                match self.view_by_id(view) {
                    Some(View::Services(services)) => {
                        if let Some(row) = services.rows.iter_mut().find(|row| row.kind == kind) {
                            row.loading = false;
                            row.page = Some(result);
                        }
                    }
                    Some(View::List(list)) => list.finish(continued, result, tick),
                    _ => {}
                }
            }
            Response::Describe { id, result } => {
                let result = self.outcome(result);
                match self.view_by_id(view) {
                    Some(View::Details(details)) => {
                        details.loading = false;
                        match result {
                            Ok(value) => details.details = Some(value),
                            Err(error) => details.error = Some(error),
                        }
                    }
                    Some(View::Compare(compare)) => {
                        if let Some(side) = compare.sides.iter_mut().find(|side| side.item.id == id)
                        {
                            side.loading = false;
                            side.details = Some(result);
                        }
                    }
                    _ => {}
                }
            }
            Response::Raw(result) => {
                let result = self.outcome(result);
                if let Some(View::Details(details)) = self.view_by_id(view) {
                    details.raw_loading = false;
                    details.raw = Some(result);
                }
            }
            Response::Logs(result) => {
                let result = self.outcome(result);
                if let Some(View::Logs(logs)) = self.view_by_id(view) {
                    logs.finish(result, tick);
                }
            }
            Response::Tail(result) => {
                let result = self.outcome(result);
                return match self.view_by_id(view) {
                    Some(View::Logs(logs)) => {
                        logs.finish(result, tick);
                        vec![]
                    }
                    // the view was closed before the session noticed
                    _ => vec![Effect::StopTail { view }],
                };
            }
        }
        // e.g. the next page, now that the first one is there
        self.poll()
    }

    pub(super) fn on_view_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if self.welcome() && key.code == KeyCode::Enter {
            self.welcome = false;
            return self.poll();
        }
        // a filter or pattern being typed takes every key
        match self.view_mut() {
            View::List(list) if list.filtering => return self.on_filter_key(key),
            View::Logs(logs) if logs.editing => return self.on_logs_key(key),
            _ => {}
        }
        match key.code {
            KeyCode::Esc if self.views.len() > 1 => {
                match self.view_mut() {
                    View::List(list) if !list.filter.is_empty() => {
                        list.set_filter(String::new());
                        return vec![];
                    }
                    View::Logs(logs) if !logs.pattern.is_empty() => {
                        logs.editing = true;
                        return self.on_logs_key(key);
                    }
                    _ => {}
                }
                let mut effects = self.pop();
                effects.extend(self.poll());
                return effects;
            }
            KeyCode::Char('q') if self.views.len() > 1 => {
                let mut effects = self.pop();
                effects.extend(self.poll());
                return effects;
            }
            KeyCode::Char('q') => {
                self.should_quit = true;
                return vec![];
            }
            KeyCode::Char('r') => return self.refresh(),
            _ => {}
        }
        if let Some(effects) = self.on_global_key(key) {
            return effects;
        }
        match self.view_mut() {
            View::Services(_) => self.on_services_key(key),
            View::List(_) => self.on_list_key(key),
            View::Details(_) => self.on_details_key(key),
            View::Logs(_) => self.on_logs_key(key),
            View::Compare(_) => self.on_compare_key(key),
        }
    }

    /// Reads the view on top again; a new credentials check first if they failed.
    fn refresh(&mut self) -> Vec<Effect> {
        if self.identity().is_none() {
            return self.check();
        }
        match self.view_mut() {
            View::Services(services) => {
                for row in &mut services.rows {
                    row.page = None;
                    row.loading = false;
                }
            }
            View::List(list) => {
                list.loaded = false;
                list.loading = false;
                list.next = None;
                list.fresh = true;
            }
            View::Details(details) => {
                details.details = None;
                details.error = None;
                details.raw = None;
                details.loading = false;
                details.raw_loading = false;
            }
            View::Logs(logs) => logs.reschedule(),
            View::Compare(compare) => {
                for side in &mut compare.sides {
                    side.details = None;
                    side.loading = false;
                }
            }
        }
        self.poll()
    }

    fn on_services_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let View::Services(services) = self.view_mut() else {
            return vec![];
        };
        let last = services.rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                services.selected = (services.selected + 1).min(last)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                services.selected = services.selected.saturating_sub(1)
            }
            KeyCode::Char('g') | KeyCode::Home => services.selected = 0,
            KeyCode::Char('G') | KeyCode::End => services.selected = last,
            KeyCode::Enter => {
                let selected = services.selected;
                return self.open_service(selected);
            }
            _ => {}
        }
        vec![]
    }

    /// A click on a row of the side bar selects it; on the start page a second click, elsewhere the first opens it.
    fn on_sidebar_mouse(&mut self, mouse: MouseEvent) -> Vec<Effect> {
        let on_start_page = self.views.len() == 1;
        let area = self.areas.sidebar;
        let Some(View::Services(services)) = self.views.first_mut() else {
            return vec![];
        };
        match mouse.kind {
            MouseEventKind::ScrollDown if on_start_page => {
                services.selected =
                    (services.selected + 1).min(services.rows.len().saturating_sub(1));
            }
            MouseEventKind::ScrollUp if on_start_page => {
                services.selected = services.selected.saturating_sub(1);
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let line = services.offset + usize::from(mouse.row - area.y);
                let Some(SidebarLine::Row(row)) = services.lines().get(line).copied() else {
                    return vec![];
                };
                let again = services.selected == row;
                services.selected = row;
                if again || !on_start_page {
                    let mut effects = self.truncate_views(1);
                    effects.extend(self.open_service(row));
                    return effects;
                }
            }
            _ => {}
        }
        vec![]
    }

    /// Opens the list of a row of the start page, at once with the page it has; the list reads it again.
    fn open_service(&mut self, index: usize) -> Vec<Effect> {
        let View::Services(services) = self.view() else {
            return vec![];
        };
        let Some(row) = services.rows.get(index) else {
            return vec![];
        };
        let kind = row.kind;
        let items = match &row.page {
            Some(Ok(page)) => Some(page.items.clone()),
            _ => None,
        };
        let id = self.new_view_id();
        let mut list = ListView::new(id, kind, Scope::Region, None);
        if let Some(items) = items {
            list.items = items;
            list.loaded = true;
        }
        self.push(View::List(list))
    }

    pub(super) fn open_list(
        &mut self,
        kind: Kind,
        scope: Scope,
        title: Option<String>,
    ) -> Vec<Effect> {
        let id = self.new_view_id();
        self.push(View::List(ListView::new(id, kind, scope, title)))
    }

    fn open_details(&mut self, kind: Kind, scope: Scope, item: Item) -> Vec<Effect> {
        let id = self.new_view_id();
        self.push(View::Details(Box::new(DetailsView::new(
            id, kind, scope, item,
        ))))
    }

    fn on_list_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let View::List(list) = self.view_mut() else {
            return vec![];
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => list.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => list.move_by(-1),
            KeyCode::PageDown => list.move_by(PAGE as isize),
            KeyCode::PageUp => list.move_by(-(PAGE as isize)),
            KeyCode::Char('g') | KeyCode::Home => list.select(0),
            KeyCode::Char('G') | KeyCode::End => list.select(usize::MAX),
            KeyCode::Char('/') => list.filtering = true,
            KeyCode::Char('o') => {
                let columns = list.info().columns.len();
                let next = list.sort.map_or(0, |(column, _)| (column + 1) % columns);
                list.set_sort(Some((next, false)));
            }
            KeyCode::Char('O') => {
                let sort = list
                    .sort
                    .map(|(column, descending)| (column, !descending))
                    .unwrap_or((0, true));
                list.set_sort(Some(sort));
            }
            KeyCode::Enter => return self.open_selected(true),
            KeyCode::Char('d') => return self.open_selected(false),
            KeyCode::Char('a') => return self.open_menu(),
            KeyCode::Char(' ') => return self.toggle_mark(),
            KeyCode::Char('=') => return self.compare(),
            KeyCode::Char(c) => return self.shortcut(c),
            _ => {}
        }
        // moving may have reached the end of what is loaded
        self.poll()
    }

    fn on_filter_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let View::List(list) = self.view_mut() else {
            return vec![];
        };
        match key.code {
            KeyCode::Esc => {
                list.filtering = false;
                list.set_filter(String::new());
            }
            KeyCode::Enter => list.filtering = false,
            KeyCode::Up => list.move_by(-1),
            KeyCode::Down => list.move_by(1),
            KeyCode::Backspace => {
                let mut filter = list.filter.clone();
                if filter.pop().is_none() {
                    list.filtering = false;
                }
                list.set_filter(filter);
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                list.set_filter(String::new())
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                let filter = format!("{}{c}", list.filter);
                list.set_filter(filter);
            }
            _ => {}
        }
        vec![]
    }

    /// Enter goes into the selected item if it has children, else to its details; `d` always to the details.
    fn open_selected(&mut self, drill: bool) -> Vec<Effect> {
        let View::List(list) = self.view() else {
            return vec![];
        };
        let Some(item) = list.selected_item().cloned() else {
            return vec![];
        };
        let (kind, scope) = (list.kind, list.scope.clone());
        match (&item.open, drill, catalog::info(kind).enter) {
            // a resource found by its tag, in its own list
            (Some((child, child_scope)), true, _) if kind == Kind::TaggedResources => {
                let mut effects = self.open_list(*child, child_scope.clone(), None);
                if let View::List(list) = self.view_mut() {
                    list.set_filter(item.state.clone().unwrap_or_default());
                }
                effects.extend(self.poll());
                effects
            }
            (Some((child, child_scope)), true, _) => {
                let title = match (child, child_scope) {
                    (Kind::S3Objects | Kind::S3Versions, _) => item.name.clone(),
                    (Kind::TaggedResources, Scope::Tag { key, value }) => {
                        format!("{key}={}", value.as_deref().unwrap_or("*"))
                    }
                    _ => format!("{} › {}", item.name, catalog::info(*child).title),
                };
                self.open_list(*child, child_scope.clone(), Some(title))
            }
            // e.g. the events of a log stream
            (None, true, Some(action)) => self.run_action(action),
            _ => self.open_details(kind, scope, item),
        }
    }

    fn on_details_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let View::Details(details) = self.view_mut() else {
            return vec![];
        };
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => details.scroll = details.scroll.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => details.scroll = details.scroll.saturating_sub(1),
            KeyCode::PageDown => details.scroll = details.scroll.saturating_add(PAGE as u16),
            KeyCode::PageUp => details.scroll = details.scroll.saturating_sub(PAGE as u16),
            KeyCode::Char('g') | KeyCode::Home => details.scroll = 0,
            KeyCode::Char('J') => {
                details.show_raw = !details.show_raw;
                details.scroll = 0;
                return self.poll();
            }
            KeyCode::Char('a') => return self.open_menu(),
            KeyCode::Char(c) => return self.shortcut(c),
            _ => {}
        }
        vec![]
    }

    pub(super) fn on_view_mouse(&mut self, mouse: MouseEvent) -> Vec<Effect> {
        let position = Position::new(mouse.column, mouse.row);
        if self.areas.sidebar.contains(position) {
            return self.on_sidebar_mouse(mouse);
        }
        let rows = self.areas.rows;
        let column = self
            .areas
            .columns
            .iter()
            .find(|(_, area)| area.contains(position))
            .map(|(column, _)| *column);
        match (self.view_mut(), mouse.kind) {
            (View::Services(services), MouseEventKind::ScrollDown) => {
                services.selected =
                    (services.selected + 1).min(services.rows.len().saturating_sub(1));
            }
            (View::Services(services), MouseEventKind::ScrollUp) => {
                services.selected = services.selected.saturating_sub(1);
            }
            (View::List(list), MouseEventKind::ScrollDown) => {
                list.move_by(1);
                return self.poll();
            }
            (View::List(list), MouseEventKind::ScrollUp) => list.move_by(-1),
            (View::List(list), MouseEventKind::Down(MouseButton::Left)) => {
                if let Some(column) = column {
                    list.sort_by(column);
                } else if rows.contains(position) {
                    let row = list.offset + usize::from(position.y - rows.y);
                    if row < list.visible().len() {
                        if list.selected == row {
                            return self.open_selected(true);
                        }
                        list.selected = row;
                    }
                }
            }
            (View::Details(details), MouseEventKind::ScrollDown) => {
                details.scroll = details.scroll.saturating_add(3)
            }
            (View::Details(details), MouseEventKind::ScrollUp) => {
                details.scroll = details.scroll.saturating_sub(3)
            }
            (View::Compare(compare), MouseEventKind::ScrollDown) => {
                compare.scroll = compare.scroll.saturating_add(3)
            }
            (View::Compare(compare), MouseEventKind::ScrollUp) => {
                compare.scroll = compare.scroll.saturating_sub(3)
            }
            (View::Logs(logs), MouseEventKind::ScrollUp) => logs.scroll_by(3),
            (View::Logs(logs), MouseEventKind::ScrollDown) => logs.scroll_by(-3),
            _ => {}
        }
        vec![]
    }

    /// `:` commands: a kind (`ec2`, `s3`, `sg` …), or `profile <name>`, `region <code>`, `theme <name>`, `q`.
    pub fn run_command(&mut self, text: &str) -> Result<Vec<Effect>, String> {
        let text = text.trim();
        let (command, argument) = text
            .split_once(' ')
            .map_or((text, ""), |(c, a)| (c, a.trim()));
        match (command, argument) {
            ("q" | "quit", _) => {
                self.should_quit = true;
                Ok(vec![])
            }
            ("profile", name) if !name.is_empty() => {
                if self.profile(name).is_none() {
                    return Err(format!("no profile {name}"));
                }
                Ok(self.switch_profile(name.to_owned()))
            }
            ("region", code) if !code.is_empty() => Ok(self.switch_region(code.to_owned())),
            ("tag" | "tags", tag) if !tag.is_empty() => {
                let (kind, scope, title) = match tag.split_once('=') {
                    Some((key, value)) if !key.trim().is_empty() => (
                        Kind::TaggedResources,
                        Scope::Tag {
                            key: key.trim().to_owned(),
                            value: Some(value.trim().to_owned()),
                        },
                        format!("{}={}", key.trim(), value.trim()),
                    ),
                    Some(_) => return Err(format!("{tag:?}: write :tag Key=value or :tag Key")),
                    None => (
                        Kind::TagValues,
                        Scope::TagKey(tag.to_owned()),
                        format!("{tag} › Values"),
                    ),
                };
                let mut effects = self.truncate_views(1);
                effects.extend(self.open_list(kind, scope, Some(title)));
                Ok(effects)
            }
            ("theme", name) => {
                let theme = crate::theme::by_name(name).ok_or_else(|| {
                    format!("no theme {name:?}, choose one of {}", crate::theme::names())
                })?;
                self.theme = theme;
                Ok(vec![])
            }
            (alias, "") => {
                let info = catalog::by_alias(alias)
                    .or_else(|| catalog::suggestions(alias).into_iter().next())
                    .ok_or_else(|| format!("unknown command {alias:?}: try :ec2, :s3, :sg …"))?;
                // like k9s: a command starts a new path from the service list
                let mut effects = self.truncate_views(1);
                effects.extend(self.open_list(info.kind, Scope::Region, None));
                Ok(effects)
            }
            _ => Err(format!("unknown command {text:?}")),
        }
    }

    pub(super) fn notice_error(&mut self, error: String) {
        self.notify(NoticeKind::Error, error);
    }
}

#[cfg(test)]
mod tests {
    use cloudeck_core::resource::Cell;

    use super::*;

    fn list(items: Vec<Item>) -> ListView {
        let mut list = ListView::new(1, Kind::Ec2Instances, Scope::Region, None);
        list.finish(false, Ok(Page { items, next: None }), 0);
        list
    }

    fn item(id: &str, name: &str, launched: Option<&str>) -> Item {
        let mut cells: Vec<Cell> = (0..8).map(|_| Cell::empty()).collect();
        cells[0] = Cell::text(name);
        cells[1] = Cell::muted(id);
        cells[7] = Cell::time(launched.map(|t| t.parse().unwrap()));
        Item::new(id, name, cells)
    }

    fn ids(list: &ListView) -> Vec<&str> {
        list.visible()
            .iter()
            .map(|&i| list.items[i].id.as_str())
            .collect()
    }

    #[test]
    fn filters_on_every_cell() {
        let mut list = list(vec![
            item("i-1", "web", None),
            item("i-2", "worker", None),
            item("i-3", "db", None),
        ]);
        list.set_filter("W".into());
        assert_eq!(ids(&list), ["i-1", "i-2"]);
        list.set_filter("i-3".into());
        assert_eq!(ids(&list), ["i-3"]);
    }

    #[test]
    fn sorts_and_keeps_empty_cells_last() {
        let mut list = list(vec![
            item("i-1", "b", Some("2026-01-02T00:00:00Z")),
            item("i-2", "a", None),
            item("i-3", "c", Some("2026-01-01T00:00:00Z")),
        ]);
        list.sort_by(7);
        assert_eq!(ids(&list), ["i-3", "i-1", "i-2"]);
        list.sort_by(7);
        assert_eq!(ids(&list), ["i-1", "i-3", "i-2"]);
        list.sort_by(7);
        assert_eq!(
            ids(&list),
            ["i-1", "i-2", "i-3"],
            "back to the order of the list"
        );
        list.sort_by(0);
        assert_eq!(ids(&list), ["i-2", "i-1", "i-3"]);
    }

    #[test]
    fn the_selection_follows_its_item() {
        let mut list = list(vec![item("i-1", "b", None), item("i-2", "a", None)]);
        list.select(1);
        list.sort_by(0);
        assert_eq!(list.selected_item().unwrap().id, "i-2");
        list.finish(
            false,
            Ok(Page {
                items: vec![
                    item("i-0", "0", None),
                    item("i-1", "b", None),
                    item("i-2", "a", None),
                ],
                next: None,
            }),
            1,
        );
        assert_eq!(list.selected_item().unwrap().id, "i-2");
    }

    #[test]
    fn pages_continue_the_list() {
        let mut list = list(vec![item("i-1", "a", None)]);
        list.finish(
            true,
            Ok(Page {
                items: vec![item("i-2", "b", None)],
                next: Some("t".into()),
            }),
            1,
        );
        assert_eq!(ids(&list), ["i-1", "i-2"]);
        assert_eq!(list.next.as_deref(), Some("t"));
    }
}
