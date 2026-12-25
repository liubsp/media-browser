use std::io::{IsTerminal, stderr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use media_browser_server::api::Api;
use media_browser_server::library::{Library, Options};
use media_browser_server::metadata::{self, Metadata};
use media_browser_server::settings::Settings;
use media_browser_server::tls::Certificates;
use media_browser_server::{AppState, router, serve};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

const USAGE: &str = "usage: media-browser-server --settings <file>
Without --settings, the environment variable MEDIA_BROWSER_SETTINGS names the file.";

fn main() -> anyhow::Result<()> {
    let log = tracing_subscriber::fmt::layer()
        .with_writer(stderr)
        .with_ansi(stderr().is_terminal());
    // Toasty tells of every step of opening its database.
    let levels = Targets::new()
        .with_default(LevelFilter::INFO)
        .with_target("toasty", LevelFilter::WARN);
    tracing_subscriber::registry()
        .with(log.with_filter(levels))
        .init();
    let settings = Settings::load(&settings_file()?)?;
    let runtime = tokio::runtime::Runtime::new()?;
    let result = runtime.block_on(run(settings));
    // A read that hangs on an unreachable mount can't be interrupted, and must not keep the program alive.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

fn settings_file() -> anyhow::Result<PathBuf> {
    let mut arguments = std::env::args_os().skip(1);
    let file = match arguments.next() {
        None => std::env::var_os("MEDIA_BROWSER_SETTINGS"),
        Some(flag) if flag == "--settings" => arguments.next(),
        Some(other) => bail!("unknown argument {}\n{USAGE}", Path::new(&other).display()),
    };
    if let Some(more) = arguments.next() {
        bail!("unknown argument {}\n{USAGE}", Path::new(&more).display());
    }
    file.map(PathBuf::from).context(USAGE)
}

async fn run(settings: Settings) -> anyhow::Result<()> {
    if settings.public_url.scheme() == "http" {
        tracing::warn!("videos stream unencrypted, since public_url starts with http://");
    }
    let tls = settings.tls.clone().map(Certificates::load).transpose()?;
    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("cannot listen on {}", settings.listen))?;

    let library = Library::open(&settings, Options::default()).await?;
    let metadata = Metadata::open(&settings, library.clone(), metadata::Options::default()).await?;
    let api = Api::new(
        library.clone(),
        metadata.clone(),
        settings.public_url.clone(),
    );
    let files = Arc::new(library.clone());
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let stop = async {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        tracing::info!("stopping");
    };

    tracing::info!("listening on {}", listener.local_addr()?);
    let router = router(AppState { files }).merge(api.router());
    serve::serve(listener, tls, router, stop).await;
    metadata.close().await;
    library.close().await;
    Ok(())
}
