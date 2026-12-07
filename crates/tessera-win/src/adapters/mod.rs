//! Adapters: Tessera's wrappers around undocumented Windows features.
//!
//! Each adapter has a `probe()` that says whether it works on this Windows
//! build, is switched on or off by its own key under `[adapters]` in
//! `config.toml` (all off in `--safe-mode`), logs which path it took, and has
//! a documented fallback for when it is off or fails. Callers check the
//! switch; adapters themselves only do the Windows work. See CLAUDE.md
//! section 7 for the full list.
//!
//! - [`taskband_order`]: the order of Windows' taskbar pins.
//! - [`tray_promoted`]: which tray icons the user chose to show in Windows.

pub mod taskband_order;
pub mod tray_promoted;
