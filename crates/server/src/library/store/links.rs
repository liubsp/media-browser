//! What makes links last: which video has which ids, where it lies and how it is recognised.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::bail;
use toasty::Db;

use crate::library::catalogue::{Node, Version, from_nanos, to_nanos};
use crate::library::identity::Record;
use crate::link::MediaId;
use crate::store::{Table, Writer, is_unusable, open};

#[derive(Clone, Debug, toasty::Model)]
#[table = "videos"]
pub struct VideoRow {
    /// The `MediaId` in the link it is shown with. An id whose video was deleted has a row without a root.
    #[key]
    pub id: String,
    /// The name in that link.
    pub link_name: String,
    /// Its other links, a JSON list of ids and names.
    pub other_links: String,
    pub root: String,
    /// The path inside the root, in bytes since it needn't be UTF-8.
    pub inside: Vec<u8>,
    pub size: i64,
    pub modified: i64,
    pub device: Option<i64>,
    pub inode: Option<i64>,
    pub added: i64,
    pub listed: i64,
    pub appeared: i64,
    /// The inode of the folder it was seen in, if that wasn't the root's own.
    pub stray: Option<i64>,
    /// Since when the file is gone.
    pub gone: Option<i64>,
}

impl VideoRow {
    pub fn new(record: &Record, gone: Option<SystemTime>) -> Self {
        let others = record.other_links.iter();
        let others: Vec<_> = others.map(|(id, name)| (id.to_string(), name)).collect();
        Self {
            id: record.id.to_string(),
            link_name: record.link_name.clone(),
            other_links: serde_json::to_string(&others).unwrap_or_default(),
            root: record.root.to_string(),
            inside: record.inside.as_os_str().as_bytes().to_owned(),
            size: record.version.size as i64,
            modified: record.version.modified,
            device: record.node.map(|(device, _)| device as i64),
            inode: record.node.map(|(_, inode)| inode as i64),
            added: to_nanos(record.added),
            listed: to_nanos(record.listed),
            appeared: to_nanos(record.appeared),
            stray: record.stray.map(|inode| inode as i64),
            gone: gone.map(to_nanos),
        }
    }

    /// A link that leads nowhere for good. No root has an empty name.
    pub fn ended(id: MediaId) -> Self {
        Self {
            id: id.to_string(),
            link_name: String::new(),
            other_links: "[]".to_owned(),
            root: String::new(),
            inside: Vec::new(),
            size: 0,
            modified: 0,
            device: None,
            inode: None,
            added: 0,
            listed: 0,
            appeared: 0,
            stray: None,
            gone: Some(to_nanos(SystemTime::now())),
        }
    }

    pub fn has_ended(&self) -> bool {
        self.root.is_empty()
    }

    pub fn record(&self) -> anyhow::Result<Record> {
        let id = |id: &str| match id.parse::<MediaId>() {
            Ok(id) => Ok(id),
            Err(_) => bail!("{id:?} is no video's id"),
        };
        let others: Vec<(String, String)> = serde_json::from_str(&self.other_links)?;
        let others = others
            .into_iter()
            .map(|(other, name)| Ok((id(&other)?, name)));
        let node = self.device.zip(self.inode);
        Ok(Record {
            id: id(&self.id)?,
            link_name: self.link_name.clone(),
            other_links: others.collect::<anyhow::Result<_>>()?,
            root: self.root.as_str().into(),
            inside: PathBuf::from(OsStr::from_bytes(&self.inside)),
            version: Version {
                size: self.size as u64,
                modified: self.modified,
            },
            node: node.map(|(device, inode)| -> Node { (device as u64, inode as u64) }),
            added: from_nanos(self.added),
            listed: from_nanos(self.listed),
            appeared: from_nanos(self.appeared),
            stray: self.stray.map(|inode| inode as u64),
            technical: None,
            probed: false,
            failing: None,
        })
    }
}

