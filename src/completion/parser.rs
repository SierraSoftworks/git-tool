use std::ffi::OsString;
use std::io::Write;

use clap::{Arg, ArgAction, ArgMatches};

use crate::engine::{App, Core, Resolver, Target};

/// Stands in for a `--` typed on the command line of a launch command.
///
/// clap consumes a leading `--` without leaving a trace, which would make
/// `gt o -- cargo build` (run `cargo build` here) indistinguishable from
/// `gt o cargo build` (run `build` in the repository `cargo`). [`mark_separators`]
/// swaps each `--` for this marker before clap sees the command line; it starts
/// with a NUL byte, which no real argument can contain.
pub const SEPARATOR: &str = "\0--";

/// The positional shared by every launch command: an optional target followed
/// by an optional command and its arguments.
///
/// Everything from the first positional onwards is captured exactly as typed,
/// so flags meant for the command (`cargo build --release`) need no quoting and
/// flags meant for Git-Tool must come before the target.
pub fn launch_args(help: &'static str) -> Arg {
    Arg::new("args")
        .help(help)
        .value_name("ARGS")
        .action(ArgAction::Append)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
}

/// Replaces the `--` tokens given to a launch command with [`SEPARATOR`], so
/// that [`parse`] can tell where the user explicitly started their command.
/// Command lines for any other command are returned untouched.
pub fn mark_separators<I, S>(app: &clap::Command, argv: I) -> Vec<OsString>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut argv: Vec<OsString> = argv.into_iter().map(Into::into).collect();

    // Find the subcommand: the first token which is neither a global flag nor
    // the value of one.
    let mut index = 1;
    let mut subcommand = None;
    while let Some(token) = argv.get(index).and_then(|token| token.to_str()) {
        if !token.starts_with('-') {
            subcommand = app.find_subcommand(token);
            break;
        }

        let takes_separate_value = app.get_arguments().any(|arg| {
            arg.get_action().takes_values()
                && (arg
                    .get_long()
                    .is_some_and(|long| token == format!("--{long}"))
                    || arg
                        .get_short()
                        .is_some_and(|short| token == format!("-{short}")))
        });

        index += if takes_separate_value { 2 } else { 1 };
    }

    let is_launch_command = subcommand.is_some_and(|cmd| {
        cmd.get_arguments()
            .any(|arg| arg.get_id() == "args" && arg.is_trailing_var_arg_set())
    });

    if is_launch_command {
        for token in argv.iter_mut().skip(index + 1) {
            if token == "--" {
                *token = SEPARATOR.into();
            }
        }
    }

    argv
}

/// The result of classifying a launch command's arguments.
///
/// Launch commands (`open`, `scratch`, `new`, `worktree`) declare the
/// [`launch_args`] positional and hand it to [`parse`], which splits it into a
/// strongly-typed target `T` (resolved via [`Resolver`]) and an optional command
/// to run within it.
#[derive(Debug)]
pub struct ParsedArgs<T> {
    /// The resolved target the command should operate on (e.g. a [`crate::engine::Repo`],
    /// [`crate::engine::Scratchpad`] or [`crate::engine::Branch`]).
    pub target: T,
    /// The command to run within the target: an application from the
    /// configuration file or a command typed directly on the command line, with
    /// its arguments and any `KEY=VALUE` overrides attached. When `None`, the
    /// user asked to be taken to the target instead.
    pub command: Option<App>,
    /// Whether the target was named on the command line (as opposed to being
    /// implied by the directory Git-Tool was run from).
    pub explicit: bool,
}

impl<T> ParsedArgs<T> {
    /// Completes a launch command within `target`: with no command the user's
    /// shell is moved there, otherwise the command is run there and its exit
    /// code is returned.
    pub async fn launch(
        &self,
        core: &Core,
        target: &(dyn Target + Send + Sync),
    ) -> Result<i32, human_errors::Error> {
        launch(core, target, self.command.as_ref(), self.explicit).await
    }
}

/// Moves the user's shell into `target` when there is no `command`, otherwise
/// runs the command there and returns its exit code.
///
/// Targets are matched loosely (`gt o tool` finds `gh:SierraSoftworks/git-tool`),
/// so when the target was `named` on the command line we say where the command
/// is about to run before it starts.
pub async fn launch(
    core: &Core,
    target: &(dyn Target + Send + Sync),
    command: Option<&App>,
    named: bool,
) -> Result<i32, human_errors::Error> {
    match command {
        None => core.enter(target).await,
        Some(app) => {
            if named {
                let _ = writeln!(
                    core.error_output(),
                    "Running '{}' in {} ({})",
                    app.get_name(),
                    target,
                    target.get_path().display()
                );
            }

            core.launcher().run(app, target).await
        }
    }
}

