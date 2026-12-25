//! From the command line to a running program, and its end.

use std::ffi::OsString;
use std::io::{IsTerminal, stderr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, bail};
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
        "start it with {program} --settings <file>, or name the file in the environment variable {VARIABLE}"
    );
    let shown = |argument: &OsString| Path::new(argument).display().to_string();
    let mut arguments = std::env::args_os().skip(1);
    let file = match arguments.next() {
        None => {
            return std::env::var_os(VARIABLE)
                .map(PathBuf::from)
                .with_context(|| format!("no settings file is named: {usage}"));
        }
        Some(flag) if flag == "--settings" => arguments.next(),
        Some(other) => bail!("unknown argument {}: {usage}", shown(&other)),
    };
    if let Some(more) = arguments.next() {
        bail!("unknown argument {}: {usage}", shown(&more));
    }
    file.map(PathBuf::from)
        .with_context(|| format!("no file follows --settings: {usage}"))
}

/// Logs why the program ends, if not because it was told to: in one line, as people read it in a container's log.
pub fn ended(result: anyhow::Result<()>) -> ExitCode {
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    tracing::error!("{}", format!("{error:#}").replace('\n', " "));
    ExitCode::FAILURE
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
