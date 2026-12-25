//! HTTPS certificates from files, read again when the files change.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

const LOOK_EVERY: Duration = Duration::from_secs(1);

/// After this long the log tells of a look that isn't done.
const SLOW: Duration = Duration::from_secs(30);

/// Where a certificate with its whole chain and its key are.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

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

    /// For the next connection. It never waits for the disk.
    pub fn acceptor(&self) -> TlsAcceptor {
        Arc::clone(&self.current().config).into()
    }

    /// Looks at the files again and again, and uses them once they changed. While they don't work, such as half-way
    /// through a renewal, the last ones that did stay in use.
    pub async fn keep_current(self: Arc<Self>) {
        let mut reported = None;
        loop {
            sleep(LOOK_EVERY).await;
            let certificates = Arc::clone(&self);
            let mut look = spawn_blocking(move || certificates.refresh());
            let looked = match timeout(SLOW, &mut look).await {
                Ok(looked) => looked,
                Err(_) => {
                    tracing::warn!(
                        "the disk with the certificate {} doesn't answer: the last working certificate stays in use",
                        self.files.certificate.display()
                    );
                    look.await
                }
            };
            let problem = match looked {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(format!("{error:#}")),
                Err(died) => Some(died.to_string()),
            };
            if let Some(problem) = &problem
                && reported.as_ref() != Some(problem)
            {
                tracing::warn!("the last working certificate stays in use: {problem}");
            }
            reported = problem;
        }
    }

    fn refresh(&self) -> anyhow::Result<()> {
        let versions = versions(&self.files)?;
        if versions != self.current().versions {
            let config = read(&self.files)?;
            *self.current() = Loaded { config, versions };
            tracing::info!("the certificate changed and is in use");
        }
        Ok(())
    }

    /// Never held while a file is read.
    fn current(&self) -> MutexGuard<'_, Loaded> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn versions(files: &Tls) -> anyhow::Result<[Version; 2]> {
    let version = |file: &Path| {
        let metadata = file
            .metadata()
            .with_context(|| cannot_read("certificate or key", file))?;
        let changed = (metadata.mtime(), metadata.mtime_nsec());
        anyhow::Ok((metadata.ino(), metadata.len(), changed.0, changed.1))
    };
    Ok([version(&files.certificate)?, version(&files.key)?])
}

fn read(Tls { certificate, key }: &Tls) -> anyhow::Result<Arc<ServerConfig>> {
    let chain: Vec<_> = CertificateDer::pem_file_iter(certificate)
        .and_then(Iterator::collect)
        .with_context(|| cannot_read("certificate", certificate))?;
    let private = PrivateKeyDer::from_pem_file(key).with_context(|| cannot_read("key", key))?;
    // The provider is named, since rustls can't choose one by itself once another dependency brings a second.
    let mut config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, private)
        .with_context(|| {
            let (certificate, key) = (certificate.display(), key.display());
            format!("tls: the certificate {certificate} doesn't work with the key {key}")
        })?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

fn cannot_read(kind: &str, file: &Path) -> String {
    format!(
        "tls: cannot read the {kind} file {}, which must be in PEM format",
        file.display()
    )
}