/// Classifies a launch command's arguments into a resolved target and an
/// optional command, following the grammar
/// `[KEY=VALUE…] [target] [KEY=VALUE…] [--] [command [args…]]`.
///
/// `context` is the target implied by the current environment (e.g. the current
/// repository for `open`, the current scratchpad for `scratch`, or `None` when a
/// target must be given explicitly).
///
/// - The first token names the target and everything after it is the command.
/// - A first token which exactly matches a configured application is the
///   command instead, run within `context`, so that `gt o code` keeps opening
///   the current repository. Without a `context` it is the target.
/// - A leading `--` runs the command which follows it within `context`.
/// - `KEY=VALUE` tokens are environment overrides until the command starts;
///   after that every token belongs to the command.
///
/// The target token is resolved through [`Resolver`], so the caller chooses what
/// `T` to resolve to simply by annotating the return type.
pub fn parse<T>(
    core: &Core,
    context: Option<&T>,
    matches: &ArgMatches,
) -> Result<ParsedArgs<T>, human_errors::Error>
where
    Core: for<'a> Resolver<&'a str, T>,
    T: Clone,
{
    let tokens = tokens(matches);
    let (mut env, rest) = take_overrides(&tokens);

    let (target, command): (Option<&str>, &[&str]) = match rest {
        [] => (None, &[]),
        [SEPARATOR, command @ ..] => (None, command),
        [first, after @ ..] => {
            let (more_env, command) = take_overrides(after);

            if let [SEPARATOR, command @ ..] = command {
                env.extend(more_env);
                (Some(*first), command)
            } else if core.config().get_app(first).is_none() {
                env.extend(more_env);
                (Some(*first), command)
            } else if context.is_some() {
                // Everything after an application's name is passed to it as typed.
                (None, rest)
            } else if after.is_empty() {
                (Some(*first), command)
            } else {
                return Err(human_errors::user(
                    format!(
                        "'{first}' is one of your applications, but there is no current target to run it in. To run it in '{target}', put the target first: `{target} {first}`.",
                        target = after.join(" ")
                    ),
                    &[
                        "Name the target first, followed by the application you want to run in it.",
                        "If you have a target which shares its name with this application, separate it from the command with `--`.",
                    ],
                ));
            }
        }
    };

    if let Some(flag) = target.filter(|target| target.starts_with('-')) {
        return Err(human_errors::user(
            format!("The option '{flag}' is not recognized by this command."),
            &[
                "Run the command with `--help` to see the options it supports.",
                "If this option is meant for the command you are running, place it after the command's name.",
            ],
        ));
    }

    let command = command_from(core, command, env)?;

    Ok(ParsedArgs {
        explicit: target.is_some(),
        target: match target {
            Some(name) => core.resolve(name)?,
            None => resolve_context(context)?,
        },
        command,
    })
}

/// Reads the command given to a launch command which has no target argument
/// (`gt /`, `gt ..`, `gt temp`), following the grammar
/// `[KEY=VALUE…] [--] [command [args…]]`.
pub fn parse_command(
    core: &Core,
    matches: &ArgMatches,
) -> Result<Option<App>, human_errors::Error> {
    let tokens = tokens(matches);
    let (env, command) = take_overrides(&tokens);

    let command = match command {
        [SEPARATOR, command @ ..] => command,
        command => command,
    };

    command_from(core, command, env)
}

fn tokens(matches: &ArgMatches) -> Vec<&str> {
    matches
        .get_many::<String>("args")
        .map(|values| values.map(|s| s.as_str()).collect())
        .unwrap_or_default()
}

/// Splits the leading `KEY=VALUE` environment overrides off a list of tokens. A
/// value keeps any further `=` characters (`FOO=a=b` yields `("FOO", "a=b")`).
fn take_overrides<'a, 'b>(tokens: &'b [&'a str]) -> (Vec<(String, String)>, &'b [&'a str]) {
    let overrides: Vec<(String, String)> = tokens
        .iter()
        .map_while(|token| match token.split_once('=') {
            Some((key, value)) if is_env_key(key) => Some((key.to_string(), value.to_string())),
            _ => None,
        })
        .collect();

    let rest = &tokens[overrides.len()..];
    (overrides, rest)
}