/// A root that was scanned once, so that what appears in it from then on is new.
#[derive(Clone, Debug, toasty::Model)]
#[table = "roots"]
pub struct RootRow {
    #[key]
    pub name: String,
    /// Where it was then. Another path is another folder.
    pub path: String,
    /// The folder it was then: what a disk that isn't mounted leaves is another.
    pub device: i64,
    pub inode: i64,
    /// Its `.mediaignore` as it was read last, which counts until it can be read again.
    pub rules: Vec<u8>,
}

/// The address the links began with at the last start.
#[derive(Clone, Debug, toasty::Model)]
#[table = "public_url"]
pub struct PublicUrlRow {
    #[key]
    pub url: String,
}

#[derive(Default)]
pub struct Stored {
    pub videos: Vec<VideoRow>,
    pub roots: Vec<RootRow>,
    pub public_url: Option<String>,
}

/// What is written as a whole or not at all. The removals come first.
#[derive(Default)]
pub struct Change {
    pub remove: Vec<MediaId>,
    pub put: Vec<VideoRow>,
    pub root: Option<RootRow>,
    pub public_url: Option<String>,
}

struct Links;

impl Table for Links {
    const FILE: &str = "links.sqlite";
    const VERSION: i64 = 2;
    const LOSS: &str = "Until then a restart may give renamed videos new links";

    type Stored = Stored;
    type Change = Change;

    fn models() -> toasty::schema::app::ModelSet {
        toasty::models!(VideoRow, RootRow, PublicUrlRow)
    }

    async fn load(db: &mut Db) -> toasty::Result<Stored> {
        let urls = PublicUrlRow::all().exec(db).await?;
        Ok(Stored {
            public_url: urls.into_iter().next().map(|row| row.url),
            videos: VideoRow::all().exec(db).await?,
            roots: RootRow::all().exec(db).await?,
        })
    }

    async fn carry_out(db: &mut toasty::Transaction<'_>, change: &Change) -> toasty::Result<()> {
        for id in &change.remove {
            VideoRow::delete_by_id(db, id.to_string()).await?;
        }
        for row in &change.put {
            VideoRow::upsert_by_id(&row.id)
                .link_name(&row.link_name)
                .other_links(&row.other_links)
                .root(&row.root)
                .inside(row.inside.clone())
                .size(row.size)
                .modified(row.modified)
                .device(row.device)
                .inode(row.inode)
                .added(row.added)
                .listed(row.listed)
                .appeared(row.appeared)
                .stray(row.stray)
                .gone(row.gone)
                .exec(db)
                .await?;
        }
        if let Some(root) = &change.root {
            RootRow::upsert_by_name(&root.name)
                .path(&root.path)
                .device(root.device)
                .inode(root.inode)
                .rules(root.rules.clone())
                .exec(db)
                .await?;
        }
        if let Some(url) = &change.public_url {
            PublicUrlRow::all().delete().exec(db).await?;
            toasty::create!(PublicUrlRow { url: url.clone() })
                .exec(db)
                .await?;
        }
        Ok(())
    }
}

/// Never begins anew in place of a file that holds anything: that would give every renamed video another link.
pub async fn open_links(data_dir: &Path) -> anyhow::Result<(Stored, Writer<Change>)> {
    let file = data_dir.join(Links::FILE);
    let was_emptied = file.metadata().is_ok_and(|file| file.len() == 0);
    let opened = open::<Links>(data_dir).await;
    if was_emptied && opened.is_ok() {
        tracing::warn!(
            "{} was empty, as a crash of the machine may leave it, and is begun anew: players lose the places in all \
             videos that were ever renamed or moved. A backup of the file brings them back, if it is put in its place \
             while the server is stopped",
            file.display()
        );
    }
    opened.map_err(|error| {
        if !is_unusable(&error) {
            return error;
        }
        error.context(format!(
            "cannot use {}, which holds the permanent links of all videos. Start the version of this server that \
             wrote it, or put a backup of the file in its place. If the file is moved away, the server begins a new \
             one, and players lose the places in all videos that were ever renamed or moved",
            file.display()
        ))
    })
}
