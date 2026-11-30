//! Where awsdeck keeps its files. XDG layout on every platform, also on macOS, as most terminal tools do.

use std::{env, path::PathBuf};

const APP: &str = "awsdeck";

/// `$XDG_CONFIG_HOME/awsdeck`, by default `~/.config/awsdeck`.
pub fn config_dir() -> Option<PathBuf> {
    xdg_dir("XDG_CONFIG_HOME", ".config")
}

/// `$XDG_STATE_HOME/awsdeck`, by default `~/.local/state/awsdeck`.
pub fn state_dir() -> Option<PathBuf> {
    xdg_dir("XDG_STATE_HOME", ".local/state")
}

/// `$XDG_CACHE_HOME/awsdeck`, by default `~/.cache/awsdeck`.
pub fn cache_dir() -> Option<PathBuf> {
    xdg_dir("XDG_CACHE_HOME", ".cache")
}

fn xdg_dir(variable: &str, fallback: &str) -> Option<PathBuf> {
    // the XDG spec says to ignore relative paths
    let base = env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(fallback)))?;
    Some(base.join(APP))
}