/// Builds the command to run from the tokens which follow the target: an
/// application from the configuration file when the first token names one,
/// otherwise a command to be found on the `PATH`.
fn command_from(
    core: &Core,
    argv: &[&str],
    env: Vec<(String, String)>,
) -> Result<Option<App>, human_errors::Error> {
    // Only the separator which started the command is ours; any other was
    // typed for the command itself (`cargo run -- --help`).
    let argv: Vec<&str> = argv
        .iter()
        .map(|token| if *token == SEPARATOR { "--" } else { token })
        .collect();

    let Some((head, args)) = argv.split_first() else {
        return match env.first() {
            None => Ok(None),
            Some((key, _)) => Err(human_errors::user(
                format!(
                    "You set the environment variable '{key}' but did not provide a command to run with it."
                ),
                &[
                    "Environment overrides only apply to a command which Git-Tool starts for you, so add one after them (for example `KEY=VALUE shell`).",
                ],
            )),
        };
    };

    let app = match core.config().get_app(head) {
        Some(app) => app.with_extra_args(args.iter().map(|arg| arg.to_string()).collect()),
        None => App::raw(&argv).expect("the command has at least one token"),
    };

    Ok(Some(app.with_overrides(env)))
}

/// Resolves the fallback target from the current context, erroring when none is
/// available (a target is always required).
fn resolve_context<T: Clone>(context: Option<&T>) -> Result<T, human_errors::Error> {
    context.cloned().ok_or_else(|| {
        human_errors::user(
            "You did not specify a target to use.",
            &[
                "Provide a target (such as a repository, branch, or scratchpad name) when running this command.",
            ],
        )
    })
}

