//! Tells the TV app on the home network where the pages are (mDNS).

use std::time::Duration;

use anyhow::Context;
use mdns_sd::{ServiceDaemon, ServiceInfo};

use crate::settings::Announce;

const SERVICE: &str = "_media-browser._tcp.local.";

/// Announces until it is dropped.
pub struct Announced(ServiceDaemon);

impl Announced {
    /// `port` is where this program listens. The app goes by the `url` alone.
    pub fn new(announce: &Announce, port: u16) -> anyhow::Result<Self> {
        let daemon = ServiceDaemon::new().context("cannot announce the pages (mDNS)")?;
        Self::by(daemon, announce, port)
    }

    pub fn by(
        daemon: ServiceDaemon,
        Announce { name, url }: &Announce,
        port: u16,
    ) -> anyhow::Result<Self> {
        let host = format!("media-browser-{port}.local.");
        let service =
            ServiceInfo::new(SERVICE, name, &host, "", port, &[("url", url.as_str())][..])
                .context("the announced name and url don't fit into an announcement")?
                .enable_addr_auto();
        daemon.register(service)?;
        Ok(Self(daemon))
    }
}

impl Drop for Announced {
    fn drop(&mut self) {
        // It takes the announcement back first; devices would otherwise show it for up to two minutes.
        if let Ok(done) = self.0.shutdown() {
            _ = done.recv_timeout(Duration::from_millis(500));
        }
    }
}
