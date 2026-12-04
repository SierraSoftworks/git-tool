use super::async_trait;
use super::*;
use crate::completion::launch_args;
use crate::engine::{App, Resolver, Target, TempMode, TempTarget};
use crate::errors::HumanErrorResultExt;
use tracing_batteries::prelude::*;

pub struct TempCommand;
crate::command!(TempCommand);

#[async_trait]
impl CommandRunnable for TempCommand {
    fn name(&self) -> String {
        String::from("temp")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("2.0")
            .visible_alias("tmp")
            .about("opens a temporary folder which is removed when you are done with it")
            .long_about("This command creates a temporary directory and runs a command within it, removing the directory again once the command exits. The command may be an application from your configuration file (`gt temp code`) or any other program along with its arguments (`gt temp git clone <url> .`); when you do not provide one, your default application (the first one in your configuration file) is used.

Use `--keep` to leave the directory in place. With `--keep` and no command, your shell is moved into the new directory if Git-Tool's shell integration is loaded (see `git-tool shell-init`).

Options for Git-Tool itself must come before the command, and KEY=VALUE tokens placed before the command set environment variables for it.")
            .arg(launch_args("The command to run within the temporary directory (defaults to your default application)."))
            .arg(
                Arg::new("keep")
                    .long("keep")
                    .short('k')
                    .help("do not remove the temp directory when the command exits.")
                    .action(clap::ArgAction::SetTrue),
            )
    }

    #[tracing::instrument(name = "gt temp", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        let command = crate::completion::parse_command(core, matches)?;

        let mode = if matches.get_flag("keep") {
            TempMode::Retain
        } else {
            TempMode::Cleanup
        };

        let temp: TempTarget = core.resolve(mode)?;

        if mode == TempMode::Retain {
            writeln!(core.output(), "temp path: {}", temp.get_path().display()).to_human_error()?;
        }

        let status = match (command, mode) {
            (Some(app), _) => core.launcher().run(&app, &temp).await?,
            // A directory which is going to stay can simply be entered.
            (None, TempMode::Retain) => core.enter(&temp).await?,
            // One which is removed afterwards needs something to wait for: its
            // lifetime is that of the default application.
            (None, TempMode::Cleanup) => {
                let app: App = core.resolve(())?;
                core.launcher().run(&app, &temp).await?
            }
        };

        // Closing a temporary directory removes it whether or not it was meant
        // to be kept, so one which should stay is simply left alone.
        if mode == TempMode::Cleanup {
            temp.close()?;
        }

        Ok(status)
    }

    #[tracing::instrument(name = "gt complete -- gt temp", skip(self, core, completer, _matches))]
    async fn complete(&self, core: &Core, completer: &Completer, _matches: &ArgMatches) {
        completer.offer_many(core.config().get_apps().map(|a| a.get_name()));
        completer.offer("--keep");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::*;
    use rstest::rstest;
    use std::path::PathBuf;
    use std::sync::{Arc, RwLock};

    /// A core which records where its temporary directory was created.
    fn core(launcher: impl FnMut(&mut MockLauncher)) -> (Core, Arc<RwLock<Option<PathBuf>>>) {
        let cfg = Config::from_str(
            "
directory: /dev

apps:
  - name: test-app
    command: test
    args:
        - '{{ .Target.Name }}'
",
        )
        .unwrap();

        let temp_path = Arc::new(RwLock::new(None));
        let core = Core::builder()
            .with_config(cfg)
            .with_null_console()
            .with_mock_resolver(|mock| {
                let temp_path = temp_path.clone();
                mock.expect_get_temp().returning(move |mode| {
                    let temp = TempTarget::new(mode).unwrap();
                    *temp_path.write().unwrap() = Some(temp.get_path().to_owned());
                    Ok(temp)
                });
            })
            .with_mock_launcher(launcher)
            .build();

        (core, temp_path)
    }

    #[rstest]
    #[case::default_app(&[], "test-app", false)]
    #[case::named_app(&["test-app"], "test-app", false)]
    #[case::raw_command(&["git", "init"], "git", true)]
    #[tokio::test]
    async fn runs_a_command_then_removes_the_directory(
        #[case] line: &[&str],
        #[case] name: &'static str,
        #[case] raw: bool,
    ) {
        let cmd = TempCommand {};
        let args = cmd
            .app()
            .get_matches_from(std::iter::once("temp").chain(line.iter().copied()));

        let (core, temp_path) = core(|mock| {
            mock.expect_hand_off().never();
            mock.expect_run()
                .once()
                .withf(move |app, target| {
                    app.get_name() == name && app.is_raw() == raw && target.get_path().exists()
                })
                .returning(|_, _| Box::pin(async { Ok(5) }));
        });

        assert_eq!(
            cmd.run(&core, &args).await.unwrap(),
            5,
            "it should forward the status code from the command"
        );

        assert!(
            !temp_path.read().unwrap().as_ref().unwrap().exists(),
            "the temp dir should be removed when the command exits"
        );
    }

    #[tokio::test]
    async fn keep_moves_the_shell_and_leaves_the_directory() {
        let cmd = TempCommand {};
        let args = cmd.app().get_matches_from(vec!["temp", "--keep"]);

        let (core, temp_path) = core(|mock| {
            mock.expect_hand_off().once().returning(|_| Ok(true));
            mock.expect_run().never();
        });

        cmd.assert_run_successful(&core, &args).await;

        let temp_path = temp_path.read().unwrap().clone().unwrap();
        assert!(temp_path.exists(), "the temp dir should be left in place");
        std::fs::remove_dir_all(temp_path).unwrap();
    }
}
