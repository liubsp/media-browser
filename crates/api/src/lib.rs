//! The JSON the server answers with and the web program reads.
//!
//! | Request | Answer |
//! |---|---|
//! | `GET /api/home` | [`Home`] |
//! | `GET /api/films` | films and videos of unknown kind, the newest first, `Vec<Tile>` |
//! | `GET /api/series` | the newest first, `Vec<Tile>` |
//! | `GET /api/series/{id}` | [`Series`], or 404 |
//! | `GET /api/items/{id}` | [`Item`], or 404 |
//! | `GET /api/folders?path=` | [`Folder`], or 404; without a path the root folders |
//! | `GET /api/search?q=` | [`Found`] |
//! | `GET /api/tiles?ids=` | `Vec<Tile>` for at most [`MOST_TILES`] ids between commas, in their order, without those that are gone |
//! | `GET /api/art/{id}/{poster or wide}?w=&v=` | a JPEG at least as wide as asked, as far as there is one, see [`Picture`] |
//! | `POST /api/refresh` | [`Refreshed`], once the disks were looked at |
//! | `GET /api/about` | [`About`] |
//! | `GET /api/removals?item=` or `?series=` and perhaps `&season=` | [`Removal`]; 404 when nothing is there, 403 when it can't be deleted now |
//! | `DELETE /api/removals/{token}?…` with the same query | [`Removed`]; 409, and nothing deleted, when the token no longer fits the files |
//!
//! An `id` is that of a video or a series. Pages about a video go by its present kind: a video may turn out to be a film,
//! and an episode a film, while its id and its link stay.

use serde::{Deserialize, Serialize};

/// Every answer under `/api/` has this header, errors and unknown addresses included. One without it isn't the server's: a
/// proxy or another program answers in its place, whatever the status says.
pub const API_HEADER: &str = "x-media-browser-api";

/// What that header says. The server and the web programs are updated one by one, and only those of the same version
/// understand each other: raise it with every change to what stands in this file, be it an address, a status, a field or
/// what one of them means. A field that is only added counts too, since an older server doesn't send it.
pub const API_VERSION: &str = "4";

/// More ids are left out of `/api/tiles`.
pub const MOST_TILES: usize = 40;

/// The widths there are of every picture.
pub const WIDTHS: [u32; 3] = [320, 640, 1280];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileKind {
    Film,
    Series,
    Episode,
    /// What can't be told to be a film or an episode.
    Video,
}

/// A film, a series, an episode or a video in a row, a grid or a list of hits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    pub id: String,
    pub kind: TileKind,
    /// `None` only for an episode without a title of its own: then its series and numbers name it.
    pub title: Option<String>,
    pub year: Option<u16>,
    pub duration_seconds: Option<u64>,
    /// Such as `4K` and `HDR`.
    pub badges: Vec<String>,
    pub art: Art,
    /// `false` while its disk is gone.
    pub available: bool,
    /// The description.
    pub text: Option<String>,
    /// Where an episode belongs.
    pub episode: Option<Place>,
}

/// Where in a series an episode is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub series_id: String,
    pub series: String,
    /// 0 for the specials.
    pub season: u16,
    /// A file may hold several.
    pub episodes: Vec<u16>,
}

/// The pictures there are, for a tall tile and for a wide one. More may come later.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Art {
    pub poster: Option<Picture>,
    pub wide: Option<Picture>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    /// Another one for every other picture. An address with it as `v` stays good for ever.
    pub version: String,
    /// Whether the picture is itself taller than wide. A poster may be a frame of the film, for want of a better one.
    pub is_tall: bool,
}

/// A video's file: what a player needs, and what a page tells of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub id: String,
    /// The permanent link. Players remember by it where a video stopped, so it is passed on as it is.
    pub url: String,
    pub mime: String,
    pub name: String,
    /// The folder it lies in, for `/api/folders`.
    pub folder: String,
    pub size_bytes: u64,
    pub available: bool,
    /// `false` for a file that never could be read so far, such as an unfinished download.
    pub readable: bool,
    /// Whether its disk lets the server delete it.
    pub deletable: bool,
    pub duration_seconds: Option<u64>,
    pub badges: Vec<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// As ffmpeg names it, such as `hevc`.
    pub video_codec: Option<String>,
    pub hdr: Option<String>,
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
}

