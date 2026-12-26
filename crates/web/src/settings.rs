//! The web program's settings file.

use std::net::SocketAddr;
use std::path::Path;

use anyhow::ensure;
use media_browser_program::settings;
use media_browser_program::tls::Tls;
use serde::Deserialize;
use url::{Host, Url};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(deserialize_with = "settings::listen")]
    pub listen: SocketAddr,
    /// Where this program reaches the server; no browser ever learns it.
    #[serde(deserialize_with = "settings::web_address")]
    pub server_url: Url,
    /// How the TV app finds these pages by itself; `None` leaves that to typing.
    pub announce: Option<Announce>,
    /// Whether the players fetch the videos through this program, at the announced address, and not from the server.
    pub relay: bool,
    /// `None` serves plain HTTP.
    pub tls: Option<Tls>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Announce {
    pub name: String,
    /// The address of the pages, as another device reaches them.
    #[serde(deserialize_with = "settings::web_address")]
    pub url: Url,
}

impl Settings {
    pub fn load(file: &Path) -> anyhow::Result<Self> {
        settings::read(file, Self::check)
    }

    /// Where the players fetch the videos from this program, if they do.
    pub fn relay_url(&self) -> Option<&Url> {
        let announce = self.announce.as_ref().filter(|_| self.relay)?;
        Some(&announce.url)
    }

    fn check(&self) -> anyhow::Result<()> {
        let Some(Announce { name, url }) = &self.announce else {
            ensure!(
                !self.relay,
                "relay: the players need an address to fetch the videos from: fill in `announce`"
            );
            return Ok(());
        };
        // One label of a DNS name.
        ensure!(
            (1..=63).contains(&name.len()),
            "announce.name must have 1 to 63 bytes, not {}: {name:?}",
            name.len()
        );
        let is_only_here = match url.host() {
            Some(Host::Domain(name)) => {
                let name = name.trim_end_matches('.');
                name == "localhost" || name.ends_with(".local")
            }
            Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
            Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
            None => true,
        };
        ensure!(
            !is_only_here,
            "announce.url must hold an address or a name that every device can find, not {url}"
        );
        ensure!(
            self.tls.is_none() || url.scheme() == "https",
            "announce.url must start with https:// while tls is set, not {url}"
        );
        Ok(())
    }
}
