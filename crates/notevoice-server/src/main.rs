//! NoteVoice.ai gateway entrypoint.

use notevoice_core::config::Settings;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,notevoice_core=debug,notevoice_server=debug".into());
    let json = std::env::var("NOTEVOICE_LOG_FORMAT")
        .map(|value| value.trim().eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if json {
        // One JSON object per line for journald/Loki/CloudWatch pipelines.
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }

    notevoice_server::serve(Settings::from_env()).await
}
