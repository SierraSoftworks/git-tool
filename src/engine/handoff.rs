//! The channel through which Git-Tool asks the shell that started it to change
//! directory.
//!
//! A program cannot change the working directory of its parent shell, so the
//! `gt` shell function installed by `git-tool shell-init` names a file in the
//! `GITTOOL_HANDOFF` environment variable before it runs the binary. When a
//! command wants the shell to move, the binary creates that file and writes a
//! single `cd<TAB>path` directive to it; the shell function applies the
//! directive once the binary has exited and then removes the file.
//!
//! The file is only ever created by the binary, as the last step of a
//! successful command, which means that nothing is left behind when a shell
//! dies while a command is running.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use human_errors::ResultExt;

/// Names the file the binary should write its directive to.
pub const HANDOFF_ENV: &str = "GITTOOL_HANDOFF";

/// Set by `git-tool shell-init` to the process ID of every shell which has
/// loaded the `gt` function. It lets us tell a shell with no integration at all
/// apart from one where the function exists but has been bypassed (by an alias,
/// say).
pub const WRAPPER_ENV: &str = "GITTOOL_WRAPPER";

/// Hand-off files older than this are leftovers from an interrupted shell and
/// are removed whenever a new shell is initialized.
const STALE_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// The wrapper is present and will read its directive from this file.
    File(PathBuf),
    /// No wrapper is present: the parent shell cannot be moved.
    Absent,
}

impl Handoff {
    /// Reads the hand-off channel provided by the wrapper function, if any.
    pub fn from_env() -> Self {
        match std::env::var_os(HANDOFF_ENV) {
            Some(path) if !path.is_empty() => Handoff::File(PathBuf::from(path)),
            _ => Handoff::Absent,
        }
    }

    /// Checks that the channel can be trusted: its file must live in a directory
    /// which only the current user can reach.
    pub fn verify(&self) -> Result<(), human_errors::Error> {
        match self {
            Handoff::File(file) => ensure_private(file.parent().unwrap_or_else(|| Path::new("."))),
            Handoff::Absent => Ok(()),
        }
    }

    /// Asks the parent shell to change into `path`. Returns `false` when there
    /// is no channel through which to ask.
    pub fn change_directory(&self, path: &Path) -> Result<bool, human_errors::Error> {
        let Handoff::File(file) = self else {
            return Ok(false);
        };

        let path = path.to_string_lossy();
        if path.contains('\n') {
            return Err(human_errors::user(
                "Git-Tool cannot move your shell into a directory whose name contains a line break.",
                &["Rename the directory so that its name fits on a single line."],
            ));
        }

        self.verify()?;

        // `create_new` refuses to open anything which already exists (including a
        // symlink), so we only ever write to a file that we created ourselves.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut handle = options.open(file).wrap_user_err(
            format!(
                "Git-Tool could not create the file '{}' which tells your shell where to move.",
                file.display()
            ),
            &["Start a new shell so that Git-Tool's shell integration is loaded afresh, then try again."],
        )?;

        handle
            .write_all(format!("cd\t{path}\n").as_bytes())
            .wrap_user_err(
                format!(
                    "Git-Tool could not write to the file '{}' which tells your shell where to move.",
                    file.display()
                ),
                &["Make sure that your temporary directory is writable and has free space."],
            )?;

        Ok(true)
    }
}

/// Whether the shell which started Git-Tool has loaded the `gt` function and
/// yet ran the binary without it.
///
/// Programs started from such a shell inherit [`WRAPPER_ENV`] as well, so the
/// variable alone would also implicate every script which calls Git-Tool. It
/// holds the shell's process ID so that only the shell itself matches.
pub fn wrapper_bypassed() -> bool {
    if std::env::var_os(HANDOFF_ENV).is_some() {
        return false;
    }

    let Ok(shell) = std::env::var(WRAPPER_ENV) else {
        return false;
    };

    #[cfg(unix)]
    {
        shell.parse::<i32>() == Ok(nix::unistd::getppid().as_raw())
    }

    #[cfg(not(unix))]
    {
        // Finding our parent is not straightforward here, so we settle for
        // whether there is a person to tell.
        use std::io::IsTerminal;
        !shell.is_empty() && std::io::stderr().is_terminal()
    }
}

