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
use taskbar::bar::{ICON_FONT_WIN10, ICON_FONT_WIN11, Target, TaskbarWindow};
use taskbar::calendar::CalendarFlyout;
use taskbar::clock::Clock;
use taskbar::icons::IconWorker;
use taskbar::launcher::Launcher;
use taskbar::network::NetworkIndicator;
use taskbar::overflow::OverflowFlyout;
use taskbar::pins::PinSaver;
use taskbar::saver::FileSaver;
use taskbar::tooltip::{HoverSpot, Screen, TrayTooltip};
use taskbar::tracker::{LiveWindows, WindowSystem};
use taskbar::tray::{LoadedPlacement, TrayPlace, TrayPointer, TrayView, icon_rects};
use taskbar::tray_drag::{ESCAPE_HOTKEY_ID, Handled, Parts, TrayDrag};
use taskbar::{Helpers, TaskbarApps};
use tessera_config::config::Config;
use tessera_config::logging::{self, Process};
use tessera_config::paths::DataDirs;
use tessera_config::tray::TrayFile;
use tessera_win::com::ComApartment;
use tessera_win::instance::{self, InstanceError, SingleInstance};
use tessera_win::menu::ScreenPoint;
use tessera_win::message_loop::{
    self, Flow, HotKey, LoopEvent, LoopWaker, Modifiers, MouseButton, Point, PointerEvent, Timer,
    VIRTUAL_KEY, VK_ESCAPE, VK_F11, VK_F12, WindowEvent,
};
use tessera_win::monitor::PixelRect;
use tessera_win::shellhook::ShellHook;
use tessera_win::tray::TrayHost;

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
        Command::Run => run_shell(&dirs, started, options.safe_mode, windows.is_win11(), None)?,
        Command::RestoreExplorer => {
            takeover::restore(&takeover::ExplorerTaskbar, &state_file)
                .context("cannot restore the taskbar")?;
        }
        Command::DebugHideTest => run_hide_test(&state_file)?,
        Command::DebugCrash => run_shell(
            &dirs,
            started,
            options.safe_mode,
            windows.is_win11(),
            Some(CRASH_TEST_DELAY),
        )?,
    }
    tracing::info!("Tessera shell exiting");
    Ok(())
}

