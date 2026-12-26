//! In-app self-update from the project's GitHub releases: find a newer
//! release, download the archive for this platform, swap the running
//! executable for the binary inside it, and relaunch.
//!
//! Asset names and the binary name must match what
//! `.github/workflows/release.yml` publishes. Errors are reported as text at
//! this boundary.

mod archive;
mod error;
mod release;
mod restart;

use error::UpdateError;

pub use restart::restart;

/// The previous binary kept beside the running executable by the last
/// update, when there is one. Its presence is what makes
/// [`rollback`] possible; see `docs/DISTRIBUSI.md` for the manual
/// procedure when the app itself will not start.
pub fn previous_binary() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    archive::previous_path_for(&exe).filter(|path| path.exists())
}

/// Swaps the running executable with the previous binary the last update
/// kept beside it, so the next launch runs the older version. The swap
/// exchanges the two files, so calling this again undoes the rollback.
/// Restart afterwards to run the restored version.
pub fn rollback() -> Result<std::path::PathBuf, String> {
    reported(archive::rollback_running_binary())
}

/// Live progress event emitted while installing an update.
#[derive(Debug, Clone)]
pub enum InstallEvent {
    Downloading { downloaded: u64, total: Option<u64> },
    Verifying,
    Replacing,
    Finished(Result<String, String>),
}

/// A release newer than the running build, and the archive that installs it.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    /// The newer version, e.g. `"0.4.0"`.
    pub version: String,
    /// The running version.
    pub current: String,
    /// Approximate archive size in bytes, when GitHub reports it.
    pub size: Option<u64>,
    /// Release page URL on GitHub, when available.
    pub html_url: Option<String>,
    asset: Asset,
}

/// The release archive for this platform.
#[derive(Debug, Clone)]
struct Asset {
    name: String,
    url: String,
    /// The release's `SHA256SUMS` URL. Required: a release without
    /// checksums is never offered or installed.
    checksums: String,
}

/// The latest release, when it is newer than `current` (the running build's
/// version). Fails on platforms the release pipeline doesn't build for, so
/// the UI can say why there is no update rather than offer one that could
/// never install.
pub async fn check(current: &str) -> Result<Option<UpdateInfo>, String> {
    reported(release::check(current).await)
}

/// Downloads the release `update` describes, as [`check`] found it, and
/// swaps it in for the running executable; returns the version installed.
/// Refuses a release that isn't newer than `current`, the running build's
/// version, and an archive that doesn't match the release's checksums.
pub async fn install(update: UpdateInfo, current: &str) -> Result<String, String> {
    reported(release::install(&update, current, |_| {}).await)
}

/// Like [`install`], but calls `on_progress` as bytes stream in, before
/// checksum verification, and before replacing the executable.
pub async fn install_with_progress(
    update: UpdateInfo,
    current: &str,
    on_progress: impl FnMut(InstallEvent),
) -> Result<String, String> {
    reported(release::install(&update, current, on_progress).await)
}

fn reported<T>(result: Result<T, UpdateError>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}
