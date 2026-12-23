//! Tells when something in a root changes, where the system can. Network mounts mostly can't: the regular scans find
//! everything anyway, only later.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use notify::event::{AccessKind, AccessMode, ModifyKind};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::Notify;

use super::catalogue::FolderId;

pub struct Watch {
    /// The folder that is watched. A disk mounted over it, or mounted again, is another.
    pub folder: FolderId,
    /// Empty until it watches, and where it can't.
    _watcher: Arc<OnceLock<RecommendedWatcher>>,
}

impl Watch {
    /// Setting it up means going through all folders, which can take long on a slow disk. That happens beside the scan,
    /// which it must not hold up.
    pub fn new(root: &str, path: &Path, folder: FolderId, changed: &Arc<Notify>) -> Self {
        let watcher = Arc::new(OnceLock::new());
        let watch = Self {
            folder,
            _watcher: Arc::clone(&watcher),
        };
        let (root, path, changed) = (root.to_owned(), path.to_owned(), Arc::clone(changed));
        let started = std::thread::Builder::new().name("watch".to_owned()).spawn(move || {
            let news = Arc::clone(&changed);
            let made = notify::recommended_watcher(move |event: notify::Result<Event>| {
                // After an error events may be missing.
                if event.is_ok_and(|event| !is_news(&event)) {
                    return;
                }
                news.notify_one();
            });
            let watching = made.and_then(|mut watcher| {
                watcher.watch(&path, RecursiveMode::Recursive)?;
                Ok(watcher)
            });
            match watching {
                Ok(watching) => {
                    let _ = watcher.set(watching);
                    // The scan may have passed what changed until now.
                    changed.notify_one();
                }
                Err(error) => tracing::info!(
                    "the root {root:?} can't be watched, so changes wait for the next scan: {error}"
                ),
            }
        });
        if let Err(error) = started {
            tracing::warn!("a root can't be watched: {error}");
        }
        watch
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
