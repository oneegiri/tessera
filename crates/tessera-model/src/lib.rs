//! Pure, platform-independent shell logic for Tessera.
//!
//! Window grouping, merging pinned and running apps, search ranking and
//! notification counting live here. Nothing in this crate calls Windows, so
//! all of it is covered by plain unit tests.
//!
//! Taskbar rules so far:
//! - [`app_key`]: window and app identities;
//! - [`window_filter`]: which windows get a button;
//! - [`tasks`]: the running-app buttons and the active highlight;
//! - [`click`]: what clicking a button does;
//! - [`menu`]: what a button's right-click menu offers;
//! - [`pins`]: pinned apps and how they merge with running ones;
//! - [`pin_import`]: ordering pins imported from Windows' taskbar;
//! - [`calendar`]: dates and the clock flyout's month grid;
//! - [`tray`]: the notification area's icon list;
//! - [`tray_placement`]: which tray icons sit on the bar or in the hidden
//!   panel;
//! - [`tray_drag`]: dragging tray icons between the bar and the panel;
//! - [`network`]: the network indicator's connection and icon.
#![forbid(unsafe_code)]

pub mod app_key;
pub mod calendar;
pub mod click;
pub mod menu;
pub mod network;
pub mod pin_import;
pub mod pins;
pub mod tasks;
pub mod tray;
pub mod tray_drag;
pub mod tray_placement;
pub mod window_filter;
