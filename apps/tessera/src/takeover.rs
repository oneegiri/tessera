//! Taking over from Explorer's taskbar and handing it back.
//!
//! The order is always "save, then change": Explorer's original taskbar
//! settings are written to `state.toml` before anything is modified, so any
//! later run (including `tessera.exe --restore-explorer` after a crash) can
//! put them back exactly.
//!
//! The rules live here; the actual Windows calls sit behind the [`Taskbar`]
//! trait so tests can check the rules with a fake taskbar instead of hiding
//! the real one.

use std::path::{Path, PathBuf};

use anyhow::Context;
use tessera_config::state::{SavedTaskbar, ShellState};
use tessera_win::explorer::{self, TaskbarState};

/// The operations on Explorer's taskbar that the takeover rules need.
pub trait Taskbar {
    /// Current settings, or `None` if Explorer's taskbar doesn't exist.
    fn state(&self) -> Option<TaskbarState>;
    /// Applies settings; `false` if Explorer's taskbar doesn't exist.
    fn set_state(&self, state: TaskbarState) -> bool;
    /// Hides the taskbars on all monitors; returns how many were found.
    fn hide(&self) -> usize;
    /// Shows the taskbars on all monitors; returns how many were found.
    fn show(&self) -> usize;
}

/// The real Explorer taskbar.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExplorerTaskbar;

impl Taskbar for ExplorerTaskbar {
    fn state(&self) -> Option<TaskbarState> {
        explorer::taskbar_state()
    }
    fn set_state(&self, state: TaskbarState) -> bool {
        explorer::set_taskbar_state(state)
    }
    fn hide(&self) -> usize {
        explorer::hide_taskbars()
    }
    fn show(&self) -> usize {
        explorer::show_taskbars()
    }
}

/// Lets a borrowed taskbar be used wherever an owned one is expected.
impl<T: Taskbar + ?Sized> Taskbar for &T {
    fn state(&self) -> Option<TaskbarState> {
        (**self).state()
    }
    fn set_state(&self, state: TaskbarState) -> bool {
        (**self).set_state(state)
    }
    fn hide(&self) -> usize {
        (**self).hide()
    }
    fn show(&self) -> usize {
        (**self).show()
    }
}

/// Explorer's taskbar, hidden by Tessera.
///
/// Restores the taskbar when dropped, so an early return or error can never
/// leave the user without a taskbar. Prefer calling [`HiddenTaskbar::restore`]
/// explicitly to get errors reported.
pub struct HiddenTaskbar<T: Taskbar> {
    /// The taskbar that was hidden.
    taskbar: T,
    /// Where the original settings were saved.
    state_file: PathBuf,
    /// Set once restored, so `Drop` doesn't restore twice.
    restored: bool,
}

impl<T: Taskbar> HiddenTaskbar<T> {
    /// Saves the taskbar settings, then hides the taskbars on every monitor.
    ///
    /// If Explorer's taskbar doesn't exist yet, logs a warning and returns a
    /// guard with nothing to undo.
    ///
    /// # Errors
    ///
    /// Fails without hiding anything if `state.toml` can't be read or written.
    pub fn hide(taskbar: T, state_file: &Path) -> anyhow::Result<Self> {
        let mut state = ShellState::load(state_file).context("cannot read the saved state")?;
        let guard = Self {
            taskbar,
            state_file: state_file.to_path_buf(),
            restored: false,
        };

        let original = match (state.explorer, guard.taskbar.state()) {
            // Settings from a previous run that never restored: the current
            // Explorer settings are Tessera's own changes, so keep the saved ones.
            (Some(saved), _) => {
                tracing::info!(?saved, "reusing taskbar settings saved by an earlier run");
                saved
            }
            (None, Some(current)) => {
                let saved = SavedTaskbar {
                    auto_hide: current.auto_hide,
                    always_on_top: current.always_on_top,
                };
                state.explorer = Some(saved);
                state
                    .save(state_file)
                    .context("cannot save the original taskbar settings")?;
                tracing::info!(?saved, "saved original taskbar settings");
                saved
            }
            (None, None) => {
                tracing::warn!("Explorer's taskbar was not found; nothing to hide");
                return Ok(guard);
            }
        };

        // Auto-hide makes Explorer release the screen strip its taskbar reserves.
        guard.taskbar.set_state(TaskbarState {
            auto_hide: true,
            always_on_top: original.always_on_top,
        });
        let hidden = guard.taskbar.hide();
        tracing::info!(hidden, "hid Explorer's taskbars");
        Ok(guard)
    }

