//! Windows version detection.
//!
//! Uses `RtlGetVersion` from `ntdll.dll` because the usual `GetVersionEx`
//! reports a fake, older version unless the executable's manifest lists the
//! OS, and is deprecated anyway. `RtlGetVersion` always reports the truth.
//!
//! Windows 11 still reports itself as version 10.0; the only reliable way to
//! tell it apart from Windows 10 is the build number (22000 and above).
//!
//! The version is detected once and cached for the life of the process; call
//! [`current`] (or [`require_supported`] at startup) to read it.

use std::fmt;
use std::sync::OnceLock;

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

use crate::dialog;

/// First build number that belongs to Windows 11 (21H2).
pub const WIN11_FIRST_BUILD: u32 = 22000;

/// Oldest supported Windows 10 build: 22H2.
pub const MIN_WIN10_BUILD: u32 = 19045;

/// Oldest supported Windows 11 build: 22H2.
pub const MIN_WIN11_BUILD: u32 = 22621;

/// Registry key holding extra version details, such as the update revision.
const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

/// Process-wide cache filled by the first successful detection.
static CURRENT: OnceLock<WinVersion> = OnceLock::new();

/// Errors from Windows version detection.
#[derive(Debug, thiserror::Error)]
pub enum VersionError {
    /// `RtlGetVersion` returned a failure status (not expected in practice).
    #[error("RtlGetVersion failed with status {0:#010x}")]
    Detection(i32),
    /// The running Windows is older than the minimum Tessera supports.
    #[error("{0} is not supported; Tessera needs Windows 10 22H2 or Windows 11 22H2 or newer")]
    Unsupported(WinVersion),
}

/// The version of Windows Tessera is running on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinVersion {
    /// Major version: 10 for both Windows 10 and Windows 11.
    pub major: u32,
    /// Minor version: 0 for both Windows 10 and Windows 11.
    pub minor: u32,
    /// Build number, e.g. 19045 (Windows 10 22H2) or 26100 (Windows 11 24H2).
    pub build: u32,
    /// Update build revision (the number after the dot, e.g. the `7171` in
    /// `26100.7171`), which changes with monthly updates. `None` if it
    /// couldn't be read; it is only informational.
    pub revision: Option<u32>,
}

impl WinVersion {
    /// Whether this is Windows 11 (any build).
    #[must_use]
    pub fn is_win11(&self) -> bool {
        self.build >= WIN11_FIRST_BUILD
    }

    /// Whether the build number is `build` or newer.
    ///
    /// Use this to choose between code paths that depend on a specific
    /// Windows release, e.g. `build_at_least(26100)` for 24H2 changes.
    #[must_use]
    pub fn build_at_least(&self, build: u32) -> bool {
        self.build >= build
    }

    /// Whether Tessera supports this version (Windows 10 22H2+ or Windows 11 22H2+).
    #[must_use]
    pub fn is_supported(&self) -> bool {
        let minimum = if self.is_win11() {
            MIN_WIN11_BUILD
        } else {
            MIN_WIN10_BUILD
        };
        self.major >= 10 && self.build >= minimum
    }
}

impl fmt::Display for WinVersion {
    /// Formats as e.g. `Windows 11 (build 26100.7171)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match (self.major, self.is_win11()) {
            (10, true) => "Windows 11",
            (10, false) => "Windows 10",
            _ => "Windows",
        };
        write!(f, "{name} (build {}", self.build)?;
        if let Some(revision) = self.revision {
            write!(f, ".{revision}")?;
        }
        write!(f, ")")
    }
}

/// Returns the running Windows version, detecting it on first use.
///
/// # Errors
///
/// Returns [`VersionError::Detection`] if Windows refuses to report its
/// version, which should never happen on a working system.
pub fn current() -> Result<WinVersion, VersionError> {
    if let Some(version) = CURRENT.get() {
        return Ok(*version);
    }
    let version = detect()?;
    // If another thread raced us here, both detected the same value, so
    // whichever one is stored is correct.
    Ok(*CURRENT.get_or_init(|| version))
}

