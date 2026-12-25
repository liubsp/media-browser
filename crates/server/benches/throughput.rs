//! How fast one stream is over loopback, plain and over HTTPS, beside the same file copied with bare `std::net`.
//! Fails below 2 Gbit/s: a film of 100 GiB in three hours needs 80 Mbit/s, and its peaks a few times that.
//!
//! Run it with `cargo bench -p media-browser-server`. It writes a file of 2 GiB under `target` and removes it.

use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use media_browser_server::library::{Library, Options};
use media_browser_server::link::MediaId;
use media_browser_server::settings::{Root, Settings, Tls};
use media_browser_server::tls::Certificates;
use media_browser_server::{AppState, router, serve};
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::CertificateDer;
use tokio_rustls::rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

const MIB: usize = 1024 * 1024;
const FILE_MIB: usize = 2048;
const ROUNDS: usize = 5;
const REQUIRED_GBIT_PER_SECOND: f64 = 2.0;

fn main() -> ExitCode {
    let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let film = folder.path().join("film.mkv");
    write_film(&film);

    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let files = Tls {
        certificate: folder.path().join("cert.pem"),
        key: folder.path().join("key.pem"),
    };
    std::fs::write(&files.certificate, made.cert.pem()).unwrap();
    std::fs::write(&files.key, made.signing_key.serialize_pem()).unwrap();

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let start = |tls| runtime.block_on(start_server(folder.path(), tls));
    let plain = start(None);
    let secure = start(Some(Certificates::load(files).unwrap()));
    let bare = start_bare_copy(&film);
    let client = tls_client(made.cert.der().clone());

    let connect = |address| TcpStream::connect(address).unwrap();
    // Interleaved, so that other load on the machine meets all three alike.
    let mut speeds = [const { Vec::new() }; 3];
    for _ in 0..ROUNDS {
        speeds[0].push(receive(connect(bare)));
        speeds[1].push(receive(request(connect(plain))));
        let session = ClientConnection::new(Arc::clone(&client), "localhost".try_into().unwrap());
        let stream = StreamOwned::new(session.unwrap(), connect(secure));
        speeds[2].push(receive(request(stream)));
    }

    println!("one stream of {FILE_MIB} MiB, {ROUNDS} rounds, Gbit/s: median (lowest to highest)");
    let mut fast_enough = true;
    for (name, mut speeds) in ["bare copy", "HTTP", "HTTPS"].into_iter().zip(speeds) {
        speeds.sort_by(f64::total_cmp);
        let median = speeds[ROUNDS / 2];
        let (lowest, highest) = (speeds[0], speeds[ROUNDS - 1]);
        println!("{name:>9}: {median:5.1} ({lowest:.1} to {highest:.1})");
        fast_enough &= median >= REQUIRED_GBIT_PER_SECOND;
    }
    if fast_enough {
        ExitCode::SUCCESS
    } else {
        println!("below the required {REQUIRED_GBIT_PER_SECOND} Gbit/s");
        ExitCode::FAILURE
    }
}

fn write_film(path: &Path) {
    let mut film = File::create(path).unwrap();
    let mut block: Vec<u8> = (0..MIB).map(|n| (n * 31 % 251) as u8).collect();
    for n in 0..FILE_MIB {
        block[..8].copy_from_slice(&n.to_le_bytes());
        film.write_all(&block).unwrap();
    }
}

async fn start_server(folder: &Path, tls: Option<Certificates>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let root = Root {
        name: "Films".to_owned(),
        path: folder.to_owned(),
    };
    let settings = Settings {
        listen: address,
        public_url: "https://media.example".parse().unwrap(),
        data_dir: folder.join(format!("data-{}", address.port())),
        roots: vec![root],
        tls: None,
        scan_interval_minutes: 60,
        tmdb_key: None,
        language: "en".to_owned(),
    };
    let options = Options {
        settle: Duration::ZERO,
        ..Options::default()
    };
    let library = Library::open(&settings, options).await.unwrap();
    library.rescan().await;
    let files = Arc::new(library);
    let router = router(AppState { files });
    tokio::spawn(serve::serve(listener, tls, router, std::future::pending()));
    address
}

fn start_bare_copy(film: &Path) -> SocketAddr {
    let film = film.to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, mut film) = (stream.unwrap(), File::open(&film).unwrap());
            let mut block = vec![0; MIB];
            for _ in 0..FILE_MIB {
                film.read_exact(&mut block).unwrap();
                stream.write_all(&block).unwrap();
            }
        }
    });
    address
}

fn tls_client(trusted: CertificateDer<'static>) -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(trusted).unwrap();
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// Asks for the film and reads the answer's head, up to the first byte of the film.
fn request<S: Read + Write>(mut stream: S) -> S {
    let id = MediaId::new("Films", Path::new("film.mkv"));
    let request = format!("GET /media/{id}/film.mkv HTTP/1.1\r\nhost: localhost\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 200 "));
    stream
}

/// Receives the whole film and returns the speed in Gbit/s.
fn receive(mut stream: impl Read) -> f64 {
    let mut block = vec![0; MIB];
    let started = Instant::now();
    let mut left = FILE_MIB * MIB;
    while left > 0 {
        let received = stream.read(&mut block).unwrap();
        assert_ne!(received, 0, "the stream ended early");
        left -= received;
    }
    (FILE_MIB * MIB * 8) as f64 / started.elapsed().as_secs_f64() / 1e9
}
