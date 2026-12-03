//! `tessera-watchdog.exe`: the supervisor process.
//!
//! Starts the shell (`tessera.exe`, expected next to this executable), waits
//! for it to end and decides what to do:
//! - the user stopped it (exit code 0): stop too;
//! - it failed to start or was ended from Task Manager (exit code 1): restore
//!   the Windows taskbar and stop, since restarting would fail the same way;
//! - it crashed: restart it after [`RESTART_DELAY`], unless it crashed
//!   [`MAX_CRASHES`] times within [`CRASH_WINDOW`]; then restore the Windows
//!   taskbar, tell the user, and stop.
//!
//! Waiting for the shell blocks inside Windows, so the watchdog uses no CPU.
//! It is kept tiny (under 2 MB of RAM) so it is the last thing to break.
//!
//! Command line (debug builds only): `--debug-crash-loop` starts the shell in
//! a mode that crashes three seconds after every start, to test giving up.

// Release builds run without a console window; debug builds keep one for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod policy;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use policy::{CrashDecision, CrashPolicy, ShellExit};
use tessera_config::logging::{self, Process};
use tessera_config::paths::DataDirs;
use tessera_win::instance::{self, InstanceError, SingleInstance};

/// File name of the shell executable, looked up next to the watchdog.
const SHELL_EXE: &str = "tessera.exe";

/// Pause before restarting a crashed shell, so a crash at startup can't spin
/// the CPU.
const RESTART_DELAY: Duration = Duration::from_secs(1);

/// Crashes within [`CRASH_WINDOW`] that make the watchdog give up.
const MAX_CRASHES: usize = 3;

/// Time window for counting crashes.
const CRASH_WINDOW: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // `{:#}` prints the full context chain on one line.
            tracing::error!("fatal: {error:#}");
            // Also print it, in case logging itself is what failed.
            eprintln!("tessera-watchdog: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the process and returns any fatal error to `main`.
fn run() -> anyhow::Result<()> {
    let dirs = DataDirs::from_env().context("cannot locate Tessera's data folders")?;
    logging::init(Process::Watchdog, &dirs.logs_dir()).context("cannot start logging")?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "Tessera watchdog starting"
    );
    let crash_loop = parse_args(std::env::args().skip(1))?;

    // Stop before doing anything else on Windows versions we don't support;
    // the user has already been shown a message box explaining why.
    let windows = tessera_win::version::require_supported()
        .context("unsupported or undetectable Windows version")?;
    tracing::info!(%windows, "detected Windows version");

    let _instance = match SingleInstance::acquire(instance::WATCHDOG_LOCK) {
        Ok(instance) => instance,
        Err(InstanceError::AlreadyRunning) => {
            tracing::info!("another watchdog is already running; exiting");
            return Ok(());
        }
        Err(error) => return Err(error).context("cannot check for another watchdog"),
    };

    let shell = shell_path()?;
    let shell_args: &[&str] = if crash_loop { &["--debug-crash"] } else { &[] };
    supervise(&shell, shell_args, &dirs.logs_dir())?;
    tracing::info!("Tessera watchdog exiting");
    Ok(())
}

/// Starts the shell and keeps it running according to the crash policy.
///
/// # Errors
///
/// Fails if the shell can't be started at all.
fn supervise(shell: &Path, args: &[&str], logs_dir: &Path) -> anyhow::Result<()> {
    let mut crashes = CrashPolicy::new(MAX_CRASHES, CRASH_WINDOW);
    loop {
        tracing::info!(shell = %shell.display(), ?args, "starting the shell");
        let status = Command::new(shell)
            .args(args)
            .status()
            .with_context(|| format!("cannot start {}", shell.display()))?;
        let code = status.code();

        match policy::classify_exit(code) {
            ShellExit::Requested => {
                tracing::info!("shell stopped by the user");
                return Ok(());
            }
            ShellExit::Failed => {
                tracing::warn!(?code, "shell failed or was ended; restoring the taskbar");
                restore_taskbar(shell);
                return Ok(());
            }
            ShellExit::Crashed => match crashes.record_crash(Instant::now()) {
                CrashDecision::Restart => {
                    tracing::warn!(?code, "shell crashed; restarting");
                    // A blocking pause, not polling: nothing runs meanwhile.
                    std::thread::sleep(RESTART_DELAY);
                }
                CrashDecision::GiveUp => {
                    tracing::error!(
                        ?code,
                        "shell crashed {MAX_CRASHES} times within {} s; giving up",
                        CRASH_WINDOW.as_secs()
                    );
                    restore_taskbar(shell);
                    tell_user_we_gave_up(logs_dir);
                    return Ok(());
                }
            },
        }
    }
}

/// Runs `tessera.exe --restore-explorer` and waits for it.
///
/// The shell's crash handler normally restores the taskbar already; this
/// covers hard crashes where no handler could run. Failures are logged, as
/// there is nothing better to do; the rescue script remains available.
fn restore_taskbar(shell: &Path) {
    match Command::new(shell).arg("--restore-explorer").status() {
        Ok(status) if status.success() => tracing::info!("Windows taskbar restored"),
        Ok(status) => tracing::error!(code = ?status.code(), "restoring the taskbar failed"),
        Err(error) => tracing::error!(%error, "cannot run the taskbar restore"),
    }
}

/// Explains, in a message box, why Tessera is gone.
fn tell_user_we_gave_up(logs_dir: &Path) {
    tessera_win::dialog::show_error(
        "Tessera",
        &format!(
            "Tessera stopped after crashing {MAX_CRASHES} times in a row.\n\n\
             The Windows taskbar has been restored.\n\n\
             Details are in the log files:\n{}",
            logs_dir.display()
        ),
    );
}

/// Path of `tessera.exe`, next to this executable.
///
/// # Errors
///
/// Fails if this executable's location can't be determined.
fn shell_path() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("cannot locate the watchdog executable")?;
    let folder = exe
        .parent()
        .context("the watchdog executable has no parent folder")?;
    Ok(folder.join(SHELL_EXE))
}

/// Reads the command line. Returns whether `--debug-crash-loop` was given.
///
/// # Errors
///
/// Fails on unknown arguments, so typos are never silently ignored.
fn parse_args(args: impl Iterator<Item = String>) -> anyhow::Result<bool> {
    let mut crash_loop = false;
    for arg in args {
        match arg.as_str() {
            "--debug-crash-loop" if cfg!(debug_assertions) => crash_loop = true,
            other => bail!("unknown argument `{other}`; the watchdog takes no arguments"),
        }
    }
    Ok(crash_loop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> anyhow::Result<bool> {
        parse_args(args.iter().map(ToString::to_string))
    }

    #[test]
    fn no_arguments_supervises_the_normal_shell() {
        assert!(!parse(&[]).unwrap());
    }

    #[test]
    fn crash_loop_option_exists_only_in_debug_builds() {
        assert_eq!(
            parse(&["--debug-crash-loop"]).is_ok(),
            cfg!(debug_assertions)
        );
    }

    #[test]
    fn unknown_arguments_are_rejected() {
        assert!(parse(&["--restore-explorer"]).is_err());
    }

    #[test]
    fn shell_is_expected_next_to_the_watchdog() {
        let path = shell_path().unwrap();
        assert_eq!(path.file_name().unwrap(), SHELL_EXE);
    }
}