/// Detects the version and, if it is unsupported, tells the user with a
/// message box before returning an error.
///
/// Call this at startup, before touching anything in the shell, so Tessera
/// never runs untested code paths on an old Windows.
///
/// # Errors
///
/// Returns [`VersionError::Unsupported`] (after the message box is closed)
/// for versions below the minimum, or [`VersionError::Detection`] if the
/// version couldn't be read.
pub fn require_supported() -> Result<WinVersion, VersionError> {
    let version = current()?;
    if version.is_supported() {
        return Ok(version);
    }
    dialog::show_error(
        "Tessera",
        &format!(
            "Tessera needs Windows 10 22H2 or Windows 11 22H2 or newer.\n\n\
             This computer is running {version}.\n\n\
             Please update Windows to use Tessera."
        ),
    );
    Err(VersionError::Unsupported(version))
}

/// Asks Windows for its version. Not cached; use [`current`] instead.
fn detect() -> Result<WinVersion, VersionError> {
    let mut info = OSVERSIONINFOW {
        // The API requires the caller to fill in the struct size.
        dwOSVersionInfoSize: u32::try_from(size_of::<OSVERSIONINFOW>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    // SAFETY: `info` is a properly sized, writable OSVERSIONINFOW owned by this
    // stack frame, and its size field is set as the API requires. The pointer
    // is only used for the duration of the call.
    let status = unsafe { RtlGetVersion(&raw mut info) };
    if status.is_err() {
        return Err(VersionError::Detection(status.0));
    }
    Ok(WinVersion {
        major: info.dwMajorVersion,
        minor: info.dwMinorVersion,
        build: info.dwBuildNumber,
        revision: read_revision(),
    })
}

/// Reads the update build revision (`UBR`) from the registry.
///
/// `RtlGetVersion` doesn't report it. Failure only costs detail in logs, so it
/// is logged at debug level and reported as `None`.
fn read_revision() -> Option<u32> {
    let result = windows_registry::LOCAL_MACHINE
        .open(CURRENT_VERSION_KEY)
        .and_then(|key| key.get_u32("UBR"));
    match result {
        Ok(revision) => Some(revision),
        Err(error) => {
            tracing::debug!(%error, "could not read the Windows update revision");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(build: u32) -> WinVersion {
        WinVersion {
            major: 10,
            minor: 0,
            build,
            revision: None,
        }
    }

    #[test]
    fn windows_11_starts_at_build_22000() {
        assert!(!version(19045).is_win11());
        assert!(!version(21999).is_win11());
        assert!(version(22000).is_win11());
        assert!(version(26100).is_win11());
    }

    #[test]
    fn supported_versions_are_win10_22h2_and_win11_22h2_or_newer() {
        assert!(!version(19044).is_supported(), "Windows 10 21H2");
        assert!(version(19045).is_supported(), "Windows 10 22H2");
        assert!(!version(22000).is_supported(), "Windows 11 21H2");
        assert!(version(22621).is_supported(), "Windows 11 22H2");
        assert!(version(26100).is_supported(), "Windows 11 24H2");
    }

    #[test]
    fn versions_before_windows_10_are_unsupported() {
        let windows_8_1 = WinVersion {
            major: 6,
            minor: 3,
            build: 9600,
            revision: None,
        };
        assert!(!windows_8_1.is_supported());
    }

    #[test]
    fn build_at_least_includes_the_given_build() {
        assert!(version(26100).build_at_least(26100));
        assert!(version(26100).build_at_least(22621));
        assert!(!version(22631).build_at_least(26100));
    }

    #[test]
    fn display_names_the_release_and_full_build() {
        let mut win11 = version(26100);
        win11.revision = Some(7171);
        assert_eq!(win11.to_string(), "Windows 11 (build 26100.7171)");
        assert_eq!(version(19045).to_string(), "Windows 10 (build 19045)");
    }

    #[test]
    #[ignore = "reads the real OS version; run manually with --ignored on Windows"]
    fn detects_a_supported_version_on_this_machine() {
        let detected = current().unwrap();
        assert_eq!(detected.major, 10);
        assert!(detected.is_supported(), "detected {detected}");
        assert_eq!(current().unwrap(), detected, "cached value must be stable");
    }
}
