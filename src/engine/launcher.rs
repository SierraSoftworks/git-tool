use super::app;
use super::handoff::{HANDOFF_ENV, Handoff, WRAPPER_ENV};
use super::{
    Config, Target,
    templates::{render, render_list},
};
use futures::{FutureExt, pin_mut};
use human_errors::ResultExt;
use tracing_batteries::prelude::*;

#[cfg(test)]
use mockall::automock;

use std::sync::Arc;
use tokio::process::Command;

#[async_trait::async_trait]
#[cfg_attr(test, automock)]
#[allow(unused_parens)]
pub trait Launcher: Send + Sync {
    /// Runs an application within the target and waits for it to exit, returning
    /// its exit code.
    async fn run(
        &self,
        a: &app::App,
        t: &(dyn Target + Send + Sync),
    ) -> Result<i32, human_errors::Error>;

    /// Asks the shell which started Git-Tool to change into the target's
    /// directory. Returns `false` when no shell integration is present to act on
    /// the request (see [`super::Core::enter`] for the fallback).
    fn hand_off(&self, t: &(dyn Target + Send + Sync)) -> Result<bool, human_errors::Error>;
}

pub fn launcher(config: Arc<Config>) -> Arc<dyn Launcher + Send + Sync> {
    Arc::new(TrueLauncher {
        config,
        handoff: Handoff::from_env(),
    })
}

/// Wraps a [`Launcher`] so that every application launch records privacy-preserving
/// telemetry events: that an application was launched, and how it exited. Nothing
/// about the application itself (its name, command, arguments or target) is reported.
pub(super) struct InstrumentedLauncher {
    pub(super) inner: Arc<dyn Launcher + Send + Sync>,
    pub(super) analytics: super::Analytics,
}

#[async_trait::async_trait]
impl Launcher for InstrumentedLauncher {
    async fn run(
        &self,
        a: &app::App,
        t: &(dyn Target + Send + Sync),
    ) -> Result<i32, human_errors::Error> {
        // Only the kind of launch is reported: a configured application or a
        // command typed on the command line. The name of either is never sent.
        self.analytics.record_event(
            "apps::launched",
            [("mode", if a.is_raw() { "raw" } else { "app" }.to_string())],
        );

        let mut overrides = a.get_overrides().to_owned();
        overrides.push((
            "GITTOOL_SESSION_ID".to_string(),
            self.analytics.session_id().to_string(),
        ));

        let a = a.with_overrides(overrides);

        let result = self.inner.run(&a, t).await;

        match &result {
            Ok(status) => self.analytics.record_event(
                "apps::exited",
                [
                    ("status", "succeeded".to_string()),
                    ("exit_code", status.to_string()),
                ],
            ),
            Err(_) => self
                .analytics
                .record_event("apps::exited", [("status", "failed".to_string())]),
        }

        result
    }

    fn hand_off(&self, t: &(dyn Target + Send + Sync)) -> Result<bool, human_errors::Error> {
        self.inner.hand_off(t)
    }
}

struct TrueLauncher {
    config: Arc<Config>,
    handoff: Handoff,
}

impl std::fmt::Debug for dyn Launcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Launcher")
    }
}

