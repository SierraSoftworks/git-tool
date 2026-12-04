use super::*;
use crate::completion::launch_args;
use crate::engine::{Repo, Resolver, Target};
use crate::tasks::*;
use tracing_batteries::prelude::*;

pub struct OpenCommand;
crate::command!(OpenCommand);

#[async_trait]
impl CommandRunnable for OpenCommand {
    fn name(&self) -> String {
        String::from("open")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("2.0")
            .visible_aliases(["o"])
            .about("moves your shell into a repository, or runs a command within it")
            .long_about("This command takes you to a repository, cloning it first if you do not have it yet. With Git-Tool's shell integration loaded (see `git-tool shell-init`), `gt open <repo>` changes the directory of the shell you ran it from.

Anything you add after the repository is run as a command within it, leaving your shell where it was: either an application from your configuration file (`gt open <repo> code`) or any other program along with its arguments (`gt open <repo> cargo build --release`). The command's exit code is passed back to you.

If you are already inside a repository, a first argument which exactly matches the name of one of your applications runs it in the current repository (`gt open code`), and `--` runs any other command there (`gt open -- cargo build`). Run with no arguments, the command takes you back to the root of the current repository.

Options for Git-Tool itself must come before the repository: everything after it belongs to the command you are running. KEY=VALUE tokens placed before the command set environment variables for it (for example `gt open FOO=bar <repo> make`).

New applications can be configured either by making changes to your configuration, or by using the `git-tool config add` command to install them from the GitHub registry. For example, you can use `gt config add apps/bash` to configure `bash` as an available app.")
            .arg(launch_args("The repository (or alias) to open, followed by an optional command to run within it."))
            .arg(Arg::new("create")
                    .long("create")
                    .short('c')
                    .help("create the repository if it does not exist.")
                    .action(clap::ArgAction::SetTrue))
            .arg(Arg::new("no-create-remote")
                    .long("no-create-remote")
                    .short('R')
                    .help("prevent the creation of a remote repository (on supported services)")
                    .action(clap::ArgAction::SetTrue))
    }

    #[tracing::instrument(name = "gt open", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        if core.config().get_config_file().is_none() {
            warn!("No configuration file has been loaded, continuing with defaults.");
            let _ = writeln!(
                core.error_output(),
                "Hi! It looks like you haven't set up a Git-Tool config file yet. Try running `git-tool setup` to get started or make sure you've set the GITTOOL_CONFIG environment variable.\n"
            );
        }

        // The current repository (when we are inside one) acts as the implied
        // target and lets a lone app-named token be treated as an application.
        let current: Option<Repo> = core.resolve(()).ok();
        let parsed = crate::completion::parse::<Repo>(core, current.as_ref(), matches)?;
        let repo = &parsed.target;

        if !repo.exists() {
            match sequence![GitClone::default()].apply_repo(core, repo).await {
                Ok(()) => {}
                Err(_) if matches.get_flag("create") => {
                    sequence![
                        GitInit {},
                        GitRemote { name: "origin" },
                        GitCheckout { branch: "main" },
                        CreateRemote {
                            enabled: !matches.get_flag("no-create-remote")
                        }
                    ]
                    .apply_repo(core, repo)
                    .await?;
                }
                Err(e) => return Err(e),
            }
        }

