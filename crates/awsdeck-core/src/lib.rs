//! Headless core of awsdeck: everything that does not draw to the terminal.
//!
//! The TUI crate (`awsdeck`) depends on this crate, never the other way round.

pub mod audit;
pub mod backend;
pub mod config;
pub mod guard;
pub mod health;
pub mod host;
pub mod model;
pub mod paths;
pub mod profiles;
pub mod project;
pub mod regions;
pub mod warnings;
