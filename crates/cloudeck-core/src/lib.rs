//! Headless core of cloudeck: everything that does not draw to the terminal.
//!
//! The TUI crate (`cloudeck`) depends on this crate, never the other way round.

pub mod audit;
pub mod backend;
pub mod catalog;
pub mod config;
pub mod errors;
pub mod guard;
pub mod host;
pub mod model;
pub mod paths;
pub mod profiles;
pub mod regions;
pub mod resource;
pub mod services;
