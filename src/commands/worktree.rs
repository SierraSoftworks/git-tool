use super::*;
use crate::completion::launch_args;
use crate::engine::{Branch, Repo, Resolver, Target, Worktree};
use crate::errors::HumanErrorResultExt;
use crate::git;
use crate::tasks::*;
use human_errors::ResultExt;
use itertools::Itertools;
use tracing_batteries::prelude::*;

pub struct WorktreeCommand;
crate::command!(WorktreeCommand);

#[async_trait]
impl CommandRunnable for WorktreeCommand {
    fn name(&self) -> String {
        String::from("worktree")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("2.0")
            .visible_aliases(["w", "wt"])
            .about("moves your shell into a git worktree for a branch, or runs a command within it")
            .long_about("This command prepares a git worktree for the specified branch of the current repository and takes you to it. It behaves like a combination of the `switch` and `open` commands: run it from within a repository (or one of its worktrees) and, with Git-Tool's shell integration loaded (see `git-tool shell-init`), `gt wt <branch>` changes the directory of the shell you ran it from. Running the command with no arguments lists the repository's existing worktrees.

Anything you add after the branch is run as a command within the worktree, leaving your shell where it was: either an application from your configuration file (`gt wt <branch> code`) or any other program along with its arguments (`gt wt <branch> cargo test`). Options for Git-Tool itself must come before the branch, and KEY=VALUE tokens placed before the command set environment variables for it. These overrides apply only to that command, never to the repository's worktree automation tasks.

Worktrees are created within the worktree directory configured in your config file (defaulting to `$DEV_DIRECTORY/worktrees`). When the requested branch does not exist yet, it will be created (use `--no-create` to disable this). The branch a new worktree is based on can be controlled with `--base`.

Use `--rm` to remove a worktree: `gt wt --rm <branch> <command>` removes it once the command exits, `gt wt --rm <branch>` removes it straight away, and `gt wt --rm` on its own removes the worktree you are in and takes you back to the repository. A worktree with uncommitted changes is never removed. Use `--path` to print the directory of an existing worktree for use in scripts.")
            .arg(launch_args("The branch to open a worktree for, followed by an optional command to run within it."))
            .arg(Arg::new("no-create")
                    .short('N')
                    .long("no-create")
                    .help("don't create the branch if it doesn't exist.")
                    .action(clap::ArgAction::SetTrue))
            .arg(Arg::new("base")
                    .long("base")
                    .help("the branch that a newly created worktree branch should be based on.")
                    .action(clap::ArgAction::Set))
            .arg(Arg::new("rm")
                    .long("rm")
                    .help("remove the worktree: once the command exits, or immediately when no command is given.")
                    .action(clap::ArgAction::SetTrue))
            .arg(Arg::new("path")
                    .long("path")
                    .help("print the path of the branch's existing worktree and do nothing else.")
                    .conflicts_with_all(["rm", "base", "no-create"])
                    .action(clap::ArgAction::SetTrue))
    }

    #[tracing::instrument(name = "gt worktree", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        let no_create = matches.get_flag("no-create");
        let base = matches.get_one::<String>("base");
        let remove = matches.get_flag("rm");
        let path_only = matches.get_flag("path");

        let repo: Repo = core.resolve(())?;
        let has_args = matches.contains_id("args");

        if !has_args && remove {
            let cwd = std::env::current_dir().to_human_error()?;
            return self.remove_current(core, &repo, &cwd).await;
        }

        if !has_args && !path_only {
            return self.list(core, &repo).await;
        }

        // A worktree always operates on an explicit branch, so there is no
        // implied context; a lone app-named token is therefore treated as the
        // branch.
        let parsed = crate::completion::parse::<Branch>(core, None, matches)?;
        let branch = &parsed.target;

        // Resolve the branch to the worktree it maps to within this repository.
        let worktree: Worktree = core.resolve((&repo, branch))?;
        let worktree_path = worktree.path();

        if path_only || (remove && parsed.command.is_none()) {
            if !worktree.exists() {
                return Err(human_errors::user(
                    format!(
                        "The branch '{branch}' does not have a worktree in '{}'.",
                        worktree_path.display()
                    ),
                    &["Run `gt worktree` to list the worktrees which exist for this repository."],
                ));
            }

            if path_only {
                writeln!(core.output(), "{}", worktree_path.display()).to_human_error()?;
                return Ok(0);
            }

            return self.remove(core, &repo, &worktree_path).await;
        }

        sequence![GitWorktree {
            path: worktree_path.clone(),
            branch: branch.to_string(),
            create_if_missing: !no_create,
            base: base.cloned(),
        }]
        .apply_repo(core, &repo)
        .await?;

        // Apply any worktree automation (symlinks and setup tasks) defined in the
        // repository's 'git-tool.yml' file before entering the worktree. The
        // configuration must be trusted before we run any of its tasks; if the
        // user declines we simply skip the automation and continue.
        if let Some(repo_config) = crate::engine::RepoConfig::for_repo(&repo)?
            && repo_config.worktree().is_some()
            && crate::commands::trust::ensure_trusted(core, &repo, &repo_config).await?
        {
            self.apply_worktree_automation(core, &repo, &worktree, &repo_config)
                .await?;
        }

        let result = parsed.launch(core, &worktree).await;

        // When requested, remove the worktree now that the command has exited. We
        // always attempt cleanup (even if the command failed), but we never force
        // the removal: if there are uncommitted changes git will refuse to delete
        // the worktree and we surface that to the user so they don't lose any work.
        if remove {
            let cleanup = remove_worktree(&repo, &worktree_path).await;

            // Surface the command's failure first, since that's the user's
            // primary concern, before reporting any cleanup problems.
            let status = result?;
            cleanup?;

            return Ok(status);
        }

        result
    }

