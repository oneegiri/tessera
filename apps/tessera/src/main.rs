//! `tessera.exe`: the core shell process.
//!
//! Hosts the taskbar, Start menu and notification island. It is the trusted,
//! lean process: no third-party code ever runs inside it.
//!
//! Command line:
//! - no arguments: run the shell. Shows Tessera's taskbar first, then hides
//!   Explorer's taskbar (never the other way round), and runs until the
//!   emergency hotkey, console close, session end or a crash.
//! - `--safe-mode`: run with the default skin and no optional features
//!   (extensions, widgets, undocumented-API adapters). Can be combined with
//!   any command below.
//! - `--restore-explorer`: give the taskbar back to Explorer and exit
//!   (recovery tool, also used by `restore-taskbar.cmd`).
//! - Debug builds only, for testing the safety net:
//!   - `--debug-hide-test`: hide Explorer's taskbar until the emergency hotkey
//!     is pressed or [`HIDE_TEST_DURATION`] passes, then restore it.
//!   - `--debug-crash`: run the full shell, then crash on purpose after
//!     [`CRASH_TEST_DELAY`] to prove the crash handler restores the taskbar
//!     and releases the bar's reserved screen space.
//!
//! Safety net, active in every mode: the crash handler, the console close /
//! Ctrl+C handler, the session-end handler (logoff/shutdown, once a window
//! exists) and the emergency hotkey (`Ctrl+Alt+Shift+F12`) whenever the
//! taskbar is hidden. Debug builds also register `Ctrl+Alt+Shift+F11`, which
//! simulates a graphics driver reset.

// Release builds run without a console window; debug builds keep one for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod crash;
mod takeover;
mod taskbar;

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use taskbar::bar::TaskbarWindow;
use taskbar::icons::IconWorker;
use taskbar::launcher::Launcher;
use taskbar::pins::PinSaver;
use taskbar::pointer::Click;
use taskbar::tracker::{LiveWindows, WindowSystem};
use taskbar::{Helpers, TaskbarApps};
use tessera_config::config::Config;
use tessera_config::logging::{self, Process};
use tessera_config::paths::DataDirs;
use tessera_win::com::ComApartment;
use tessera_win::instance::{self, InstanceError, SingleInstance};
use tessera_win::message_loop::{
    self, Flow, HotKey, LoopEvent, LoopWaker, Modifiers, MouseButton, Timer, VIRTUAL_KEY, VK_F11,
    VK_F12, WindowEvent,
};
use tessera_win::shellhook::ShellHook;

/// Id of the debug hotkey that simulates a graphics device loss.
const DEVICE_LOSS_HOTKEY_ID: i32 = 2;

/// Modifier keys shared by Tessera's emergency and debug hotkeys.
const SAFETY_MODIFIERS: Modifiers = Modifiers {
    ctrl: true,
    alt: true,
    shift: true,
};

/// How long `--debug-hide-test` keeps Explorer's taskbar hidden at most.
const HIDE_TEST_DURATION: Duration = Duration::from_secs(10);

/// How long `--debug-crash` waits before crashing on purpose.
const CRASH_TEST_DELAY: Duration = Duration::from_secs(3);

/// Id of the emergency hotkey, reported back by the message loop.
const EMERGENCY_HOTKEY_ID: i32 = 1;

/// What this run of `tessera.exe` should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    /// Run the shell.
    Run,
    /// Restore Explorer's taskbar and exit.
    RestoreExplorer,
    /// Hide Explorer's taskbar until the hotkey or a timeout (debug builds only).
    DebugHideTest,
    /// Run the shell, then crash on purpose (debug builds only).
    DebugCrash,
}

