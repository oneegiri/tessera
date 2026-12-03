//! Inter-process communication for Tessera.
//!
//! Defines the messages exchanged between `tessera.exe`,
//! `tessera-extensions.exe`, `tessera-watchdog.exe` and external extensions,
//! sent as one JSON object per line over named pipes.
#![forbid(unsafe_code)]
