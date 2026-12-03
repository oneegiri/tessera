//! Extension support for Tessera.
//!
//! Parses `extension.toml` manifests, enforces the permission model, and hosts
//! sandboxed Luau scripts with memory and CPU limits. Used only by the
//! extension host process, never by the core shell.
#![forbid(unsafe_code)]