/// Everything chosen on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Options {
    /// The action to perform.
    command: Command,
    /// Run with defaults only and every optional feature disabled.
    safe_mode: bool,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // `{:#}` prints the full context chain on one line.
            tracing::error!("fatal: {error:#}");
            // Also print it, in case logging itself is what failed.
            eprintln!("tessera: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the process and returns any fatal error to `main`.
fn run() -> anyhow::Result<()> {
    let started = Instant::now();
    let dirs = DataDirs::from_env().context("cannot locate Tessera's data folders")?;
    logging::init(Process::Shell, &dirs.logs_dir()).context("cannot start logging")?;
    let state_file = dirs.state_file();

    // The safety net goes up before anything can touch the taskbar.
    crash::install_panic_hook(state_file.clone());
    if let Err(error) = crash::install_console_handler(state_file.clone()) {
        tracing::warn!("console close handling unavailable: {error:#}");
    }

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "Tessera shell starting"
    );
    let options = parse_args(std::env::args().skip(1))?;
    tracing::info!(?options.command, options.safe_mode, "options selected");
    if options.safe_mode {
        tracing::warn!("safe mode: default skin, no extensions, widgets or adapters");
    }

    // Stop before doing anything else on Windows versions we don't support;
    // the user has already been shown a message box explaining why.
    let windows = tessera_win::version::require_supported()
        .context("unsupported or undetectable Windows version")?;
    tracing::info!(%windows, "detected Windows version");

    // Two shells would fight over Explorer's taskbar. The restore command is
    // exempt: it must work even while (or because) a shell is running.
    let _instance = if options.command == Command::RestoreExplorer {
        None
    } else {
        match SingleInstance::acquire(instance::SHELL_LOCK) {
            Ok(instance) => Some(instance),
            Err(InstanceError::AlreadyRunning) => {
                tracing::info!("Tessera is already running; exiting");
                return Ok(());
            }
            Err(error) => return Err(error).context("cannot check for another Tessera"),
        }
    };

    match options.command {
        Command::Run => run_shell(&dirs, started, options.safe_mode, None)?,
        Command::RestoreExplorer => {
            takeover::restore(&takeover::ExplorerTaskbar, &state_file)
                .context("cannot restore the taskbar")?;
        }
        Command::DebugHideTest => run_hide_test(&state_file)?,
        Command::DebugCrash => {
            run_shell(&dirs, started, options.safe_mode, Some(CRASH_TEST_DELAY))?
        }
    }
    tracing::info!("Tessera shell exiting");
    Ok(())
}

