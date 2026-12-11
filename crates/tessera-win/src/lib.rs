//! Windows integration layer for Tessera.
//!
//! This is the **only** crate in the workspace allowed to contain `unsafe`
//! code. It wraps Win32, COM and WinRT APIs in safe Rust types so that every
//! other crate can use Windows features without touching raw pointers or
//! handles. Every handle it hands out is owned by an RAII type that releases
//! it on drop.
//!
//! Undocumented Windows behaviour is confined to dedicated adapter modules,
//! each behind a build check and a config flag, with a documented fallback.

pub mod adapters;
pub mod appbar;
pub mod apps;
pub mod com;
pub mod console;
pub mod datetime;
pub mod dialog;
pub mod explorer;
pub mod gfx;
pub mod icons;
pub mod instance;
pub mod menu;
pub mod message_loop;
pub mod monitor;
pub mod network;
pub mod shellhook;
pub mod shortcuts;
pub mod top_windows;
pub mod tray;
pub mod version;
pub mod window;
pub mod window_actions;
