//! What the server remembers about its files from one start to the next, in an SQLite file. The catalogue in memory
//! answers every question. Losing the file means reading all films again, and new links for those that were renamed.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use toasty::Db;
use toasty_driver_sqlite::{JournalMode, Sqlite, Synchronous};
use tokio::sync::{mpsc, oneshot};

use super::catalogue::{Version, from_nanos, to_nanos};
use super::identity::Record;
use crate::link::MediaId;

/// Goes up with every change of the tables. A file with another version is set aside and a new one begun.
const VERSION: i64 = 1;

const FILE: &str = "library.sqlite";

#[derive(Clone, Debug, toasty::Model)]
#[table = "files"]
pub struct FileRow {
    /// The `MediaId`.
    #[key]
    pub id: String,
    /// The name in its link, which with the id is never changed.
    pub link_name: String,
    pub root: String,
    /// The path inside the root, in bytes since it needn't be UTF-8.
    pub inside: Vec<u8>,
    pub size: i64,
    pub modified: i64,
    pub added: i64,
    pub probed: bool,
    /// JSON; none for a file ffprobe can't read.
    pub technical: Option<String>,
    /// Since when the file is gone.
    pub gone: Option<i64>,
}

impl FileRow {
    pub fn new(record: &Record, gone: Option<SystemTime>) -> Self {
        let technical = record.technical.as_deref().map(serde_json::to_string);
        Self {
            id: record.id.to_string(),
            link_name: record.link_name.clone(),
            root: record.root.to_string(),
            inside: record.inside.as_os_str().as_bytes().to_owned(),
            size: record.version.size as i64,
            modified: record.version.modified,
            added: to_nanos(record.added),
            probed: record.probed,
            technical: technical.and_then(Result::ok),
            gone: gone.map(to_nanos),
        }
    }

    /// `None` if its id is none.
    pub fn record(&self) -> Option<Record> {
        let technical = self
            .technical
            .as_deref()
            .map(serde_json::from_str)
            .transpose();
        Some(Record {
            id: self.id.parse().ok()?,
            root: self.root.as_str().into(),
            inside: PathBuf::from(OsStr::from_bytes(&self.inside)),
            link_name: self.link_name.clone(),
            version: Version {
                size: self.size as u64,
                modified: self.modified,
            },
            added: from_nanos(self.added),
            // Data that can't be read here is read from the film again.
            probed: self.probed && technical.is_ok(),
            technical: technical.ok().flatten().map(Arc::new),
        })
    }
}

/// A root that was scanned once, so that what appears in it from then on is new.
#[derive(Clone, Debug, toasty::Model)]
#[table = "roots"]
pub struct RootRow {
    #[key]
    pub name: String,
    /// The folder it was then: what a disk that isn't mounted leaves is another.
    pub device: i64,
    pub inode: i64,
}

/// The address the links began with at the last start.
#[derive(Clone, Debug, toasty::Model)]
#[table = "public_url"]
pub struct PublicUrlRow {
    #[key]
    pub url: String,
}

pub enum Write {
    Put(Vec<FileRow>),
    Remove(Vec<MediaId>),
    Scanned(RootRow),
    PublicUrl(String),
    /// Ends the store once everything before it is written.
    Close(oneshot::Sender<()>),
}

#[derive(Default)]
pub struct Stored {
    pub files: Vec<FileRow>,
    pub roots: Vec<RootRow>,
    pub public_url: Option<String>,
}

/// Opens the store and returns what it holds. Writes are carried out in order on a thread of their own, so that a slow
/// disk holds up neither streams nor scans.
pub async fn open(data_dir: &Path) -> anyhow::Result<(Stored, mpsc::UnboundedSender<Write>)> {
    let data_dir = data_dir.to_owned();
    let (writes, queue) = mpsc::unbounded_channel();
    let (opened, result) = oneshot::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("library-store".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                match open_or_begin(&data_dir).await {
                    Ok((db, stored)) => {
                        let _ = opened.send(Ok(stored));
                        keep_writing(db, queue).await;
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                    }
                }
            });
        })?;
    Ok((result.await??, writes))
}

async fn open_or_begin(data_dir: &Path) -> anyhow::Result<(Db, Stored)> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("cannot create the data folder {}", data_dir.display()))?;
    let file = data_dir.join(FILE);
    if file.exists() {
        match load(&file).await {
            Ok(loaded) => return Ok(loaded),
            Err(error) if is_unusable(&error) => {
                let aside = set_aside(&file)?;
                tracing::warn!(
                    "{} can't be used ({error:#}); it is now {} and a new one begins",
                    file.display(),
                    aside.display()
                );
            }
            Err(error) => return Err(error),
        }
    }
    let db = begin(&file)
        .await
        .with_context(|| format!("cannot create {}", file.display()))?;
    Ok((db, Stored::default()))
}

