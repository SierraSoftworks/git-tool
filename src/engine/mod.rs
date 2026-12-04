mod analytics;
mod app;
mod auth;
mod branch;
pub mod builder;
mod config;
pub mod features;
pub mod handoff;
mod http;
mod identifier;
mod launcher;
mod prompt;
mod repo;
mod repo_config;
mod resolve;
mod scratchpad;
mod service;
mod target;
mod templates;
mod worktree;

use std::{io::Write, sync::Arc};

#[cfg(test)]
pub use self::http::mocks::MockHttpRoute;

use crate::console::ConsoleProvider;

pub use human_errors::Error;

pub use self::http::HttpClient;
pub use analytics::Analytics;
pub use app::App;
pub use auth::KeyChain;
pub use branch::Branch;
pub use config::Config;
pub use identifier::Identifier;
pub use launcher::Launcher;
#[cfg(test)]
pub use launcher::MockLauncher;
pub use prompt::Prompter;
pub use repo::Repo;
pub use repo_config::RepoConfig;
use resolve::ResolverBackend;
pub use resolve::{ResolveMany, Resolver};
pub use scratchpad::Scratchpad;
pub use service::{Service, ServiceAPI};
pub use target::{Target, TempMode, TempTarget};
pub use templates::{render, render_list};
pub use worktree::Worktree;

pub struct Core {
    config: Arc<Config>,
    console: Arc<dyn ConsoleProvider + Send + Sync>,
    launcher: Arc<dyn Launcher + Send + Sync>,
    resolver: ResolverBackend,
    keychain: Arc<dyn KeyChain + Send + Sync>,
    http_client: Arc<dyn HttpClient + Send + Sync>,
    analytics: Analytics,
}

impl Core {
    pub fn builder() -> builder::CoreBuilderWithoutConfig {
        builder::CoreBuilderWithoutConfig
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn keychain(&self) -> &(dyn KeyChain + Send + Sync) {
        self.keychain.as_ref()
    }

    pub fn launcher(&self) -> &(dyn Launcher + Send + Sync) {
        self.launcher.as_ref()
    }

    pub fn console(&self) -> Arc<dyn ConsoleProvider + Send + Sync> {
        self.console.clone()
    }

    pub fn output(&self) -> Box<dyn Write + Send> {
        self.console.output()
    }

    /// The stream for hints, warnings and notices addressed to the person at the
    /// terminal. Unlike [`Core::output`], scripts do not read it.
    pub fn error_output(&self) -> Box<dyn Write + Send> {
        self.console.error()
    }

    pub fn prompter(&self) -> Prompter {
        Prompter::new(self.console.clone())
    }

    pub fn http_client(&self) -> &(dyn HttpClient + Send + Sync) {
        self.http_client.as_ref()
    }

    pub fn analytics(&self) -> &Analytics {
        &self.analytics
    }

    /// Enters a target: the shell which started Git-Tool is asked to change into
    /// the target's directory.
    ///
    /// When no shell integration is present there is nobody to ask, since a
    /// program cannot move its parent. In that case we do what Git-Tool has
    /// always done and launch the default application (the first one in the
    /// configuration file) within the target, waiting for it to exit.
    pub async fn enter(&self, target: &(dyn Target + Send + Sync)) -> Result<i32, Error> {
        if self.launcher.hand_off(target)? {
            self.analytics
                .record_event("targets::entered", [("mode", "cd".to_string())]);
            return Ok(0);
        }

        // The wrapper was loaded into this shell, yet it did not run us: something
        // (usually a leftover `alias gt=git-tool`) is standing in front of it.
        if handoff::wrapper_bypassed() {
            let _ = writeln!(
                self.error_output(),
                "Git-Tool's shell integration is loaded but was bypassed, so a new shell is being started instead of moving this one. Run `git-tool doctor` for details."
            );
        }

        let app: App = self.resolve(())?;
        self.analytics
            .record_event("targets::entered", [("mode", "default-app".to_string())]);

        self.launcher.run(&app, target).await
    }
}
