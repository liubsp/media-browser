//! Hands a file's original bytes to a player, whole or in part.

mod body;
mod range;

use std::fs::{File, Metadata};
use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_RANGE, RANGE,
};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;
use tokio::time::timeout;

use self::body::{FileBody, Source, Version};
use self::range::Selected;
use crate::disk::Disk;
use crate::link::MediaId;
use crate::{AppState, library};

/// How long a disk may take to open a file, which includes spinning up.
const OPEN_LIMIT: Duration = Duration::from_secs(20);

/// The files that have a link. Only a file it knows, or a subtitle file beside one, can be opened: no path from a
/// request reaches the disk.
pub trait MediaFiles: Send + Sync {
    fn file(&self, id: &MediaId) -> Option<MediaFile>;

    /// Looks where a video went that isn't what `file` said, for a few seconds at most.
    fn look_for<'a>(&'a self, id: &'a MediaId) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

pub struct MediaFile {
    pub path: PathBuf,
    /// The name in the link, which it keeps when the file is renamed.
    pub link_name: String,
    /// A file at its path with another size or time may be another video.
    pub version: library::Version,
    /// `false` while its disk is gone.
    pub is_available: bool,
    /// Whether the library shows it, and so looks what becomes of it.
    pub is_listed: bool,
    /// Where whatever reads the file waits.
    pub disk: Disk,
}

/// The content type of a video's file, or `None` where the name isn't a video's.
pub fn video_type(name: &str) -> Option<&'static str> {
    Some(match extension(name)?.as_str() {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "ts" | "m2ts" => "video/mp2t",
        _ => return None,
    })
}

pub fn subtitle_type(name: &str) -> Option<&'static str> {
    Some(match extension(name)?.as_str() {
        "srt" => "application/x-subrip",
        "ass" | "ssa" => "text/x-ssa",
        "vtt" => "text/vtt",
        _ => return None,
    })
}

fn extension(name: &str) -> Option<String> {
    Some(name.rsplit_once('.')?.1.to_ascii_lowercase())
}

/// `/media/{id}/{file name}`: the video with that id, or the subtitle file of that name beside it. The path is taken
/// apart here because a name that isn't UTF-8 is no reason to refuse a video.
pub async fn media(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    // nginx would otherwise read ahead of a player into its own memory and disk.
    let unbuffered = [("x-accel-buffering", "no")];
    (unbuffered, answer(&state, &method, &uri, &headers).await)
}

