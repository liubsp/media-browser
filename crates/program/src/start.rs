//! From the command line to a running program, and its end.

use std::ffi::OsString;
use std::io::{IsTerminal, stderr};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::de::DeserializeOwned;
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::prelude::*;

/// Names the settings file where the command line doesn't.
const VARIABLE: &str = "MEDIA_BROWSER_SETTINGS";

pub fn log() {
    let log = tracing_subscriber::fmt::layer()
        .with_writer(stderr)
        .with_ansi(stderr().is_terminal());
    // Toasty tells of every step of opening its database.
    let levels = Targets::new()
        .with_default(LevelFilter::INFO)
        .with_target("toasty", LevelFilter::WARN);
    tracing_subscriber::registry()
        .with(log.with_filter(levels))
        .init();
}

/// The file after `--settings`, else the one the environment names.
pub fn settings_file(program: &str) -> anyhow::Result<PathBuf> {
    let usage = format!(
        "usage: {program} --settings <file>
Without --settings, the environment variable {VARIABLE} names the file."
    );
    let shown = |argument: &OsString| Path::new(argument).display().to_string();
    let mut arguments = std::env::args_os().skip(1);
    let file = match arguments.next() {
        None => std::env::var_os(VARIABLE),
        Some(flag) if flag == "--settings" => arguments.next(),
        Some(other) => bail!("unknown argument {}\n{usage}", shown(&other)),
    };
    if let Some(more) = arguments.next() {
        bail!("unknown argument {}\n{usage}", shown(&more));
    }
    file.map(PathBuf::from).context(usage)
}

/// Reads settings that also have to pass `check`.
pub fn read_settings<T: DeserializeOwned>(
    file: &Path,
    check: impl FnOnce(&T) -> anyhow::Result<()>,
) -> anyhow::Result<T> {
    let text = std::fs::read_to_string(file)
        .with_context(|| format!("cannot read the settings file {}", file.display()))?;
    let not_valid = || format!("the settings file {} is not valid", file.display());
    let settings: T = ron::from_str(&text).with_context(not_valid)?;
    check(&settings).with_context(not_valid)?;
    Ok(settings)
}

/// Completes when the system or somebody at the terminal wants the program to end.
pub fn told_to_stop() -> anyhow::Result<impl Future<Output = ()>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
        tracing::info!("stopping");
    })
}