    #[tracing::instrument(
        name = "gt complete -- gt worktree",
        skip(self, core, completer, matches)
    )]
    async fn complete(&self, core: &Core, completer: &Completer, matches: &ArgMatches) {
        // Once the branch has been named, what follows is a command.
        if matches.contains_id("args") {
            completer.offer_apps(core);
            return;
        }

        completer.offer("--no-create");
        completer.offer("--base");
        completer.offer("--rm");
        completer.offer("--path");

        let repo: Result<Repo, _> = core.resolve(());
        if let Ok(repo) = repo
            && let Ok(branches) = git::git_branches(&repo.get_path()).await
        {
            completer.offer_many(branches.iter().unique().sorted());
        }
    }
}

impl WorktreeCommand {
    /// Lists the repository's worktrees, one branch per line.
    async fn list(&self, core: &Core, repo: &Repo) -> Result<i32, human_errors::Error> {
        let worktrees = git::git_worktree_list(&repo.get_path()).await?;
        let mut output = core.output();
        // `git worktree list` always reports the primary working tree
        // first, followed by each linked worktree, so we can rely on the
        // ordering to label the primary checkout.
        for (index, worktree) in worktrees.iter().enumerate() {
            let label = match &worktree.branch {
                Some(branch) => branch.clone(),
                None => match &worktree.head {
                    Some(head) => {
                        format!("(detached HEAD {})", &head[..head.len().min(8)])
                    }
                    None => "(detached HEAD)".to_string(),
                },
            };

            let suffix = if index == 0 { " [primary]" } else { "" };
            writeln!(output, "{label}{suffix}").to_human_error()?;
        }

        Ok(0)
    }

    /// Removes the worktree which contains `cwd` and takes the user's shell back
    /// to the repository it belonged to.
    async fn remove_current(
        &self,
        core: &Core,
        repo: &Repo,
        cwd: &std::path::Path,
    ) -> Result<i32, human_errors::Error> {
        match git::WorkingTree::containing(cwd) {
            Some(tree) if tree.is_linked() => self.remove_from(core, repo, &tree.root, cwd).await,
            _ => Err(human_errors::user(
                "You are not inside a worktree, so there is nothing for `--rm` to remove.",
                &[
                    "Name the branch whose worktree you want to remove: `gt worktree --rm <branch>`.",
                    "Run `gt worktree` to list the worktrees which exist for this repository.",
                ],
            )),
        }
    }

