#![allow(clippy::blocks_in_conditions)]

extern crate base64;
extern crate chrono;
extern crate clap;
extern crate gotmpl;
extern crate lazy_static;
extern crate serde_json;
extern crate tokio;
extern crate tracing_batteries;

use git_tool::{
    commands::{self, CommandRunnable},
    engine::{self, features},
    safe_eprintln, telemetry,
};
use std::sync::Arc;
use tracing_batteries::{Session, prelude::*};

#[cfg(feature = "telemetry")]
type TelemetrySession = Arc<Session>;
#[cfg(not(feature = "telemetry"))]
type TelemetrySession = ();

/// Commands which the shell runs on the user's behalf (on every prompt or key
/// press) or which Git-Tool runs for itself. They would misrepresent how
/// Git-Tool is used, and must stay fast, so they never report telemetry or talk
/// to the user unless tracing was asked for.
fn is_background_command(matches: &clap::ArgMatches) -> bool {
    match matches.subcommand() {
        Some(("shell-init" | "complete", _)) => true,
        Some(("update", update)) => update.get_flag("check"),
        _ => false,
    }
}

/// Telemetry is opt-in: a session (and the network connections which come with
/// it) only exists when the configuration switches it on, or when one command
/// is being traced with `--trace`.
fn wants_telemetry(matches: &clap::ArgMatches, config: Option<&engine::Config>) -> bool {
    if !cfg!(feature = "telemetry") {
        return false;
    }

    matches.get_flag("trace")
        || (!is_background_command(matches)
            && config.is_some_and(|config| config.get_features().has(features::TELEMETRY)))
}

