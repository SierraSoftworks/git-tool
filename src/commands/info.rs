use crate::errors::HumanErrorResultExt;

use super::engine::Target;
use super::*;
use clap::Arg;
use tracing_batteries::prelude::*;

pub struct InfoCommand;
crate::command!(InfoCommand);

#[async_trait]
impl CommandRunnable for InfoCommand {
    fn name(&self) -> String {
        String::from("info")
    }

    fn app(&self) -> clap::Command {
        clap::Command::new(self.name())
            .version("1.0")
            .about("gets the details of a specific repository")
            .visible_alias("i")
            .long_about("Gets the details of a specific repository, either the currently open one or one provided by its name or alias.

Use `--path` to print only the repository's directory, which is the form to use in scripts (for example `cd \"$(git-tool info --path my/repo)\"`). It fails when you do not have the repository locally, and never clones it.")
            .arg(Arg::new("repo")
                    .help("The name of the repository to get information about.")
                    .index(1))
            .arg(Arg::new("path")
                    .long("path")
                    .help("print only the path of the repository, failing if it does not exist locally.")
                    .action(clap::ArgAction::SetTrue))
    }

    #[tracing::instrument(name = "gt info", err, skip(self, core, matches))]
    async fn run(&self, core: &Core, matches: &ArgMatches) -> Result<i32, human_errors::Error> {
        let mut output = core.output();
        let repo: Repo = match matches.get_one::<String>("repo") {
            Some(name) => core.resolve(name.as_str())?,
            None => core.resolve(())?,
        };

        if matches.get_flag("path") {
            if !repo.exists() {
                return Err(human_errors::user(
                    format!(
                        "The repository '{repo}' does not exist on this machine (it would be at '{}').",
                        repo.path.display()
                    ),
                    &["Clone it first by running `gt open` with the repository's name."],
                ));
            }

            writeln!(output, "{}", repo.path.display()).to_human_error()?;
            return Ok(0);
        }

        writeln!(output, "Name:      {}", repo.get_name()).to_human_error()?;
        writeln!(output, "Namespace: {}", &repo.namespace).to_human_error()?;
        writeln!(output, "Service:   {}", &repo.service).to_human_error()?;
        writeln!(output, "Path:      {}", repo.path.display()).to_human_error()?;

        if let Ok(svc) = core.config().get_service(&repo.service) {
            writeln!(output).to_human_error()?;
            writeln!(output, "URLs:").to_human_error()?;
            writeln!(output, " - Website:  {}", svc.get_website(&repo)?).to_human_error()?;
            writeln!(output, " - Git:  {}", svc.get_git_url(&repo)?).to_human_error()?;
        }

        Ok(0)
    }

    #[tracing::instrument(name = "gt complete -- gt info", skip(self, core, completer, _matches))]
    async fn complete(&self, core: &Core, completer: &Completer, _matches: &ArgMatches) {
        completer.offer_aliases(core);
        completer.offer_repos(core);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mockall::predicate::eq;

    use super::*;
    use crate::{console::MockConsoleProvider, engine::*};

    #[tokio::test]
    async fn run() {
        let cmd = InfoCommand {};

        let args = cmd.app().get_matches_from(vec!["info", "repo"]);

        let cfg = Config::from_str("directory: /dev").unwrap();

        let console = Arc::new(MockConsoleProvider::new());
        let core = Core::builder()
            .with_config(cfg)
            .with_console(console.clone())
            .with_mock_resolver(|mock| {
                let identifier: Identifier = "repo".parse().unwrap();
                mock.expect_get_best_repo()
                    .with(eq(identifier))
                    .returning(|_| {
                        Ok(Repo::new(
                            "gh:sierrasoftworks/git-tool",
                            std::path::PathBuf::from("/test"),
                        ))
                    });
            })
            .build();
        cmd.assert_run_successful(&core, &args).await;
    }

    #[rstest::rstest]
    #[case::exists(true)]
    #[case::missing(false)]
    #[tokio::test]
    async fn path_prints_only_an_existing_repo(#[case] exists: bool) {
        let cmd = InfoCommand {};
        let args = cmd.app().get_matches_from(vec!["info", "--path", "repo"]);

        let temp = tempfile::tempdir().unwrap();
        let path = if exists {
            temp.path().to_path_buf()
        } else {
            temp.path().join("missing")
        };

        let console = Arc::new(MockConsoleProvider::new());
        let core = Core::builder()
            .with_config(Config::from_str("directory: /dev").unwrap())
            .with_console(console.clone())
            .with_mock_resolver(|mock| {
                let path = path.clone();
                mock.expect_get_best_repo()
                    .returning(move |_| Ok(Repo::new("gh:sierrasoftworks/git-tool", path.clone())));
            })
            .build();

        let result = cmd.run(&core, &args).await;

        assert_eq!(result.is_ok(), exists);
        assert_eq!(
            console.to_string().trim(),
            if exists {
                path.display().to_string()
            } else {
                String::new()
            },
            "only the path of an existing repository should be printed"
        );
    }
}