#[async_trait::async_trait]
impl Launcher for TrueLauncher {
    #[tracing::instrument(name = "launch", err, skip(self, t, a), fields(app=%a, target=%t))]
    async fn run(
        &self,
        a: &app::App,
        t: &(dyn Target + Send + Sync),
    ) -> Result<i32, human_errors::Error> {
        let context = t.template_context(&self.config)?;

        // A command typed on the command line is passed through exactly as it was
        // typed; only applications from the configuration file are templates.
        let (program, mut args) = if a.is_raw() {
            (a.get_command().to_string(), a.get_args())
        } else {
            (
                render(a.get_command(), context.clone())?,
                render_list(a.get_args(), context.clone())?,
            )
        };
        args.extend(a.get_extra_args().iter().cloned());

        let env_args = render_list(a.get_environment(), context.clone())?;
        // Configured environment entries are rendered through the template engine
        // above; any entry which isn't shaped like `KEY=VALUE` is simply ignored
        // rather than panicking. The literal launch-time overrides are appended
        // last so that, under `Command::envs` later-wins semantics, they take
        // precedence over any configured value with the same key.
        let mut env_tuples: Vec<(String, String)> = env_args
            .iter()
            .filter_map(|e| {
                e.split_once('=')
                    .map(|(k, v)| (k.to_string(), v.to_string()))
            })
            .collect();
        env_tuples.extend(a.get_overrides().iter().cloned());

        let mut child = Command::new(program)
            .args(args)
            .current_dir(t.get_path())
            .envs(env_tuples)
            // The hand-off channel belongs to this invocation alone: a program we
            // launch must not be able to move the shell which started us.
            .env_remove(HANDOFF_ENV)
            .env_remove(WRAPPER_ENV)
            .spawn()
            .wrap_user_err(
                if a.is_raw() {
                    format!("Could not run '{}': it is not an application in your Git-Tool config and it could not be started as a program.", a.get_command())
                } else {
                    format!("Could not launch the application '{}' due to an OS-level error.", a.get_command())
                },
                &["Make sure that the program exists on your $PATH and is executable before trying again."],
            )?;

        self.forward_signals(&mut child).await
    }

    fn hand_off(&self, t: &(dyn Target + Send + Sync)) -> Result<bool, human_errors::Error> {
        self.handoff.change_directory(&t.get_path())
    }
}

impl TrueLauncher {
    #[cfg(windows)]
    async fn forward_signals(
        &self,
        child: &mut tokio::process::Child,
    ) -> Result<i32, human_errors::Error> {
        loop {
            let ctrlc = tokio::signal::ctrl_c().fuse();
            pin_mut!(ctrlc);

            tokio::select! {
                _ = ctrlc => {
                    // We capture the Ctrl+C signal and ignore it so that the child process
                    // can handle it as necessary.
                },
                status = child.wait() => {
                    return Ok(status.wrap_system_err(
                        "We could not determine the exit status code for the program you ran.",
                        &["Please report this error to us on GitHub so that we can work with you to investigate the cause."],
                    )?.code().unwrap_or_default());
                }
            }
        }
    }

    #[cfg(unix)]
    async fn forward_signals(
        &self,
        child: &mut tokio::process::Child,
    ) -> Result<i32, human_errors::Error> {
        use crate::errors::HumanErrorResultExt as _;

        let child_id = child.id().ok_or_else(|| human_errors::user("Unable to determine the child process's PID because the child process has already exited.", &["This might not be a problem, depending on the program you are running, however it may also indicate that the process is not running correctly."]))?;

        let pid = nix::unistd::Pid::from_raw(child_id.try_into().map_err(|err| human_errors::wrap_system(
                err,
                "Unable to convert child process ID to a valid PID. This may impact Git-Tool's ability to forward signals to a child application.",
                &["Please report this error to us on GitHub, along with information about your operating system and version of Git-Tool, so that we can investigate further."],
            ))?);

        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .to_human_error()?;
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .to_human_error()?;
        let mut sigquit = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::quit())
            .to_human_error()?;
        let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
            .to_human_error()?;