/// A soundtrack or subtitles inside a video's file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// As written in the file, mostly three letters such as `ger`.
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: Option<String>,
    pub channels: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Film(Film),
    Episode(Episode),
    Video(Video),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Film {
    #[serde(flatten)]
    pub file: File,
    pub title: String,
    /// Only where it differs.
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub text: Option<String>,
    pub genres: Vec<String>,
    /// In tenths, up to 100. `None` too where only a few people rated it.
    pub rating: Option<u8>,
    pub directors: Vec<String>,
    /// The main ones.
    pub actors: Vec<String>,
    /// Its address at YouTube.
    pub trailer: Option<String>,
    pub art: Art,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    #[serde(flatten)]
    pub file: File,
    #[serde(flatten)]
    pub place: Place,
    /// `None` where it has none of its own: then its numbers name it.
    pub title: Option<String>,
    pub text: Option<String>,
    /// `YYYY-MM-DD`.
    pub aired: Option<String>,
    pub art: Art,
}

/// A video of unknown kind, a trailer or the like, or one that can't be read yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Video {
    #[serde(flatten)]
    pub file: File,
    pub title: String,
    pub art: Art,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub id: String,
    pub title: String,
    /// Only where it differs.
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub text: Option<String>,
    pub genres: Vec<String>,
    /// In tenths, up to 100. `None` too where only a few people rated it.
    pub rating: Option<u8>,
    pub creators: Vec<String>,
    /// The main ones.
    pub actors: Vec<String>,
    /// When the next episode comes, `YYYY-MM-DD`: today or later.
    pub next_aired: Option<String>,
    /// Whether no more episodes will come.
    pub has_ended: bool,
    pub badges: Vec<String>,
    pub art: Art,
    pub available: bool,
    /// Whether its disks let the server delete it.
    pub deletable: bool,
    /// Those with an episode that is there.
    pub seasons: Vec<Season>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Season {
    /// 0 for the specials.
    pub number: u16,
    pub title: Option<String>,
    pub episodes: Vec<Episode>,
}

/// A folder as it lies on the disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    /// Begins with the root folder's name; empty for the list of root folders.
    pub path: String,
    pub name: String,
    pub available: bool,
    pub folders: Vec<Subfolder>,
    pub videos: Vec<FolderVideo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subfolder {
    pub path: String,
    pub name: String,
    pub available: bool,
    /// How many folders and videos it shows.
    pub entries: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderVideo {
    pub id: String,
    pub kind: TileKind,
    /// The file's.
    pub name: String,
    pub duration_seconds: Option<u64>,
    pub available: bool,
    /// `false` for a file that never could be read so far.
    pub readable: bool,
}

/// The newest films and series, [`MOST_TILES`] of each at most, the newest first. A series is as new as its newest episode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub films: Vec<Tile>,
    pub series: Vec<Tile>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// And videos of unknown kind.
    pub films: Vec<Tile>,
    pub series: Vec<Tile>,
    /// Found by their own titles.
    pub episodes: Vec<Tile>,
}

/// What a look at the disks found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refreshed {
    pub added: usize,
    pub gone: usize,
    /// The names of the root folders whose disk didn't answer.
    pub silent: Vec<String>,
}

/// What would be deleted, for the question before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    /// Of the film, episode, video or series; `None` for an episode without a title of its own.
    pub title: Option<String>,
    pub videos: usize,
    pub subtitles: usize,
    /// Pictures, texts, samples and whatever else goes along.
    pub extras: usize,
    /// The names of the first few of these, without their folders. Those come first that are the least surely the video's.
    pub extra_names: Vec<String>,
    /// Of all of them together.
    pub bytes: u64,
    /// Whether other files stay beside them that no page shows.
    pub others_stay: bool,
    /// Stands for exactly these files with their sizes and times. Good for one deletion.
    pub token: String,
}

/// What came of a deletion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    /// How many files are gone.
    pub deleted: usize,
    /// The names of the files the disk refused to delete, without their folders.
    pub refused: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    /// Whom the server asks for descriptions and artwork, such as TMDB.
    pub sources: Vec<String>,
}
