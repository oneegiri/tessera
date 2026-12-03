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
//! - [`pins`]: pinned apps and how they merge with running ones.
#![forbid(unsafe_code)]

pub mod app_key;
pub mod click;
pub mod pins;
pub mod tasks;
pub mod window_filter;
