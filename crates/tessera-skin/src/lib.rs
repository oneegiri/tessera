//! Skin loading for Tessera.
//!
//! Parses skin folders (tokens, layout files, assets), resolves inheritance
//! between skins, and watches skin files so changes apply without restarting.
//! An invalid skin never crashes the shell: the error is reported and the
//! previous skin stays active.
#![forbid(unsafe_code)]