async fn answer(state: &AppState, method: &Method, uri: &Uri, headers: &HeaderMap) -> Response {
    let mut segments = uri.path().rsplit('/');
    let name = segments.next().unwrap_or_default();
    let name = percent_decode_str(name).decode_utf8_lossy().into_owned();
    let Some(id) = segments.next().and_then(|id| id.parse().ok()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut opened = open(state, &id, &name).await;
    if let Err(Failure::Moved) = opened {
        state.files.look_for(&id).await;
        opened = open(state, &id, &name).await;
        // One that is still listed was edited or replaced a moment ago, and plays again once it settled.
        let is_listed = || state.files.file(&id).is_some_and(|file| file.is_listed);
        if matches!(opened, Err(Failure::Moved)) && is_listed() {
            opened = Err(Failure::Unavailable);
        }
    }
    match opened {
        Ok(opened) => opened.respond(method, headers),
        Err(Failure::Moved | Failure::Missing) => StatusCode::NOT_FOUND.into_response(),
        // It will be back.
        Err(Failure::Unavailable) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Err(Failure::Error(error)) => {
            tracing::warn!("cannot open {uri}: {error}");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

enum Failure {
    /// The video isn't where it was, or something else is.
    Moved,
    /// There is no such file, and no video is missing.
    Missing,
    /// The video's disk is gone, or it is being written.
    Unavailable,
    Error(io::Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound => Self::Missing,
            _ => Self::Error(error),
        }
    }
}

async fn open(state: &AppState, id: &MediaId, name: &str) -> Result<Opened, Failure> {
    // One that went lately may turn up elsewhere.
    let video = state.files.file(id).ok_or(Failure::Moved)?;
    if !video.is_available {
        return Err(Failure::Unavailable);
    }
    let name = name.to_owned();
    let (disk, path) = (video.disk.clone(), video.path.clone());
    let opened = disk.run(path, move || Opened::new(video, &name));
    match timeout(OPEN_LIMIT, opened).await {
        Ok(opened) => opened?,
        Err(_) => Err(Failure::Unavailable),
    }
}

fn regular(metadata: &Metadata) -> io::Result<()> {
    if metadata.is_file() {
        Ok(())
    } else {
        Err(ErrorKind::NotFound.into())
    }
}

struct Opened {
    source: Source,
    content_type: &'static str,
}

impl Opened {
    fn new(video: MediaFile, requested: &str) -> Result<Self, Failure> {
        if requested.contains('/') || matches!(requested, "." | "..") {
            return Err(Failure::Missing);
        }
        let is_video = |metadata: &Metadata| {
            if library::version(metadata) == video.version {
                Ok(())
            } else {
                Err(Failure::Moved)
            }
        };
        let there = std::fs::metadata(&video.path);
        is_video(&there.map_err(|error| match Failure::from(error) {
            Failure::Missing => Failure::Moved,
            failure => failure,
        })?)?;
        let Some(content_type) = subtitle_type(requested) else {
            let content_type = video_type(&video.path.to_string_lossy());
            let opened = Self::open(
                video.path.clone(),
                video.disk.clone(),
                content_type.unwrap_or("application/octet-stream"),
            )?;
            // It may be another file by now.
            is_video(&opened.source.file.metadata()?)?;
            return Ok(opened);
        };
        let path = subtitles_beside(&video, requested)?;
        Self::open(path, video.disk.clone(), content_type)
    }

    fn open(path: PathBuf, disk: Disk, content_type: &'static str) -> Result<Self, Failure> {
        // Before opening, since opening a pipe waits for its other end; after, since it may be another file by then.
        regular(&std::fs::metadata(&path)?)?;
        let file = File::open(&path)?;
        let metadata = file.metadata()?;
        regular(&metadata)?;
        let version = Version::of(&metadata);
        Ok(Self {
            source: Source {
                file,
                version,
                path,
                disk,
            },
            content_type,
        })
    }

    fn respond(self, method: &Method, request: &HeaderMap) -> Response {
        let len = self.source.version.len;
        let etag = self.source.version.etag();
        // Ranges are defined for GET alone.
        let range = request
            .get(RANGE)
            .filter(|_| method == Method::GET)
            .filter(|_| request.get(IF_RANGE).is_none_or(|known| *known == etag));
        let selected = range.map_or(Selected::Whole, |range| {
            range::select(range.as_bytes(), len)
        });

        let (status, part) = match selected {
            Selected::Whole => (StatusCode::OK, 0..len),
            Selected::Part(part) => (StatusCode::PARTIAL_CONTENT, part),
            Selected::Nothing => {
                let headers = [(CONTENT_RANGE, format!("bytes */{len}"))];
                return (StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response();
            }
        };
        let headers = [
            (CONTENT_TYPE, self.content_type.to_owned()),
            (CONTENT_LENGTH, (part.end - part.start).to_string()),
            (ACCEPT_RANGES, "bytes".to_owned()),
            (ETAG, etag),
        ];
        let content_range = (status == StatusCode::PARTIAL_CONTENT).then(|| {
            let last = part.end - 1;
            [(CONTENT_RANGE, format!("bytes {}-{last}/{len}", part.start))]
        });
        let body = if method == Method::HEAD {
            Body::empty()
        } else {
            Body::new(FileBody::new(self.source, part))
        };
        (status, headers, content_range, body).into_response()
    }
}

/// What follows a video's name in the name of a file with subtitles for it, such as `.en.srt` in `Alien.en.srt`. It
/// starts with neither a letter nor a digit: `Aliens.srt` belongs to another video.
fn subtitle_suffix<'a>(video_name: &str, file_name: &'a str) -> Option<&'a str> {
    subtitle_type(file_name)?;
    let suffix = file_name.strip_prefix(stem(video_name))?;
    (!suffix.starts_with(char::is_alphanumeric)).then_some(suffix)
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// Which of the videos in a folder, by their names, a subtitle file there belongs to: the one with the longest name that
/// fits, so `Alien 2.srt` goes with `Alien 2.mkv` and not with `Alien.mkv`.
pub fn video_of_subtitles<'a>(
    videos: impl IntoIterator<Item = &'a str>,
    subtitles: &str,
) -> Option<&'a str> {
    let fitting = videos.into_iter();
    let fitting = fitting.filter(|video| subtitle_suffix(video, subtitles).is_some());
    fitting.max_by_key(|video| stem(video).len())
}

/// The video's subtitle file named `requested`. Players derive that name from the link, whose name the video may no
/// longer have: `Old.en.srt` then means `New.en.srt`. The file is found by listing the folder, so the requested name is
/// only ever compared.
fn subtitles_beside(video: &MediaFile, requested: &str) -> io::Result<PathBuf> {
    let present = video.path.file_name().unwrap_or_default().to_string_lossy();
    let by_link = subtitle_suffix(&video.link_name, requested);
    let by_link = by_link.map(|suffix| format!("{}{suffix}", stem(&present)));
    let wanted = [by_link, Some(requested.to_owned())];
    let folder = video.path.parent().ok_or(ErrorKind::NotFound)?;
    let mut videos = Vec::new();
    let mut found = [None, None];
    for entry in folder.read_dir()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(at) = wanted
            .iter()
            .position(|wanted| wanted.as_ref() == Some(&name))
        {
            found[at] = Some((name, entry.path()));
        } else if video_type(&name).is_some() {
            videos.push(name);
        }
    }
    let is_own = |name: &str| {
        let video = video_of_subtitles(videos.iter().map(String::as_str), name);
        video.is_some_and(|video| stem(video) == stem(&present))
    };
    let own = found.into_iter().flatten().find(|(name, _)| is_own(name));
    own.map(|(_, path)| path)
        .ok_or_else(|| ErrorKind::NotFound.into())
}
