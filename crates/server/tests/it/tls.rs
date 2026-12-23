use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::Method;
use media_browser_server::settings::Tls;
use media_browser_server::tls::Certificates;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::CertificateDer;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use crate::support::{Films, Server, collect, handshake, link_path, send};

const FILM: &str = "Alien.mkv";

pub struct Certificate {
    der: CertificateDer<'static>,
    pub pem: String,
    pub key: String,
}

impl Certificate {
    pub fn new() -> Self {
        let made = rcgen::generate_simple_self_signed(["media.example".to_owned()]).unwrap();
        Self {
            der: made.cert.der().clone(),
            pem: made.cert.pem(),
            key: made.signing_key.serialize_pem(),
        }
    }

    /// Connects as a client that trusts this certificate alone.
    pub async fn connect(&self, server: &Server) -> io::Result<TlsStream<TcpStream>> {
        let mut roots = RootCertStore::empty();
        roots.add(self.der.clone()).unwrap();
        let mut config =
            ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();
        // As a client that would rather speak HTTP/2.
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let stream = TcpStream::connect(server.address).await?;
        let name = "media.example".try_into().unwrap();
        TlsConnector::from(Arc::new(config))
            .connect(name, stream)
            .await
    }
}

/// A folder with a film, and with the certificate files.
struct Setup {
    films: Films,
    files: Tls,
}

impl Setup {
    fn new(certificate: &Certificate) -> Self {
        let films = Films::new();
        films.add(FILM, "the film");
        let path = |name| -> PathBuf { films.path(name) };
        let files = Tls {
            certificate: path("cert.pem"),
            key: path("key.pem"),
        };
        let setup = Self { films, files };
        setup.install_certificate(certificate);
        setup.install_key(certificate);
        setup
    }

    fn install_certificate(&self, certificate: &Certificate) {
        std::fs::write(&self.files.certificate, &certificate.pem).unwrap();
    }

    fn install_key(&self, certificate: &Certificate) {
        std::fs::write(&self.files.key, &certificate.key).unwrap();
    }

    async fn serve(&self) -> Server {
        let certificates = Certificates::load(self.files.clone()).unwrap();
        self.films.serve_with(Some(certificates)).await
    }
}

#[tokio::test]
async fn a_film_plays_over_https() {
    let certificate = Certificate::new();
    let server = Setup::new(&certificate);
    let server = server.serve().await;
    let stream = certificate.connect(&server).await.unwrap();
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    let mut connection = handshake(stream).await;
    let response = send(&mut connection, Method::GET, &link_path(FILM), &[]).await;
    assert_eq!(collect(response).await.body, b"the film");
}

#[tokio::test]
async fn a_renewed_certificate_is_used_without_a_restart() {
    let (a, b) = (Certificate::new(), Certificate::new());
    let setup = Setup::new(&a);
    let server = setup.serve().await;
    a.connect(&server).await.unwrap();
    assert!(b.connect(&server).await.is_err());

    // Half-way through a renewal, certificate and key don't match: the old pair serves on.
    setup.install_certificate(&b);
    a.connect(&server).await.unwrap();

    setup.install_key(&b);
    b.connect(&server).await.unwrap();
    assert!(a.connect(&server).await.is_err());

    std::fs::remove_file(&setup.files.certificate).unwrap();
    b.connect(&server).await.unwrap();
}

#[tokio::test]
async fn a_client_that_says_nothing_holds_up_no_other() {
    let certificate = Certificate::new();
    let setup = Setup::new(&certificate);
    let server = setup.serve().await;
    let _silent = TcpStream::connect(server.address).await.unwrap();
    let connected = timeout(Duration::from_secs(5), certificate.connect(&server)).await;
    assert!(connected.is_ok_and(|connected| connected.is_ok()));
}

#[test]
fn missing_or_mismatched_files_are_errors_that_name_them() {
    let (a, b) = (Certificate::new(), Certificate::new());
    let setup = Setup::new(&a);
    let error = || match Certificates::load(setup.files.clone()) {
        Ok(_) => "none".to_owned(),
        Err(error) => format!("{error:#}"),
    };
    setup.install_key(&b);
    assert!(error().contains("cert.pem"), "{}", error());
    std::fs::remove_file(&setup.files.key).unwrap();
    assert!(error().contains("key.pem"), "{}", error());
    setup.install_key(&a);
    std::fs::write(&setup.files.certificate, "").unwrap();
    assert!(error().contains("cert.pem"), "{}", error());
}