fn load_config(matches: &clap::ArgMatches) -> Result<engine::Config, human_errors::Error> {
    if let Some(cfg_file) = matches.get_one::<String>("config") {
        engine::Config::from_file(std::path::Path::new(cfg_file))
    } else if let Some(path) = engine::Config::default_path() {
        Ok(engine::Config::from_file_or_default(&path))
    } else {
        Ok(engine::Config::default())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    std::process::exit({
        let app = commands::app();

        // A `--` given to a launch command is marked before clap sees it, since
        // clap would otherwise swallow it without telling us where the command
        // started.
        let args = git_tool::completion::mark_separators(&app, std::env::args_os());
        let parsed = app.clone().try_get_matches_from(args);

        // The configuration says whether telemetry is switched on, so it is read
        // before a session is started rather than after.
        let config = parsed.as_ref().ok().map(load_config);

        let session_id = std::env::var("GITTOOL_SESSION_ID")
            .unwrap_or_else(|_| tracing_batteries::Analytics::session_id());

        let session: Option<TelemetrySession> = parsed
            .as_ref()
            .ok()
            .filter(|matches| {
                wants_telemetry(matches, config.as_ref().and_then(|c| c.as_ref().ok()))
            })
            .map(|_| telemetry::setup(&session_id));

        let status = match host(app, parsed, config, session.as_ref(), &session_id).await {
            Ok(status) => status,
            Err(err) => {
                #[cfg(feature = "telemetry")]
                if let Some(session) = &session
                    && err.is(human_errors::Kind::System)
                {
                    session.record_human_error(&err);
                }

                let _ = err;
                1
            }
        };

        if let Some(session) = session {
            telemetry::shutdown(session);
        }

        status
    });
}

#[tracing::instrument(err, skip(app, parsed, config, session), fields(otel.name=EmptyField, command=EmptyField, exit_code=EmptyField, otel.status_code=0, exception=EmptyField))]
async fn host(
    app: clap::Command,
    parsed: Result<clap::ArgMatches, clap::Error>,
    config: Option<Result<engine::Config, human_errors::Error>>,
    session: Option<&TelemetrySession>,
    session_id: &str,
) -> Result<i32, human_errors::Error> {
    let matches = match parsed {
        Ok(matches) => {
            if let Some(context) = matches.get_one::<String>("trace-context") {
                load_trace_context(&Span::current(), context);
                debug!("Loaded trace context from command line parameters.");
            }

            matches
        }
        Err(error)
            if error.kind() != clap::error::ErrorKind::DisplayVersion
                && error.kind() != clap::error::ErrorKind::DisplayHelp =>
        {
            error.print().unwrap_or_default();

            return Err(human_errors::wrap_user(
                error,
                "You did no provide a valid set of command line arguments to Git-Tool.",
                &[
                    "Read the help message printed above and try running Git-Tool again, or take a look at our documentation on https://git-tool.sierrasoftworks.com.",
                ],
            ));
        }
        Err(error) => {
            error.print().unwrap_or_default();
            return Ok(2);
        }
    };

    let subcommand_name = matches.subcommand_name().unwrap_or_default();
    let command_name = format!("gt {}", subcommand_name).trim().to_string();

    Span::current()
        .record("command", command_name.as_str())
        .record("otel.name", command_name.as_str());

    #[cfg(feature = "telemetry")]
    let _page = session.map(|session| session.record_new_page(format!("/{}", subcommand_name)));

    #[cfg(feature = "telemetry")]
    let analytics = match session {
        Some(session) => engine::Analytics::new(session.clone(), session_id),
        None => engine::Analytics::without_session(session_id),
    };
    #[cfg(not(feature = "telemetry"))]
    let analytics = engine::Analytics::without_session(session_id);

    // The event is named after the command so that a session trace reads
    // naturally; the name is one of the hard-coded subcommands (clap rejects
    // anything else before we get here) or `help` when none was given.
    let command_event = format!("commands::{}", matches.subcommand_name().unwrap_or("help"));

    let config = config.unwrap_or_else(|| Ok(engine::Config::default()));

    match run(matches, config, analytics.clone(), session.is_some()).await {
        Ok(-2) => {
            app.clone().print_help().unwrap_or_default();

            Span::current()
                .record("otel.status_code", 2_u32)
                .record("exit_code", 2_u32);

            analytics.record_event("commands::help", [("subcommand", command_name.clone())]);

            warn!("Exiting with status code {}", 2);
            Ok(2)
        }
        Ok(status) => {
            info!("Exiting with status code {}", status);
            Span::current().record("exit_code", status);

            Ok(status)
        }
        Err(error) => {
            safe_eprintln!("{}", human_errors::pretty(&error));

            error!("Exiting with status code {}", 1);
            Span::current()
                .record("otel.status_code", 2_u32)
                .record("exit_code", 1_u32);

            if error.is(human_errors::Kind::System) {
                Span::current().record("exception", display(&error));
                let error = tracing_batteries::ErrorInfo::from_human_error(&error).with_metadata(
                    "trace.id",
                    format!(
                        "{:032x}",
                        Span::current().context().span().span_context().trace_id()
                    ),
                );

                analytics.record_custom_error(error);
            } else {
                Span::current().record("exception", error.description());

                analytics.record_event(
                    command_event.clone(),
                    [
                        ("status", "failed".to_string()),
                        ("error_kind", "user".to_string()),
                    ],
                );
            }

            if session.is_some() {
                safe_eprintln!(
                    "Trace ID: {:032x}",
                    Span::current().context().span().span_context().trace_id()
                );
            }

            Err(error)
        }
    }
}

#[tracing::instrument(err, skip(matches, config, analytics), fields(command=matches.subcommand_name().unwrap_or("")))]
async fn run(
    matches: clap::ArgMatches,
    config: Result<engine::Config, human_errors::Error>,
    analytics: engine::Analytics,
    telemetry_enabled: bool,
) -> Result<i32, human_errors::Error> {
    let core = engine::Core::builder()
        .with_config(config?)
        .with_analytics(analytics)
        .build();

    let background = is_background_command(&matches);

    // If the user explicitly enables tracing, then print their trace ID
    if matches.get_flag("trace") {
        debug!("Tracing enabled by command line flag.");
        safe_eprintln!(
            "Tracing enabled, your trace ID is: {:032x}",
            Span::current().context().span().span_context().trace_id()
        );
    } else if telemetry_enabled && !background {
        telemetry::notify_enabled_once(&core);
    }

    debug!("Looking for an appropriate matching command implementation.");
    for cmd in inventory::iter::<commands::Command> {
        if let Some(cmd_matches) = matches.subcommand_matches(&cmd.name()) {
            debug!("Found a command implementation for '{}'", cmd.name());

            sentry::add_breadcrumb(sentry::Breadcrumb {
                ty: "default".into(),
                level: sentry::Level::Info,
                category: Some("commands".into()),
                message: Some(format!("Running {}", cmd.name())),
                ..Default::default()
            });

            sentry::configure_scope(|scope| {
                scope.set_transaction(Some(&cmd.name()));
                scope.set_tag("command", cmd.name());
            });

            let result = cmd.run(&core, cmd_matches).await;

            // A new release is announced from what an earlier check recorded;
            // nothing here waits on the network.
            if !background
                && cmd.name() != "update"
                && core
                    .config()
                    .get_features()
                    .has(features::CHECK_FOR_UPDATES)
            {
                git_tool::update::notify_and_refresh(&core);
            }

            return result;
        }
    }

    warn!("Did not find a matching command, printing the help message.");
    Ok(-2)
}

fn load_trace_context(span: &Span, context: &str) {
    let carrier: std::collections::HashMap<String, String> =
        serde_json::from_str(context).unwrap_or_default();
    let parent_context = opentelemetry::global::get_text_map_propagator(|p| p.extract(&carrier));
    span.set_parent(parent_context).unwrap_or_default();
}