/// The directory in which wrapper functions should place their hand-off files.
fn directory() -> PathBuf {
    #[cfg(unix)]
    {
        match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
            Some(runtime) if runtime.is_dir() => runtime.join("git-tool"),
            _ => std::env::temp_dir().join(format!("git-tool-{}", nix::unistd::getuid())),
        }
    }

    #[cfg(not(unix))]
    {
        // The temporary directory is already private to the user on Windows.
        std::env::temp_dir().join("git-tool-handoff")
    }
}

/// Creates (if necessary) the private directory used for hand-off files and
/// removes any stale files from it. Returns `None` when a directory which only
/// the current user can write to could not be prepared, in which case the
/// wrapper function must not be given a hand-off channel.
pub fn prepare_directory() -> Option<PathBuf> {
    prepare(&directory())
}

fn prepare(dir: &Path) -> Option<PathBuf> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }

    builder.create(dir).ok()?;
    ensure_private(dir).ok()?;

    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let stale = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| SystemTime::now().duration_since(modified).ok())
                .is_some_and(|age| age > STALE_AFTER);

            if stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    Some(dir.to_path_buf())
}

/// Checks that `dir` is a real directory which belongs to the current user and
/// which nobody else can read or write, so that the directive we place in it
/// can only have come from us.
fn ensure_private(dir: &Path) -> Result<(), human_errors::Error> {
    let advice = &[
        "Start a new shell so that Git-Tool's shell integration is loaded afresh, then try again.",
    ];

    let metadata = std::fs::symlink_metadata(dir).wrap_user_err(
        format!(
            "Git-Tool could not inspect the directory '{}' used to tell your shell where to move.",
            dir.display()
        ),
        advice,
    )?;

    if !metadata.is_dir() {
        return Err(human_errors::user(
            format!(
                "The path '{}' used to tell your shell where to move is not a directory.",
                dir.display()
            ),
            advice,
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.uid() != nix::unistd::getuid().as_raw() || metadata.mode() & 0o077 != 0 {
            return Err(human_errors::user(
                format!(
                    "The directory '{}' used to tell your shell where to move can be accessed by other users, so Git-Tool will not use it.",
                    dir.display()
                ),
                &[
                    "Remove the directory and start a new shell so that Git-Tool can create it afresh with the correct permissions.",
                ],
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn private_dir() -> (tempfile::TempDir, PathBuf) {
        let temp = tempdir().unwrap();
        let dir = prepare(&temp.path().join("handoff")).expect("a private directory");
        (temp, dir)
    }

    #[test]
    fn absent_channel_does_nothing() {
        assert!(
            !Handoff::Absent.change_directory(Path::new("/tmp")).unwrap(),
            "without a wrapper there is nobody to ask"
        );
    }

    #[test]
    fn writes_a_cd_directive() {
        let (_temp, dir) = private_dir();
        let file = dir.join("1.2");

        assert!(
            Handoff::File(file.clone())
                .change_directory(Path::new("/some/dir with space"))
                .unwrap()
        );

        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "cd\t/some/dir with space\n"
        );
    }

    #[test]
    fn refuses_to_reuse_an_existing_file() {
        let (_temp, dir) = private_dir();
        let file = dir.join("1.2");
        std::fs::write(&file, "cd\t/elsewhere\n").unwrap();

        Handoff::File(file.clone())
            .change_directory(Path::new("/some/dir"))
            .expect_err("an existing file may not be ours to write to");

        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "cd\t/elsewhere\n",
            "the existing file should be left untouched"
        );
    }

    #[test]
    #[cfg(unix)]
    fn refuses_a_directory_open_to_others() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempdir().unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();

        Handoff::File(temp.path().join("1.2"))
            .change_directory(Path::new("/some/dir"))
            .expect_err("a directory other users can read is not private");

        assert!(
            prepare(temp.path()).is_none(),
            "an existing directory open to others should not be adopted"
        );
    }

    #[test]
    fn prepare_sweeps_stale_files() {
        let (_temp, dir) = private_dir();

        let fresh = dir.join("fresh");
        let stale = dir.join("stale");
        std::fs::write(&fresh, "").unwrap();
        std::fs::write(&stale, "").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - STALE_AFTER * 2)
            .unwrap();

        prepare(&dir).expect("the directory is still private");

        assert!(fresh.exists(), "a file in use should be left alone");
        assert!(!stale.exists(), "a leftover file should be removed");
    }
}
