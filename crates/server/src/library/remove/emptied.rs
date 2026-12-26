//! Folders that wait for a file in them to be closed. On NFS a file that was deleted while somebody played it stays, as
//! `.nfs…`, until then. The folders are tried again every minute, also after a restart.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use toasty::Db;
use tokio::time::sleep;

use super::carry::remove_folders;
use crate::library::Inner;
use crate::link::MediaId;
use crate::settings::Settings;
use crate::store::{Table, Writer, open_or_renew};

#[derive(Clone, Debug, toasty::Model)]
#[table = "folders"]
struct FolderRow {
    /// Made of the other two.
    #[key]
    id: String,
    root: String,
    /// The path inside the root, in bytes since it needn't be UTF-8.
    inside: Vec<u8>,
}

struct Folders;

impl Table for Folders {
    const FILE: &str = "emptied.sqlite";
    const VERSION: i64 = 1;
    const LOSS: &str = "Until then a restart may leave a few empty folders behind";

    type Stored = Vec<FolderRow>;
    /// All there are.
    type Change = Vec<FolderRow>;

    fn models() -> toasty::schema::app::ModelSet {
        toasty::models!(FolderRow)
    }

    async fn load(db: &mut Db) -> toasty::Result<Self::Stored> {
        FolderRow::all().exec(db).await
    }

    async fn carry_out(
        db: &mut toasty::Transaction<'_>,
        folders: &Self::Change,
    ) -> toasty::Result<()> {
        FolderRow::all().delete().exec(db).await?;
        for row in folders {
            toasty::create!(FolderRow {
                id: row.id.clone(),
                root: row.root.clone(),
                inside: row.inside.clone(),
            })
            .exec(db)
            .await?;
        }
        Ok(())
    }
}

pub struct Emptied {
    /// The names of the roots.
    roots: Vec<String>,
    /// By root and path inside.
    folders: Mutex<BTreeSet<(usize, PathBuf)>>,
    writer: Writer<Vec<FolderRow>>,
}

impl Emptied {
    pub async fn open(settings: &Settings) -> anyhow::Result<Self> {
        let loss = "a few empty folders may stay";
        let (stored, writer) = open_or_renew::<Folders>(&settings.data_dir, loss).await?;
        let roots = settings.roots.iter().map(|root| root.name.clone());
        let roots: Vec<String> = roots.collect();
        let known = stored.iter().filter_map(|row| {
            let root = roots.iter().position(|name| *name == row.root)?;
            Some((root, PathBuf::from(OsStr::from_bytes(&row.inside))))
        });
        Ok(Self {
            folders: Mutex::new(known.collect()),
            roots,
            writer,
        })
    }

    fn lock(&self) -> MutexGuard<'_, BTreeSet<(usize, PathBuf)>> {
        self.folders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn of(&self, root: usize) -> Vec<PathBuf> {
        let folders = self.lock();
        let own = folders.iter().filter(|(of, _)| *of == root);
        own.map(|(_, inside)| inside.clone()).collect()
    }

    pub fn keep(&self, root: usize, waiting: Vec<PathBuf>) {
        self.change(root, &[], waiting);
    }

    fn change(&self, root: usize, tried: &[PathBuf], waiting: Vec<PathBuf>) {
        let mut folders = self.lock();
        let before = folders.clone();
        folders.retain(|(of, inside)| *of != root || !tried.contains(inside));
        folders.extend(waiting.into_iter().map(|inside| (root, inside)));
        if *folders == before {
            return;
        }
        let row = |(root, inside): &(usize, PathBuf)| FolderRow {
            id: MediaId::new(&self.roots[*root], inside).to_string(),
            root: self.roots[*root].clone(),
            inside: Path::as_os_str(inside).as_bytes().to_owned(),
        };
        self.writer.write(folders.iter().map(row).collect());
    }

    pub async fn close(&self) {
        self.writer.close().await;
    }
}

/// Tries the folders of one root again and again, for as long as nothing else is in them.
pub async fn keep_trying(inner: Arc<Inner>, root: usize, minute: Duration) {
    loop {
        sleep(minute).await;
        let folders = inner.emptied.of(root);
        if folders.is_empty() {
            continue;
        }
        let Some(place) = inner.read().place(root) else {
            continue;
        };
        let (path, tried) = (place.root.clone(), folders.clone());
        let work = move || remove_folders(&place, folders);
        let Ok(cleared) = inner.disks[root].run(path.clone(), work).await else {
            continue;
        };
        if !cleared.removed.is_empty() {
            let removed = cleared.removed.iter().map(|folder| path.join(folder));
            tracing::info!(
                "deleted the empty folders {:?}",
                removed.collect::<Vec<_>>()
            );
        }
        inner.emptied.change(root, &tried, cleared.waiting);
    }
}