        loop {
            let sigint = sigint.recv().fuse();
            let sigterm = sigterm.recv().fuse();
            let sigquit = sigquit.recv().fuse();
            let sighup = sighup.recv().fuse();

            pin_mut!(sigint, sigterm, sigquit);

            tokio::select! {
                _ = sigint => {
                    debug!("Forwarding SIGINT to child process.");
                    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGINT).to_human_error()?;
                },
                _ = sigterm => {
                    debug!("Forwarding SIGTERM to child process.");
                    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM).to_human_error()?;
                },
                _ = sigquit => {
                    debug!("Forwarding SIGQUIT to child process.");
                    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGQUIT).to_human_error()?;
                },
                _ = sighup => {
                    debug!("Forwarding SIGHUP to child process.");
                    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGHUP).to_human_error()?;
                },
                status = child.wait() => {
                    return Ok(status.to_human_error()?.code().unwrap_or_default())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Scratchpad;
    use super::*;
    use crate::test::get_dev_dir;

    #[tokio::test]
    #[cfg(windows)]
    async fn run_app_windows() {
        let a: app::App = app::App::builder()
            .with_name("test")
            .with_command("powershell.exe")
            .with_args(vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "exit $env:TEST_CODE",
            ])
            .with_environment(vec!["TEST_CODE={{ .Target.Name }}"])
            .into();

        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let config = Arc::new(Config::default());
        let launcher = launcher(config);

        let result = launcher.run(&a, &t).await.unwrap();
        assert_eq!(result, 123);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_app_linux() {
        let a: app::App = app::App::builder()
            .with_name("test")
            .with_command("sh")
            .with_args(vec!["-c", "exit $TEST_CODE"])
            .with_environment(vec!["TEST_CODE={{ .Target.Name }}"])
            .into();

        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let config = Arc::new(Config::default());
        let launcher = launcher(config);

        let result = launcher.run(&a, &t).await.unwrap();
        assert_eq!(result, 123);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_raw_command_as_typed() {
        // A raw command is never templated, and it cannot see the hand-off channel.
        let a = app::App::raw(&[
            "sh",
            "-c",
            r#"test "$1" = "{{ .Target.Name }}" && test -z "$GITTOOL_HANDOFF""#,
            "sh",
            "{{ .Target.Name }}",
        ])
        .unwrap();

        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let launcher = TrueLauncher {
            config: Arc::new(Config::default()),
            handoff: Handoff::Absent,
        };

        // SAFETY: no other test reads or writes this variable.
        unsafe { std::env::set_var(HANDOFF_ENV, "/nonexistent/handoff") };
        let result = launcher.run(&a, &t).await;
        unsafe { std::env::remove_var(HANDOFF_ENV) };

        assert_eq!(result.unwrap(), 0);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_app_with_extra_args() {
        let a: app::App = app::App::builder()
            .with_name("test")
            .with_command("sh")
            .with_args(vec!["-c", "exit $1", "{{ .Target.Name }}"])
            .into();
        let a = a.with_extra_args(vec!["7".to_string()]);

        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let launcher = launcher(Arc::new(Config::default()));

        assert_eq!(
            launcher.run(&a, &t).await.unwrap(),
            7,
            "arguments from the command line follow the configured ones"
        );
    }

    #[test]
    fn hand_off_without_a_wrapper() {
        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let launcher = TrueLauncher {
            config: Arc::new(Config::default()),
            handoff: Handoff::Absent,
        };

        assert!(!launcher.hand_off(&t).unwrap());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn run_app_override_wins() {
        // The configured environment would resolve TEST_CODE to the target name
        // ("123"), but the literal override is appended last and therefore wins.
        // The override value is also taken verbatim: it is not run through the
        // template engine.
        let a: app::App = app::App::builder()
            .with_name("test")
            .with_command("sh")
            .with_args(vec!["-c", "exit $TEST_CODE"])
            .with_environment(vec!["TEST_CODE={{ .Target.Name }}"])
            .into();
        let a = a.with_overrides(vec![("TEST_CODE".to_string(), "42".to_string())]);

        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let config = Arc::new(Config::default());
        let launcher = launcher(config);

        let result = launcher.run(&a, &t).await.unwrap();
        assert_eq!(
            result, 42,
            "the literal override should win over the configured value"
        );
    }

    #[tokio::test]
    #[cfg(windows)]
    async fn run_app_override_wins() {
        let a: app::App = app::App::builder()
            .with_name("test")
            .with_command("powershell.exe")
            .with_args(vec![
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "exit $env:TEST_CODE",
            ])
            .with_environment(vec!["TEST_CODE={{ .Target.Name }}"])
            .into();
        let a = a.with_overrides(vec![("TEST_CODE".to_string(), "42".to_string())]);

        let test_dir = get_dev_dir();
        let t = Scratchpad::new("123", test_dir);

        let config = Arc::new(Config::default());
        let launcher = launcher(config);

        let result = launcher.run(&a, &t).await.unwrap();
        assert_eq!(
            result, 42,
            "the literal override should win over the configured value"
        );
    }
}
