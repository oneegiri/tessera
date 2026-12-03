//! Lightweight retained-mode UI toolkit for Tessera.
//!
//! Draws every shell surface (taskbar, Start menu, notification island,
//! flyouts, widgets) with Direct2D and DirectWrite into DirectComposition
//! surfaces. Animations run on the compositor so they cost no CPU per frame.
//! Layout uses flexbox/grid rules and all styling comes from skin tokens.
#![forbid(unsafe_code)]

pub mod geometry;
pub mod presenter;
pub mod scene;
