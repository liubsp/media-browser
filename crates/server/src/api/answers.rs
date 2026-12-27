//! Makes the API's types from what the library holds and what TMDB tells.

use std::time::{Duration, SystemTime};

use media_browser_api as api;
use media_browser_names::Recognised;

use super::Api;
use crate::artwork::{Chosen, Key, Stored};
use crate::library::{Folder, Hdr, Item, Series, Technical, Track};
use crate::metadata::{DAY, day};
use crate::stream::video_type;

/// Films in 4K may be cut to a wider or a narrower picture than the screen's.
const LEAST_4K: (u32, u32) = (3200, 1800);

/// The ratings of fewer people say little.
const LEAST_VOTES: u32 = 20;

impl Api {
    pub fn tiles_of(&self, items: &[impl AsRef<Item>]) -> Vec<api::Tile> {
        items.iter().map(|item| self.tile(item.as_ref())).collect()
    }

    pub fn tiles_of_series(&self, series: &[Series]) -> Vec<api::Tile> {
        series
            .iter()
            .map(|series| self.series_tile(series))
            .collect()
    }

    /// Of a video that can be played, or could once, or of a series.
    pub fn tile_by_id(&self, id: &str) -> Option<api::Tile> {
        if let Some(item) = self.library.item(&id.parse().ok()?) {
            return self.library.can_play(&item).then(|| self.tile(&item));
        }
        let series = self.library.series_by_id(&id.parse().ok()?)?;
        Some(self.series_tile(&series))
    }

    pub fn art_by_id(&self, id: &str) -> Option<Chosen> {
        if let Some(item) = self.library.item(&id.parse().ok()?) {
            return Some(self.metadata.art_of(&item));
        }
        let series = self.library.series_by_id(&id.parse().ok()?)?;
        Some(self.metadata.art_of_series(&series))
    }

    pub fn tile(&self, item: &Item) -> api::Tile {
        api::Tile {
            id: item.id.to_string(),
            kind: kind(item),
            title: title(item),
            year: item.year(),
            duration_seconds: duration(item),
            badges: badges(item.technical.as_deref()),
            art: art(self.metadata.art_of(item)),
            available: item.available,
            text: self.text(item),
            episode: place(item),
        }
    }

    pub fn series_tile(&self, series: &Series) -> api::Tile {
        let shown = self.metadata.shown();
        let entry = shown.series(&series.id);
        api::Tile {
            id: series.id.to_string(),
            kind: api::TileKind::Series,
            title: Some(series.name.clone()),
            year: series.year,
            duration_seconds: None,
            badges: series_badges(series),
            art: art(self.metadata.art_of_series(series)),
            available: series.available,
            text: entry.and_then(|entry| entry.overview.clone()),
            episode: None,
        }
    }

    fn text(&self, item: &Item) -> Option<String> {
        let shown = self.metadata.shown();
        if let Some(film) = shown.film(&item.id) {
            return film.overview.clone();
        }
        let Recognised::Episode {
            season, episodes, ..
        } = &item.recognised
        else {
            return None;
        };
        let series = item.series?;
        let texts = episodes.iter().filter_map(|number| {
            let episode = shown.episode(&series, *season, *number)?;
            episode.overview.clone()
        });
        let texts: Vec<String> = texts.collect();
        (!texts.is_empty()).then(|| texts.join("\n\n"))
    }

    pub fn item(&self, item: &Item) -> api::Item {
        if !self.library.can_play(item) {
            return api::Item::Video(api::Video {
                file: self.file(item),
                title: item.file_name.clone(),
                art: api::Art::default(),
            });
        }
        let shown = self.metadata.shown();
        let art = art(self.metadata.art_of(item));
        match (&item.recognised, place(item)) {
            (Recognised::Film { title, year }, _) => {
                let entry = shown.film(&item.id);
                api::Item::Film(api::Film {
                    file: self.file(item),
                    title: title.clone(),
                    original_title: entry
                        .and_then(|film| original(&film.title, &film.original_title)),
                    year: *year,
                    text: self.text(item),
                    genres: entry.map(|film| film.genres.clone()).unwrap_or_default(),
                    rating: entry.and_then(|film| rating(film.rating, film.votes)),
                    directors: entry.map(|film| film.directors.clone()).unwrap_or_default(),
                    actors: entry.map(|film| film.actors.clone()).unwrap_or_default(),
                    trailer: entry.and_then(|film| {
                        let key = film.trailer.as_ref()?;
                        Some(format!("https://www.youtube.com/watch?v={key}"))
                    }),
                    art,
                })
            }
            (Recognised::Episode { .. }, Some(place)) => {
                api::Item::Episode(self.episode(item, place))
            }
            _ => api::Item::Video(api::Video {
                file: self.file(item),
                title: item.title().to_owned(),
                art,
            }),
        }
    }

