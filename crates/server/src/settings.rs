//! The server's settings file.

use std::collections::HashSet;
use std::fmt;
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
    /// `None` serves plain HTTP, for a reverse proxy that adds HTTPS.
    pub tls: Option<Tls>,
    pub scan_interval_minutes: u32,
    pub tmdb_key: Option<Secret>,
    /// Of titles and descriptions, such as `en` or `pt-BR`.
    #[serde(default = "english")]
    pub language: String,
}

fn english() -> String {
    "en".to_owned()
}

/// A text that nothing prints.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(kept secret)")
    }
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
            matches!(url.scheme(), "https" | "http"),
            "public_url must start with https:// or http://, not {url}"
        );
        ensure!(
            url.query().is_none() && url.fragment().is_none(),
            "public_url must not contain ? or #: {url}"
        );

        ensure!(
            self.tls.is_none() || url.path() == "/",
            "public_url must have no path while tls is set: {url} works only behind a proxy that takes the path off"
        );

        ensure!(
            self.tls.is_none() || url.scheme() == "https",
            "public_url must start with https:// while tls is set, not {url}: the server then speaks nothing else"
        );

        let (language, country) = self
            .language
            .split_once('-')
            .unwrap_or((&self.language, "AA"));
        ensure!(
            language.len() == 2
                && language.bytes().all(|b| b.is_ascii_lowercase())
                && country.len() == 2
                && country.bytes().all(|b| b.is_ascii_uppercase()),
            "language must be a code such as \"en\" or \"pt-BR\", not {:?}",
            self.language
        );

        ensure!(
            self.scan_interval_minutes > 0,
            "scan_interval_minutes must be at least 1"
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