    /// Removes the worktree at `worktree`, taking the user's shell back to the
    /// repository when it is currently inside the worktree.
    async fn remove(
        &self,
        core: &Core,
        repo: &Repo,
        worktree: &std::path::Path,
    ) -> Result<i32, human_errors::Error> {
        let cwd = std::env::current_dir().to_human_error()?;
        self.remove_from(core, repo, worktree, &cwd).await
    }

    async fn remove_from(
        &self,
        core: &Core,
        repo: &Repo,
        worktree: &std::path::Path,
        cwd: &std::path::Path,
    ) -> Result<i32, human_errors::Error> {
        // Checked before the directory disappears: afterwards there is nothing
        // left to compare the shell's location against.
        let shell_is_inside = match (cwd.canonicalize(), worktree.canonicalize()) {
            (Ok(cwd), Ok(worktree)) => cwd.starts_with(worktree),
            _ => false,
        };

        remove_worktree(repo, worktree).await?;

        // The shell is now standing in a directory which no longer exists. Only
        // the shell can move itself, so without the integration we can do no
        // more than say where to go.
        if shell_is_inside && !core.launcher().hand_off(repo)? {
            let _ = writeln!(
                core.error_output(),
                "The worktree you were in has been removed. Run `cd {}` to return to the repository.",
                repo.get_path().display()
            );
        }

        Ok(0)
    }

    /// Applies the worktree automation defined in a repository's 'git-tool.yml'
    /// configuration: it creates the requested symlinks from the worktree back to
    /// the original repository and then runs the configured setup tasks within the
    /// worktree. Symlink and task failures are surfaced as warnings rather than
    /// hard errors, since the worktree itself has already been created and the user
    /// can continue working in it.
    async fn apply_worktree_automation(
        &self,
        core: &Core,
        repo: &Repo,
        worktree_target: &Worktree,
        config: &crate::engine::RepoConfig,
    ) -> Result<(), human_errors::Error> {
        let worktree = match config.worktree() {
            Some(worktree) => worktree,
            None => return Ok(()),
        };

        for entry in worktree.symlinks() {
            let original = repo.get_path().join(entry);
            let link = worktree_target.get_path().join(entry);

            if link.exists() {
                continue;
            }

            if !original.exists() {
                writeln!(
                    core.error_output(),
                    "Warning: skipping worktree symlink '{entry}' because it does not exist in the source repository."
                )
                .to_human_error()?;
                continue;
            }

            if let Err(err) = crate::fs::create_link(&original, &link) {
                writeln!(
                    core.error_output(),
                    "Warning: could not create worktree symlink '{entry}': {}",
                    err.message()
                )
                .to_human_error()?;
            }
        }

        for task_name in worktree.tasks() {
            match config.get_task(task_name) {
                Some(task) => {
                    let app = task.to_app(task_name);
                    if let Err(err) = core.launcher().run(&app, worktree_target).await {
                        writeln!(
                            core.error_output(),
                            "Warning: worktree task '{task_name}' failed: {}",
                            err.message()
                        )
                        .to_human_error()?;
                    }
                }
                None => {
                    writeln!(
                        core.error_output(),
                        "Warning: worktree task '{task_name}' is not defined in the repository configuration."
                    )
                    .to_human_error()?;
                }
            }
        }

        Ok(())
    }
}

