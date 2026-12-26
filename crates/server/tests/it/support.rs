use std::fs::File;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::Response;
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper_util::rt::TokioIo;
use media_browser_server::library::Library;
use media_browser_server::link::{MediaId, media_url};
use media_browser_server::settings::{Root, Settings};
use media_browser_server::tls::Certificates;
use media_browser_server::{AppState, router, serve};
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpSocket};
use url::Url;

use crate::shelf::quick;

pub const ROOT: &str = "Media";

/// A folder of media, removed at the end of the test.
pub struct Media(TempDir);

impl Media {
    pub fn new() -> Self {
        Self(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap())
    }

    pub fn path(&self, inside: &str) -> PathBuf {
        self.0.path().join(inside)
    }

    pub fn add(&self, inside: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(inside);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    /// Starts a server for the films now in the folder, which runs until the test ends.
    pub async fn serve(&self) -> Server {
        self.serve_with(None).await
    }

    pub async fn serve_with(&self, tls: Option<Certificates>) -> Server {
        let root = Root {
            name: ROOT.to_owned(),
            path: self.0.path().to_owned(),
        };
        let settings = settings(self.path(".data"), vec![root]);
        let library = Library::open(&settings, quick()).await.unwrap();
        library.rescan().await;
        serve_library(library, tls).await
    }
}

pub async fn serve_library(library: Library, tls: Option<Certificates>) -> Server {
    let files = Arc::new(library);
    serve_router(router(AppState { files }), tls).await
}

pub async fn serve_router(router: Router, tls: Option<Certificates>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve::serve(listener, tls, router, std::future::pending()));
    Server { address }
}

pub fn settings(data_dir: PathBuf, roots: Vec<Root>) -> Settings {
    Settings {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_url: "https://media.example".parse().unwrap(),
        data_dir,
        roots,
        tls: None,
        scan_interval_minutes: 60,
        tmdb_key: None,
        language: "en".to_owned(),
    }
}

pub struct Server {
    pub address: SocketAddr,
}

/// The part of a film's link a player sends to the server.
pub fn link_path(inside: &str) -> String {
    let inside = Path::new(inside);
    let name = inside.file_name().unwrap().to_str().unwrap();
    let public_url = Url::parse("https://media.example").unwrap();
    let link = media_url(&public_url, &MediaId::new(ROOT, inside), name);
    Url::parse(&link).unwrap().path().to_owned()
}

/// `/media/{id}/{name}` for a film, with `name` sent exactly as given.
pub fn path_named(film: &str, name: &str) -> String {
    format!("/media/{}/{name}", MediaId::new(ROOT, Path::new(film)))
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map_or("", |value| value.to_str().unwrap())
    }
}

impl Server {
    pub async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Reply {
        let mut connection = self.connect().await;
        collect(send(&mut connection, Method::GET, path, headers).await).await
    }

    pub async fn post(&self, path: &str) -> Reply {
        let mut connection = self.connect().await;
        collect(send(&mut connection, Method::POST, path, &[]).await).await
    }

    pub async fn delete(&self, path: &str) -> Reply {
        let mut connection = self.connect().await;
        collect(send(&mut connection, Method::DELETE, path, &[]).await).await
    }

    pub async fn connect(&self) -> SendRequest<Empty<Bytes>> {
        // A small receive buffer, so that a client that stops reading holds little.
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(256 * 1024).unwrap();
        handshake(socket.connect(self.address).await.unwrap()).await
    }
}

pub async fn handshake(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
) -> SendRequest<Empty<Bytes>> {
    let (connection, driver) = http1::handshake(TokioIo::new(stream)).await.unwrap();
    tokio::spawn(driver);
    connection
}

pub async fn send(
    connection: &mut SendRequest<Empty<Bytes>>,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
) -> Response<Incoming> {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "media.example");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    connection.ready().await.unwrap();
    let request = request.body(Empty::new()).unwrap();
    connection.send_request(request).await.unwrap()
}

pub async fn collect(response: Response<Incoming>) -> Reply {
    let (head, body) = response.into_parts();
    Reply {
        status: head.status,
        headers: head.headers,
        body: body.collect().await.unwrap().to_bytes().to_vec(),
    }
}

/// A named pipe: whoever opens it to read waits until someone opens it to write.
pub fn make_pipe(media: &Media, inside: &str) -> PathBuf {
    let path = media.path(inside);
    let made = Command::new("mkfifo").arg(&path).status().unwrap();
    assert!(made.success());
    path
}

/// Removes the pipe and lets go whoever waits for its other end, so that a test can end.
pub fn release_pipe(path: &Path) {
    let end = File::options().read(true).write(true).open(path).unwrap();
    std::fs::remove_file(path).unwrap();
    // A reader that wakes to find this end closed again would go on waiting.
    std::thread::sleep(Duration::from_millis(500));
    drop(end);
}

/// Bytes in which every 8-byte word is different, so that a misplaced part shows.
pub fn pattern(len: usize) -> Vec<u8> {
    (0..len as u64 / 8 + 1)
        .flat_map(|n| n.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_le_bytes())
        .take(len)
        .collect()
}
