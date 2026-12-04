use super::*;
use crate::completion::{launch, launch_args, parse_command};
use crate::engine::{Scratchpad, Target};
use crate::errors::HumanErrorResultExt;
use crate::git::WorkingTree;
use std::path::Path;
use tracing_batteries::prelude::*;

/// `gt /`: the root of whatever the shell is currently inside.
pub struct TargetRootCommand;
crate::command!(TargetRootCommand);

/// `gt ..`: the root of the repository a worktree was created from.
pub struct RepoRootCommand;
crate::command!(RepoRootCommand);

#[async_trait]
impl CommandRunnable for TargetRootCommand {
    fn name(&self) -> String {
        String::from("/")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("1.0")
            .about("moves your shell to the root of the worktree, scratchpad or repository you are in")
            .long_about("This command takes you to the top-level directory of whatever you are currently working in: a worktree, a scratchpad or a repository. With Git-Tool's shell integration loaded (see `git-tool shell-init`), `gt /` changes the directory of the shell you ran it from.

Anything you add is run as a command in that directory instead, leaving your shell where it was (for example `gt / cargo build`).")
            .arg(launch_args("An optional command to run in the root directory."))
    }

    #[tracing::instrument(name = "gt /", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        let command = parse_command(core, matches)?;
        let cwd = std::env::current_dir().to_human_error()?;
        let target = current_target(core, &cwd)?;

        launch(core, target.as_ref(), command.as_ref(), false).await
    }

    #[tracing::instrument(name = "gt complete -- gt /", skip(self, core, completer, _matches))]
    async fn complete(&self, core: &Core, completer: &Completer, _matches: &ArgMatches) {
        completer.offer_apps(core);
    }
}

#[async_trait]
impl CommandRunnable for RepoRootCommand {
    fn name(&self) -> String {
        String::from("..")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("1.0")
            .about("moves your shell to the root of the repository you are in")
            .long_about("This command takes you to the top-level directory of the repository you are currently working in. From within a worktree, that is the repository the worktree was created from. With Git-Tool's shell integration loaded (see `git-tool shell-init`), `gt ..` changes the directory of the shell you ran it from.

Anything you add is run as a command in that directory instead, leaving your shell where it was (for example `gt .. git fetch`).")
            .arg(launch_args("An optional command to run in the repository's root directory."))
    }

    #[tracing::instrument(name = "gt ..", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        let command = parse_command(core, matches)?;
        let repo: Repo = core.resolve(())?;

        launch(core, &repo, command.as_ref(), false).await
    }

    #[tracing::instrument(name = "gt complete -- gt ..", skip(self, core, completer, _matches))]
    async fn complete(&self, core: &Core, completer: &Completer, _matches: &ArgMatches) {
        completer.offer_apps(core);
    }
}

/// Works out which target contains `cwd`: a scratchpad, a linked worktree of the
/// current repository, or the current repository itself.
fn current_target(
    core: &Core,
    cwd: &Path,
) -> Result<Box<dyn Target + Send + Sync>, human_errors::Error> {
    if let Some(scratchpad) = scratchpad_containing(core, cwd) {
        return Ok(Box::new(scratchpad));
    }

    let repo: Repo = core.resolve(()).map_err(|_| {
        human_errors::user(
            format!(
                "The directory '{}' is not inside a repository, worktree or scratchpad.",
                cwd.display()
            ),
            &[
                "Run this command from within a repository in your development directory, one of its worktrees, or a scratchpad.",
            ],
        )
    })?;

    Ok(Box::new(match WorkingTree::containing(cwd) {
        // A worktree is the repository it was created from, somewhere else.
        Some(tree) if tree.is_linked() => Repo::new(&repo.to_string(), tree.root),
        _ => repo,
    }))
}

fn scratchpad_containing(core: &Core, cwd: &Path) -> Option<Scratchpad> {
    let scratch_dir = core.config().get_scratch_directory().canonicalize().ok()?;
    let cwd = cwd.canonicalize().ok()?;

    let name = cwd.strip_prefix(&scratch_dir).ok()?.components().next()?;
    let name = name.as_os_str().to_str()?;

    Some(Scratchpad::new(name, scratch_dir.join(name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::*;
    use rstest::rstest;
    use tempfile::tempdir;

    /// A development directory holding a repository (`repo`), a worktree of it
    /// (`worktrees/feature`) and a scratchpad (`scratch/2024w01`), each with a
    /// `nested` directory inside.
    fn layout() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();

        let repo = base.join("repo");
        let git_dir = repo.join(".git").join("worktrees").join("feature");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();

        let worktree = base.join("worktrees").join("feature");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .unwrap();

        for root in [&repo, &worktree, &base.join("scratch").join("2024w01")] {
            std::fs::create_dir_all(root.join("nested")).unwrap();
        }

        (temp, base)
    }

    fn core(base: &Path, launcher: impl FnMut(&mut MockLauncher)) -> Core {
        let repo = base.join("repo");

        Core::builder()
            .with_config(Config::for_dev_directory(base))
            .with_null_console()
            .with_mock_resolver(move |mock| {
                let repo = repo.clone();
                mock.expect_get_current_repo()
                    .returning(move || Ok(Repo::new("gh:acme/demo", repo.clone())));
            })
            .with_mock_launcher(launcher)
            .build()
    }

    #[rstest]
    #[case::repo("repo/nested", "repo")]
    #[case::worktree("worktrees/feature/nested", "worktrees/feature")]
    #[case::scratchpad("scratch/2024w01/nested", "scratch/2024w01")]
    fn finds_the_root_of_the_current_target(#[case] cwd: &str, #[case] root: &str) {
        let (_temp, base) = layout();
        let core = core(&base, |_| {});

        let target = current_target(&core, &base.join(cwd)).unwrap();

        assert_eq!(target.get_path(), base.join(root));
    }

    #[rstest]
    #[case::moves_the_shell(&[], false)]
    #[case::runs_a_command(&["cargo", "build"], true)]
    #[tokio::test]
    async fn repo_root(#[case] line: &[&str], #[case] runs: bool) {
        let (_temp, base) = layout();
        let repo = base.join("repo");

        let core = core(&base, |mock| {
            let (hand_off_to, run_in) = (repo.clone(), repo.clone());
            mock.expect_hand_off()
                .times(if runs { 0 } else { 1 })
                .withf(move |target| target.get_path() == hand_off_to)
                .returning(|_| Ok(true));
            mock.expect_run()
                .times(if runs { 1 } else { 0 })
                .withf(move |app, target| app.is_raw() && target.get_path() == run_in)
                .returning(|_, _| Box::pin(async { Ok(0) }));
        });

        let cmd = RepoRootCommand {};
        let args = cmd
            .app()
            .get_matches_from(std::iter::once("..").chain(line.iter().copied()));

        cmd.assert_run_successful(&core, &args).await;
    }
}