/// Runs the shell: Tessera's taskbar first, then Explorer's taskbar hidden,
/// until the emergency hotkey is pressed. `win11` picks Windows 11's symbol
/// font. With `crash_after`, crashes on purpose once that time has passed
/// (`--debug-crash`).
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
    win11: bool,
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
    let icon_font = if win11 {
        ICON_FONT_WIN11
    } else {
        ICON_FONT_WIN10
    };
    let mut bar = TaskbarWindow::show(icon_font).context("cannot show Tessera's bar")?;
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
    // Without the tray host, apps' tray icons stay with Explorer's hidden
    // taskbar (nothing is lost, they just aren't shown).
    let tray = start_tray(config.adapters.tray_host, bar.screen_rect());
    // Where each icon goes (bar or hidden panel): small files and registry
    // values, read once.
    let placement = if tray.is_some() {
        taskbar::tray::load_placement(&dirs.tray_file(), config.adapters.tray_promoted)
    } else {
        LoadedPlacement::default()
    };
    // A damaged tray.toml is never overwritten; moved icons then stay
    // where they were put until exit.
    let tray_saver = if tray.is_some() && placement.can_save {
        FileSaver::<TrayFile>::start(dirs.tray_file())
            .inspect_err(|error| tracing::warn!("saving tray icon places unavailable: {error:#}"))
            .ok()
    } else {
        None
    };
    let mut tray_view = TrayView::new(bar.tray_icon_size_px(), placement, tray_saver);
    let mut overflow = OverflowFlyout::default();
    let mut tray_drag = TrayDrag::default();
    let mut tooltip = TrayTooltip::default();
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
    let mut clock = Clock::new(config.clock.show_seconds);
    show_clock(&mut bar, &mut clock);
    let mut calendar = CalendarFlyout::default();
    // Started after the bar is up: the first report arrives on a wake-up.
    let mut network = NetworkIndicator::start(LoopWaker::current());

    message_loop::run(|event| {
        let flow = match event {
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
                if network.collect()
                    && let Err(error) = bar.set_network(network.icon())
                {
                    tracing::error!("drawing the network icon failed: {error:#}");
                }
                Flow::Continue
            }
            LoopEvent::ExplorerTaskbarShown => {
                hidden.hide_again();
                // Showing its taskbar also puts Explorer's tray window in front;
                // apps must keep finding Tessera's.
                if let Some(tray) = &tray {
                    tray.bring_to_front();
                }
                Flow::Continue
            }
            LoopEvent::TrayChanged => {
                show_tray(&mut bar, &mut tray_view, tray.as_ref(), &mut overflow);
                tray_drag.icons_changed(&mut Parts {
                    bar: &mut bar,
                    view: &mut tray_view,
                    overflow: &mut overflow,
                });
                tooltip.icons_changed(&tray_view, tooltip_screen(&bar));
                Flow::Continue
            }
            LoopEvent::HotKey(ESCAPE_HOTKEY_ID) => {
                tray_drag.escape(&mut Parts {
                    bar: &mut bar,
                    view: &mut tray_view,
                    overflow: &mut overflow,
                });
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
            LoopEvent::Timer(id) if clock.owns_timer(id) => {
                show_clock(&mut bar, &mut clock);
                Flow::Continue
            }
            LoopEvent::Window { window, event } if window == bar_window => {
                match event {
                    WindowEvent::DpiChanged(_)
                    | WindowEvent::DisplayChanged
                    | WindowEvent::AppBarPositionChanged => {
                        // A drag, the tooltip and the flyouts were placed for
                        // the old bar.
                        tooltip.hide(&tray_view);
                        tray_drag.cancel(&mut Parts {
                            bar: &mut bar,
                            view: &mut tray_view,
                            overflow: &mut overflow,
                        });
                        calendar.close(false);
                        overflow.close(false);
                        // A failed relayout leaves the old bar in place; never exit for it.
                        if let Err(error) = bar.relayout() {
                            tracing::error!("updating the bar's position failed: {error:#}");
                        }
                        if let Some(host) = &tray {
                            host.set_rect(bar.screen_rect());
                        }
                        // New scaling: icons are fetched again at the new size.
                        if apps.set_icon_size(bar.icon_size_px()) {
                            show_buttons(&mut bar, &apps);
                        }
                        if tray_view.set_size(bar.tray_icon_size_px()) {
                            show_tray(&mut bar, &mut tray_view, tray.as_ref(), &mut overflow);
                        }
                    }
                    WindowEvent::TimeChanged
                    | WindowEvent::RegionalFormatsChanged
                    | WindowEvent::Resumed => {
                        tracing::info!(?event, "refreshing the clock");
                        show_clock(&mut bar, &mut clock);
                    }
                    // Hiding the bar for fullscreen apps comes with the real taskbar.
                    WindowEvent::FullscreenApp(active) => {
                        tracing::info!(active, "fullscreen app state changed");
                    }
                    // Only flyouts take focus and receive these.
                    WindowEvent::Deactivated | WindowEvent::KeyDown(_) => {}
                    WindowEvent::CaptureLost => tray_drag.capture_lost(&mut Parts {
                        bar: &mut bar,
                        view: &mut tray_view,
                        overflow: &mut overflow,
                    }),
                    WindowEvent::Pointer(pointer) => {
                        let parts = &mut Parts {
                            bar: &mut bar,
                            view: &mut tray_view,
                            overflow: &mut overflow,
                        };
                        let handled = tray_drag.handle_pointer(TrayPlace::Bar, pointer, parts);
                        if handled == Handled::Pass {
                            bar_tooltip(
                                &mut tooltip,
                                &bar,
                                &tray_view,
                                pointer,
                                tray_drag.is_held(),
                            );
                        } else {
                            tooltip.hide(&tray_view);
                        }
                        if handled == Handled::Moved {
                            show_tray(&mut bar, &mut tray_view, tray.as_ref(), &mut overflow);
                        }
                        if handled == Handled::Pass {
                            // The bar never takes focus, so pressing it doesn't
                            // deactivate a flyout: close them here (the clock's and
                            // the ^ button's own clicks toggle theirs instead).
                            if let PointerEvent::Press(point, _) = pointer {
                                let target = bar.target_at(point);
                                if target != Some(Target::Clock) {
                                    calendar.close(true);
                                }
                                if target != Some(Target::Chevron) {
                                    overflow.close(true);
                                }
                            }
                            // Tray apps hear about moves and presses too, not just
                            // clicks (double-clicks and their own pop-ups need them).
                            tray_mouse_before_bar(
                                &mut bar,
                                &mut tray_view,
                                tray.as_ref(),
                                &mut overflow,
                                pointer,
                            );
                            // The bar's look follows from the window events that the
                            // action triggers (activation, minimize), not from the click.
                            if let Some(click) = bar.handle_pointer(pointer) {
                                match (click.target, click.mouse) {
                                    (Target::App(index), MouseButton::Left) => {
                                        apps.click(index);
                                    }
                                    (Target::App(index), MouseButton::Right) => {
                                        let pins_changed =
                                            show_button_menu(&bar, &mut apps, index, click.at);
                                        // Worker wake-ups and clock ticks sent while the
                                        // menu was open were lost (see `tessera_win::menu`).
                                        let icons_changed = apps.collect_icons();
                                        if pins_changed || icons_changed {
                                            show_buttons(&mut bar, &apps);
                                        }
                                        show_clock(&mut bar, &mut clock);
                                    }
                                    (Target::Clock, MouseButton::Left) => {
                                        toggle_calendar(&mut calendar, &bar);
                                    }
                                    (Target::Clock, MouseButton::Right) => {}
                                    (Target::Tray(index), mouse) => {
                                        let at = to_screen(&bar, click.at);
                                        tray_view.pointer(
                                            TrayPlace::Bar,
                                            index,
                                            TrayPointer::Click(mouse),
                                            at,
                                        );
                                    }
                                    // The press already closed the calendar.
                                    (Target::Chevron, MouseButton::Left) => {
                                        toggle_overflow(&mut overflow, &bar);
                                    }
                                    (Target::Chevron, MouseButton::Right) => {}
                                    // TODO: open Windows' list of networks (`ms-availablenetworks:`).
                                    (Target::Network, _) => {}
                                }
                            }
                        }
                    }
                }
                Flow::Continue
            }
            LoopEvent::Window { window, event } if overflow.window_id() == Some(window) => {
                match event {
                    // The user clicked outside it (or into what an icon opened)
                    // or switched windows: focus stays where they put it.
                    WindowEvent::Deactivated
                    | WindowEvent::DpiChanged(_)
                    | WindowEvent::DisplayChanged => {
                        tooltip.hide(&tray_view);
                        tray_drag.cancel(&mut Parts {
                            bar: &mut bar,
                            view: &mut tray_view,
                            overflow: &mut overflow,
                        });
                        overflow.close(false);
                    }
                    WindowEvent::KeyDown(key) if key == VK_ESCAPE => {
                        tooltip.hide(&tray_view);
                        overflow.close(true);
                    }
                    WindowEvent::CaptureLost => tray_drag.capture_lost(&mut Parts {
                        bar: &mut bar,
                        view: &mut tray_view,
                        overflow: &mut overflow,
                    }),
                    WindowEvent::Pointer(pointer) => {
                        let parts = &mut Parts {
                            bar: &mut bar,
                            view: &mut tray_view,
                            overflow: &mut overflow,
                        };
                        match tray_drag.handle_pointer(TrayPlace::Overflow, pointer, parts) {
                            Handled::Pass => {
                                panel_tooltip(
                                    &mut tooltip,
                                    &bar,
                                    &overflow,
                                    &tray_view,
                                    pointer,
                                    tray_drag.is_held(),
                                );
                                overflow_pointer(
                                    &mut bar,
                                    &mut tray_view,
                                    tray.as_ref(),
                                    &mut overflow,
                                    pointer,
                                );
                            }
                            Handled::Moved => {
                                tooltip.hide(&tray_view);
                                show_tray(&mut bar, &mut tray_view, tray.as_ref(), &mut overflow);
                            }
                            Handled::Taken => tooltip.hide(&tray_view),
                        }
                    }
                    _ => {}
                }
                Flow::Continue
            }
            LoopEvent::Window { window, event } if calendar.window_id() == Some(window) => {
                match event {
                    // The user clicked outside it or switched windows: focus
                    // stays where they put it.
                    WindowEvent::Deactivated
                    | WindowEvent::DpiChanged(_)
                    | WindowEvent::DisplayChanged => calendar.close(false),
                    WindowEvent::KeyDown(key) if key == VK_ESCAPE => calendar.close(true),
                    WindowEvent::Pointer(pointer) => calendar.handle_pointer(pointer),
                    // The clock refreshes from the bar's copy of these.
                    _ => {}
                }
                Flow::Continue
            }
            _ => Flow::Continue,
        };
        // Any event may have opened or closed the hidden-icons panel.
        if let Err(error) = bar.set_overflow_open(overflow.is_open()) {
            tracing::error!("drawing the ^ button failed: {error:#}");
        }
        // Any event may also have moved icons; apps asking where theirs is
        // are answered from this table, inside their own call.
        if let Some(host) = &tray {
            host.set_icon_rects(icon_rects(
                &tray_view.keys(TrayPlace::Bar),
                &tray_view.keys(TrayPlace::Overflow),
                |index| bar.tray_slot_screen_rect(index),
                |index| overflow.cell_screen_rect(index),
                bar.chevron_screen_rect(),
                overflow.is_open(),
            ));
        }
        flow
    })?;

    // Tray requests go straight to Explorer again (it already has every
    // icon, since each request was passed on to it).
    drop(tray);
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

