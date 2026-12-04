use crate::completion::{Shell, get_shells};
use crate::engine::features;
use crate::engine::handoff::{Handoff, WRAPPER_ENV};
use crate::errors::HumanErrorResultExt;

use super::*;
use tracing_batteries::prelude::*;

pub struct DoctorCommand;
crate::command!(DoctorCommand);

#[async_trait]
impl CommandRunnable for DoctorCommand {
    fn name(&self) -> String {
        String::from("doctor")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("1.0")
            .about("checks that your environment is configured correctly for Git-Tool")
            .long_about("Runs a series of checks to ensure that the environment is ready to run the application")
    }

    #[tracing::instrument(name = "gt doctor", err, skip(self, core, _matches))]
    async fn run(&self, core: &Core, _matches: &ArgMatches) -> Result<i32, engine::Error> {
        writeln!(core.output(), "Checking environment...").to_human_error()?;

        if core.config().file_exists() {
            writeln!(core.output(), "[OK] Config file exists").to_human_error()?;
        } else {
            writeln!(
                core.output(),
                "[WARNING] Config file does not exist, you are using the built-in defaults"
            )
            .to_human_error()?;
        }

        if !core.config().get_dev_directory().exists() {
            Err(human_errors::user(
                "Your development directory does not exist.",
                &[
                    "Make sure that the dev directory you have specified in your configuration file exists and is writable by Git-Tool.",
                ],
            ))?;
        }

        writeln!(core.output(), "[OK] Development directory exists").to_human_error()?;

        if !core.config().get_scratch_directory().exists() {
            Err(human_errors::user(
                "Your scratch directory does not exist.",
                &[
                    "Make sure that the scratch directory you have specified in your configuration file exists and is writable by Git-Tool.",
                ],
            ))?;
        }

        for line in current_shell_integration_report() {
            writeln!(core.output(), "{line}").to_human_error()?;
        }

        if core.config().get_features().has(features::TELEMETRY) {
            writeln!(
                core.output(),
                "[INFO] Telemetry is switched on: each command sends crash reports and usage data before it returns (`gt config feature telemetry false` switches it off)"
            )
            .to_human_error()?;
        } else {
            writeln!(core.output(), "[OK] Telemetry is switched off").to_human_error()?;
        }

        for svc in core.config().get_services() {
            if let Some(online_service) = online::services().iter().find(|s| s.handles(svc)) {
                match online_service.test(core, svc).await {
                    Ok(_) => {
                        writeln!(core.output(), "[OK] Access to '{}' is working", &svc.name)
                            .to_human_error()?;
                    }
                    Err(err) => {
                        writeln!(
                            core.output(),
                            "[ERROR] Access to '{}' is not working, run `git-tool auth {}` to fix it: {}",
                            &svc.name,
                            &svc.name,
                            err
                        ).to_human_error()?;
                    }
                }
            }
        }

        Ok(0)
    }

    #[tracing::instrument(
        name = "gt complete -- gt doctor",
        skip(self, _core, _completer, _matches)
    )]
    async fn complete(&self, _core: &Core, _completer: &Completer, _matches: &ArgMatches) {}
}

/// Reports on the shell integration of the shell this command was run from.
fn current_shell_integration_report() -> Vec<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .and_then(|path| shell_named(&path));

    let profile = shell.as_ref().and_then(|shell| {
        let file = shell.config_file().strip_prefix("~/")?;
        std::fs::read_to_string(dirs::home_dir()?.join(file)).ok()
    });

    shell_integration_report(
        &Handoff::from_env(),
        std::env::var_os(WRAPPER_ENV).is_some(),
        shell.as_deref(),
        profile.as_deref(),
    )
}

/// Finds the supported shell whose program is at `path` (the value of `$SHELL`).
fn shell_named(path: &str) -> Option<Box<dyn Shell>> {
    let name = std::path::Path::new(path).file_stem()?.to_str()?;
    let name = if name == "pwsh" { "powershell" } else { name };

    get_shells().into_iter().find(|shell| shell.name() == name)
}

