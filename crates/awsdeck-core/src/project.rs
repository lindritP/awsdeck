//! The project file `.awsdeck.toml`: what awsdeck needs to know about one project that it cannot find out itself.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::Deserialize;

pub const FILE_NAME: &str = ".awsdeck.toml";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub project: About,
    pub server: Option<Server>,
    pub deploy: Option<Deploy>,
    pub health: Option<Health>,
    #[serde(default)]
    pub backups: Backups,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct About {
    pub name: String,
    /// The AWS profile for this project; the command line can override it.
    pub profile: Option<String>,
    pub region: Option<String>,
}

/// One EC2 instance that runs the project, usually with Docker Compose.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// `i-0123…` or `tag:Name=web`
    pub instance: InstanceSelector,
    /// Only show the containers of this Compose project (the label `com.docker.compose.project`).
    pub compose_project: Option<String>,
    /// The shell on the server switches to this user (`sudo -iu`).
    pub run_as: Option<String>,
}

/// Deployments are runs of an SSM document with the release (an image tag) as parameter.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deploy {
    pub ssm_document: String,
    pub parameter: String,
    /// A release can be deployed once its tag exists in all of them.
    pub ecr_repositories: Vec<String>,
    /// Tags that are no releases.
    #[serde(default = "default_ignored_tags")]
    pub ignore_tags: Vec<String>,
}

fn default_ignored_tags() -> Vec<String> {
    vec!["latest".into(), "buildcache".into()]
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub url: String,
    /// Text the response must contain.
    pub expect: Option<String>,
    /// The URL's host must resolve to the server's public IP address.
    #[serde(default)]
    pub check_dns: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backups {
    pub s3: Option<S3Backups>,
    pub aws_backup_vault: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct S3Backups {
    pub bucket: String,
    pub prefix: String,
    /// A warning once the newest backup is older.
    #[serde(default = "default_max_age_hours")]
    pub max_age_hours: u32,
}

fn default_max_age_hours() -> u32 {
    26
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum InstanceSelector {
    Id(String),
    Tag { key: String, value: String },
}

impl FromStr for InstanceSelector {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Some(tag) = text.strip_prefix("tag:") {
            return match tag.split_once('=') {
                Some((key, value)) if !key.is_empty() && !value.is_empty() => Ok(Self::Tag {
                    key: key.into(),
                    value: value.into(),
                }),
                _ => Err(format!("{text:?}: write a tag as tag:Key=Value")),
            };
        }
        if text.starts_with("i-") && text.len() > 2 {
            return Ok(Self::Id(text.into()));
        }
        Err(format!(
            "{text:?} is neither an instance ID (i-…) nor a tag (tag:Key=Value)"
        ))
    }
}

impl TryFrom<String> for InstanceSelector {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl fmt::Display for InstanceSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id(id) => f.write_str(id),
            Self::Tag { key, value } => write!(f, "tag:{key}={value}"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid project file {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("invalid project file {path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

impl Project {
    /// The project file in `start` or the nearest folder above it.
    pub fn find(start: &Path) -> Option<PathBuf> {
        start
            .ancestors()
            .map(|dir| dir.join(FILE_NAME))
            .find(|path| path.is_file())
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let text = fs::read_to_string(path).map_err(|source| ProjectError::Read {
            path: path.to_owned(),
            source,
        })?;
        let project: Self = toml::from_str(&text).map_err(|source| ProjectError::Parse {
            path: path.to_owned(),
            source: Box::new(source),
        })?;
        project
            .validate()
            .map_err(|message| ProjectError::Invalid {
                path: path.to_owned(),
                message,
            })?;
        Ok(project)
    }

    fn validate(&self) -> Result<(), String> {
        if let Some(deploy) = &self.deploy {
            if deploy.ecr_repositories.is_empty() {
                return Err("[deploy] needs at least one entry in ecr_repositories".into());
            }
            if self.server.is_none() {
                return Err("[deploy] needs a [server] to deploy to".into());
            }
        }
        if let Some(health) = &self.health {
            if !health.url.starts_with("https://") && !health.url.starts_with("http://") {
                return Err(format!(
                    "[health] url {:?} must start with https:// or http://",
                    health.url
                ));
            }
            if health.check_dns && self.server.is_none() {
                return Err(
                    "[health] check_dns compares with the [server]'s IP address, add a [server]"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
        [project]
        name = "Fliesen Office"
        profile = "fliesen"
        region = "eu-central-1"

        [server]
        instance = "tag:Name=fliesen-office"
        compose_project = "fliesen-office"
        run_as = "ec2-user"

        [deploy]
        ssm_document = "fliesen-office-deploy"
        parameter = "ReleaseId"
        ecr_repositories = ["invoice-backend", "invoice-frontend"]

        [health]
        url = "https://app.example.com/api/actuator/health"
        expect = "UP"
        check_dns = true

        [backups]
        s3 = { bucket = "app-bucket", prefix = "backups/db/daily/" }
        aws_backup_vault = "fliesen-office"
    "#;

    fn write(dir: &Path, text: &str) -> PathBuf {
        let path = dir.join(FILE_NAME);
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn reads_a_full_project() {
        let project: Project = toml::from_str(FULL).unwrap();
        project.validate().unwrap();
        let server = project.server.unwrap();
        assert_eq!(
            server.instance,
            InstanceSelector::Tag {
                key: "Name".into(),
                value: "fliesen-office".into()
            }
        );
        let deploy = project.deploy.unwrap();
        assert_eq!(deploy.ignore_tags, ["latest", "buildcache"]);
        let s3 = project.backups.s3.unwrap();
        assert_eq!(s3.max_age_hours, 26);
    }

    #[test]
    fn only_the_name_is_required() {
        let project: Project = toml::from_str("[project]\nname = \"x\"").unwrap();
        assert!(project.server.is_none());
        assert_eq!(project.backups, Backups::default());
    }

    #[test]
    fn instance_selectors() {
        assert_eq!("i-0abc".parse(), Ok(InstanceSelector::Id("i-0abc".into())));
        assert!("tag:Name".parse::<InstanceSelector>().is_err());
        assert!("web-1".parse::<InstanceSelector>().is_err());
        assert_eq!(
            "tag:Name=web"
                .parse::<InstanceSelector>()
                .unwrap()
                .to_string(),
            "tag:Name=web"
        );
    }

    #[test]
    fn typos_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(
            dir.path(),
            "[project]\nname = \"x\"\n[server]\ninstanse = \"i-1\"",
        );
        let error = Project::load(&path).unwrap_err().to_string();
        assert!(error.contains("instanse"), "{error}");
    }

    #[test]
    fn deploy_needs_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let text = "[project]\nname = \"x\"\n[deploy]\nssm_document = \"d\"\nparameter = \"p\"\necr_repositories = [\"r\"]";
        let error = Project::load(&write(dir.path(), text))
            .unwrap_err()
            .to_string();
        assert!(error.contains("[server]"), "{error}");
    }

    #[test]
    fn found_in_a_parent_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "[project]\nname = \"x\"");
        let nested = dir.path().join("a/b");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(Project::find(&nested), Some(path));
        assert_eq!(Project::find(Path::new("/")), None);
    }
}
