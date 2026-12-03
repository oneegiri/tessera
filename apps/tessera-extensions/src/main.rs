//! `tessera-extensions.exe`: the widget and extension host.
//!
//! Runs desktop widgets and sandboxed Luau extensions in a separate process,
//! so a misbehaving extension can never take the taskbar down with it.
// Release builds run without a console window; debug builds keep one for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use anyhow::Context;
use tessera_config::logging::{self, Process};
use tessera_config::paths::DataDirs;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // `{:#}` prints the full context chain on one line.
            tracing::error!("fatal: {error:#}");
            // Also print it, in case logging itself is what failed.
            eprintln!("tessera-extensions: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the process and returns any fatal error to `main`.
fn run() -> anyhow::Result<()> {
    let dirs = DataDirs::from_env().context("cannot locate Tessera's data folders")?;
    logging::init(Process::Extensions, &dirs.logs_dir()).context("cannot start logging")?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "Tessera extension host starting"
    );
    // Stop before doing anything else on Windows versions we don't support;
    // the user has already been shown a message box explaining why.
    let windows = tessera_win::version::require_supported()
        .context("unsupported or undetectable Windows version")?;
    tracing::info!(%windows, "detected Windows version");
    tracing::info!("Tessera extension host exiting");
    Ok(())
}