    fn episode(&self, item: &Item, place: api::Place) -> api::Episode {
        let shown = self.metadata.shown();
        let first = place.episodes.first().zip(item.series);
        let entry = first.and_then(|(number, id)| shown.episode(&id, place.season, *number));
        api::Episode {
            file: self.file(item),
            title: title(item),
            text: self.text(item),
            aired: entry.and_then(|episode| episode.aired.clone()),
            art: art(self.metadata.art_of(item)),
            place,
        }
    }

    pub fn series(&self, series: &Series) -> api::Series {
        let shown = self.metadata.shown();
        let entry = shown.series(&series.id);
        let seasons = series.seasons.iter().map(|season| api::Season {
            number: season.number,
            title: entry.and_then(|entry| {
                let mut seasons = entry.seasons.iter();
                seasons
                    .find(|known| known.number == season.number)?
                    .title
                    .clone()
            }),
            episodes: season
                .episodes
                .iter()
                .filter_map(|item| Some(self.episode(item, place(item)?)))
                .collect(),
        });
        api::Series {
            id: series.id.to_string(),
            title: series.name.clone(),
            original_title: entry.and_then(|entry| original(&entry.title, &entry.original_title)),
            year: series.year,
            text: entry.and_then(|entry| entry.overview.clone()),
            genres: entry.map(|entry| entry.genres.clone()).unwrap_or_default(),
            rating: entry.and_then(|entry| rating(entry.rating, entry.votes)),
            creators: entry
                .map(|entry| entry.creators.clone())
                .unwrap_or_default(),
            actors: entry.map(|entry| entry.actors.clone()).unwrap_or_default(),
            next_aired: entry.and_then(|entry| {
                let is_past =
                    |date: &String| day(date).is_none_or(|day| day + DAY <= SystemTime::now());
                entry.next_aired.clone().filter(|date| !is_past(date))
            }),
            has_ended: entry.is_some_and(|entry| entry.has_ended),
            badges: series_badges(series),
            art: art(self.metadata.art_of_series(series)),
            available: series.available,
            deletable: {
                let mut episodes = series.seasons.iter().flat_map(|season| &season.episodes);
                episodes.all(|episode| self.library.can_delete(episode))
            },
            seasons: seasons.collect(),
        }
    }

    fn file(&self, item: &Item) -> api::File {
        let technical = item.technical.as_deref();
        let tracks = |tracks: fn(&Technical) -> &Vec<Track>| {
            let tracks = technical.map(tracks).into_iter().flatten();
            tracks.map(track).collect()
        };
        api::File {
            id: item.id.to_string(),
            url: item.url(&self.public_url),
            mime: video_type(&item.file_name)
                .unwrap_or("application/octet-stream")
                .to_owned(),
            name: item.file_name.clone(),
            folder: folder_of(item),
            size_bytes: item.version.size,
            available: item.available,
            readable: self.library.can_play(item),
            deletable: self.library.can_delete(item),
            duration_seconds: duration(item),
            badges: badges(technical),
            width: technical.and_then(|t| t.width),
            height: technical.and_then(|t| t.height),
            video_codec: technical.and_then(|t| t.video_codec.clone()),
            hdr: technical
                .and_then(|t| t.hdr)
                .map(|hdr| hdr_name(hdr).to_owned()),
            audio: tracks(|t| &t.audio),
            subtitles: tracks(|t| &t.subtitles),
        }
    }