        parsed.launch(core, repo).await
    }

    #[tracing::instrument(
        name = "gt complete -- gt complete",
        skip(self, core, completer, matches)
    )]
    async fn complete(&self, core: &Core, completer: &Completer, matches: &ArgMatches) {
        // Once the repository has been named, what follows is a command.
        if matches.contains_id("args") {
            completer.offer_apps(core);
            return;
        }

        completer.offer_aliases(core);
        completer.offer("--create");
        completer.offer("--no-create-remote");
        completer.offer("--");
        completer.offer_apps(core);
        completer.offer_repos(core);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::*;
    use mockall::predicate::eq;
    use rstest::rstest;
    use tempfile::tempdir;

    const CONFIG: &str = "
directory: /dev

apps:
  - name: test-app
    command: test
    args:
        - '{{ .Target.Name }}'

features:
  http_transport: true
";

    /// A core in which `repo` resolves to an existing repository named `basic`
    /// and the shell is not inside any repository.
    fn core(temp: &tempfile::TempDir, launcher: impl FnMut(&mut MockLauncher)) -> Core {
        std::fs::create_dir(temp.path().join("repo")).expect("create test repo dir");
        let temp_path = temp.path().to_owned();

        Core::builder()
            .with_config(Config::from_str(CONFIG).unwrap())
            .with_null_console()
            .with_mock_resolver(|mock| {
                let temp_path = temp_path.clone();
                let identifier: Identifier = "repo".parse().unwrap();
                mock.expect_get_current_repo()
                    .returning(|| Err(human_errors::user("not in a repository", &[])));
                mock.expect_get_best_repo()
                    .with(eq(identifier))
                    .returning(move |_| {
                        Ok(Repo::new("gh:git-fixtures/basic", temp_path.join("repo")))
                    });
            })
            .with_mock_launcher(launcher)
            .build()
    }

    #[tokio::test]
    async fn moves_the_shell_when_no_command_is_given() {
        let cmd = OpenCommand {};
        let temp = tempdir().unwrap();
        let repo_path = temp.path().join("repo");

        let core = core(&temp, |mock| {
            let repo_path = repo_path.clone();
            mock.expect_hand_off()
                .once()
                .withf(move |repo| repo.get_path() == repo_path)
                .returning(|_| Ok(true));
            mock.expect_run().never();
        });

        let args = cmd.app().get_matches_from(vec!["open", "repo"]);
        cmd.assert_run_successful(&core, &args).await;
    }

    #[tokio::test]
    async fn launches_the_default_app_without_shell_integration() {
        let cmd = OpenCommand {};
        let temp = tempdir().unwrap();

        let core = core(&temp, |mock| {
            mock.expect_hand_off().returning(|_| Ok(false));
            mock.expect_run()
                .once()
                .withf(|app, repo| app.get_name() == "test-app" && repo.get_name() == "basic")
                .returning(|_, _| Box::pin(async { Ok(5) }));
        });

        let args = cmd.app().get_matches_from(vec!["open", "repo"]);
        assert_eq!(
            cmd.run(&core, &args).await.unwrap(),
            5,
            "the status code of the default app should be forwarded"
        );
    }

    #[rstest]
    #[case::app(&["repo", "test-app", "--wait"], "test-app", false, &["--wait"], &[])]
    #[case::raw(&["repo", "cargo", "build"], "cargo", true, &["build"], &[])]
    #[case::env(&["FOO=bar", "repo", "test-app"], "test-app", false, &[], &[("FOO", "bar")])]
    #[tokio::test]
    async fn runs_a_command_in_the_repo(
        #[case] line: &[&str],
        #[case] name: &'static str,
        #[case] raw: bool,
        #[case] extra_args: &'static [&'static str],
        #[case] overrides: &'static [(&'static str, &'static str)],
    ) {
        let cmd = OpenCommand {};
        let temp = tempdir().unwrap();

        let core = core(&temp, |mock| {
            mock.expect_hand_off().never();
            mock.expect_run()
                .once()
                .withf(move |app, repo| {
                    repo.get_name() == "basic"
                        && app.get_name() == name
                        && app.is_raw() == raw
                        && app.get_extra_args() == extra_args
                        && overrides.iter().all(|(key, value)| {
                            app.get_overrides()
                                .contains(&(key.to_string(), value.to_string()))
                        })
                })
                .returning(|_, _| Box::pin(async { Ok(5) }));
        });

        let args = cmd
            .app()
            .get_matches_from(std::iter::once("open").chain(line.iter().copied()));

        assert_eq!(
            cmd.run(&core, &args).await.unwrap(),
            5,
            "the status code of the command should be forwarded"
        );
    }
}
