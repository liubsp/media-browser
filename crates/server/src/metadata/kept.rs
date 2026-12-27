//! What the lookup found and its jobs, as they are kept from one start to the next: JSON under a key, each by itself, so
//! that one that can't be understood costs no other.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toasty::Db;

use media_browser_metadata::EntryId;

use super::plan::Purpose;
use super::seen::Subject;
use crate::store::{Table, Writer, open_or_renew};

/// What a row holds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Key {
    /// A `Find`.
    Find(Subject),
    /// An `Entry`.
    Entry(EntryId),
    /// A `Job`.
    Job(Purpose),
    /// The language everything was fetched in.
    Language,
}

#[derive(Clone, Debug, toasty::Model)]
#[table = "kept"]
struct Row {
    #[key]
    key: String,
    content: String,
}

#[derive(Default)]
pub struct Change {
    /// With what each holds from now on, or nothing.
    rows: Vec<(String, Option<String>)>,
}

impl Change {
    pub fn put(&mut self, key: &Key, content: &impl Serialize) {
        match (serde_json::to_string(key), serde_json::to_string(content)) {
            (Ok(key), Ok(content)) => self.rows.push((key, Some(content))),
            (Err(error), _) | (_, Err(error)) => {
                tracing::error!("{key:?} can't be kept: {error}");
            }
        }
    }

    pub fn remove(&mut self, key: &Key) {
        let key = serde_json::to_string(key);
        self.rows.extend(key.ok().map(|key| (key, None)));
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// What a row holds, if it can be understood.
pub fn read<T: DeserializeOwned>(content: &str) -> Option<T> {
    serde_json::from_str(content).ok()
}

struct Found;

impl Table for Found {
    const FILE: &str = "metadata.sqlite";
    const VERSION: i64 = 3;
    const LOSS: &str = "Until then a restart has to fetch some descriptions again";

    type Stored = Vec<(String, String)>;
    type Change = Change;

    fn models() -> toasty::ModelSet {
        toasty::models!(Row)
    }

    async fn load(db: &mut Db) -> toasty::Result<Self::Stored> {
        let rows = Row::all().exec(db).await?;
        Ok(rows.into_iter().map(|row| (row.key, row.content)).collect())
    }

    async fn carry_out(db: &mut toasty::Transaction<'_>, change: &Change) -> toasty::Result<()> {
        for (key, content) in &change.rows {
            match content {
                Some(content) => {
                    let row = Row::upsert_by_key(key).content(content.clone());
                    row.exec(db).await?;
                }
                None => {
                    Row::delete_by_key(db, key.clone()).await?;
                }
            }
        }
        Ok(())
    }
}

/// A file that can't be used is thrown away. Keys that can't be understood are left out.
pub async fn open(data_dir: &Path) -> anyhow::Result<(Vec<(Key, String)>, Writer<Change>)> {
    let loss = "all descriptions are fetched again";
    let (rows, writer) = open_or_renew::<Found>(data_dir, loss).await?;
    let rows = rows.into_iter();
    let known = rows.filter_map(|(key, content)| Some((read(&key)?, content)));
    Ok((known.collect(), writer))
}