    pub fn folder(&self, folder: Folder) -> api::Folder {
        let folders = folder.folders.into_iter().map(|folder| api::Subfolder {
            path: folder.path,
            name: folder.name,
            available: folder.available,
            entries: folder.entries,
        });
        let videos = folder.files.iter().map(|item| {
            let readable = self.library.can_play(item);
            api::FolderVideo {
                id: item.id.to_string(),
                kind: if readable {
                    kind(item)
                } else {
                    api::TileKind::Video
                },
                name: item.file_name.clone(),
                duration_seconds: duration(item),
                available: item.available,
                readable,
            }
        });
        api::Folder {
            folders: folders.collect(),
            videos: videos.collect(),
            path: folder.path,
            name: folder.name,
            available: folder.available,
        }
    }
}

fn kind(item: &Item) -> api::TileKind {
    match item.recognised {
        Recognised::Film { .. } => api::TileKind::Film,
        Recognised::Episode { .. } => api::TileKind::Episode,
        Recognised::Extra | Recognised::Unknown { .. } => api::TileKind::Video,
    }
}

/// The name a page shows. An episode without a title has none: its file's name would pass for one.
pub fn title(item: &Item) -> Option<String> {
    match &item.recognised {
        Recognised::Episode { title, .. } => title.clone(),
        _ => Some(item.title().to_owned()),
    }
}

fn place(item: &Item) -> Option<api::Place> {
    match &item.recognised {
        Recognised::Episode {
            series,
            season,
            episodes,
            ..
        } => Some(api::Place {
            series_id: item.series?.to_string(),
            series: series.clone(),
            season: *season,
            episodes: episodes.clone(),
        }),
        _ => None,
    }
}

fn art(chosen: Chosen) -> api::Art {
    let picture = |(_, stored): (Key, Stored)| api::Picture {
        version: stored.version,
        is_tall: stored.is_tall,
    };
    api::Art {
        poster: chosen.poster.map(picture),
        wide: chosen.wide.map(picture),
    }
}

/// The folder a video lies in, from its root on.
fn folder_of(item: &Item) -> String {
    let folders = item.inside.parent().into_iter().flatten();
    let folders = folders.map(|name| name.to_string_lossy().into_owned());
    let names: Vec<String> = [item.root.to_string()].into_iter().chain(folders).collect();
    names.join("/")
}

fn duration(item: &Item) -> Option<u64> {
    let duration: Option<Duration> = item.technical.as_ref()?.duration;
    duration.map(|duration| duration.as_secs())
}

fn badges(technical: Option<&Technical>) -> Vec<String> {
    let Some(technical) = technical else {
        return Vec::new();
    };
    let is_4k = technical.width >= Some(LEAST_4K.0) || technical.height >= Some(LEAST_4K.1);
    let badges = [is_4k.then_some("4K"), technical.hdr.map(|_| "HDR")];
    badges.into_iter().flatten().map(str::to_owned).collect()
}

/// What all of its episodes have.
fn series_badges(series: &Series) -> Vec<String> {
    let episodes = series.seasons.iter().flat_map(|season| &season.episodes);
    let mut all = episodes.map(|episode| badges(episode.technical.as_deref()));
    let first = all.next().unwrap_or_default();
    all.fold(first, |mut common, next| {
        common.retain(|badge| next.contains(badge));
        common
    })
}

fn hdr_name(hdr: Hdr) -> &'static str {
    match hdr {
        Hdr::Hdr10 => "HDR10",
        Hdr::Hdr10Plus => "HDR10+",
        Hdr::Hlg => "HLG",
        Hdr::DolbyVision => "Dolby Vision",
    }
}

fn track(track: &Track) -> api::Track {
    api::Track {
        language: track.language.clone(),
        title: track.title.clone(),
        codec: track.codec.clone(),
        channels: track.channels,
    }
}

fn rating(rating: Option<u8>, votes: u32) -> Option<u8> {
    rating.filter(|_| votes >= LEAST_VOTES)
}

fn original(title: &str, original: &str) -> Option<String> {
    let differs = !original.is_empty() && title.to_lowercase() != original.to_lowercase();
    differs.then(|| original.to_owned())
}
