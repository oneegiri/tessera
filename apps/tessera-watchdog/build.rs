//! Build script: embeds the shared application manifest into the executable.
//!
//! The manifest (`packaging/app.manifest`, referenced by `packaging/app.rc`)
//! declares Windows 10/11 support, per-monitor DPI awareness, Common Controls
//! v6 and UTF-8 as the process code page. Without it, Windows would report a
//! fake OS version and scale our windows blurrily.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../packaging/app.rc");
    println!("cargo:rerun-if-changed=../../packaging/app.manifest");
    // `manifest_required` turns a missing resource compiler into a build error
    // instead of silently producing an executable without the manifest.
    embed_resource::compile("../../packaging/app.rc", embed_resource::NONE).manifest_required()?;
    Ok(())
}