/// Runs the shell: Tessera's taskbar first, then Explorer's taskbar hidden,
/// until the emergency hotkey is pressed. With `crash_after`, crashes on
/// purpose once that time has passed (`--debug-crash`).
///
/// # Errors
///
/// Fails if the bar can't be shown (Explorer's taskbar is then never hidden),
/// or the taskbar can't be hidden or restored. The taskbar is restored on
/// every path, including errors.
fn run_shell(
    dirs: &DataDirs,
    started: Instant,
    safe_mode: bool,
    crash_after: Option<Duration>,
) -> anyhow::Result<()> {
    let state_file = dirs.state_file();
    let state_file = state_file.as_path();
    // COM is needed for app identities; without it they fall back to
    // program paths, which is worse grouping but no reason to stop.
    let _com = ComApartment::single_threaded()
        .inspect_err(|error| tracing::warn!("COM unavailable: {error:#}"))
        .ok();
    let config = load_config(dirs, safe_mode);
    // A small file, read once before the first frame so pins appear with it.
    let mut pins = taskbar::pins::load(&dirs.pins_file());
    // First run: start from the pins of Windows' own taskbar (a few small
    // shortcut files, read once; saved below so this never repeats).
    if pins.first_run {
        pins.pins = taskbar::import::import_windows_pins(config.adapters.taskband_order);
    }
    let mut bar = TaskbarWindow::show().context("cannot show Tessera's bar")?;
    tracing::info!(
        elapsed_ms = started.elapsed().as_millis(),
        "first frame shown (budget: 300 ms)"
    );

    // Only now that Tessera's bar is visible may Explorer's be hidden.
    let hidden = takeover::HiddenTaskbar::hide(takeover::ExplorerTaskbar, state_file)
        .context("cannot hide the taskbar")?;
    // Explorer's taskbar no longer holds its strip; claim the freed space
    // now rather than waiting for the shell's notification.
    if let Err(error) = bar.relayout() {
        tracing::error!("moving the bar after hiding Explorer's taskbar failed: {error:#}");
    }
    install_session_end_handler(state_file);
    let _emergency = register_emergency_hotkey();
    let _device_loss = cfg!(debug_assertions)
        .then(|| register_hotkey(DEVICE_LOSS_HOTKEY_ID, VK_F11, "Ctrl+Alt+Shift+F11"))
        .flatten();
    let crash_timer = crash_after.map(Timer::start).transpose()?;
    if let Some(delay) = crash_after {
        tracing::info!(seconds = delay.as_secs(), "will crash on purpose");
    }
    let bar_window = bar.window_id();

    // Start listening before the first scan, so no window is missed in
    // between. Without notifications the list only shows the startup state.
    let _shell_hook = ShellHook::start()
        .inspect_err(|error| tracing::warn!("live window updates unavailable: {error:#}"))
        .ok();
    // Without the icon thread, buttons keep grey placeholder squares.
    let icon_worker = IconWorker::start(LoopWaker::current())
        .inspect_err(|error| tracing::warn!("app icons unavailable: {error:#}"))
        .ok();
    // Without the launcher thread, pins without windows can't be started.
    let launcher = Launcher::start()
        .inspect_err(|error| tracing::warn!("starting pinned apps unavailable: {error:#}"))
        .ok();
    // A damaged pins file is never overwritten; pin changes then last until exit.
    let saver = if pins.can_save {
        PinSaver::start(dirs.pins_file())
            .inspect_err(|error| tracing::warn!("saving pins unavailable: {error:#}"))
            .ok()
    } else {
        None
    };
    // Saved even when nothing was imported, so the import runs only once.
    if pins.first_run
        && let Some(saver) = &saver
    {
        saver.save(&pins.pins);
    }
    let helpers = Helpers {
        icons: icon_worker,
        launcher,
        saver,
    };
    let mut apps = TaskbarApps::new(LiveWindows, pins.pins, bar.icon_size_px(), helpers);
    show_buttons(&mut bar, &apps);

    message_loop::run(|event| match event {
        LoopEvent::Shell(shell_event) => {
            if apps.handle_shell(shell_event) {
                show_buttons(&mut bar, &apps);
            }
            Flow::Continue
        }
        LoopEvent::Wake => {
            if apps.collect_icons() {
                show_buttons(&mut bar, &apps);
            }
            Flow::Continue
        }
        LoopEvent::ExplorerTaskbarShown => {
            hidden.hide_again();
            Flow::Continue
        }
        LoopEvent::HotKey(EMERGENCY_HOTKEY_ID) => {
            tracing::info!("emergency hotkey pressed");
            Flow::Exit
        }
        LoopEvent::HotKey(DEVICE_LOSS_HOTKEY_ID) => {
            if let Err(error) = bar.simulate_device_loss() {
                tracing::error!("redrawing after simulated device loss failed: {error:#}");
            }
            Flow::Continue
        }
        LoopEvent::Timer(id) if crash_timer.as_ref().is_some_and(|timer| timer.id() == id) => {
            crash_on_purpose()
        }
        LoopEvent::Window { window, event } if window == bar_window => {
            match event {
                WindowEvent::DpiChanged(_)
                | WindowEvent::DisplayChanged
                | WindowEvent::AppBarPositionChanged => {
                    // A failed relayout leaves the old bar in place; never exit for it.
                    if let Err(error) = bar.relayout() {
                        tracing::error!("updating the bar's position failed: {error:#}");
                    }
                    // New scaling: icons are fetched again at the new size.
                    if apps.set_icon_size(bar.icon_size_px()) {
                        show_buttons(&mut bar, &apps);
                    }
                }
                // Hiding the bar for fullscreen apps comes with the real taskbar.
                WindowEvent::FullscreenApp(active) => {
                    tracing::info!(active, "fullscreen app state changed");
                }
                WindowEvent::Pointer(pointer) => {
                    // The bar's look follows from the window events that the
                    // action triggers (activation, minimize), not from the click.
                    match bar.handle_pointer(pointer) {
                        Some(click) if click.mouse == MouseButton::Left => {
                            apps.click(click.index);
                        }
                        Some(click) => {
                            let pins_changed = show_button_menu(&bar, &mut apps, click);
                            // Worker wake-ups sent while the menu was open
                            // were lost (see `tessera_win::menu`).
                            let icons_changed = apps.collect_icons();
                            if pins_changed || icons_changed {
                                show_buttons(&mut bar, &apps);
                            }
                        }
                        None => {}
                    }
                }
            }
            Flow::Continue
        }
        _ => Flow::Continue,
    })?;

    // Give back the reserved screen space before handing the taskbar back.
    drop(bar);
    hidden.restore().context("cannot restore the taskbar")
}

