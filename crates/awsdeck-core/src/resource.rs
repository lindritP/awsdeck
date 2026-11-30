//! What every list in awsdeck is made of, whatever the service: items with cells, the place Enter leads to, details
//! and actions.

use jiff::Timestamp;

use crate::guard::Risk;

/// A kind of resource: one list in awsdeck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Ec2Instances,
    Ec2Volumes,
    Ec2Addresses,
    Ec2SecurityGroups,
    Ec2SecurityGroupRules,
    /// Docker containers on an instance, read through SSM.
    Ec2Containers,
    S3Buckets,
    S3Objects,
    S3Versions,
    LambdaFunctions,
    LambdaVersions,
    LogGroups,
    LogStreams,
    EcrRepositories,
    EcrImages,
    SsmParameters,
    SsmDocuments,
    SsmCommands,
}

/// What a list is limited to: the whole region, or the children of a resource.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Region,
    /// Security groups with these IDs, e.g. those of an instance.
    SecurityGroups(Vec<String>),
    /// The rules of one security group.
    SecurityGroup(String),
    /// Something on one instance, e.g. its containers.
    Instance(String),
    /// One folder of a bucket; `prefix` is empty or ends with `/`.
    Folder {
        bucket: String,
        region: String,
        prefix: String,
    },
    /// One object, e.g. for its versions.
    Object {
        bucket: String,
        region: String,
        key: String,
    },
    /// One Lambda function, e.g. for its versions.
    Function(String),
    /// One CloudWatch log group, e.g. for its streams.
    LogGroup(String),
    /// One ECR repository, e.g. for its images.
    Repository(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Muted,
    Good,
    Warn,
    Bad,
    Accent,
}

/// What a column sorts by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SortValue {
    None,
    Number(i64),
    Time(Timestamp),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub tone: Tone,
    pub sort: SortValue,
}

impl Cell {
    pub fn text(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            sort: SortValue::Text(text.to_lowercase()),
            text,
            tone: Tone::Normal,
        }
    }

    pub fn muted(text: impl Into<String>) -> Self {
        Self {
            tone: Tone::Muted,
            ..Self::text(text)
        }
    }

    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub fn number(text: impl Into<String>, value: i64) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Normal,
            sort: SortValue::Number(value),
        }
    }

    /// A time; the TUI shows it as an age (`3 days ago`).
    pub fn time(at: Option<Timestamp>) -> Self {
        Self {
            text: at.map(|at| at.to_string()).unwrap_or_default(),
            tone: Tone::Muted,
            sort: at.map_or(SortValue::None, SortValue::Time),
        }
    }

    pub fn empty() -> Self {
        Self {
            text: String::new(),
            tone: Tone::Muted,
            sort: SortValue::None,
        }
    }
}

/// One row of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Unique in its list: an instance ID, a bucket name, a key, a version ID.
    pub id: String,
    /// What the user calls it: the Name tag, a file name. Typed to confirm dangerous actions.
    pub name: String,
    pub cells: Vec<Cell>,
    /// Where Enter leads, if anywhere.
    pub open: Option<(Kind, Scope)>,
    /// Decides which actions make sense, e.g. `running` or `stopped`.
    pub state: Option<String>,
    /// The raw data, where the list already has it as JSON (e.g. `docker ps`).
    pub raw: Option<String>,
}

impl Item {
    pub fn new(id: impl Into<String>, name: impl Into<String>, cells: Vec<Cell>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            cells,
            open: None,
            state: None,
            raw: None,
        }
    }

    pub fn opens(mut self, kind: Kind, scope: Scope) -> Self {
        self.open = Some((kind, scope));
        self
    }

    pub fn state(mut self, state: impl Into<String>) -> Self {
        self.state = Some(state.into());
        self
    }
}

/// One page of a list; `next` continues it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Page {
    pub items: Vec<Item>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Details {
    pub sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub fields: Vec<(String, String)>,
}

impl Section {
    pub fn new(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            fields: Vec::new(),
        }
    }

    /// Adds a field unless its value is empty.
    pub fn field(mut self, label: &str, value: impl Into<String>) -> Self {
        let value = value.into();
        if !value.is_empty() {
            self.fields.push((label.to_owned(), value));
        }
        self
    }

    pub fn field_opt(self, label: &str, value: Option<impl Into<String>>) -> Self {
        match value {
            Some(value) => self.field(label, value),
            None => self,
        }
    }
}

/// Everything awsdeck can do with a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Start,
    Stop,
    Reboot,
    Terminate,
    /// A shell on the instance through Session Manager.
    Shell,
    /// The Docker containers on the instance.
    Containers,
    ContainerLogs,
    ContainerShell,
    Snapshot,
    DeleteVolume,
    Disassociate,
    Release,
    AddRule,
    RemoveRule,
    Download,
    Upload,
    DeleteObject,
    RestoreVersion,
    PresignedUrl,
    Invoke,
    /// Log events of a group or stream, read again every few seconds.
    Events,
    /// CloudWatch Live Tail: events as they come, billed by the minute.
    LiveTail,
    SetRetention,
    DeleteLogGroup,
    DeleteLogStream,
    ScanFindings,
    CopyPullCommand,
    DeleteImage,
    ShowValue,
    CopyValue,
    PutValue,
    DeleteParameter,
    RunDocument,
    /// Puts the ID into the clipboard.
    CopyId,
}

/// How the TUI carries out an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The backend changes something in AWS (or reads something, like a download).
    Api,
    /// A program gets the terminal, e.g. a shell.
    Terminal,
    /// Opens another view.
    View,
    /// Nothing leaves the computer.
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: &'static str,
    pub default: String,
    pub hint: &'static str,
    /// Shown as dots while typed, e.g. a password.
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionSpec {
    pub action: Action,
    pub label: &'static str,
    /// Works without the menu, from the list.
    pub key: Option<char>,
    /// `None` for actions that change nothing in AWS.
    pub risk: Option<Risk>,
    pub effect: Effect,
    /// Asked before the action runs, e.g. where to save a download.
    pub fields: Vec<Field>,
}

impl ActionSpec {
    pub fn new(action: Action, label: &'static str, effect: Effect) -> Self {
        Self {
            action,
            label,
            key: None,
            risk: None,
            effect,
            fields: Vec::new(),
        }
    }

    pub fn key(mut self, key: char) -> Self {
        self.key = Some(key);
        self
    }

    pub fn risk(mut self, risk: Risk) -> Self {
        self.risk = Some(risk);
        self
    }

    pub fn field(
        mut self,
        label: &'static str,
        default: impl Into<String>,
        hint: &'static str,
    ) -> Self {
        self.fields.push(Field {
            label,
            default: default.into(),
            hint,
            secret: false,
        });
        self
    }

    pub fn secret_field(mut self, label: &'static str, hint: &'static str) -> Self {
        self.fields.push(Field {
            label,
            default: String::new(),
            hint,
            secret: true,
        });
        self
    }
}
