use afl::fuzz;
use git_tool::{
    completion,
    engine::{App, Branch, Core},
};
use std::sync::OnceLock;

mod common;

fn core() -> &'static Core {
    static CORE: OnceLock<Core> = OnceLock::new();
    CORE.get_or_init(|| Core::builder().with_default_config().build())
}

/// A command line with a single launch command, declared the way the real ones are.
fn cli() -> clap::Command {
    clap::Command::new("gt")
        .subcommand(clap::Command::new("open").arg(completion::launch_args("target and command")))
}

/// Asserts that a command is made up of exactly what the user typed: it runs to
/// the end of the command line, and its overrides are tokens which precede it.
fn assert_as_typed(app: &App, tokens: &[String]) {
    let command: Vec<&str> = std::iter::once(app.get_name())
        .chain(app.get_extra_args().iter().map(String::as_str))
        .collect();

    let (before, typed) = tokens.split_at(
        tokens
            .len()
            .checked_sub(command.len())
            .expect("the command to have no more tokens than were typed"),
    );
    assert_eq!(typed, command);

    for (key, value) in app.get_overrides() {
        assert!(before.contains(&format!("{key}={value}")));
    }
}

fn main() {
    fuzz!(|data: &[u8]| {
        let (context_flag, input) = data.split_first().unwrap_or((&0, &[]));
        let tokens = common::fields(input);

        let cli = cli();
        let arguments = completion::mark_separators(
            &cli,
            ["gt", "open"]
                .into_iter()
                .chain(tokens.iter().map(String::as_str)),
        );

        let Ok(matches) = cli.try_get_matches_from(arguments) else {
            return;
        };
        let matches = matches
            .subcommand_matches("open")
            .expect("the open subcommand");

        let context = (*context_flag & 1 != 0)
            .then(|| "current".parse::<Branch>().expect("a valid context branch"));

        if let Ok(parsed) = completion::parse::<Branch>(core(), context.as_ref(), matches) {
            assert!(!parsed.target.as_str().is_empty());
            assert!(parsed.explicit || context.is_some());

            if let Some(app) = &parsed.command {
                assert_as_typed(app, &tokens);
            }
        }

        if let Ok(Some(app)) = completion::parse_command(core(), matches) {
            assert_as_typed(&app, &tokens);
        }
    });
}
