//! Settings files. Every error names the setting, what is wrong with it and what is expected, in one line.

use std::net::SocketAddr;
use std::path::Path;

use anyhow::{Context, anyhow};
use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer};
use url::Url;

/// Reads settings that also have to pass `check`.
pub fn read<T: DeserializeOwned>(
    file: &Path,
    check: impl FnOnce(&T) -> anyhow::Result<()>,
) -> anyhow::Result<T> {
    let text = std::fs::read_to_string(file)
        .with_context(|| format!("cannot read the settings file {}", file.display()))?;
    let settings = parse(&text).and_then(|settings| check(&settings).map(|()| settings));
    settings.with_context(|| format!("the settings file {} is not valid", file.display()))
}

fn parse<T: DeserializeOwned>(text: &str) -> anyhow::Result<T> {
    let mut reader = ron::Deserializer::from_str(text)?;
    let settings = serde_path_to_error::deserialize(&mut reader).map_err(|error| {
        let setting = error.path().to_string();
        let error = reader.span_error(error.into_inner());
        let (line, what) = (error.span.start.line, error.code);
        match &*setting {
            "." => anyhow!("line {line}: {what}"),
            setting => anyhow!("line {line}: {setting}: {what}"),
        }
    })?;
    reader.end().map_err(|error| reader.span_error(error))?;
    Ok(settings)
}

/// For an address and port to listen on.
pub fn listen<'de, D: Deserializer<'de>>(reader: D) -> Result<SocketAddr, D::Error> {
    let text = String::deserialize(reader)?;
    text.parse().map_err(|_| {
        D::Error::custom(format!(
            "{text:?} is not an IP address with a port, such as \"0.0.0.0:8080\""
        ))
    })
}

/// For the address of a web server.
pub fn web_address<'de, D: Deserializer<'de>>(reader: D) -> Result<Url, D::Error> {
    let text = String::deserialize(reader)?;
    let is_plain = |url: &Url| {
        matches!(url.scheme(), "https" | "http")
            && url.query().is_none()
            && url.fragment().is_none()
    };
    text.parse().ok().filter(is_plain).ok_or_else(|| {
        D::Error::custom(format!(
            "{text:?} is not an address that starts with http:// or https:// and has no ? or #, such as \
             \"http://192.168.1.10:8080\""
        ))
    })
}
