//! The user's settings in `~/.config/awsdeck/config.toml`. Every setting is optional.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// One of the built-in themes; the terminal's own colours if unset.
    pub theme: Option<String>,
    /// Start in read-only mode: no action can change anything in AWS.
    pub read_only: bool,
    /// Profiles that need the resource name typed before any change. `*` matches any text, e.g. `"*prod*"`.
    pub protected_profiles: Vec<String>,
    /// The profile to start with, instead of `AWS_PROFILE` or `default`.
    pub default_profile: Option<String>,
    /// The region for profiles without one.
    pub default_region: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid settings in {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
}

impl Config {
    pub fn default_path() -> Option<PathBuf> {
        crate::paths::config_dir().map(|dir| dir.join("config.toml"))
    }

    /// The settings in `path`, or the defaults if there is no such file.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|source| ConfigError::Parse {
                path: path.to_owned(),
                source: Box::new(source),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    pub fn is_protected(&self, profile: &str) -> bool {
        self.protected_profiles
            .iter()
            .any(|pattern| wildcard_match(pattern, profile))
    }
}

/// Whether `text` matches `pattern`, in which `*` stands for any text (also none).
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        // no `*` at all
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(index) => rest = &rest[index + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(wildcard_match("prod", "prod"));
        assert!(!wildcard_match("prod", "prod-eu"));
        assert!(wildcard_match("*prod*", "acme-prod-eu"));
        assert!(wildcard_match("*prod*", "prod"));
        assert!(wildcard_match("prod-*", "prod-eu"));
        assert!(!wildcard_match("prod-*", "acme-prod-eu"));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXcYYb"));
        assert!(wildcard_match("*", "anything"));
        assert!(!wildcard_match("ab*ba", "aba"));
    }

    #[test]
    fn reads_all_settings() {
        let config: Config = toml::from_str(
            r#"
            theme = "nord"
            read_only = true
            protected_profiles = ["fliesen", "*prod*"]
            default_profile = "fliesen"
            default_region = "eu-central-1"
            "#,
        )
        .unwrap();
        assert_eq!(config.theme.as_deref(), Some("nord"));
        assert!(config.read_only);
        assert!(config.is_protected("fliesen"));
        assert!(config.is_protected("acme-prod"));
        assert!(!config.is_protected("sandbox"));
        assert_eq!(config.default_profile.as_deref(), Some("fliesen"));
        assert_eq!(config.default_region.as_deref(), Some("eu-central-1"));
    }

    #[test]
    fn rejects_unknown_settings() {
        let error = toml::from_str::<Config>("protected_profile = [\"x\"]").unwrap_err();
        assert!(error.to_string().contains("unknown field"), "{error}");
    }

    #[test]
    fn missing_file_means_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(&dir.path().join("config.toml")).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn invalid_file_names_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "read_only = maybe").unwrap();
        let error = Config::load(&path).unwrap_err().to_string();
        assert!(error.contains(&path.display().to_string()), "{error}");
    }
}
