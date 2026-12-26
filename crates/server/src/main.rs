use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow};
use media_browser_program::start;
use media_browser_server::api::Api;
use media_browser_server::library::{Library, Options};
use media_browser_server::metadata::{self, Metadata};
use media_browser_server::settings::Settings;
use media_browser_server::tls::Certificates;
use media_browser_server::{AppState, router, serve};
use tokio::net::TcpListener;

fn main() -> ExitCode {
    start::log();
    start::ended(from_settings())
}

fn from_settings() -> anyhow::Result<()> {
    let settings = Settings::load(&start::settings_file("media-browser-server")?)?;
    let runtime = tokio::runtime::Runtime::new()?;
    let result = runtime.block_on(run(settings));
    // A read that hangs on an unreachable mount can't be interrupted, and must not keep the program alive.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn run(settings: Settings) -> anyhow::Result<()> {
    if settings.public_url.scheme() == "http" {
        tracing::warn!("videos stream unencrypted, since public_url starts with http://");
    }
    let tls = settings.tls.clone().map(Certificates::load).transpose()?;
    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("listen: cannot listen on {}", settings.listen))?;

    let library = Library::open(&settings, Options::default()).await?;
    let metadata = Metadata::open(&settings, library.clone(), metadata::Options::default()).await?;
    let api = Api::new(
        library.clone(),
        metadata.clone(),
        settings.public_url.clone(),
    );
    let files = Arc::new(library.clone());
    let told = start::told_to_stop()?;
    let mut ended = Ok(());
    let stop = async {
        tokio::select! {
            () = told => {}
            () = library.links_lost() => {
                ended = Err(anyhow!("the links of the videos can't be kept any more: start the server again"));
            }
        }
    };

    tracing::info!("listening on {}", listener.local_addr()?);
    let router = router(AppState { files }).merge(api.router());
    serve::serve(listener, tls, router, stop).await;
    metadata.close().await;
    library.close().await;
    ended
}