/// Starts receiving the apps' tray icons, unless the `tray_host` adapter is
/// switched off. A failure is logged; the shell runs on without tray icons.
fn start_tray(enabled: bool, bar: PixelRect) -> Option<TrayHost> {
    if !enabled {
        tracing::info!("tray host switched off; tray icons stay with Explorer");
        return None;
    }
    TrayHost::start(bar)
        .inspect_err(|error| tracing::warn!("tray icons unavailable: {error:#}"))
        .ok()
}

/// Shows the current tray icons on the bar and in the hidden-icons panel
/// (none without a tray host). A drawing failure is logged; the bar keeps
/// its previous frame.
fn show_tray(
    bar: &mut TaskbarWindow,
    view: &mut TrayView,
    tray: Option<&TrayHost>,
    overflow: &mut OverflowFlyout,
) {
    let Some(tray) = tray else {
        return;
    };
    let lists = view.refresh(tray);
    let has_hidden = !lists.overflow.is_empty();
    if let Err(error) = bar.set_tray(lists.bar, has_hidden) {
        tracing::error!("drawing the tray icons failed: {error:#}");
    }
    // The ^ button moves when icons come and go on the bar.
    overflow.set_icons(lists.overflow, bar.chevron_screen_rect());
}

/// What a move or press means for a tray icon's app; `None` for releases
/// and leaving (clicks are reported separately) and resting (tooltips).
fn early_tray_pointer(pointer: PointerEvent) -> Option<(Point, TrayPointer)> {
    match pointer {
        PointerEvent::Move(point) => Some((point, TrayPointer::Move)),
        PointerEvent::Press(point, mouse) => Some((point, TrayPointer::Press(mouse))),
        PointerEvent::Release(..) | PointerEvent::Leave | PointerEvent::Hover(_) => None,
    }
}

