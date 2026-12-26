//! What the server remembers from one start to the next, in SQLite files. What is in memory answers every question.
//!
//! `links.sqlite` holds what makes links last: it can't be made again, so the server refuses to start without
//! understanding it. `readings.sqlite` holds what ffprobe could read again and `metadata.sqlite` what could be fetched
//! again, and both are begun anew whenever they don't fit. So is `emptied.sqlite`, which holds the folders that are to be
//! removed once a player lets go of the last file in them.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use toasty::Db;
use toasty_driver_sqlite::{JournalMode, Sqlite, Synchronous};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout_at};

/// After a write that failed, the next try waits this long, and twice as long after each further one.
const FIRST_RETRY: Duration = Duration::from_millis(250);
const LAST_RETRY: Duration = Duration::from_secs(60);

/// One of the files.
pub trait Table: Send + 'static {
    const FILE: &str;
    /// Goes up with every change of the tables. There are no readers for older ones.
    const VERSION: i64;
    /// What losing the file would mean.
    const LOSS: &str;

    type Stored: Default + Send;
    type Change: Send;

    fn models() -> toasty::ModelSet;

    fn load(db: &mut Db) -> impl Future<Output = toasty::Result<Self::Stored>>;

    fn carry_out(
        transaction: &mut toasty::Transaction<'_>,
        change: &Self::Change,
    ) -> impl Future<Output = toasty::Result<()>>;
}

enum Write<C> {
    Change(C),
    /// Ends the store once everything before it is written.
    Close(oneshot::Sender<()>),
    Retry,
}

/// Takes changes, which a thread of its own carries out in order, so that a slow disk holds up neither streams nor scans.
pub struct Writer<C>(mpsc::UnboundedSender<Write<C>>);

impl<C> Writer<C> {
    /// After `close` nothing is written any more.
    pub fn write(&self, change: C) {
        let _ = self.0.send(Write::Change(change));
    }

    /// Completes when nothing can be written any more, since the thread died, or once it was closed.
    pub async fn died(&self) {
        self.0.closed().await;
    }

    /// Returns once everything is written or can't be.
    pub async fn close(&self) {
        let (closed, done) = oneshot::channel();
        let _ = self.0.send(Write::Close(closed));
        let _ = done.await;
    }
}

/// Opens one of the files and returns what it holds.
pub async fn open<T: Table>(data_dir: &Path) -> anyhow::Result<(T::Stored, Writer<T::Change>)> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("cannot create the data folder {}", data_dir.display()))?;
    let file = data_dir.join(T::FILE);
    let (writes, queue) = mpsc::unbounded_channel();
    let (opened, result) = oneshot::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name(T::FILE.to_owned())
        .spawn(move || {
            let work = async {
                match open_or_begin::<T>(&file).await {
                    Ok((db, stored)) => {
                        let _ = opened.send(Ok(stored));
                        keep_writing::<T>(db, queue).await;
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                    }
                }
            };
            // Nothing of it is used after a panic.
            if catch_unwind(AssertUnwindSafe(|| runtime.block_on(work))).is_err() {
                tracing::error!(
                    "nothing is written to {} any more until the next start: the thread for it died",
                    T::FILE
                );
            }
        })?;
    Ok((result.await??, Writer(writes)))
}

async fn open_or_begin<T: Table>(file: &Path) -> anyhow::Result<(Db, T::Stored)> {
    if file.exists() {
        let cannot = || format!("cannot read {}", file.display());
        let mut db = connect::<T>(file).await.with_context(cannot)?;
        match version(&mut db).await.with_context(cannot)? {
            version if version == T::VERSION => {
                let stored = T::load(&mut db).await.with_context(cannot)?;
                return Ok((db, stored));
            }
            // Its making was cut short, so nothing was ever written to it.
            0 => {
                drop(db);
                remove(file)?;
            }
            other => bail!(OtherVersion {
                other,
                wanted: T::VERSION
            }),
        }
    }
    let begun: toasty::Result<Db> = async {
        let mut db = connect::<T>(file).await?;
        db.push_schema().await?;
        // Last, as the sign that the file is complete.
        toasty::sql::statement(format!("PRAGMA user_version = {}", T::VERSION))
            .exec(&mut db)
            .await?;
        Ok(db)
    }
    .await;
    let db = begun.with_context(|| format!("cannot create {}", file.display()))?;
    Ok((db, T::Stored::default()))
}

/// Opens a file whose content can be had again. One that can't be used is thrown away, and `loss` says in the log what
/// comes of that.
pub async fn open_or_renew<T: Table>(
    data_dir: &Path,
    loss: &str,
) -> anyhow::Result<(T::Stored, Writer<T::Change>)> {
    match open::<T>(data_dir).await {
        Err(error) if is_unusable(&error) => {
            let file = data_dir.join(T::FILE);
            tracing::warn!("{loss}, since {} can't be used: {error:#}", file.display());
            remove(&file)?;
            open::<T>(data_dir).await
        }
        opened => opened,
    }
}