/// Asks git to remove a worktree. The removal is never forced: git refuses to
/// delete a worktree which holds uncommitted changes, and we pass that on so
/// that no work is lost.
async fn remove_worktree(
    repo: &Repo,
    worktree: &std::path::Path,
) -> Result<(), human_errors::Error> {
    git::git_worktree_remove(&repo.get_path(), worktree)
        .await
        .wrap_user_err(
            format!(
                "Git-Tool could not remove the worktree at '{}'. This usually means that it still contains changes which haven't been committed.",
                worktree.display()
            ),
            &[
                "Commit or discard your changes within the worktree and then try again.",
                "If your shell (or another program) is inside the worktree on Windows, leave it first with `gt ..`.",
            ],
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{builder::CoreBuilderWithConfig, *};
    use tempfile::tempdir;

    #[tokio::test]
    async fn apply_worktree_automation_creates_symlinks_and_runs_tasks() {
        let cmd = WorktreeCommand {};
        let temp = tempdir().unwrap();

        // The source repository contains a 'target' directory (to be symlinked)
        // and a git-tool.yml describing the worktree automation.
        let repo = Repo::new(
            "gh:sierrasoftworks/test-worktree-automation",
            temp.path().join("repo"),
        );
        std::fs::create_dir_all(repo.get_path().join("target")).unwrap();
        std::fs::write(repo.get_path().join("target").join("marker.txt"), "built").unwrap();
        std::fs::write(
            repo.get_path().join("git-tool.yml"),
            "worktree:\n  symlinks:\n    - target\n  tasks:\n    - setup\ntasks:\n  setup:\n    command: echo\n    args:\n      - setup\n",
        )
        .unwrap();

        let config = Config::for_dev_directory(temp.path());
        let branch: Branch = "feature/automation".parse().unwrap();
        let worktree_target = Worktree::new(&repo, &branch, &config);
        std::fs::create_dir_all(worktree_target.path()).unwrap();

        let repo_config = RepoConfig::for_repo(&repo).unwrap().unwrap();

        let core = Core::builder()
            .with_config(config)
            .with_null_console()
            .with_mock_launcher(|mock| {
                mock.expect_run()
                    .withf(|app, _| app.get_name() == "setup")
                    .times(1)
                    .returning(|_, _| Box::pin(async { Ok(0) }));
            })
            .build();

        cmd.apply_worktree_automation(&core, &repo, &worktree_target, &repo_config)
            .await
            .unwrap();

        let link = worktree_target.path().join("target");
        assert!(link.exists(), "the symlink should have been created");
        assert_eq!(
            std::fs::read_to_string(link.join("marker.txt")).unwrap(),
            "built"
        );
    }

    /// Initializes a real git repository (with an initial commit) and configures
    /// it to be returned as the current repository by the resolver.
    async fn setup_current_repo(
        core: CoreBuilderWithConfig,
        temp: &tempfile::TempDir,
    ) -> (CoreBuilderWithConfig, Repo) {
        let repo = Repo::new(
            "gh:sierrasoftworks/test-worktree-command",
            temp.path().join("repo"),
        );

        let repo_path = repo.get_path();
        let core = core.with_mock_resolver(move |mock| {
            let repo_path = repo_path.clone();
            mock.expect_get_current_repo().returning(move || {
                Ok(Repo::new(
                    "gh:sierrasoftworks/test-worktree-command",
                    repo_path.clone(),
                ))
            });
        });

        (core, repo)
    }

    async fn commit_initial(repo: &Repo) {
        let path = repo.get_path();
        git::git_config_set(&path, "user.name", "Example User")
            .await
            .unwrap();
        git::git_config_set(&path, "user.email", "user@example.com")
            .await
            .unwrap();
        std::fs::write(path.join("README.md"), "testing").unwrap();
        git::git_add(&path, &vec!["README.md"]).await.unwrap();
        git::git_commit(&path, "Initial commit", &vec!["README.md"])
            .await
            .unwrap();
    }

    /// A real git repository with one commit, returned as the current
    /// repository by the resolver, with worktrees placed under the same
    /// temporary directory.
    struct Fixture {
        temp: tempfile::TempDir,
        repo: Repo,
        console: std::sync::Arc<crate::console::MockConsoleProvider>,
        core: Core,
    }

    impl Fixture {
        async fn new(launcher: impl FnMut(&mut MockLauncher)) -> Self {
            let temp = tempdir().unwrap();
            let console = crate::console::mock();

            let core = Core::builder()
                .with_config(Config::for_dev_directory(temp.path()))
                .with_console(console.clone());
            let (core, repo) = setup_current_repo(core, &temp).await;
            let core = core.with_mock_launcher(launcher).build();

            sequence!(GitInit {}, GitCheckout { branch: "main" })
                .apply_repo(&core, &repo)
                .await
                .unwrap();
            commit_initial(&repo).await;

            Self {
                temp,
                repo,
                console,
                core,
            }
        }

        /// The directory in which the worktree for `branch` belongs.
        fn worktree(&self, branch: &str) -> std::path::PathBuf {
            worktree_path(self.temp.path(), branch)
        }

        async fn run(&self, line: &[&str]) -> Result<i32, human_errors::Error> {
            let cmd = WorktreeCommand {};
            let args = cmd
                .app()
                .get_matches_from(std::iter::once("worktree").chain(line.iter().copied()));
            cmd.run(&self.core, &args).await
        }
    }

    fn worktree_path(temp: &std::path::Path, branch: &str) -> std::path::PathBuf {
        let repo = Repo::new(
            "gh:sierrasoftworks/test-worktree-command",
            temp.join("repo"),
        );

        temp.join("worktrees")
            .join(Worktree::dir_name(&repo, &branch.parse().unwrap()))
    }

    /// A launcher standing in for a shell with Git-Tool's integration loaded.
    fn shell_integration(mock: &mut MockLauncher) {
        mock.expect_hand_off().returning(|_| Ok(true));
    }

    #[tokio::test]
    async fn moves_the_shell_into_a_new_worktree() {
        let handed_off = std::sync::Arc::new(std::sync::Mutex::new(None));

        let fixture = Fixture::new(|mock| {
            let handed_off = handed_off.clone();
            mock.expect_hand_off().once().returning(move |target| {
                *handed_off.lock().unwrap() = Some(target.get_path());
                Ok(true)
            });
            mock.expect_run().never();
        })
        .await;

        let status = fixture.run(&["feature/test"]).await.unwrap();
        let expected = fixture.worktree("feature/test");

        assert_eq!(status, 0);
        assert_eq!(handed_off.lock().unwrap().as_ref(), Some(&expected));
        assert_eq!(
            git::git_current_branch(&expected).await.unwrap(),
            "feature/test",
            "the worktree should have been created for the branch"
        );
    }

    #[tokio::test]
    async fn runs_a_command_in_the_worktree() {
        let fixture = Fixture::new(|mock| {
            mock.expect_hand_off().never();
            mock.expect_run()
                .once()
                .withf(|app, target| {
                    app.get_name() == "shell"
                        && app.get_extra_args() == ["-l"]
                        && app
                            .get_overrides()
                            .contains(&("FOO".to_string(), "bar".to_string()))
                        && target.get_path().join(".git").exists()
                })
                .returning(|_, _| Box::pin(async { Ok(7) }));
        })
        .await;

        // `shell` is an app in the default configuration.
        let status = fixture
            .run(&["FOO=bar", "feature/env", "shell", "-l"])
            .await
            .unwrap();

        assert_eq!(status, 7, "the command's status code should be forwarded");
        assert!(fixture.worktree("feature/env").exists());
    }

    #[tokio::test]
    async fn rm_with_a_command_removes_the_worktree_when_it_exits() {
        let fixture = Fixture::new(|mock| {
            mock.expect_run()
                // The worktree must still exist while the command runs.
                .withf(|_, target| target.get_path().join(".git").exists())
                .returning(|_, _| Box::pin(async { Ok(0) }));
        })
        .await;

        let status = fixture
            .run(&["--rm", "feature/test", "shell"])
            .await
            .unwrap();

        assert_eq!(status, 0, "the command's status code should be forwarded");
        assert!(
            !fixture.worktree("feature/test").exists(),
            "the worktree should have been removed after the command exited"
        );
    }

    #[tokio::test]
    async fn rm_with_a_command_cleans_up_after_a_failure() {
        let fixture = Fixture::new(|mock| {
            mock.expect_run().returning(|_, _| {
                Box::pin(async {
                    Err(human_errors::user(
                        "The application exited with an error.",
                        &["Try running the command again."],
                    ))
                })
            });
        })
        .await;

        fixture
            .run(&["--rm", "feature/boom", "shell"])
            .await
            .expect_err("the command's error should be surfaced to the caller");

        assert!(
            !fixture.worktree("feature/boom").exists(),
            "the worktree should still be cleaned up even when the command fails"
        );
    }

    #[tokio::test]
    async fn rm_preserves_a_dirty_worktree() {
        let fixture = Fixture::new(shell_integration).await;
        let worktree = fixture.worktree("feature/dirty");

        fixture.run(&["feature/dirty"]).await.unwrap();
        // Leave an uncommitted file behind so that removal (without --force) must
        // refuse to delete the worktree.
        std::fs::write(worktree.join("uncommitted.txt"), "work in progress").unwrap();

        fixture
            .run(&["--rm", "feature/dirty"])
            .await
            .expect_err("removal should fail when the worktree has uncommitted changes");

        assert!(
            worktree.exists(),
            "the worktree must be preserved so the user does not lose their uncommitted work"
        );
    }

    #[tokio::test]
    async fn rm_without_a_command_removes_the_worktree_immediately() {
        let fixture = Fixture::new(|mock| {
            // Once to enter the new worktree; the shell running the tests is not
            // inside it, so removing it does not need to move anything.
            mock.expect_hand_off().once().returning(|_| Ok(true));
            mock.expect_run().never();
        })
        .await;

        fixture.run(&["feature/done"]).await.unwrap();
        assert!(fixture.worktree("feature/done").exists());

        fixture.run(&["--rm", "feature/done"]).await.unwrap();
        assert!(!fixture.worktree("feature/done").exists());

        fixture
            .run(&["--rm", "feature/done"])
            .await
            .expect_err("there is no longer a worktree to remove");
    }

    #[tokio::test]
    async fn rm_of_the_current_worktree_returns_to_the_repository() {
        let handed_off = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));

        let fixture = Fixture::new(|mock| {
            let handed_off = handed_off.clone();
            mock.expect_hand_off().returning(move |target| {
                handed_off.lock().unwrap().push(target.get_path());
                Ok(true)
            });
        })
        .await;

        fixture.run(&["feature/here"]).await.unwrap();
        let worktree = fixture.worktree("feature/here");
        std::fs::create_dir(worktree.join("nested")).unwrap();
        // An empty directory is not a change as far as git is concerned.

        let cmd = WorktreeCommand {};
        cmd.remove_current(&fixture.core, &fixture.repo, &worktree.join("nested"))
            .await
            .unwrap();

        assert!(!worktree.exists(), "the worktree should have been removed");
        assert_eq!(
            handed_off.lock().unwrap().last(),
            Some(&fixture.repo.get_path()),
            "the shell should be sent back to the repository"
        );

        cmd.remove_current(&fixture.core, &fixture.repo, &fixture.repo.get_path())
            .await
            .expect_err("the primary checkout is not a worktree which can be removed");
    }

    #[tokio::test]
    async fn path_prints_an_existing_worktree_and_nothing_else() {
        let fixture = Fixture::new(|mock| {
            mock.expect_hand_off().once().returning(|_| Ok(true));
            mock.expect_run().never();
        })
        .await;

        fixture
            .run(&["--path", "feature/missing"])
            .await
            .expect_err("a worktree which does not exist has no path to print");
        assert!(
            !fixture.worktree("feature/missing").exists(),
            "looking up a path must never create the worktree"
        );

        fixture.run(&["feature/present"]).await.unwrap();
        fixture.run(&["--path", "feature/present"]).await.unwrap();

        assert_eq!(
            fixture.console.to_string().trim(),
            fixture.worktree("feature/present").display().to_string()
        );
    }

    #[tokio::test]
    async fn warns_when_base_ignored_for_existing_branch() {
        let fixture = Fixture::new(shell_integration).await;

        // Create a second branch that is not currently checked out, so that a
        // worktree can be created for it.
        git::git_checkout(&fixture.repo.get_path(), "feature/existing")
            .await
            .unwrap();
        git::git_checkout(&fixture.repo.get_path(), "main")
            .await
            .unwrap();

        // 'feature/existing' already exists, so the requested --base should be
        // ignored and the user warned about it.
        fixture
            .run(&["--base", "develop", "feature/existing"])
            .await
            .unwrap();

        assert!(
            fixture.console.errors().contains("ignoring '--base'"),
            "a warning should be printed when --base is ignored for an existing branch"
        );
    }

    #[tokio::test]
    async fn lists_worktrees_when_run_without_arguments() {
        let fixture = Fixture::new(|_| {}).await;

        let status = fixture.run(&[]).await.unwrap();

        assert_eq!(status, 0, "listing worktrees should succeed");
        assert!(
            fixture.console.to_string().contains("[primary]"),
            "the primary worktree should be labelled in the listing"
        );
    }
}