/// Reads `config.toml` (defaults if missing; a damaged file is logged and
/// the defaults are used) and applies `--safe-mode`.
fn load_config(dirs: &DataDirs, safe_mode: bool) -> Config {
    let config = Config::load(&dirs.config_file()).unwrap_or_else(|error| {
        tracing::error!("config file is damaged; using the defaults: {error:#}");
        Config::default()
    });
    let config = config.effective(safe_mode);
    tracing::info!(adapters = ?config.adapters, "settings loaded");
    config
}

/// Shows the pinned and running apps' buttons on the bar. A drawing failure
/// is logged; the bar keeps its previous frame.
fn show_buttons<S: WindowSystem>(bar: &mut TaskbarWindow, apps: &TaskbarApps<S>) {
    if let Err(error) = bar.set_buttons(apps.buttons()) {
        tracing::error!("drawing the taskbar buttons failed: {error:#}");
    }
}

/// Shows the right-click menu of the clicked button and carries out the
/// chosen entry. The buttons can't change while the menu is open (window
/// events wait until it closes), so the index still means the same app.
/// Returns whether the buttons changed (pinned or unpinned).
fn show_button_menu<S: WindowSystem>(
    bar: &TaskbarWindow,
    apps: &mut TaskbarApps<S>,
    click: Click,
) -> bool {
    let Some(menu) = apps.menu(click.index) else {
        return false;
    };
    let chosen = bar
        .show_menu(&menu.entries(), click.at)
        .and_then(|id| menu.item_for(id));
    let Some(item) = chosen else {
        return false;
    };
    tracing::info!(button = click.index, ?item, "menu entry chosen");
    apps.run_menu(click.index, item)
}

/// Releases the bar's screen space and restores the taskbar when Windows
/// logs off, shuts down or restarts.
fn install_session_end_handler(state_file: &Path) {
    let state_file = state_file.to_path_buf();
    let installed = tessera_win::window::on_session_end(move || {
        tracing::info!("session ending; restoring the taskbar");
        // The loop keeps running after this handler; nothing may hide the
        // taskbar again.
        tessera_win::explorer::block_hiding();
        tessera_win::appbar::release_all_in_process();
        if let Err(error) = takeover::restore(&takeover::ExplorerTaskbar, &state_file) {
            tracing::error!("restoring the taskbar at session end failed: {error:#}");
        }
    });
    if let Err(error) = installed {
        tracing::warn!("session end handling unavailable: {error:#}");
    }
}

/// Hides Explorer's taskbar (with no bar of Tessera's) until the emergency
/// hotkey is pressed or [`HIDE_TEST_DURATION`] passes, then restores it.
///
/// # Errors
///
/// Fails if the taskbar can't be hidden or restored, or the loop fails. The
/// taskbar is restored on every path, including errors.
fn run_hide_test(state_file: &Path) -> anyhow::Result<()> {
    let hidden = takeover::HiddenTaskbar::hide(takeover::ExplorerTaskbar, state_file)
        .context("cannot hide the taskbar")?;
    let _hotkey = register_emergency_hotkey();
    let timer = Timer::start(HIDE_TEST_DURATION)?;
    tracing::info!(
        seconds = HIDE_TEST_DURATION.as_secs(),
        "taskbar hidden; press Ctrl+Alt+Shift+F12 to restore it now"
    );

    message_loop::run(|event| match event {
        LoopEvent::HotKey(EMERGENCY_HOTKEY_ID) => {
            tracing::info!("emergency hotkey pressed");
            Flow::Exit
        }
        LoopEvent::Timer(id) if id == timer.id() => Flow::Exit,
        LoopEvent::ExplorerTaskbarShown => {
            hidden.hide_again();
            Flow::Continue
        }
        _ => Flow::Continue,
    })?;

    hidden.restore().context("cannot restore the taskbar")
}