    /// Gives the taskbar back to Explorer, reporting any error.
    ///
    /// # Errors
    ///
    /// See [`restore`].
    pub fn restore(mut self) -> anyhow::Result<()> {
        self.restored = true;
        restore(&self.taskbar, &self.state_file)
    }
}

impl<T: Taskbar> Drop for HiddenTaskbar<T> {
    fn drop(&mut self) {
        if !self.restored
            && let Err(error) = restore(&self.taskbar, &self.state_file)
        {
            tracing::error!("restoring the taskbar failed: {error:#}");
        }
    }
}

/// Restores the original taskbar settings and shows the taskbars.
///
/// Works on its own, without a [`HiddenTaskbar`], which is what
/// `--restore-explorer` uses after a crash. The taskbars are always shown,
/// even if the saved settings can't be read.
///
/// # Errors
///
/// Returns an error if `state.toml` is damaged (the taskbars are still shown)
/// or can't be updated after restoring.
pub fn restore(taskbar: &impl Taskbar, state_file: &Path) -> anyhow::Result<()> {
    let mut state = match ShellState::load(state_file) {
        Ok(state) => state,
        Err(error) => {
            taskbar.show();
            return Err(error)
                .context("taskbars shown, but the original taskbar settings could not be read");
        }
    };

    if let Some(saved) = state.explorer {
        let applied = taskbar.set_state(TaskbarState {
            auto_hide: saved.auto_hide,
            always_on_top: saved.always_on_top,
        });
        if !applied {
            // Keep the saved settings so a later run can still apply them.
            tracing::warn!("Explorer's taskbar was not found; settings kept for the next restore");
            taskbar.show();
            return Ok(());
        }
        tracing::info!(?saved, "restored original taskbar settings");
    }

    let shown = taskbar.show();
    tracing::info!(shown, "showed Explorer's taskbars");

    if state.explorer.take().is_some() {
        state
            .save(state_file)
            .context("taskbar restored, but state.toml could not be updated")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// One thing the code asked the fake taskbar to do.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Call {
        /// `set_state`, plus whether `state.toml` already held saved
        /// settings at that moment (proves "save, then change").
        SetState {
            state: TaskbarState,
            file_had_saved_settings: bool,
        },
        Hide,
        Show,
    }

    /// A pretend Explorer taskbar that records every call.
    struct FakeTaskbar {
        /// Current settings; `None` simulates Explorer not running.
        current: RefCell<Option<TaskbarState>>,
        calls: RefCell<Vec<Call>>,
        state_file: PathBuf,
    }

    impl FakeTaskbar {
        fn new(state_file: &Path, current: Option<TaskbarState>) -> Self {
            Self {
                current: RefCell::new(current),
                calls: RefCell::default(),
                state_file: state_file.to_path_buf(),
            }
        }
        fn calls(&self) -> Vec<Call> {
            self.calls.borrow().clone()
        }
    }

    impl Taskbar for FakeTaskbar {
        fn state(&self) -> Option<TaskbarState> {
            *self.current.borrow()
        }
        fn set_state(&self, state: TaskbarState) -> bool {
            let file_had_saved_settings =
                ShellState::load(&self.state_file).is_ok_and(|saved| saved.explorer.is_some());
            self.calls.borrow_mut().push(Call::SetState {
                state,
                file_had_saved_settings,
            });
            let mut current = self.current.borrow_mut();
            if current.is_none() {
                return false;
            }
            *current = Some(state);
            true
        }
        fn hide(&self) -> usize {
            self.calls.borrow_mut().push(Call::Hide);
            1
        }
        fn show(&self) -> usize {
            self.calls.borrow_mut().push(Call::Show);
            1
        }
    }

    const VISIBLE: TaskbarState = TaskbarState {
        auto_hide: false,
        always_on_top: true,
    };

    const AUTO_HIDDEN: TaskbarState = TaskbarState {
        auto_hide: true,
        always_on_top: true,
    };

    /// A fresh, empty folder and the `state.toml` path inside it.
    fn state_file(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tessera-takeover-test-{}-{test}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("state.toml")
    }

    fn saved_settings(path: &Path) -> Option<SavedTaskbar> {
        ShellState::load(path).unwrap().explorer
    }

    #[test]
    fn hide_saves_the_original_settings_before_changing_anything() {
        let path = state_file("save-first");
        let taskbar = FakeTaskbar::new(&path, Some(VISIBLE));
        let hidden = HiddenTaskbar::hide(&taskbar, &path).unwrap();

        assert_eq!(
            taskbar.calls(),
            [
                Call::SetState {
                    state: AUTO_HIDDEN,
                    file_had_saved_settings: true,
                },
                Call::Hide,
            ]
        );
        assert_eq!(
            saved_settings(&path),
            Some(SavedTaskbar {
                auto_hide: false,
                always_on_top: true,
            })
        );
        hidden.restore().unwrap();
    }

    #[test]
    fn restore_puts_back_the_original_settings_and_forgets_them() {
        let path = state_file("restore");
        let taskbar = FakeTaskbar::new(&path, Some(VISIBLE));
        HiddenTaskbar::hide(&taskbar, &path)
            .unwrap()
            .restore()
            .unwrap();

        assert_eq!(taskbar.state(), Some(VISIBLE));
        assert_eq!(taskbar.calls().last(), Some(&Call::Show));
        assert_eq!(saved_settings(&path), None);
    }

    #[test]
    fn settings_saved_by_a_crashed_run_are_kept() {
        let path = state_file("crashed-run");
        // A previous run saved "auto-hide off", hid the taskbar, then crashed,
        // so Explorer is still in the auto-hide state Tessera set.
        let original = SavedTaskbar {
            auto_hide: false,
            always_on_top: true,
        };
        ShellState {
            explorer: Some(original),
        }
        .save(&path)
        .unwrap();
        let taskbar = FakeTaskbar::new(&path, Some(AUTO_HIDDEN));

        let hidden = HiddenTaskbar::hide(&taskbar, &path).unwrap();
        assert_eq!(saved_settings(&path), Some(original));

        hidden.restore().unwrap();
        assert_eq!(taskbar.state(), Some(VISIBLE));
    }

    #[test]
    fn dropping_the_guard_restores_the_taskbar() {
        let path = state_file("drop");
        let taskbar = FakeTaskbar::new(&path, Some(VISIBLE));
        drop(HiddenTaskbar::hide(&taskbar, &path).unwrap());

        assert_eq!(taskbar.state(), Some(VISIBLE));
        assert_eq!(taskbar.calls().last(), Some(&Call::Show));
    }

    #[test]
    fn nothing_is_hidden_or_saved_when_explorer_is_not_running() {
        let path = state_file("no-explorer");
        let taskbar = FakeTaskbar::new(&path, None);
        let hidden = HiddenTaskbar::hide(&taskbar, &path).unwrap();

        assert!(!taskbar.calls().contains(&Call::Hide));
        assert_eq!(saved_settings(&path), None);
        hidden.restore().unwrap();
    }

    #[test]
    fn damaged_state_file_prevents_hiding() {
        let path = state_file("damaged-hide");
        std::fs::write(&path, "explorer = 42").unwrap();
        let taskbar = FakeTaskbar::new(&path, Some(VISIBLE));

        assert!(HiddenTaskbar::hide(&taskbar, &path).is_err());
        assert!(taskbar.calls().is_empty());
    }

    #[test]
    fn damaged_state_file_still_shows_the_taskbar_on_restore() {
        let path = state_file("damaged-restore");
        std::fs::write(&path, "explorer = 42").unwrap();
        let taskbar = FakeTaskbar::new(&path, Some(AUTO_HIDDEN));

        assert!(restore(&taskbar, &path).is_err());
        assert_eq!(taskbar.calls(), [Call::Show]);
    }

    #[test]
    fn restore_without_explorer_keeps_the_saved_settings_for_later() {
        let path = state_file("restore-no-explorer");
        let original = SavedTaskbar {
            auto_hide: false,
            always_on_top: true,
        };
        ShellState {
            explorer: Some(original),
        }
        .save(&path)
        .unwrap();
        let taskbar = FakeTaskbar::new(&path, None);

        restore(&taskbar, &path).unwrap();
        assert_eq!(saved_settings(&path), Some(original));
    }
}