#[derive(Debug)]
struct OtherVersion(i64);

impl std::fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "it has version {}, not {VERSION}", self.0)
    }
}

impl std::error::Error for OtherVersion {}

/// Whether the file itself is at fault. A full disk, a missing permission or a lock is not: those would only come back
/// with a new file.
fn is_unusable(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    error.is::<OtherVersion>()
        || text.contains("file is not a database")
        || text.contains("disk image is malformed")
}

async fn load(file: &Path) -> anyhow::Result<(Db, Stored)> {
    let cannot = || format!("cannot read {}", file.display());
    let mut db = connect(file).await.with_context(cannot)?;
    let version = version(&mut db).await.with_context(cannot)?;
    if version != VERSION {
        bail!(OtherVersion(version));
    }
    let urls = PublicUrlRow::all()
        .exec(&mut db)
        .await
        .with_context(cannot)?;
    let stored = Stored {
        public_url: urls.into_iter().next().map(|row| row.url),
        files: FileRow::all().exec(&mut db).await.with_context(cannot)?,
        roots: RootRow::all().exec(&mut db).await.with_context(cannot)?,
    };
    Ok((db, stored))
}

async fn begin(file: &Path) -> anyhow::Result<Db> {
    let mut db = connect(file).await?;
    db.push_schema().await?;
    // Last: a file whose making was cut short has version 0, which is refused.
    toasty::sql::statement(format!("PRAGMA user_version = {VERSION}"))
        .exec(&mut db)
        .await?;
    Ok(db)
}

async fn connect(file: &Path) -> toasty::Result<Db> {
    let sqlite = Sqlite::open(file)
        .journal_mode(JournalMode::Wal)
        .synchronous(Synchronous::Normal);
    Db::builder()
        .models(toasty::models!(FileRow, RootRow, PublicUrlRow))
        .max_pool_size(1)
        .build(sqlite)
        .await
}

async fn version(db: &mut Db) -> anyhow::Result<i64> {
    let rows = toasty::sql::query("PRAGMA user_version").exec(db).await?;
    let first = rows.first().and_then(|row| row.as_record()?.fields.first());
    first
        .and_then(|value| value.to_i64())
        .context("it tells no version")
}

fn set_aside(file: &Path) -> anyhow::Result<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let with = |suffix: &str| {
        let mut path = file.as_os_str().to_owned();
        path.push(suffix);
        PathBuf::from(path)
    };
    let aside = format!(".old-{now}");
    // SQLite's own files belong to it: beside a new database they would be taken for its own.
    for suffix in ["-wal", "-shm", ""] {
        let from = with(suffix);
        if from.exists() {
            std::fs::rename(&from, with(&format!("{aside}{suffix}")))
                .with_context(|| format!("cannot rename {}", from.display()))?;
        }
    }
    Ok(with(&aside))
}

async fn keep_writing(mut db: Db, mut queue: mpsc::UnboundedReceiver<Write>) {
    let mut failing = false;
    let mut writes = Vec::new();
    while queue.recv_many(&mut writes, 256).await > 0 {
        let result = carry_out(&mut db, &writes).await;
        if let Err(error) = &result
            && !failing
        {
            tracing::error!(
                "cannot write to {FILE}, so the next start has to read some files again: {error}"
            );
        }
        failing = result.is_err();
        let close = writes.drain(..).find_map(|write| match write {
            Write::Close(closed) => Some(closed),
            _ => None,
        });
        if let Some(closed) = close {
            drop(db);
            let _ = closed.send(());
            return;
        }
    }
}

async fn carry_out(db: &mut Db, writes: &[Write]) -> toasty::Result<()> {
    let mut transaction = db.transaction().await?;
    for write in writes {
        match write {
            Write::Put(rows) => {
                for row in rows {
                    FileRow::upsert_by_id(&row.id)
                        .link_name(&row.link_name)
                        .root(&row.root)
                        .inside(row.inside.clone())
                        .size(row.size)
                        .modified(row.modified)
                        .added(row.added)
                        .probed(row.probed)
                        .technical(row.technical.clone())
                        .gone(row.gone)
                        .exec(&mut transaction)
                        .await?;
                }
            }
            Write::Remove(ids) => {
                for id in ids {
                    FileRow::delete_by_id(&mut transaction, id.to_string()).await?;
                }
            }
            Write::Scanned(root) => {
                RootRow::upsert_by_name(&root.name)
                    .device(root.device)
                    .inode(root.inode)
                    .exec(&mut transaction)
                    .await?;
            }
            Write::PublicUrl(url) => {
                PublicUrlRow::all().delete().exec(&mut transaction).await?;
                toasty::create!(PublicUrlRow { url: url.clone() })
                    .exec(&mut transaction)
                    .await?;
            }
            Write::Close(_) => {}
        }
    }
    transaction.commit().await
}
