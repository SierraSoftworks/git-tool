use super::navigation;
use super::*;
use crate::errors::HumanErrorResultExt;
use std::path::{Path, PathBuf};
use tracing_batteries::prelude::*;

pub struct RootCommand;
crate::command!(RootCommand);

#[async_trait]
impl CommandRunnable for RootCommand {
    fn name(&self) -> String {
        String::from("root")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("1.0")
            .about("changes your shell's directory to the root of the current repository")
            .long_about("Changes your shell's directory to the root of the current repository's main checkout. This works from any sub-directory of the repository and from within any of its worktrees, which makes it a quick way to get back to where you started.

Changing your shell's directory requires the `gt` shell function provided by `git-tool shell-init <shell>`. Without it (or when `--print` is given) the path is printed instead.")
            .arg(
                Arg::new("print")
                    .long("print")
                    .short('p')
                    .help("print the path of the repository's root instead of changing into it.")
                    .action(ArgAction::SetTrue),
            )
    }

    #[tracing::instrument(name = "gt root", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        let root = repository_root(&navigation::current_dir()?).await?;

        let cd_file = if matches.get_flag("print") {
            None
        } else {
            navigation::cd_file()
        };

        if !navigation::request_cd(cd_file.as_deref(), &root)? {
            writeln!(core.output(), "{}", root.display()).to_human_error()?;
            if !matches.get_flag("print") {
                navigation::hint_missing_shell_integration();
            }
        }

        Ok(0)
    }

    #[tracing::instrument(
        name = "gt complete -- gt root",
        skip(self, _core, completer, _matches)
    )]
    async fn complete(&self, _core: &Core, completer: &Completer, _matches: &ArgMatches) {
        completer.offer("--print");
    }
}

/// Finds the root of the main checkout of the repository containing `start`,
/// regardless of whether `start` is inside the main checkout or a worktree.
pub async fn repository_root(start: &Path) -> Result<PathBuf, human_errors::Error> {
    let worktrees = navigation::worktrees_for(start).await?;
    Ok(worktrees[0].path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::navigation::fixtures::repo_with_nested_worktree;
    use tempfile::tempdir;

    #[tokio::test]
    async fn finds_the_root_from_a_sub_directory() {
        let temp = tempdir().unwrap();
        let (repo, _) = repo_with_nested_worktree(&temp).await;

        assert_eq!(
            repository_root(&repo.join("terraform/stack"))
                .await
                .unwrap(),
            repo
        );
    }

    #[tokio::test]
    async fn finds_the_main_checkout_from_a_worktree() {
        let temp = tempdir().unwrap();
        let (repo, worktree) = repo_with_nested_worktree(&temp).await;

        assert_eq!(repository_root(&worktree).await.unwrap(), repo);
        assert_eq!(
            repository_root(&worktree.join("terraform/stack"))
                .await
                .unwrap(),
            repo
        );
    }

    #[tokio::test]
    async fn fails_outside_of_a_repository() {
        let temp = tempdir().unwrap();
        assert!(repository_root(temp.path()).await.is_err());
    }
}