/// Passes pointer moves and presses over a tray icon on the bar on to its
/// app. A press first drops icons of apps that quit without removing them;
/// if that changed the icons, the press is not passed on (it may have
/// landed on a different icon than the one now under the pointer).
fn tray_mouse_before_bar(
    bar: &mut TaskbarWindow,
    view: &mut TrayView,
    tray: Option<&TrayHost>,
    overflow: &mut OverflowFlyout,
    pointer: PointerEvent,
) {
    let Some(host) = tray else {
        return;
    };
    let Some((point, event)) = early_tray_pointer(pointer) else {
        return;
    };
    let Some(Target::Tray(index)) = bar.target_at(point) else {
        return;
    };
    if matches!(event, TrayPointer::Press(_)) && host.remove_dead() {
        show_tray(bar, view, tray, overflow);
        return;
    }
    view.pointer(TrayPlace::Bar, index, event, to_screen(bar, point));
}

/// Handles the mouse over the hidden-icons panel: moves, presses and clicks
/// on an icon are passed on to its app, with the same check for apps that
/// quit as on the bar.
fn overflow_pointer(
    bar: &mut TaskbarWindow,
    view: &mut TrayView,
    tray: Option<&TrayHost>,
    overflow: &mut OverflowFlyout,
    pointer: PointerEvent,
) {
    let Some(host) = tray else {
        return;
    };
    if let Some((point, event)) = early_tray_pointer(pointer)
        && let Some(index) = overflow.target_at(point)
    {
        if matches!(event, TrayPointer::Press(_)) && host.remove_dead() {
            show_tray(bar, view, tray, overflow);
            return;
        }
        view.pointer(TrayPlace::Overflow, index, event, overflow.to_screen(point));
    }
    if let Some(click) = overflow.handle_pointer(pointer) {
        let at = overflow.to_screen(click.at);
        view.pointer(
            TrayPlace::Overflow,
            click.target,
            TrayPointer::Click(click.mouse),
            at,
        );
    }
}

/// Opens the hidden-icons panel above the ^ button, or closes it (giving
/// focus back) if it is open. A panel that can't open is logged.
fn toggle_overflow(overflow: &mut OverflowFlyout, bar: &TaskbarWindow) {
    if overflow.is_open() {
        overflow.close(true);
        return;
    }
    let Some(anchor) = bar.chevron_screen_rect() else {
        return;
    };
    if let Err(error) = overflow.open(bar.screen_rect(), anchor, bar.scale()) {
        tracing::error!("cannot open the hidden icons: {error:#}");
    }
}

