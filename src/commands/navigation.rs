//! Helpers shared by the commands which move your shell to a new directory
//! (`gt root`, `gt worktree cd` and `gt worktree rm`).
//!
//! A child process cannot change the working directory of the shell which
//! started it, so Git-Tool relies on the `gt` shell function installed by
//! `gt shell-init`. That function points the [`CD_FILE_ENV`] environment variable
//! at a temporary file before running Git-Tool, and changes into whatever
//! directory Git-Tool wrote to it once Git-Tool exits. When Git-Tool runs without
//! that shell integration, these commands print the directory instead so that it
//! can still be used (for example `cd "$(git-tool root)"`).

use crate::engine::Config;
use crate::git;
use human_errors::ResultExt;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

/// The environment variable which the `gt` shell function sets to the file
/// Git-Tool should write the directory it wants the shell to move to.
pub const CD_FILE_ENV: &str = "GITTOOL_CD_FILE";

/// Returns the file the `gt` shell function asked us to write a directory change
/// request to, if Git-Tool is running under its shell integration.
pub fn cd_file() -> Option<PathBuf> {
    std::env::var_os(CD_FILE_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Asks the shell integration to change into `target` once Git-Tool exits.
/// Returns `false` (without doing anything) when there is no shell integration
/// to hand the request to, letting the caller decide how to fall back.
pub fn request_cd(cd_file: Option<&Path>, target: &Path) -> Result<bool, human_errors::Error> {
    let Some(cd_file) = cd_file else {
        return Ok(false);
    };

    std::fs::write(cd_file, target.to_string_lossy().as_bytes()).wrap_system_err(
        format!(
            "Git-Tool could not tell your shell to change into '{}'.",
            target.display()
        ),
        &[
            "Make sure that your temporary directory is writable, or run `cd` with the path printed by `git-tool worktree path` yourself.",
        ],
    )?;

    Ok(true)
}

/// Explains why nothing happened when a directory change was requested without
/// the shell integration. The hint is only shown on an interactive terminal, so
/// that `cd "$(git-tool root)"` and similar substitutions only see the path.
pub fn hint_missing_shell_integration() {
    if std::io::stdout().is_terminal() {
        crate::safe_eprintln!(
            "Git-Tool can only change your shell's directory through the `gt` function provided by `git-tool shell-init <shell>`. Add it to your shell profile, or `cd` into the path above yourself."
        );
    }
}

/// Resolves the directory we are working from, so that it can be compared with
/// the (canonical) worktree paths reported by git.
pub fn current_dir() -> Result<PathBuf, human_errors::Error> {
    let cwd = std::env::current_dir().wrap_system_err(
        "Could not determine your current working directory due to an OS-level error.",
        &["Please report this issue on GitHub so that we can work with you to investigate the cause and resolve it."],
    )?;

    Ok(std::fs::canonicalize(&cwd).unwrap_or(cwd))
}

/// Lists the worktrees of the repository containing `start`. The primary
/// checkout is always the first entry. This works for any git repository,
/// including worktrees which live outside of your development directory.
pub async fn worktrees_for(start: &Path) -> Result<Vec<git::Worktree>, human_errors::Error> {
    let worktrees = git::git_worktree_list(start).await.wrap_user_err(
        format!(
            "Git-Tool could not find a git repository containing '{}'.",
            start.display()
        ),
        &["Run this command from within a git repository or one of its worktrees."],
    )?;

    if worktrees.is_empty() {
        return Err(human_errors::user(
            format!(
                "Git did not report any worktrees for the repository containing '{}'.",
                start.display()
            ),
            &["Run this command from within a git repository or one of its worktrees."],
        ));
    }

    Ok(worktrees)
}

/// Finds the worktree which contains `path`. Worktrees may be nested inside one
/// another (for example `.agents/worktrees/<name>` inside the primary checkout),
/// so the most specific (longest) match wins.
pub fn containing_worktree<'a>(
    worktrees: &'a [git::Worktree],
    path: &Path,
) -> Option<&'a git::Worktree> {
    worktrees
        .iter()
        .filter(|worktree| path.starts_with(&worktree.path))
        .max_by_key(|worktree| worktree.path.components().count())
}

