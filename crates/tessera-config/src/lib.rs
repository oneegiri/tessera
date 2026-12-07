//! Configuration and persistence for Tessera.
//!
//! Owns where Tessera keeps its files ([`paths`]), how logging to those files
//! is set up ([`logging`]), and reading and writing the TOML files:
//! [`config`] (`config.toml`), [`state`] (`state.toml`), [`pins`]
//! (`pins.toml`), [`tray`] (`tray.toml`), and more in later phases. All
//! files go through
//! [`toml_file`], which writes them atomically.
#![forbid(unsafe_code)]

pub mod config;
pub mod logging;
pub mod paths;
pub mod pins;
pub mod state;
pub mod toml_file;
pub mod tray;