/// Registers `Ctrl+Alt+Shift+F12`, which restores the taskbar and exits.
///
/// If another program already owns the combination, logs a warning and
/// carries on: the crash handler, rescue script and watchdog still work.
fn register_emergency_hotkey() -> Option<HotKey> {
    register_hotkey(EMERGENCY_HOTKEY_ID, VK_F12, "Ctrl+Alt+Shift+F12")
}

/// Registers `Ctrl+Alt+Shift+<key>`; logs a warning and returns `None` if
/// another program already owns it.
fn register_hotkey(id: i32, key: VIRTUAL_KEY, name: &str) -> Option<HotKey> {
    match HotKey::register(id, SAFETY_MODIFIERS, key) {
        Ok(hotkey) => Some(hotkey),
        Err(error) => {
            tracing::warn!("hotkey {name} unavailable (another program may own it): {error:#}");
            None
        }
    }
}

/// Crashes deliberately so the crash handler can be tested (`--debug-crash`).
#[expect(
    clippy::panic,
    reason = "deliberate crash for testing the crash handler"
)]
fn crash_on_purpose() -> ! {
    panic!("deliberate crash requested with --debug-crash");
}

/// Turns command-line arguments (without the program name) into [`Options`].
///
/// # Errors
///
/// Fails on unknown arguments or more than one command, listing what is
/// accepted, so typos are never silently ignored.
fn parse_args(args: impl Iterator<Item = String>) -> anyhow::Result<Options> {
    let debug = cfg!(debug_assertions);
    let mut command = None;
    let mut safe_mode = false;
    for arg in args {
        let next = match arg.as_str() {
            "--safe-mode" => {
                safe_mode = true;
                continue;
            }
            "--restore-explorer" => Command::RestoreExplorer,
            "--debug-hide-test" if debug => Command::DebugHideTest,
            "--debug-crash" if debug => Command::DebugCrash,
            other => bail!("unknown argument `{other}`; accepted: --safe-mode, --restore-explorer"),
        };
        if command.replace(next).is_some() {
            bail!("only one command can be given at a time");
        }
    }
    Ok(Options {
        command: command.unwrap_or(Command::Run),
        safe_mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> anyhow::Result<Options> {
        parse_args(args.iter().map(ToString::to_string))
    }

    #[test]
    fn no_arguments_runs_the_shell_normally() {
        let options = parse(&[]).unwrap();
        assert_eq!(options.command, Command::Run);
        assert!(!options.safe_mode);
    }

    #[test]
    fn restore_explorer_flag_is_recognised() {
        assert_eq!(
            parse(&["--restore-explorer"]).unwrap().command,
            Command::RestoreExplorer
        );
    }

    #[test]
    fn safe_mode_combines_with_a_command_in_any_order() {
        for args in [
            ["--safe-mode", "--restore-explorer"],
            ["--restore-explorer", "--safe-mode"],
        ] {
            let options = parse(&args).unwrap();
            assert!(options.safe_mode);
            assert_eq!(options.command, Command::RestoreExplorer);
        }
    }

    #[test]
    fn debug_commands_exist_only_in_debug_builds() {
        let debug = cfg!(debug_assertions);
        assert_eq!(parse(&["--debug-hide-test"]).is_ok(), debug);
        assert_eq!(parse(&["--debug-crash"]).is_ok(), debug);
    }

    #[test]
    fn unknown_arguments_and_two_commands_are_rejected() {
        assert!(parse(&["--restore-explorr"]).is_err());
        assert!(parse(&["--restore-explorer", "--restore-explorer"]).is_err());
    }
}
