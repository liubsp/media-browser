//! Tells when something in a root changes, where the system can. It knows nothing of what other machines change on a
//! network disk: the regular scans find that.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind, RemoveKind};
use notify::{ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::Notify;

use super::catalogue::FolderId;
use super::walk::{Kind, is_left_out, kind};

pub struct Watch {
    /// The folder that is watched. A disk mounted over it, or mounted again, is another.
    pub folder: FolderId,
    /// Empty until it watches, and where it can't.
    _watcher: Arc<OnceLock<RecommendedWatcher>>,
}

/// What the library knows of a path.
pub struct About {
    /// Whether the root's rules leave it out.
    pub is_left_out: bool,
    pub holds_videos: bool,
}

impl Watch {
    /// Setting it up means going through all folders, which can take long on a slow disk. That happens beside the scan,
    /// which it must not hold up. `about` tells what the library knows of a path inside the root.
    pub fn new(
        root: &str,
        path: &Path,
        folder: FolderId,
        changed: &Arc<Notify>,
        about: impl Fn(&Path) -> About + Send + 'static,
    ) -> Self {
        let watcher = Arc::new(OnceLock::new());
        let watch = Self {
            folder,
            _watcher: Arc::clone(&watcher),
        };
        let (root, path, changed) = (root.to_owned(), path.to_owned(), Arc::clone(changed));
        let started = std::thread::Builder::new()
            .name("watch".to_owned())
            .spawn(move || {
                if is_nfs(&path) {
                    tracing::info!(
                        "the root {root:?} is on NFS, which doesn't tell of changes: they show at the next regular \
                         scan or when someone asks for one"
                    );
                    return;
                }
                match watch_folder(&root, &path, &changed, about) {
                    Ok(watching) => {
                        let _ = watcher.set(watching);
                        tracing::info!(
                            "the root {root:?} is watched: what this machine changes in it shows soon, and what \
                             other machines change on a network disk at the next regular scan"
                        );
                        // The scan may have passed what changed until now.
                        changed.notify_one();
                    }
                    Err(error) => tracing::warn!(
                        "the root {root:?} can't be watched, so changes in it show at the next regular scan or when \
                         someone asks for one: {}",
                        reason(&error)
                    ),
                }
            });
        if let Err(error) = started {
            tracing::warn!("a root can't be watched: {error}");
        }
        watch
    }
}

/// A watch would list every folder there once more, and may ask about every file in it.
#[cfg(target_os = "linux")]
fn is_nfs(path: &Path) -> bool {
    rustix::fs::statfs(path).is_ok_and(|disk| disk.f_type == rustix::fs::NFS_SUPER_MAGIC)
}

#[cfg(not(target_os = "linux"))]
fn is_nfs(_: &Path) -> bool {
    false
}

fn watch_folder(
    root: &str,
    path: &Path,
    changed: &Arc<Notify>,
    about: impl Fn(&Path) -> About + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    // As the system names it in what it tells.
    let path = path.canonicalize()?;
    let (inside, name, changed) = (path.clone(), root.to_owned(), Arc::clone(changed));
    let mut is_full = false;
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        match event {
            Ok(event) if !is_news(&inside, &event, &about) => return,
            Ok(_) => {}
            // Some news may be missing.
            Err(error) => {
                if matches!(error.kind, ErrorKind::MaxFilesWatch) && !is_full {
                    is_full = true;
                    tracing::warn!(
                        "new folders in the root {name:?} can't be watched, so changes in them show at the next \
                         regular scan or when someone asks for one: {}",
                        reason(&error)
                    );
                }
            }
        }
        changed.notify_one();
    })?;
    watcher.watch(&path, RecursiveMode::Recursive)?;
    Ok(watcher)
}

fn reason(error: &notify::Error) -> String {
    match error.kind {
        ErrorKind::MaxFilesWatch => "it has more folders than Linux lets programs watch. The limit is \
                                     fs.inotify.max_user_watches, which sysctl raises on the machine itself, not \
                                     in a container"
            .to_owned(),
        _ => error.to_string(),
    }
}

/// Whether videos or subtitles may have come, gone or been finished. A file being written says so again and again,
/// which is no news: it waits until it settles.
fn is_news(root: &Path, event: &Event, about: &dyn Fn(&Path) -> About) -> bool {
    /// What the system says the thing is.
    enum Said {
        File,
        Folder,
        Nothing,
    }
    let said = match event.kind {
        EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_)) => return false,
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => Said::File,
        EventKind::Access(_) => return false,
        EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => Said::File,
        EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => {
            Said::Folder
        }
        _ => Said::Nothing,
    };
    let matters = |path: &PathBuf| {
        let Ok(inside) = path.strip_prefix(root) else {
            return true;
        };
        let Some(name) = inside.file_name() else {
            // The root itself.
            return true;
        };
        if inside.iter().any(is_left_out) {
            return false;
        }
        let kind = kind(name);
        if kind == Kind::Other {
            return false;
        }
        let known = about(inside);
        if known.is_left_out {
            return false;
        }
        if matches!(kind, Kind::Video | Kind::Subtitle) {
            return true;
        }
        match said {
            Said::File => false,
            Said::Folder => true,
            Said::Nothing => match path.symlink_metadata() {
                Ok(there) => !there.is_file(),
                Err(_) => known.holds_videos,
            },
        }
    };
    event.need_rescan() || event.paths.is_empty() || event.paths.iter().any(matters)
}
