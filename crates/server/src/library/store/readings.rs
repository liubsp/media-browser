//! What ffprobe read of the videos, so that it doesn't read them again at every start.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use toasty::Db;

use super::{Table, Writer, is_unusable, open, remove};
use crate::library::catalogue::{Version, from_nanos, to_nanos};
use crate::library::identity::Record;
use crate::library::probe::Technical;
use crate::link::MediaId;

/// One version of a video that was read, or couldn't be.
#[derive(Clone, Debug, toasty::Model)]
#[table = "readings"]
pub struct Reading {
    /// The video's `MediaId`.
    #[key]
    pub id: String,
    pub size: i64,
    pub modified: i64,
    /// JSON; none for a file that couldn't be read yet. Where this version can't be read, it is of an earlier one.
    pub technical: Option<String>,
    pub is_read: bool,
    /// Since when reading it fails, or tells no duration.
    pub failing: Option<i64>,
}

impl Reading {
    /// `None` for a video that wasn't tried yet.
    pub fn new(record: &Record) -> Option<Self> {
        let technical = record.technical.as_deref().map(serde_json::to_string);
        let was_tried = record.probed || record.failing.is_some();
        was_tried.then(|| Self {
            id: record.id.to_string(),
            size: record.version.size as i64,
            modified: record.version.modified,
            technical: technical.and_then(Result::ok),
            is_read: record.probed,
            failing: record.failing.map(to_nanos),
        })
    }
}

/// Everything that was read, by video.
#[derive(Default)]
pub struct Readings(HashMap<String, Reading>);

impl Readings {
    /// Adds what is known of the video's present version. Data that can't be understood is read from the video again.
    pub fn complete(&self, record: &mut Record) {
        let Some(reading) = self.0.get(&record.id.to_string()) else {
            return;
        };
        let version = Version {
            size: reading.size as u64,
            modified: reading.modified,
        };
        let technical = reading.technical.as_deref();
        let technical = technical.map(serde_json::from_str::<Technical>).transpose();
        if let Ok(technical) = technical {
            record.technical = technical.map(Arc::new);
            let is_same = version == record.version;
            record.probed = reading.is_read && is_same;
            let failing = reading.failing.map(from_nanos);
            record.failing = failing.map(|since| if is_same { since } else { SystemTime::now() });
        }
    }
}

#[derive(Default)]
pub struct Change {
    pub remove: Vec<MediaId>,
    pub put: Vec<Reading>,
}

struct Videos;

impl Table for Videos {
    const FILE: &str = "readings.sqlite";
    const VERSION: i64 = 3;
    const LOSS: &str = "Until then a restart has to read some videos again";

    type Stored = Readings;
    type Change = Change;

    fn models() -> toasty::schema::app::ModelSet {
        toasty::models!(Reading)
    }

    async fn load(db: &mut Db) -> toasty::Result<Readings> {
        let rows = Reading::all().exec(db).await?;
        let by_id = rows.into_iter().map(|row| (row.id.clone(), row));
        Ok(Readings(by_id.collect()))
    }

    async fn carry_out(db: &mut toasty::Transaction<'_>, change: &Change) -> toasty::Result<()> {
        for id in &change.remove {
            Reading::delete_by_id(db, id.to_string()).await?;
        }
        for row in &change.put {
            Reading::upsert_by_id(&row.id)
                .size(row.size)
                .modified(row.modified)
                .technical(row.technical.clone())
                .is_read(row.is_read)
                .failing(row.failing)
                .exec(db)
                .await?;
        }
        Ok(())
    }
}

/// A file that can't be used is thrown away.
pub async fn open_readings(data_dir: &Path) -> anyhow::Result<(Readings, Writer<Change>)> {
    match open::<Videos>(data_dir).await {
        Err(error) if is_unusable(&error) => {
            let file = data_dir.join(Videos::FILE);
            tracing::warn!(
                "all videos are read again, since {} can't be used: {error:#}",
                file.display()
            );
            remove(&file)?;
            open::<Videos>(data_dir).await
        }
        opened => opened,
    }
}