/// Describes whether Git-Tool is able to change the directory of the shell it
/// was run from, and what to do about it when it cannot.
///
/// `handoff` is the channel this command was given, `loaded` says whether
/// `shell-init` has run in the shell, and `profile` is the content of the
/// shell's configuration file (when we know which shell it is and can read it).
fn shell_integration_report(
    handoff: &Handoff,
    loaded: bool,
    shell: Option<&dyn Shell>,
    profile: Option<&str>,
) -> Vec<String> {
    let mut report = Vec::new();

    match (handoff, handoff.verify(), loaded) {
        (Handoff::File(_), Ok(()), _) => report.push(
            "[OK] Shell integration is active: Git-Tool can change your shell's directory".into(),
        ),
        (Handoff::File(_), Err(err), _) => report.push(format!(
            "[ERROR] Shell integration is active but cannot be used: {}",
            err.description()
        )),
        (Handoff::Absent, _, true) => report.push(
            "[WARNING] Shell integration is loaded, but this command was not run through the `gt` function. If you ran `gt doctor`, an alias named `gt` is standing in front of the function: remove it from your shell's config file. (This is expected if you ran `git-tool doctor` directly.)".into(),
        ),
        (Handoff::Absent, _, false) => report.push(match shell {
            Some(shell) => format!(
                "[WARNING] Shell integration is not loaded, so Git-Tool will launch your default application instead of changing your shell's directory. Add `{}` to {} and start a new shell",
                shell.install(),
                shell.config_file()
            ),
            None => "[WARNING] Shell integration is not loaded, so Git-Tool will launch your default application instead of changing your shell's directory. See `git-tool shell-init --help` for the shells which are supported".into(),
        }),
    }

    if let (Some(shell), Some(profile)) = (shell, profile) {
        // Comments are not instructions, whatever they happen to mention.
        let lines = || {
            profile
                .lines()
                .map(str::trim)
                .filter(|line| !line.starts_with('#'))
        };

        if !lines().any(|line| line.contains("shell-init")) {
            report.push(format!(
                "[WARNING] {} does not load Git-Tool's shell integration: add `{}` to it",
                shell.config_file(),
                shell.install()
            ));
        }

        if let Some(alias) = lines().find(|line| {
            let line = line.to_lowercase();
            [
                "alias gt=",
                "alias gt ",
                "new-alias -name gt",
                "set-alias -name gt",
                "set-alias gt",
                "new-alias gt",
            ]
            .iter()
            .any(|pattern| line.starts_with(pattern))
        }) {
            report.push(format!(
                "[WARNING] {} defines an alias for `gt` which takes priority over Git-Tool's shell integration: remove the line `{alias}`",
                shell.config_file()
            ));
        }
    }

    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case::not_loaded(false, "eval \"$(other-tool init)\"", &["[WARNING] Shell integration is not loaded", "does not load"])]
    #[case::loaded_but_bypassed(true, "eval \"$(git-tool shell-init bash)\"\nalias gt=git-tool", &["not run through the `gt` function", "remove the line `alias gt=git-tool`"])]
    #[case::commented_alias(true, "eval \"$(git-tool shell-init bash)\"\n# alias gt=git-tool", &["not run through the `gt` function"])]
    fn shell_integration_problems_are_reported(
        #[case] loaded: bool,
        #[case] profile: &str,
        #[case] expected: &[&str],
    ) {
        let shell = shell_named("/bin/bash").expect("bash is a supported shell");

        let report = shell_integration_report(
            &Handoff::Absent,
            loaded,
            Some(shell.as_ref()),
            Some(profile),
        );

        assert_eq!(report.len(), expected.len(), "{report:#?}");
        for (line, expected) in report.iter().zip(expected) {
            assert!(line.contains(expected), "expected '{expected}' in '{line}'");
        }
    }

    #[rstest]
    #[case::private(0o700, "[OK]")]
    #[case::open_to_others(0o755, "[ERROR]")]
    #[cfg(unix)]
    fn active_shell_integration_is_reported(#[case] mode: u32, #[case] expected: &str) {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(mode)).unwrap();
        let handoff = Handoff::File(temp.path().join("1.2"));

        let report = shell_integration_report(&handoff, true, None, None);

        assert_eq!(report.len(), 1);
        assert!(report[0].starts_with(expected), "{}", report[0]);
    }

    #[tokio::test]
    #[cfg_attr(feature = "pure-tests", ignore)]
    async fn run() {
        let args = ArgMatches::default();

        let temp = tempfile::tempdir().unwrap();

        let console = crate::console::mock();
        let core = Core::builder()
            .with_config_for_dev_directory(temp.path())
            .with_console(console.clone())
            .build();

        std::fs::create_dir_all(core.config().get_scratch_directory()).unwrap();

        unsafe {
            std::env::set_var(
                "GITTOOL_CONFIG",
                temp.path().join("config.yml").to_str().unwrap(),
            );
        }

        // Ensure that the config file is created
        core.config()
            .save(temp.path().join("config.yml"))
            .await
            .unwrap();

        let cmd = DoctorCommand {};
        cmd.assert_run_successful(&core, &args).await;

        assert!(
            console.to_string().contains("Checking environment..."),
            "the output should contain the default app"
        );
    }
}
