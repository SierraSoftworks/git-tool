//! Self-update support, built on the [`update-rs`](https://docs.rs/update-rs)
//! crate (which was extracted from this project).
//!
//! This module configures the updater for Git-Tool's GitHub releases and its
//! relaunch convention, then re-exports the handful of types the rest of the
//! application needs; all of the three-phase download/replace/relaunch machinery
//! lives in the crate.

pub use update_rs::Release;

use crate::engine::Core;
use std::ffi::OsString;
use update_rs::{GitHubSource, Launcher, UpdateManager, naming};

/// The GitHub repository Git-Tool's releases are published to.
const REPO: &str = "SierraSoftworks/git-tool";

/// Relaunches Git-Tool between update phases via its `update --state <json>`
/// sub-command — the convention Git-Tool has used since its Go implementation.
///
/// Keeping it means an update started by an older installed release (which
/// relaunches the new binary with `update --state <json>`) hands off cleanly to
/// this one. The active trace context is carried inside the state itself (via
/// update-rs's `opentelemetry` feature), so no extra arguments are needed.
struct GitToolLauncher {
    session_id: String,
}

impl Launcher for GitToolLauncher {
    fn resume_args(&self, state_json: &str) -> Vec<OsString> {
        vec!["update".into(), "--state".into(), state_json.into()]
    }

    fn extra_envs(&self) -> Vec<(OsString, OsString)> {
        vec![("GITTOOL_SESSION_ID".into(), self.session_id.clone().into())]
    }
}

/// Build an [`UpdateManager`] configured for Git-Tool's releases.
///
/// It downloads the Go-style `git-tool-<os>-<arch>[.exe]` asset for the current
/// platform (matching the names produced by `.github/workflows/release.yml`)
/// from the project's GitHub releases, whose tags are `vX.Y.Z`, reusing
/// Git-Tool's shared HTTP client (from `core`), and relaunches through the
/// `update --state` sub-command.
pub fn manager(core: &Core) -> UpdateManager<GitHubSource> {
    UpdateManager::new(
        GitHubSource::new(REPO, naming::go("git-tool"))
            .with_release_tag_prefix("v")
            .with_client(core.http_client().reqwest_client()),
    )
    .with_launcher(Box::new(GitToolLauncher {
        session_id: core.analytics().session_id().to_string(),
    }))
}

/// How long the result of an update check is trusted before another is made.
const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// The directory in which Git-Tool keeps small pieces of state between runs.
pub fn state_dir() -> Option<std::path::PathBuf> {
    let dirs = directories_next::ProjectDirs::from("com", "SierraSoftworks", "Git-Tool")?;

    Some(dirs.data_local_dir().to_path_buf())
}

/// A file which remembers the outcome of the last update check, so that
/// commands can tell the user about a new release without waiting on the
/// network.
///
/// Its content is the newest release known to be available (empty when there is
/// none) and its modification time is when that was last checked.
pub struct UpdateMarker {
    path: std::path::PathBuf,
}

impl UpdateMarker {
    pub fn new(state_dir: &std::path::Path) -> Self {
        Self {
            path: state_dir.join("update-available"),
        }
    }

    /// The recorded release, if it is newer than the `current` version.
    pub fn available(&self, current: &semver::Version) -> Option<semver::Version> {
        std::fs::read_to_string(&self.path)
            .ok()?
            .trim()
            .parse::<semver::Version>()
            .ok()
            .filter(|latest| latest > current)
    }

    /// Whether enough time has passed since the last check to make another.
    pub fn is_due(&self) -> bool {
        std::fs::metadata(&self.path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|checked| checked.elapsed().ok())
            .is_none_or(|age| age > CHECK_INTERVAL)
    }

    /// Marks a check as having been made just now, keeping what is recorded.
    /// The command which notices that a check is due claims it this way before
    /// starting one, so that the commands which follow it do not start more.
    pub fn claim(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .set_modified(std::time::SystemTime::now())
    }

    /// Records the outcome of a check: the newest release which is available,
    /// or `None` when Git-Tool is up to date.
    pub fn record(&self, latest: Option<&semver::Version>) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        std::fs::write(
            &self.path,
            latest
                .map(|version| version.to_string())
                .unwrap_or_default(),
        )
    }
}

/// Tells the user about a new release found by an earlier check and, when the
/// last check is more than a day old, starts another in the background.
///
/// Nothing here waits on the network: the notice comes from the marker file and
/// the check is made by a separate process (`git-tool update --check`) which
/// outlives this one and rewrites the marker for the commands which follow.
pub fn notify_and_refresh(core: &Core) {
    let Some(marker) = state_dir().map(|dir| UpdateMarker::new(&dir)) else {
        return;
    };

    if let Ok(current) = version!().parse::<semver::Version>()
        && let Some(latest) = marker.available(&current)
    {
        use std::io::Write;
        let _ = writeln!(
            core.error_output(),
            "A new version of Git-Tool is available (v{latest}). You can update it using `gt update`."
        );
    }

    if marker.is_due() && marker.claim().is_ok() {
        start_background_check();
    }
}

/// Starts `git-tool update --check` as a process of its own, which is left to
/// finish (or fail) without anyone waiting for it.
fn start_background_check() {
    let Ok(app) = std::env::current_exe() else {
        return;
    };

    let mut check = std::process::Command::new(app);
    check
        .args(["update", "--check"])
        .env_remove(crate::engine::handoff::HANDOFF_ENV)
        .env_remove(crate::engine::handoff::WRAPPER_ENV)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    // The check must not be tied to the terminal: closing it, or pressing
    // Ctrl+C in it, is not a reason to abandon the check.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        check.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        check.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    let _ = check.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn version(value: &str) -> semver::Version {
        value.parse().unwrap()
    }

    #[rstest]
    #[case::newer(Some("4.1.0"), true)]
    #[case::same(Some("4.0.0"), false)]
    #[case::older(Some("3.9.0"), false)]
    #[case::up_to_date(None, false)]
    fn marker_reports_only_newer_releases(#[case] recorded: Option<&str>, #[case] available: bool) {
        let temp = tempfile::tempdir().unwrap();
        let marker = UpdateMarker::new(temp.path());

        marker.record(recorded.map(version).as_ref()).unwrap();

        assert_eq!(marker.available(&version("4.0.0")).is_some(), available);
    }

    #[test]
    fn marker_is_due_until_claimed_and_again_once_stale() {
        let temp = tempfile::tempdir().unwrap();
        let marker = UpdateMarker::new(&temp.path().join("state"));
        assert!(marker.is_due(), "a check which was never made is due");

        marker.record(Some(&version("4.1.0"))).unwrap();
        marker.claim().unwrap();
        assert!(!marker.is_due(), "a check which was just made is not due");
        assert!(
            marker.available(&version("4.0.0")).is_some(),
            "claiming a check should keep the last known release"
        );

        std::fs::File::options()
            .write(true)
            .open(&marker.path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - CHECK_INTERVAL * 2)
            .unwrap();
        assert!(marker.is_due(), "a day-old check should be repeated");
    }
}
