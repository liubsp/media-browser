//! The server's settings file.

use std::collections::HashSet;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::ensure;
use media_browser_program::settings;
pub use media_browser_program::tls::Tls;
use serde::Deserialize;
use url::Url;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(deserialize_with = "settings::listen")]
    pub listen: SocketAddr,
    /// The address players reach this server by; every link starts with it.
    #[serde(deserialize_with = "settings::web_address")]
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

impl Root {
    /// Whether the other one is the same folder or lies inside, as the paths are written: no disk is asked, since one that
    /// hangs would hold up the start.
    fn holds(&self, other: &Self) -> bool {
        let whole = |path: &Path| std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        whole(&other.path).starts_with(whole(&self.path))
    }
}

impl Settings {
    pub fn load(file: &Path) -> anyhow::Result<Self> {
        settings::read(file, Self::check)
    }

    fn check(&self) -> anyhow::Result<()> {
        let url = &self.public_url;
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
            ensure!(
                !name.is_empty(),
                "roots: the one with the path {} needs a name, such as \"Media\"",
                path.display()
            );
            // "a/b" + "c" and "a" + "b/c" would make the same link.
            ensure!(
                !name.contains('/'),
                "roots: the name {name:?} must not contain /"
            );
            ensure!(
                names.insert(name),
                "roots: two are named {name:?}, and each needs a name of its own"
            );
        }
        for (at, one) in self.roots.iter().enumerate() {
            for other in &self.roots[at + 1..] {
                ensure!(
                    !one.holds(other) && !other.holds(one),
                    "roots: {:?} at {} and {:?} at {} lie inside one another, so every video there would be listed \
                     twice. Name only the outer one, or folders beside each other",
                    one.name,
                    one.path.display(),
                    other.name,
                    other.path.display()
                );
            }
        }
        Ok(())
    }
}
