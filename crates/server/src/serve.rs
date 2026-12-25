//! Accepts the players' connections.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::tls::Certificates;

/// How long open streams may go on after the server is told to stop.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// How long a client may take to set up TLS, which happens before any video is asked for.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(30);

/// Serves until `stop` completes. A connection is never ended for being idle, nor a stream for being paused: only TCP
/// ends them, once it finds the client gone.
pub async fn serve(
    listener: TcpListener,
    tls: Option<Certificates>,
    router: Router,
    stop: impl Future<Output = ()>,
) {
    let tls = tls.map(Arc::new);
    // Ends with this function, as everything in the set does.
    let mut renewal = JoinSet::new();
    if let Some(tls) = &tls {
        renewal.spawn(Arc::clone(tls).keep_current());
    }
    let (stopping, stopped) = watch::channel(());
    let mut connections = JoinSet::new();
    let mut stop = std::pin::pin!(stop);
    loop {
        let accepted = tokio::select! {
            () = &mut stop => break,
            accepted = listener.accept() => accepted,
            Some(_) = connections.join_next() => continue,
        };
        match accepted {
            Ok((stream, client)) => {
                let (tls, router, stopped) = (tls.clone(), router.clone(), stopped.clone());
                connections.spawn(connection(stream, client, tls, router, stopped));
            }
            Err(error) => {
                // Often too many open files, which lasts: without a pause this loop would spin.
                tracing::warn!("cannot accept a connection: {error}");
                sleep(Duration::from_millis(200)).await;
            }
        }
    }
    drop(listener);
    drop(stopping);
    let all_done = async { while connections.join_next().await.is_some() {} };
    if timeout(STOP_GRACE, all_done).await.is_err() {
        tracing::info!("stopped with streams still open");
    }
}

async fn connection(
    stream: TcpStream,
    client: SocketAddr,
    tls: Option<Arc<Certificates>>,
    router: Router,
    stopped: watch::Receiver<()>,
) {
    if let Err(error) = keep_alive(&stream) {
        tracing::debug!("{client}: cannot set up the connection: {error}");
    }
    let Some(tls) = tls else {
        return http(stream, client, router, stopped).await;
    };
    match timeout(HANDSHAKE_LIMIT, tls.acceptor().accept(stream)).await {
        Ok(Ok(stream)) => http(stream, client, router, stopped).await,
        Ok(Err(error)) => tracing::debug!("{client}: no TLS connection: {error}"),
        Err(_) => tracing::debug!("{client}: no TLS connection in time"),
    }
}

/// Lets TCP find out that the client of a silent connection has vanished without closing it. While a stream has data
/// waiting for its client, the system's own limits for unanswered data decide instead.
fn keep_alive(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let probes = TcpKeepalive::new()
        .with_time(Duration::from_secs(5 * 60))
        .with_interval(Duration::from_secs(60))
        .with_retries(10);
    SockRef::from(stream).set_tcp_keepalive(&probes)
}

async fn http(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    client: SocketAddr,
    router: Router,
    mut stopped: watch::Receiver<()>,
) {
    // Without a timer hyper has no timeouts of its own.
    let service = TowerToHyperService::new(router);
    let connection = http1::Builder::new().serve_connection(TokioIo::new(stream), service);
    let mut connection = std::pin::pin!(connection);
    let result = tokio::select! {
        result = &mut connection => result,
        _ = stopped.changed() => {
            connection.as_mut().graceful_shutdown();
            connection.await
        }
    };
    if let Err(error) = result {
        tracing::debug!("{client}: connection ended: {error}");
    }
}
