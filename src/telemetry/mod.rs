use std::sync::Arc;
use tracing_batteries::prelude::*;

/// Initializes the telemetry session for this run of Git-Tool.
///
/// The session is returned behind an [`Arc`] so that a handle to it can be shared
/// with the [`crate::engine::Core`] (via [`crate::engine::Analytics`]), allowing usage
/// events to be recorded from anywhere in the application. The `main` function keeps
/// the original reference and hands it back to [`shutdown`] once the run completes.
#[cfg(feature = "telemetry")]
pub fn setup(id: &str) -> Arc<tracing_batteries::Session> {
    Arc::new(session(id))
}

#[cfg(feature = "telemetry")]
fn session(id: &str) -> tracing_batteries::Session {
    tracing_batteries::Session::new("git-tool", version!())
        .with_context(
            "host.environment",
            if cfg!(debug_assertions) {
                "Development"
            } else {
                "Customer"
            },
        )
        .with_battery(tracing_batteries::Sentry::new(
            sentry::ClientOptions::new()
                .dsn("https://0787127414b24323be5a3d34767cb9b8@o219072.ingest.sentry.io/1486938")
                .release(version!("git-tool@v"))
                .environment({
                    #[cfg(debug_assertions)]
                    let environment = "Development";
                    #[cfg(not(debug_assertions))]
                    let environment = "Customer";

                    environment
                })
                .default_integrations(true)
                .attach_stacktrace(true)
                .send_default_pii(false)
                .before_send(|mut event| {
                    // Don't send the server name (as it may leak information about the user)
                    event.server_name = None;

                    Some(event)
                }),
        ))
        .with_battery(tracing_batteries::OpenTelemetry::new(
            "https://telemetry.sierrasoftworks.com",
        ))
        .with_battery(
            tracing_batteries::Analytics::new("https://analytics.sierrasoftworks.com")
                .with_session_id(id)
                .without_initial_page(),
        )
}

#[cfg(not(feature = "telemetry"))]
pub fn setup(_id: &str) -> () {
    ()
}

/// Shuts down the telemetry session, flushing any buffered telemetry before the
/// process exits.
///
/// By this point the [`crate::engine::Core`] (and with it every shared handle to the
/// session) has been dropped, so reclaiming exclusive ownership from the [`Arc`] is
/// expected to succeed; if some handle does still exist we skip the final flush
/// rather than blocking or crashing on our way out.
#[cfg(feature = "telemetry")]
pub fn shutdown(session: Arc<tracing_batteries::Session>) {
    match Arc::try_unwrap(session) {
        Ok(session) => session.shutdown(),
        Err(_) => {
            warn!("The telemetry session is still shared elsewhere, skipping the final flush.")
        }
    }
}

#[cfg(not(feature = "telemetry"))]
pub fn shutdown(_session: ()) {}

/// Tells the user, the first time it applies, that telemetry is switched on in
/// their configuration and what that costs them.
///
/// Telemetry used to be on unless it was declined during setup, and its cost was
/// hidden behind applications which ran for hours. Commands now return in
/// milliseconds, so anyone who still has it switched on deserves to know that
/// each command waits for its reports to be sent, and how to stop that.
pub fn notify_enabled_once(core: &crate::engine::Core) {
    use std::io::Write;

    let Some(state_dir) = crate::update::state_dir() else {
        return;
    };

    if acknowledge_enabled(&state_dir) {
        let _ = writeln!(
            core.error_output(),
            "Telemetry is switched on in your Git-Tool configuration, so each command sends crash reports and usage data before it returns. Run `gt config feature telemetry false` to switch it off. (This notice is only shown once.)"
        );
    }
}

/// Records that the user knows telemetry is switched on. Returns `true` when
/// this is the first time, which is when they still need to be told.
pub fn acknowledge_enabled(state_dir: &std::path::Path) -> bool {
    let marker = state_dir.join("telemetry-notice");

    std::fs::create_dir_all(state_dir).is_ok()
        && std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)
            .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_notice_is_only_due_once() {
        let temp = tempfile::tempdir().unwrap();
        let state_dir = temp.path().join("state");

        assert!(
            acknowledge_enabled(&state_dir),
            "the first run should tell the user"
        );
        assert!(
            !acknowledge_enabled(&state_dir),
            "later runs should stay quiet"
        );
    }
}