/// Returns `true` when `key` is a valid environment variable identifier
/// (`^[A-Za-z_][A-Za-z0-9_]*$`). An empty key is not valid, so tokens like
/// `=bar` are treated as positionals rather than environment overrides.
fn is_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }

    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Branch;
    use rstest::rstest;

    fn core() -> Core {
        // The default configuration registers a `shell` application which we use
        // as the "known app" throughout these tests.
        Core::builder().with_default_config().build()
    }

    /// A launch command with one flag of its own, wrapped in a root command
    /// with a value-taking global flag, mirroring the real command line.
    fn app() -> clap::Command {
        clap::Command::new("gt")
            .arg(
                Arg::new("config")
                    .long("config")
                    .short('c')
                    .action(ArgAction::Set),
            )
            .subcommand(
                clap::Command::new("open")
                    .alias("o")
                    .arg(launch_args("target and command"))
                    .arg(Arg::new("create").long("create").action(ArgAction::SetTrue)),
            )
            .subcommand(clap::Command::new("other").arg(Arg::new("thing").last(true)))
    }

    /// Parses a command line (given as it would be typed after `gt o`) the way
    /// the real binary does: separators are marked, then clap takes over.
    fn matches(line: &str) -> ArgMatches {
        let argv = mark_separators(&app(), "gt o".split(' ').chain(line.split_whitespace()));

        app()
            .get_matches_from(argv)
            .subcommand_matches("open")
            .expect("the open subcommand")
            .clone()
    }

    fn branch(name: &str) -> Branch {
        name.parse().unwrap()
    }

    /// A readable summary of a command: `name[raw] args… KEY=VALUE…`.
    fn describe(command: Option<&App>) -> String {
        let Some(app) = command else {
            return "-".to_string();
        };

        std::iter::once(format!(
            "{}{}",
            app.get_name(),
            if app.is_raw() { "[raw]" } else { "" }
        ))
        .chain(app.get_extra_args().iter().cloned())
        .chain(app.get_overrides().iter().map(|(k, v)| format!("{k}={v}")))
        .collect::<Vec<_>>()
        .join(" ")
    }

    // We resolve to `Branch` throughout: it resolves from a bare string without
    // touching the filesystem, so the tests focus purely on classification.

    #[rstest]
    // Navigation: no command.
    #[case::context_only("", Some("current"), "current", "-")]
    #[case::target_only("feature", None, "feature", "-")]
    #[case::target_over_context("feature", Some("current"), "feature", "-")]
    #[case::app_name_without_context_is_target("shell", None, "shell", "-")]
    #[case::invalid_env_key_is_target("1FOO=bar", None, "1FOO=bar", "-")]
    #[case::empty_separator("--", Some("current"), "current", "-")]
    // An application or a raw command after the target.
    #[case::target_then_app("feature shell", None, "feature", "shell")]
    #[case::target_then_app_args("feature shell -c ls", None, "feature", "shell -c ls")]
    #[case::target_then_raw(
        "feature cargo build --release",
        None,
        "feature",
        "cargo[raw] build --release"
    )]
    #[case::flags_after_target_belong_to_command(
        "feature cargo --create",
        None,
        "feature",
        "cargo[raw] --create"
    )]
    #[case::inner_separator_is_kept(
        "feature cargo run -- --help",
        None,
        "feature",
        "cargo[raw] run -- --help"
    )]
    // An exact application name runs on the current target.
    #[case::app_first("shell", Some("current"), "current", "shell")]
    #[case::app_first_args(
        "shell feature FOO=bar",
        Some("current"),
        "current",
        "shell feature FOO=bar"
    )]
    // The explicit separator.
    #[case::separator_first("-- cargo build", Some("current"), "current", "cargo[raw] build")]
    #[case::separator_after_target("feature -- shell -l", Some("current"), "feature", "shell -l")]
    #[case::separator_names_app_like_target(
        "shell -- cargo",
        Some("current"),
        "shell",
        "cargo[raw]"
    )]
    // Environment overrides apply until the command starts.
    #[case::env_before_target("FOO=bar feature shell", None, "feature", "shell FOO=bar")]
    #[case::env_after_target(
        "feature FOO=a=b BAR= make CC=clang",
        None,
        "feature",
        "make[raw] CC=clang FOO=a=b BAR="
    )]
    #[case::env_before_app("FOO=bar shell", Some("current"), "current", "shell FOO=bar")]
    #[case::env_before_separator(
        "FOO=bar -- cargo",
        Some("current"),
        "current",
        "cargo[raw] FOO=bar"
    )]
    fn classification(
        #[case] line: &str,
        #[case] context: Option<&str>,
        #[case] target: &str,
        #[case] command: &str,
    ) {
        let context = context.map(branch);
        let parsed = parse::<Branch>(&core(), context.as_ref(), &matches(line))
            .unwrap_or_else(|err| panic!("{}", err));

        assert_eq!(parsed.target.as_str(), target);
        assert_eq!(describe(parsed.command.as_ref()), command);
        assert_eq!(
            parsed.explicit,
            parsed.target.as_str() != "current",
            "a target is explicit exactly when it was named on the command line"
        );
    }

    #[rstest]
    #[case::no_target("", None)]
    #[case::command_without_target("-- cargo build", None)]
    #[case::app_first_without_context("shell feature", None)]
    #[case::env_without_command("FOO=bar", Some("current"))]
    #[case::env_and_target_without_command("feature FOO=bar", None)]
    #[case::unknown_flag("--bogus feature", None)]
    fn rejected(#[case] line: &str, #[case] context: Option<&str>) {
        let context = context.map(branch);

        assert!(
            parse::<Branch>(&core(), context.as_ref(), &matches(line))
                .expect_err("the command line should be rejected")
                .is(human_errors::Kind::User)
        );
    }

    #[test]
    fn flags_before_the_target_are_ours() {
        let matches = matches("--create feature cargo --create");
        assert!(matches.get_flag("create"));

        let parsed = parse::<Branch>(&core(), None, &matches).unwrap();
        assert_eq!(parsed.target.as_str(), "feature");
        assert_eq!(describe(parsed.command.as_ref()), "cargo[raw] --create");
    }

    #[rstest]
    #[case::none("", "-")]
    #[case::app("shell -l", "shell -l")]
    #[case::raw("cargo build", "cargo[raw] build")]
    #[case::separator("-- cargo build", "cargo[raw] build")]
    #[case::env("FOO=bar cargo", "cargo[raw] FOO=bar")]
    fn command_only(#[case] line: &str, #[case] command: &str) {
        let parsed = parse_command(&core(), &matches(line)).unwrap();
        assert_eq!(describe(parsed.as_ref()), command);
    }

    #[rstest]
    #[case::subcommand(&["gt", "open", "--", "a", "--", "b"], &["gt", "open", SEPARATOR, "a", SEPARATOR, "b"])]
    #[case::alias(&["gt", "o", "repo", "--"], &["gt", "o", "repo", SEPARATOR])]
    #[case::global_flag_value(&["gt", "--config", "o", "open", "--"], &["gt", "--config", "o", "open", SEPARATOR])]
    #[case::short_global_flag(&["gt", "-c", "file", "o", "--"], &["gt", "-c", "file", "o", SEPARATOR])]
    #[case::other_command(&["gt", "other", "--", "thing"], &["gt", "other", "--", "thing"])]
    #[case::no_command(&["gt", "--"], &["gt", "--"])]
    fn separators(#[case] argv: &[&str], #[case] expected: &[&str]) {
        let marked = mark_separators(&app(), argv.iter().copied());
        assert_eq!(marked, expected);
    }
}
