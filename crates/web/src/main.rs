use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;
use media_browser_program::serve::serve;
use media_browser_program::start;
use media_browser_program::tls::Certificates;
use media_browser_web::announce::Announced;
use media_browser_web::app::{Web, service};
use media_browser_web::client::Client;
use media_browser_web::relay::Relay;
use media_browser_web::settings::Settings;
use tokio::net::TcpListener;
use tokio::time::sleep;

const TRY_AGAIN: Duration = Duration::from_secs(2);

#[tokio::main]
async fn main() -> ExitCode {
    start::log();
    start::ended(run().await)
}

async fn run() -> anyhow::Result<()> {
    let settings = Settings::load(&start::settings_file("media-browser-web")?)?;
    let relay = settings.relay_url().map(Relay::at);
    let tls = settings.tls.map(Certificates::load).transpose()?;
    let client = Client::new(&settings.server_url)?;
    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("listen: cannot listen on {}", settings.listen))?;
    let address = listener.local_addr()?;
    let stop = start::told_to_stop()?;
    tracing::info!("listening on {address}");

    let announced = settings
        .announce
        .map(|announce| Announced::new(&announce, address.port()))
        .transpose()?;
    let tried = client.clone();
    tokio::spawn(async move {
        if let Err(why) = tried.try_out().await {
            tracing::warn!(
                "the server doesn't answer as it should at {}: {why}",
                tried.address()
            );
            // It may have been started at the same time.
            while tried.try_out().await.is_err() {
                sleep(TRY_AGAIN).await;
            }
        }
        tracing::info!("the server answers at {}", tried.address());
    });
    serve(listener, tls, service(Web::new(client, relay)), stop).await;
    drop(announced);
    Ok(())
}
