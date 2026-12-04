use std::path::{Path, PathBuf};

/// The checkout which contains a directory, as described by git's own
/// bookkeeping on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingTree {
    /// The top-level directory of the checkout containing the directory.
    pub root: PathBuf,
    /// The top-level directory of the repository's primary checkout. This is the
    /// same as `root` unless the checkout is a linked worktree (one created by
    /// `git worktree add`).
    pub primary: PathBuf,
}

impl WorkingTree {
    /// Finds the checkout which contains `path` by walking up the directory tree
    /// until a `.git` entry is found. This reads git's files directly rather than
    /// starting a `git` process, so it is cheap enough to run on every command.
    pub fn containing(path: &Path) -> Option<WorkingTree> {
        let path = path.canonicalize().ok()?;

        path.ancestors().find_map(|root| {
            let dot_git = root.join(".git");

            if dot_git.is_dir() {
                Some(WorkingTree {
                    root: root.to_path_buf(),
                    primary: root.to_path_buf(),
                })
            } else if dot_git.is_file() {
                Some(WorkingTree {
                    root: root.to_path_buf(),
                    primary: primary_checkout(root, &dot_git).unwrap_or(root.to_path_buf()),
                })
            } else {
                None
            }
        })
    }

    /// Whether this checkout is a linked worktree rather than the repository's
    /// primary checkout.
    pub fn is_linked(&self) -> bool {
        self.root != self.primary
    }
}

/// Follows a linked worktree's `.git` file back to the primary checkout.
///
/// The file holds `gitdir: <repo>/.git/worktrees/<name>`, and that directory
/// holds a `commondir` file pointing (usually relatively) at `<repo>/.git`.
/// Submodules also use a `.git` file but have no `commondir`: they are their own
/// primary checkout.
fn primary_checkout(root: &Path, dot_git: &Path) -> Option<PathBuf> {
    let contents = std::fs::read_to_string(dot_git).ok()?;
    let git_dir = root.join(contents.trim().strip_prefix("gitdir:")?.trim());

    let common_dir = std::fs::read_to_string(git_dir.join("commondir")).ok()?;
    let common_dir = git_dir.join(common_dir.trim()).canonicalize().ok()?;

    common_dir.parent().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    /// Lays out the files git creates for a repository at `repo` with a linked
    /// worktree at `worktree`.
    fn linked_worktree(repo: &Path, worktree: &Path) {
        let git_dir = repo.join(".git").join("worktrees").join("feature");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();

        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .unwrap();
    }

    #[test]
    fn primary_checkout_is_its_own_primary() {
        let temp = tempdir().unwrap();
        let repo = temp.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();

        let tree = WorkingTree::containing(&repo.join("src")).expect("a checkout");
        assert_eq!(tree.root, repo);
        assert!(!tree.is_linked());
    }

    #[test]
    fn linked_worktree_points_at_its_primary() {
        let temp = tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (repo, worktree) = (base.join("repo"), base.join("worktrees").join("feature"));
        linked_worktree(&repo, &worktree);

        let tree = WorkingTree::containing(&worktree.join("src")).expect("a checkout");
        assert_eq!(tree.root, worktree);
        assert_eq!(tree.primary, repo);
        assert!(tree.is_linked());
    }

    #[test]
    fn directory_outside_any_checkout() {
        let temp = tempdir().unwrap();
        // A parent of the temporary directory may itself be a checkout, so we
        // only assert that nothing *inside* it is reported.
        let found = WorkingTree::containing(temp.path());
        assert!(found.is_none_or(|tree| !tree.root.starts_with(temp.path())));
    }
}
