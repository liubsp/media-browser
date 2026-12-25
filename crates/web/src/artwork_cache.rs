//! Keeps pictures in memory, so that pages far from the server don't fetch them from far away again for every device.

use bytes::Bytes;
use moka::sync::Cache;

use crate::client::{Client, Picture, Problem};

/// The pictures of some 1,000 titles in the size of a tile.
const MOST_BYTES: u64 = 100 << 20;

pub struct ArtworkCache(Cache<String, Bytes>);

impl ArtworkCache {
    pub fn new() -> Self {
        let weigh = |_: &String, jpeg: &Bytes| u32::try_from(jpeg.len()).unwrap_or(u32::MAX);
        let cache = Cache::builder().weigher(weigh).max_capacity(MOST_BYTES);
        Self(cache.build())
    }

    pub async fn get(
        &self,
        client: &Client,
        id: &str,
        shape: &str,
        query: &str,
    ) -> Result<Picture, Problem> {
        let key = format!("{id}/{shape}?{query}");
        if let Some(jpeg) = self.0.get(&key) {
            return Ok(Picture {
                jpeg,
                is_lasting: true,
            });
        }
        let picture = client.picture(id, shape, query).await?;
        if picture.is_lasting {
            self.0.insert(key, picture.jpeg.clone());
        }
        Ok(picture)
    }
}
