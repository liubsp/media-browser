//! The server's settings file.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use serde::Deserialize;
use url::Url;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub listen: SocketAddr,
    /// The address players reach this server by; every link starts with it.
    pub public_url: Url,
    pub data_dir: PathBuf,
    pub roots: Vec<Root>,
    /// May be `None` only while `listen` is a loopback address.
    pub tls: Option<Tls>,
    pub scan_interval_minutes: u32,
    pub tmdb_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Root {
    /// Part of every link inside this root.
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

impl Settings {
    pub fn load(file: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("cannot read the settings file {}", file.display()))?;
        let settings: Self = ron::from_str(&text)
            .with_context(|| format!("the settings file {} is not valid", file.display()))?;
        settings
            .check()
            .with_context(|| format!("the settings file {} is not valid", file.display()))?;
        Ok(settings)
    }

    fn check(&self) -> anyhow::Result<()> {
        let url = &self.public_url;
        ensure!(
            url.scheme() == "https",
            "public_url must start with https://, since films never cross a network unencrypted: {url}"
        );
        ensure!(
            url.query().is_none() && url.fragment().is_none(),
            "public_url must not contain ? or #: {url}"
        );

        // An IPv4-mapped address such as ::ffff:127.0.0.1 doesn't count as loopback here.
        ensure!(
            self.tls.is_some() || self.listen.ip().is_loopback(),
            "without a certificate, films would cross the network unencrypted from {}: set tls to a certificate and \
             its key, or listen on 127.0.0.1 or [::1] behind a reverse proxy on this machine that adds HTTPS",
            self.listen
        );

        let mut names = HashSet::new();
        for Root { name, path } in &self.roots {
            ensure!(!name.is_empty(), "the root {} has no name", path.display());
            // "a/b" + "c" and "a" + "b/c" would make the same link.
            ensure!(!name.contains('/'), "the root name {name:?} contains /");
            ensure!(names.insert(name), "two roots are named {name:?}");
        }
        Ok(())
    }
}