#[derive(Debug)]
struct OtherVersion {
    other: i64,
    wanted: i64,
}

impl std::fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "it has version {}, not {}", self.other, self.wanted)
    }
}

impl std::error::Error for OtherVersion {}

/// Whether the file itself is at fault. A full disk, a missing permission or a lock is not: those would only come back
/// with a new file.
pub fn is_unusable(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    error.is::<OtherVersion>()
        || text.contains("file is not a database")
        || text.contains("disk image is malformed")
}

async fn connect<T: Table>(file: &Path) -> toasty::Result<Db> {
    // No change waits in a file beside it, so a copy of the file alone is a whole backup.
    let sqlite = Sqlite::open(file)
        .journal_mode(JournalMode::Delete)
        .synchronous(Synchronous::Full);
    Db::builder()
        .models(T::models())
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

/// SQLite's own files go with it: beside a new database they would be taken for its own.
fn remove(file: &Path) -> anyhow::Result<()> {
    for suffix in ["-journal", ""] {
        let mut path = file.as_os_str().to_owned();
        path.push(suffix);
        let path = PathBuf::from(path);
        if path.exists() {
            std::fs::remove_file(&path)
                .with_context(|| format!("cannot remove {}", path.display()))?;
        }
    }
    Ok(())
}

/// Changes that can't be written now are kept and tried again, in the order they were made.
async fn keep_writing<T: Table>(mut db: Db, mut queue: mpsc::UnboundedReceiver<Write<T::Change>>) {
    let mut changes = Vec::new();
    // Set while writing fails: when to try again, and how long to wait after that.
    let mut retry: Option<(Instant, Duration)> = None;
    loop {
        let mut next = match retry {
            None => queue.recv().await,
            Some((at, _)) => match timeout_at(at, queue.recv()).await {
                Ok(next) => next,
                Err(_) => Some(Write::Retry),
            },
        };
        let mut close = None;
        let is_over = next.is_none();
        while let Some(write) = next {
            match write {
                Write::Change(change) => changes.push(change),
                Write::Close(closed) => close = Some(closed),
                Write::Retry => {}
            }
            next = queue.try_recv().ok();
        }
        let is_last = is_over || close.is_some();
        if !is_last && retry.is_some_and(|(at, _)| Instant::now() < at) {
            continue;
        }

        match carry_out::<T>(&mut db, &changes).await {
            Ok(()) => {
                changes.clear();
                if retry.take().is_some() {
                    tracing::info!("{} can be written again, and nothing is missing", T::FILE);
                }
            }
            Err(error) => {
                let wait = retry.map_or(FIRST_RETRY, |(_, wait)| wait);
                if retry.is_none() || is_last {
                    let next = if is_last {
                        ""
                    } else {
                        "; this is tried again until it works"
                    };
                    tracing::error!("cannot write to {}: {error}{next}. {}", T::FILE, T::LOSS);
                }
                retry = Some((Instant::now() + wait, LAST_RETRY.min(2 * wait)));
            }
        }
        if is_last {
            drop(db);
            if let Some(closed) = close {
                let _ = closed.send(());
            }
            return;
        }
    }
}

async fn carry_out<T: Table>(db: &mut Db, changes: &[T::Change]) -> toasty::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut transaction = db.transaction().await?;
    for change in changes {
        T::carry_out(&mut transaction, change).await?;
    }
    transaction.commit().await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    #[derive(Clone, Debug, toasty::Model)]
    struct Row {
        #[key]
        id: String,
    }

    struct Fragile;

    impl Table for Fragile {
        const FILE: &str = "fragile.sqlite";
        const VERSION: i64 = 1;
        const LOSS: &str = "";

        type Stored = ();
        type Change = &'static str;

        fn models() -> toasty::ModelSet {
            toasty::models!(Row)
        }

        async fn load(_: &mut Db) -> toasty::Result<()> {
            Ok(())
        }

        async fn carry_out(
            _: &mut toasty::Transaction<'_>,
            change: &Self::Change,
        ) -> toasty::Result<()> {
            assert_ne!(*change, "deadly", "a test lets the thread die");
            Ok(())
        }
    }

    /// Nothing from outside lets the thread die, so this is tested in here.
    #[tokio::test]
    async fn a_writer_tells_when_its_thread_died() {
        let folder = tempfile::tempdir().unwrap();
        let ((), writer) = open::<Fragile>(folder.path()).await.unwrap();
        writer.write("harmless");
        let soon = Duration::from_millis(300);
        assert!(timeout(soon, writer.died()).await.is_err());
        writer.write("deadly");
        let limit = Duration::from_secs(5);
        timeout(limit, writer.died()).await.expect("it is told");
        // Nor does it hold up the end of the server.
        timeout(limit, writer.close()).await.expect("it ends");
    }
}
