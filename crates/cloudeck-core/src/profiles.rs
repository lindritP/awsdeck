//! The AWS profiles of `~/.aws/config` and `~/.aws/credentials`.
//!
//! Only what the profile picker needs: names, how each profile gets its credentials, and its region. The SDK reads the
//! files again itself when it resolves credentials.

use std::{collections::BTreeMap, env, fs, path::PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    /// IAM Identity Center: needs `aws sso login` in a browser now and then.
    Sso,
    AssumeRole,
    /// Access keys in the credentials file.
    Static,
    /// `credential_process`
    Process,
    Other,
}

impl ProfileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sso => "SSO",
            Self::AssumeRole => "role",
            Self::Static => "keys",
            Self::Process => "process",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub kind: ProfileKind,
    pub region: Option<String>,
}

/// Reads both files from where the AWS CLI looks for them. A missing file counts as empty.
pub fn load() -> Vec<Profile> {
    let read = |variable: &str, default: &str| {
        env::var_os(variable)
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|home| home.join(".aws").join(default)))
            .and_then(|path| fs::read_to_string(path).ok())
            .unwrap_or_default()
    };
    parse(
        &read("AWS_CONFIG_FILE", "config"),
        &read("AWS_SHARED_CREDENTIALS_FILE", "credentials"),
    )
}

/// Profiles from the text of both files: `default` first, then by name.
pub fn parse(config: &str, credentials: &str) -> Vec<Profile> {
    let mut settings: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (section, keys) in sections(config) {
        let name = match section.split_once(char::is_whitespace) {
            Some(("profile", name)) => name.trim(),
            None if section == "default" => "default",
            // sso-session, services and other sections are no profiles
            _ => continue,
        };
        settings.entry(name.to_owned()).or_default().extend(keys);
    }
    for (name, keys) in sections(credentials) {
        let profile = settings.entry(name).or_default();
        for (key, value) in keys {
            profile.entry(key).or_insert(value);
        }
    }

    let mut profiles: Vec<Profile> = settings
        .into_iter()
        .map(|(name, keys)| Profile {
            kind: kind_of(&keys),
            region: keys.get("region").cloned(),
            name,
        })
        .collect();
    profiles.sort_by(|a, b| (a.name != "default", &a.name).cmp(&(b.name != "default", &b.name)));
    profiles
}

fn kind_of(keys: &BTreeMap<String, String>) -> ProfileKind {
    let has = |key: &str| keys.contains_key(key);
    if has("sso_session") || has("sso_start_url") {
        ProfileKind::Sso
    } else if has("role_arn") {
        ProfileKind::AssumeRole
    } else if has("credential_process") {
        ProfileKind::Process
    } else if has("aws_access_key_id") {
        ProfileKind::Static
    } else {
        ProfileKind::Other
    }
}

/// The sections of an INI file of the AWS CLI with their keys (lowercase).
fn sections(text: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let mut sections: Vec<(String, BTreeMap<String, String>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            sections.push((header.trim().to_owned(), BTreeMap::new()));
            continue;
        }
        // indented lines are nested settings, e.g. below `s3 =`
        if raw.starts_with(char::is_whitespace) {
            continue;
        }
        if let (Some((_, keys)), Some((key, value))) = (sections.last_mut(), line.split_once('=')) {
            keys.insert(key.trim().to_lowercase(), value.trim().to_owned());
        }
    }
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "
[default]
region = eu-central-1

[profile prod]
sso_session = company
sso_account_id = 111122223333
sso_role_name = AdministratorAccess
region = eu-west-1
s3 =
  region = should-be-ignored

[sso-session company]
sso_start_url = https://example.awsapps.com/start
sso_region = eu-central-1

# a comment
[profile ci]
role_arn = arn:aws:iam::111122223333:role/ci
source_profile = default

[profile legacy-sso]
sso_start_url = https://example.awsapps.com/start

[profile tool]
credential_process = /usr/local/bin/creds
";

    const CREDENTIALS: &str = "
[default]
aws_access_key_id = AKIAEXAMPLE
aws_secret_access_key = secret

[keys-only]
aws_access_key_id = AKIAEXAMPLE2
";

    fn profile(name: &str, kind: ProfileKind, region: Option<&str>) -> Profile {
        Profile {
            name: name.into(),
            kind,
            region: region.map(Into::into),
        }
    }

    #[test]
    fn reads_profiles_from_both_files() {
        assert_eq!(
            parse(CONFIG, CREDENTIALS),
            [
                profile("default", ProfileKind::Static, Some("eu-central-1")),
                profile("ci", ProfileKind::AssumeRole, None),
                profile("keys-only", ProfileKind::Static, None),
                profile("legacy-sso", ProfileKind::Sso, None),
                profile("prod", ProfileKind::Sso, Some("eu-west-1")),
                profile("tool", ProfileKind::Process, None),
            ]
        );
    }

    #[test]
    fn empty_files_have_no_profiles() {
        assert_eq!(parse("", ""), []);
    }

    #[test]
    fn config_file_wins_over_credentials_file() {
        let profiles = parse(
            "[profile x]\nregion = us-east-1\n",
            "[x]\nregion = eu-west-1\n",
        );
        assert_eq!(profiles[0].region.as_deref(), Some("us-east-1"));
    }
}