/// A position on the bar (window pixels) as a screen position.
fn to_screen(bar: &TaskbarWindow, point: Point) -> ScreenPoint {
    let rect = bar.screen_rect();
    ScreenPoint {
        x: rect.x + point.x,
        y: rect.y + point.y,
    }
}

/// Where a mouse event happened (window pixels); `None` for leaving.
fn pointer_point(pointer: PointerEvent) -> Option<Point> {
    match pointer {
        PointerEvent::Move(point)
        | PointerEvent::Hover(point)
        | PointerEvent::Press(point, _)
        | PointerEvent::Release(point, _) => Some(point),
        PointerEvent::Leave => None,
    }
}

/// Where tooltips may go: the bar's monitor, at the bar's scale.
fn tooltip_screen(bar: &TaskbarWindow) -> Screen {
    Screen {
        scale: bar.scale(),
        bounds: bar.monitor_rect(),
    }
}

/// Passes a mouse event on the bar to the tray tooltips. `held` is true
/// while a press or drag on a tray icon is in progress.
fn bar_tooltip(
    tooltip: &mut TrayTooltip,
    bar: &TaskbarWindow,
    view: &TrayView,
    pointer: PointerEvent,
    held: bool,
) {
    let point = pointer_point(pointer);
    let spot = point.and_then(|point| match bar.target_at(point)? {
        Target::Tray(index) => Some(HoverSpot {
            key: view.key_at(TrayPlace::Bar, index)?,
            anchor: bar.tray_slot_screen_rect(index)?,
        }),
        _ => None,
    });
    let at = point.map_or(ScreenPoint { x: 0, y: 0 }, |point| to_screen(bar, point));
    tooltip.handle_pointer(pointer, spot, at, held, view, tooltip_screen(bar));
}

/// Passes a mouse event on the hidden-icons panel to the tray tooltips.
fn panel_tooltip(
    tooltip: &mut TrayTooltip,
    bar: &TaskbarWindow,
    overflow: &OverflowFlyout,
    view: &TrayView,
    pointer: PointerEvent,
    held: bool,
) {
    let point = pointer_point(pointer);
    let spot = point.and_then(|point| {
        let index = overflow.target_at(point)?;
        Some(HoverSpot {
            key: view.key_at(TrayPlace::Overflow, index)?,
            anchor: overflow.cell_screen_rect(index)?,
        })
    });
    let at = point.map_or(ScreenPoint { x: 0, y: 0 }, |point| {
        overflow.to_screen(point)
    });
    tooltip.handle_pointer(pointer, spot, at, held, view, tooltip_screen(bar));
}

/// Reads the time, shows it and aims the clock's timer at the next change.
/// A drawing failure is logged; the bar keeps its previous frame.
fn show_clock(bar: &mut TaskbarWindow, clock: &mut Clock) {
    if let Err(error) = bar.set_clock(clock.tick()) {
        tracing::error!("drawing the clock failed: {error:#}");
    }
}

/// Opens the calendar above the bar's clock, or closes it (giving focus
/// back) if it is open. A calendar that can't open is logged.
fn toggle_calendar(calendar: &mut CalendarFlyout, bar: &TaskbarWindow) {
    if calendar.is_open() {
        calendar.close(true);
    } else if let Err(error) = calendar.open(bar.screen_rect(), bar.scale()) {
        tracing::error!("cannot open the calendar: {error:#}");
    }
}

/// Shows the pinned and running apps' buttons on the bar. A drawing failure
/// is logged; the bar keeps its previous frame.
fn show_buttons<S: WindowSystem>(bar: &mut TaskbarWindow, apps: &TaskbarApps<S>) {
    if let Err(error) = bar.set_buttons(apps.buttons()) {
        tracing::error!("drawing the taskbar buttons failed: {error:#}");
    }
}

/// Shows the right-click menu of button `index` at `at` (where the click
/// ended) and carries out the chosen entry. The buttons can't change while
/// the menu is open (window events wait until it closes), so the index
/// still means the same app. Returns whether the buttons changed (pinned or
/// unpinned).
fn show_button_menu<S: WindowSystem>(
    bar: &TaskbarWindow,
    apps: &mut TaskbarApps<S>,
    index: usize,
    at: Point,
) -> bool {
    let Some(menu) = apps.menu(index) else {
        return false;
    };
    let chosen = bar
        .show_menu(&menu.entries(), at)
        .and_then(|id| menu.item_for(id));
    let Some(item) = chosen else {
        return false;
    };
    tracing::info!(button = index, ?item, "menu entry chosen");
    apps.run_menu(index, item)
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
