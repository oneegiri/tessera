//! Configuration and persistence for Tessera.
//!
//! Owns where Tessera keeps its files ([`paths`]), how logging to those files
//! is set up ([`logging`]), and (in later phases) reading and writing the TOML
//! configuration files: `config.toml`, `pins.toml`, `state.toml` and friends.
#![forbid(unsafe_code)]

pub mod logging;
pub mod paths;
pub mod state;
