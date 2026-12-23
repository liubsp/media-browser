//! Tells when something in a root changes, where the system can. Network mounts mostly can't: the regular scans find
//! everything anyway, only later.

use std::path::Path;
use std::sync::Arc;

use notify::event::{AccessKind, AccessMode, ModifyKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::Notify;

use super::scan::FolderId;

pub struct Watch {
    /// The folder that is watched. A disk mounted over it, or mounted again, is another.
    pub folder: FolderId,
    /// `None` where it can't be watched.
    _watcher: Option<RecommendedWatcher>,
}

impl Watch {
    /// Goes through all folders below, which takes a while on a slow disk.
    pub fn new(root: &str, path: &Path, folder: FolderId, changed: Arc<Notify>) -> Self {
        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            // After an error events may be missing.
            if event.is_ok_and(|event| !is_news(&event)) {
                return;
            }
            changed.notify_one();
        })
        .and_then(|mut watcher| {
            watcher.watch(path, RecursiveMode::Recursive)?;
            Ok(watcher)
        });
        if let Err(error) = &watcher {
            tracing::info!(
                "the root {root:?} can't be watched, so changes wait for the next scan: {error}"
            );
        }
        Self {
            folder,
            _watcher: watcher.ok(),
        }
    }
}

/// Whether files may have come, gone or been finished. A file being written says so again and again, which is no news:
/// it waits until it settles.
fn is_news(event: &Event) -> bool {
    match event.kind {
        EventKind::Access(kind) => kind == AccessKind::Close(AccessMode::Write),
        EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_)) => false,
        _ => true,
    }
}