/// The name a worktree is offered under for auto-completion. Worktrees created
/// by Git-Tool live in folders named after the repository, branch and a hash, so
/// they are offered by branch; any other worktree is offered by its folder name.
pub fn worktree_name(worktree: &git::Worktree, config: &Config) -> Option<String> {
    let folder = worktree
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());

    let managed_dir = std::fs::canonicalize(config.get_worktree_directory())
        .unwrap_or_else(|_| config.get_worktree_directory());

    match (&worktree.branch, worktree.path.starts_with(&managed_dir)) {
        (Some(branch), true) => Some(branch.clone()),
        _ => folder,
    }
}

/// Finds the worktree a user referred to by name, accepting either the name of
/// the folder it lives in or the branch it has checked out.
pub fn find_worktree<'a>(
    worktrees: &'a [git::Worktree],
    name: &str,
) -> Result<&'a git::Worktree, human_errors::Error> {
    let by_folder: Vec<_> = worktrees
        .iter()
        .filter(|worktree| {
            worktree
                .path
                .file_name()
                .is_some_and(|folder| folder.to_string_lossy() == name)
        })
        .collect();

    let matches = if by_folder.is_empty() {
        worktrees
            .iter()
            .filter(|worktree| worktree.branch.as_deref() == Some(name))
            .collect()
    } else {
        by_folder
    };

    match matches.as_slice() {
        [worktree] => Ok(worktree),
        [] => Err(human_errors::user(
            format!("Could not find a worktree named '{name}' in this repository."),
            &[
                "Worktrees can be referred to by the name of their folder or by the branch they have checked out.",
                "Run `gt worktree` to list the worktrees for this repository.",
            ],
        )),
        many => Err(human_errors::user(
            format!(
                "More than one worktree matches '{name}': {}.",
                many.iter()
                    .map(|worktree| format!("'{}'", worktree.path.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            &["Refer to the worktree by the branch it has checked out instead."],
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn worktree(path: &str, branch: Option<&str>) -> git::Worktree {
        git::Worktree {
            path: PathBuf::from(path),
            branch: branch.map(|b| b.to_string()),
            head: None,
        }
    }

    fn sample() -> Vec<git::Worktree> {
        vec![
            worktree("/src/gh/acme/gateway", Some("main")),
            worktree(
                "/src/gh/acme/gateway/.agents/worktrees/panes",
                Some("feat/panes"),
            ),
            worktree("/src/gh/acme/gateway/.agents/worktrees/flaky", None),
        ]
    }

    #[test]
    fn containing_worktree_prefers_the_most_specific_match() {
        let worktrees = sample();

        let found = containing_worktree(
            &worktrees,
            Path::new("/src/gh/acme/gateway/.agents/worktrees/panes/terraform"),
        )
        .unwrap();
        assert_eq!(found.branch.as_deref(), Some("feat/panes"));

        let found = containing_worktree(
            &worktrees,
            Path::new("/src/gh/acme/gateway/terraform/stack"),
        )
        .unwrap();
        assert_eq!(found.branch.as_deref(), Some("main"));

        assert!(containing_worktree(&worktrees, Path::new("/src/gh/acme/other")).is_none());
    }

    #[test]
    fn containing_worktree_does_not_match_sibling_prefixes() {
        let worktrees = vec![worktree("/src/gateway", Some("main"))];
        assert!(containing_worktree(&worktrees, Path::new("/src/gateway-old")).is_none());
    }

    #[test]
    fn find_worktree_by_folder_or_branch() {
        let worktrees = sample();

        assert_eq!(
            find_worktree(&worktrees, "panes").unwrap().path,
            PathBuf::from("/src/gh/acme/gateway/.agents/worktrees/panes")
        );
        assert_eq!(
            find_worktree(&worktrees, "feat/panes").unwrap().path,
            PathBuf::from("/src/gh/acme/gateway/.agents/worktrees/panes")
        );
        assert_eq!(
            find_worktree(&worktrees, "flaky").unwrap().path,
            PathBuf::from("/src/gh/acme/gateway/.agents/worktrees/flaky")
        );
        assert!(find_worktree(&worktrees, "missing").is_err());
    }

    #[test]
    fn find_worktree_prefers_folder_names_over_branches() {
        let worktrees = vec![
            worktree("/repo", Some("panes")),
            worktree("/repo/.worktrees/panes", Some("feat/panes")),
        ];

        assert_eq!(
            find_worktree(&worktrees, "panes").unwrap().path,
            PathBuf::from("/repo/.worktrees/panes")
        );
    }

    #[test]
    fn find_worktree_reports_ambiguous_names() {
        let worktrees = vec![
            worktree("/repo", Some("main")),
            worktree("/repo/a/panes", Some("one")),
            worktree("/repo/b/panes", Some("two")),
        ];

        let err = find_worktree(&worktrees, "panes").unwrap_err();
        assert!(err.message().contains("More than one worktree"));
        assert_eq!(
            find_worktree(&worktrees, "two").unwrap().path,
            PathBuf::from("/repo/b/panes")
        );
    }

    #[test]
    fn worktree_names_use_branches_for_managed_worktrees() {
        let temp = tempdir().unwrap();
        let config = Config::for_dev_directory(temp.path());
        let managed = config
            .get_worktree_directory()
            .join("gateway-feat-x-12345678");

        assert_eq!(
            worktree_name(
                &git::Worktree {
                    path: managed,
                    branch: Some("feat/x".into()),
                    head: None
                },
                &config
            )
            .as_deref(),
            Some("feat/x")
        );

        assert_eq!(
            worktree_name(
                &worktree("/repo/.agents/worktrees/panes", Some("feat/panes")),
                &config
            )
            .as_deref(),
            Some("panes")
        );
    }

    #[test]
    fn request_cd_writes_the_target_when_integrated() {
        let temp = tempdir().unwrap();
        let cd_file = temp.path().join("cd");

        assert!(request_cd(Some(&cd_file), Path::new("/some/where")).unwrap());
        assert_eq!(std::fs::read_to_string(&cd_file).unwrap(), "/some/where");
    }

    #[test]
    fn request_cd_does_nothing_without_integration() {
        assert!(!request_cd(None, Path::new("/some/where")).unwrap());
    }
}

#[cfg(test)]
pub mod fixtures {
    use crate::git;
    use std::path::PathBuf;

    /// Creates a repository with an initial commit and a linked worktree nested
    /// inside it (mirroring the `.agents/worktrees/<name>` layout used by some
    /// tools), returning the canonical paths of both.
    pub async fn repo_with_nested_worktree(temp: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        let repo = temp.path().join("repo");
        git::git_init(&repo).await.unwrap();
        git::git_checkout(&repo, "main").await.unwrap();
        git::git_config_set(&repo, "user.name", "Example User")
            .await
            .unwrap();
        git::git_config_set(&repo, "user.email", "user@example.com")
            .await
            .unwrap();
        std::fs::create_dir_all(repo.join("terraform/stack")).unwrap();
        std::fs::write(repo.join("terraform/stack/main.tf"), "testing").unwrap();
        git::git_add(&repo, &vec!["terraform/stack/main.tf"])
            .await
            .unwrap();
        git::git_commit(&repo, "Initial commit", &vec!["terraform/stack/main.tf"])
            .await
            .unwrap();

        let worktree = repo.join(".agents/worktrees/panes");
        git::git_worktree_add(&repo, &worktree, "feat/panes", true, None)
            .await
            .unwrap();

        (
            std::fs::canonicalize(repo).unwrap(),
            std::fs::canonicalize(worktree).unwrap(),
        )
    }
}
