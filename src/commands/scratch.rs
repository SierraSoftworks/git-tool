use super::async_trait;
use super::*;
use super::{engine::Resolver, engine::Scratchpad, engine::Target, tasks::Task};
use crate::completion::launch_args;
use tracing_batteries::prelude::*;

pub struct ScratchCommand;
crate::command!(ScratchCommand);

#[async_trait]
impl CommandRunnable for ScratchCommand {
    fn name(&self) -> String {
        String::from("scratch")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("1.0")
            .visible_alias("s")
            .about("moves your shell into a scratchpad, or runs a command within it")
            .long_about("This command takes you to a scratchpad directory, creating it if necessary. With Git-Tool's shell integration loaded (see `git-tool shell-init`), `gt scratch [name]` changes the directory of the shell you ran it from; when no name is given, the current week's scratchpad is used.

Anything you add after the scratchpad's name is run as a command within it, leaving your shell where it was: either an application from your configuration file (`gt scratch 2024w05 code`) or any other program along with its arguments. A first argument which exactly matches the name of one of your applications runs it in the current week's scratchpad (`gt scratch code`), and `--` runs any other command there (`gt scratch -- ls -la`).

KEY=VALUE tokens placed before the command set environment variables for it (for example `gt scratch FOO=bar shell`).")
            .arg(launch_args("The scratchpad to open (defaults to the current week), followed by an optional command to run within it."))
    }

    #[tracing::instrument(name = "gt scratch", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        // The current week's scratchpad is both the fallback target and the
        // context that lets a lone app-named token be treated as an application.
        let current: Scratchpad = core.resolve(())?;
        let parsed = crate::completion::parse::<Scratchpad>(core, Some(&current), matches)?;

        let scratchpad = &parsed.target;

        if !scratchpad.exists() {
            sequence![tasks::NewFolder {}]
                .apply_scratchpad(core, scratchpad)
                .await?;
        }

        parsed.launch(core, scratchpad).await
    }

    #[tracing::instrument(
        name = "gt complete -- gt scratch",
        skip(self, core, completer, matches)
    )]
    async fn complete(&self, core: &Core, completer: &Completer, matches: &ArgMatches) {
        // Once the scratchpad has been named, what follows is a command.
        if matches.contains_id("args") {
            completer.offer_apps(core);
            return;
        }

        completer.offer("--");

        let time = chrono::Local::now();
        completer.offer(time.format("%Yw%V").to_string());

        completer.offer_many(core.config().get_apps().map(|a| a.get_name()));

        let pads: Result<Vec<Scratchpad>, _> = core.resolve_many(());
        if let Ok(pads) = pads {
            completer.offer_many(pads.iter().map(|p| p.get_name()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::*;
    use rstest::rstest;

    /// A core in which the current week's scratchpad is `2020w07` and any other
    /// name resolves to a scratchpad of that name.
    fn core(temp: &tempfile::TempDir, launcher: impl FnMut(&mut MockLauncher)) -> Core {
        let cfg = Config::from_str(&format!(
            "
directory: {}
scratchpads: {}

apps:
  - name: test-app
    command: test
    args:
        - '{{ .Target.Name }}'
",
            temp.path().display(),
            temp.path().join("scratch").display()
        ))
        .unwrap();

        let scratch_path = temp.path().join("scratch");
        Core::builder()
            .with_config(cfg)
            .with_null_console()
            .with_mock_resolver(|mock| {
                let current_path = scratch_path.clone();
                mock.expect_get_current_scratchpad().returning(move || {
                    Ok(Scratchpad::new("2020w07", current_path.join("2020w07")))
                });
                let scratch_path = scratch_path.clone();
                mock.expect_get_scratchpad()
                    .returning(move |name| Ok(Scratchpad::new(name, scratch_path.join(name))));
            })
            .with_mock_launcher(launcher)
            .build()
    }

    #[rstest]
    #[case::current_week(&[], "2020w07")]
    #[case::named(&["2020w01"], "2020w01")]
    #[tokio::test]
    async fn moves_the_shell_when_no_command_is_given(
        #[case] line: &[&str],
        #[case] scratchpad: &'static str,
    ) {
        let cmd = ScratchCommand {};
        let temp = tempfile::tempdir().unwrap();
        let expected = temp.path().join("scratch").join(scratchpad);

        let core = core(&temp, |mock| {
            let expected = expected.clone();
            mock.expect_hand_off()
                .once()
                .withf(move |target| target.get_path() == expected)
                .returning(|_| Ok(true));
            mock.expect_run().never();
        });

        let args = cmd
            .app()
            .get_matches_from(std::iter::once("scratch").chain(line.iter().copied()));
        cmd.assert_run_successful(&core, &args).await;

        assert!(
            expected.exists(),
            "the scratchpad should be created before the shell is moved into it"
        );
    }

    #[rstest]
    #[case::app_in_current_week(&["test-app"], "2020w07", "test-app", false)]
    #[case::app_in_named(&["2020w01", "test-app"], "2020w01", "test-app", false)]
    #[case::raw_in_named(&["2020w01", "ls", "-la"], "2020w01", "ls", true)]
    #[case::env_override(&["FOO=bar", "2020w01", "test-app"], "2020w01", "test-app", false)]
    #[tokio::test]
    async fn runs_a_command_in_the_scratchpad(
        #[case] line: &[&str],
        #[case] scratchpad: &'static str,
        #[case] name: &'static str,
        #[case] raw: bool,
    ) {
        let cmd = ScratchCommand {};
        let temp = tempfile::tempdir().unwrap();
        let expected = temp.path().join("scratch").join(scratchpad);
        let has_override = line.contains(&"FOO=bar");

        let core = core(&temp, |mock| {
            let expected = expected.clone();
            mock.expect_hand_off().never();
            mock.expect_run()
                .once()
                .withf(move |app, target| {
                    app.get_name() == name
                        && app.is_raw() == raw
                        && target.get_path() == expected
                        && app
                            .get_overrides()
                            .contains(&("FOO".to_string(), "bar".to_string()))
                            == has_override
                })
                .returning(|_, _| Box::pin(async { Ok(5) }));
        });

        let args = cmd
            .app()
            .get_matches_from(std::iter::once("scratch").chain(line.iter().copied()));

        assert_eq!(
            cmd.run(&core, &args).await.unwrap(),
            5,
            "it should forward the status code from the command"
        );
    }
}
