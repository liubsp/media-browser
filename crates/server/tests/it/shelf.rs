//! Folders of films on several disks, and the library that scans them.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use media_browser_server::library::{Item, Library, Options};
use media_browser_server::settings::{Root, Settings};
use tempfile::TempDir;
use tokio::time::timeout;

use crate::support;

pub struct Shelf {
    folder: TempDir,
    pub settings: Settings,
}

impl Shelf {
    /// Every root is a folder of that name.
    pub fn new(roots: &[&str]) -> Self {
        let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let root = |name: &&str| {
            let path = folder.path().join(name);
            std::fs::create_dir(&path).unwrap();
            Root {
                name: name.to_string(),
                path,
            }
        };
        let roots = roots.iter().map(root).collect();
        let settings = support::settings(folder.path().join("data"), roots);
        Self { folder, settings }
    }

    /// `path` begins with the root.
    pub fn path(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    /// Writes a file of its own size and time.
    pub fn add(&self, path: &str) {
        self.write(path, path);
    }

    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // At once, so that a scan never meets half of it.
        let unfinished = path.with_file_name(".unfinished");
        std::fs::write(&unfinished, content).unwrap();
        std::fs::rename(unfinished, path).unwrap();
    }

    pub fn set_modified(&self, path: &str, time: SystemTime) {
        let file = File::options().write(true).open(self.path(path));
        file.unwrap().set_modified(time).unwrap();
    }

    pub fn rename(&self, from: &str, to: &str) {
        let to = self.path(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(self.path(from), to).unwrap();
    }

    pub fn remove(&self, path: &str) {
        std::fs::remove_file(self.path(path)).unwrap();
    }

    pub fn remove_folder(&self, path: &str) {
        std::fs::remove_dir_all(self.path(path)).unwrap();
    }

    /// Opens the library and waits for a scan.
    pub async fn open(&self) -> Library {
        self.open_with(quick()).await
    }

    pub async fn open_with(&self, options: Options) -> Library {
        let library = Library::open(&self.settings, options).await.unwrap();
        library.rescan().await;
        library
    }

    pub fn forget_database(&self) {
        std::fs::remove_dir_all(&self.settings.data_dir).unwrap();
    }

    /// The whole link of the file that now lies at `path`.
    pub fn link(&self, library: &Library, path: &str) -> String {
        let item = at(library, path).unwrap_or_else(|| panic!("{path} isn't listed"));
        item.url(&self.settings.public_url)
    }
}

/// Files count as complete at once, and none is read: starting a program for every video of every test slows the whole
/// machine down, since macOS checks each one it starts.
pub fn quick() -> Options {
    Options {
        settle: Duration::ZERO,
        ffprobe: "none/ffprobe".into(),
        ..Options::default()
    }
}

pub fn at(library: &Library, path: &str) -> Option<Arc<Item>> {
    let path = Path::new(path);
    let folder = library.folder(path.parent()?.to_str()?)?;
    let name = path.file_name()?.to_str()?;
    folder.files.into_iter().find(|item| item.file_name == name)
}

/// Waits for the library to say that something changed, until `holds`.
pub async fn until(library: &Library, holds: impl Fn(&Library) -> bool) {
    let mut events = library.events();
    let waited = timeout(Duration::from_secs(30), async {
        while !holds(library) {
            // One that fell behind has only to look again.
            let _ = events.recv().await;
        }
    });
    waited.await.expect("it never came");
}
