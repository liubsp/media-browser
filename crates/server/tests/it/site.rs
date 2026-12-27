//! The whole server as the pages meet it, over videos that only tell their length.

use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_api::{Folder, FolderVideo, Home, Item, Tile};
use media_browser_server::api::Api;
use media_browser_server::library::{Library, Options};
use media_browser_server::settings::Secret;
use media_browser_server::{AppState, artwork, metadata, router};
use serde::de::DeserializeOwned;
use tokio::time::{sleep, timeout};

use crate::probing::stand_in;
use crate::shelf::{Shelf, quick};
use crate::support::{Server, serve_router};
use crate::tmdb::Tmdb;

pub const KEY: &str = "0123456789abcdef0123456789abcdef";

/// The first words of a file are the length ffprobe tells, in seconds, and the pictures a second. Without them, it can't
/// be read.
const LENGTH: &str = r#"for last; do :; done
read -r seconds rate rest < "${last#file:}"
case "$seconds" in
[0-9]*) echo "{\"streams\": [{\"codec_type\": \"video\", \"avg_frame_rate\": \"$rate/1\"}],
    \"format\": {\"duration\": \"$seconds\"}}" ;;
*) echo "not a video" >&2; exit 1 ;;
esac"#;

impl Shelf {
    /// A video of that length.
    pub fn video(&self, path: &str, minutes: u64) {
        self.video_at(path, minutes, 24);
    }

    /// With so many pictures a second.
    pub fn video_at(&self, path: &str, minutes: u64, rate: u32) {
        self.write(path, format!("{} {rate} {path}\n", minutes * 60));
    }

    /// Only what its videos tell of themselves is read, and what can't be read is soon tried again.
    pub fn lengths(&self) -> Options {
        Options {
            ffprobe: stand_in(self, LENGTH),
            minute: Duration::from_millis(100),
            ..quick()
        }
    }
}

pub struct Site {
    pub server: Server,
    pub library: Library,
    pub metadata: metadata::Metadata,
}

impl Site {
    /// Without a key.
    pub async fn plain(shelf: &Shelf) -> Self {
        Self::open(shelf, shelf.lengths(), no_pictures()).await
    }

    pub async fn with_tmdb(shelf: &mut Shelf, tmdb: &Tmdb) -> Self {
        shelf.settings.tmdb_key = Some(Secret(KEY.to_owned()));
        let options = metadata::Options {
            tmdb: tmdb.address(),
            ..no_pictures()
        };
        Self::open(shelf, shelf.lengths(), options).await
    }

    pub async fn open(shelf: &Shelf, options: Options, metadata: metadata::Options) -> Self {
        let library = shelf.open_with(options).await;
        let opened = metadata::Metadata::open(&shelf.settings, library.clone(), metadata);
        let metadata = opened.await.unwrap();
        let public_url = shelf.settings.public_url.clone();
        let api = Api::new(library.clone(), metadata.clone(), public_url);
        let files = std::sync::Arc::new(library.clone());
        let router = router(AppState { files }).merge(api.router());
        Self {
            server: serve_router(router, None).await,
            library,
            metadata,
        }
    }

    /// Ends it as the program does.
    pub async fn close(self) {
        self.metadata.close().await;
        self.library.close().await;
    }

    pub async fn json<T: DeserializeOwned>(&self, path: &str) -> T {
        let reply = self.server.get(path, &[]).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        serde_json::from_slice(&reply.body).unwrap()
    }

    /// Asks as a page would that is opened again and again, until the answer is as wanted.
    pub async fn until<T: DeserializeOwned>(&self, path: &str, holds: impl Fn(&T) -> bool) -> T {
        let asked = timeout(Duration::from_secs(30), async {
            loop {
                let reply = self.server.get(path, &[]).await;
                if let Ok(answer) = serde_json::from_slice(&reply.body)
                    && holds(&answer)
                {
                    return answer;
                }
                sleep(Duration::from_millis(20)).await;
            }
        });
        match asked.await {
            Ok(answer) => answer,
            Err(_) => {
                let last = self.server.get(path, &[]).await;
                panic!("{path} stays {}", String::from_utf8_lossy(&last.body));
            }
        }
    }

    pub async fn titles(&self, path: &str) -> Vec<String> {
        titles(&self.json::<Vec<Tile>>(path).await)
    }

    /// A list by title, in whatever order it comes.
    pub async fn tiles(&self, path: &str) -> Vec<Tile> {
        by_title(self.json(path).await)
    }

    /// Waits until a list, by title, is as wanted.
    pub async fn tiles_until(&self, path: &str, holds: impl Fn(&Vec<Tile>) -> bool) -> Vec<Tile> {
        by_title(
            self.until(path, |tiles: &Vec<Tile>| holds(&by_title(tiles.clone())))
                .await,
        )
    }

    /// Waits for a list of just these titles.
    pub async fn shows(&self, path: &str, wanted: &[&str]) -> Vec<Tile> {
        self.tiles_until(path, |tiles| titles(tiles) == wanted)
            .await
    }

    /// The file at this path, which begins with the root.
    pub async fn file(&self, path: &str) -> Option<FolderVideo> {
        let (folder, name) = path.rsplit_once('/').unwrap();
        let folder = folder.replace(' ', "%20");
        let reply = self
            .server
            .get(&format!("/api/folders?path={folder}"), &[])
            .await;
        let folder: Folder = serde_json::from_slice(&reply.body).ok()?;
        folder.videos.into_iter().find(|video| video.name == name)
    }

    pub async fn item(&self, path: &str) -> Item {
        let file = self
            .file(path)
            .await
            .unwrap_or_else(|| panic!("{path} isn't there"));
        self.json(&format!("/api/items/{}", file.id)).await
    }

    pub async fn url(&self, path: &str) -> String {
        match self.item(path).await {
            Item::Film(film) => film.file.url,
            Item::Episode(episode) => episode.file.url,
            Item::Video(video) => video.file.url,
        }
    }

    pub async fn home(&self) -> Home {
        self.json("/api/home").await
    }
}

/// Without those of episodes that have none.
fn by_title(mut tiles: Vec<Tile>) -> Vec<Tile> {
    tiles.sort_by_key(|tile| tile.title.as_deref().map(str::to_lowercase));
    tiles
}

pub fn titles(tiles: &[Tile]) -> Vec<String> {
    tiles.iter().filter_map(|tile| tile.title.clone()).collect()
}

pub fn no_pictures() -> metadata::Options {
    metadata::Options {
        // Nobody may be asked.
        tmdb: "http://tmdb.invalid/3".to_owned(),
        artwork: artwork::Options {
            ffmpeg: PathBuf::from("none/ffmpeg"),
            ..artwork::Options::default()
        },
        ..metadata::Options::default()
    }
}
