//! HTTPS certificates from files, read again when the files change.

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::Context;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::settings::Tls;

pub struct Certificates {
    files: Tls,
    current: Mutex<Loaded>,
}

struct Loaded {
    config: Arc<ServerConfig>,
    versions: [Version; 2],
}

/// Tells whether a file was replaced: its inode, size and time of change.
type Version = (u64, u64, i64, i64);

impl Certificates {
    pub fn load(files: Tls) -> anyhow::Result<Self> {
        // The versions come first: a change during the reading then shows as one afterwards.
        let versions = versions(&files)?;
        let config = read(&files)?;
        let current = Mutex::new(Loaded { config, versions });
        Ok(Self { files, current })
    }

    /// For the next connection. While the changed files don't work, such as half-way through a renewal, the last
    /// ones that did stay in use, and the next connection tries again.
    pub fn acceptor(&self) -> TlsAcceptor {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = self.refresh(&mut current) {
            tracing::warn!("the last working certificate stays in use: {error:#}");
        }
        Arc::clone(&current.config).into()
    }

    fn refresh(&self, current: &mut Loaded) -> anyhow::Result<()> {
        let versions = versions(&self.files)?;
        if versions != current.versions {
            let config = read(&self.files)?;
            *current = Loaded { config, versions };
            tracing::info!("the certificate changed and is in use");
        }
        Ok(())
    }
}

fn versions(files: &Tls) -> anyhow::Result<[Version; 2]> {
    let version = |file: &Path| {
        let metadata = file.metadata().with_context(|| cannot_read(file))?;
        let changed = (metadata.mtime(), metadata.mtime_nsec());
        anyhow::Ok((metadata.ino(), metadata.len(), changed.0, changed.1))
    };
    Ok([version(&files.certificate)?, version(&files.key)?])
}

fn read(Tls { certificate, key }: &Tls) -> anyhow::Result<Arc<ServerConfig>> {
    let chain: Vec<_> = CertificateDer::pem_file_iter(certificate)
        .and_then(Iterator::collect)
        .with_context(|| cannot_read(certificate))?;
    let private = PrivateKeyDer::from_pem_file(key).with_context(|| cannot_read(key))?;
    // The provider is named, since rustls can't choose one by itself once another dependency brings a second.
    let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, private)
        .with_context(|| {
            let (certificate, key) = (certificate.display(), key.display());
            format!("the certificate {certificate} doesn't work with the key {key}")
        })?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

fn cannot_read(file: &Path) -> String {
    format!("cannot read the certificate file {}", file.display())
}
