//! An invented library: films, series of three seasons, folders, a file still on its way and a disk that is away.

use media_browser_api::{
    Art, Episode, File, Film, Folder, FolderVideo, Found, Home, Item, MOST_TILES, Picture, Place,
    Season, Series, Subfolder, Tile, TileKind, Track, Video,
};

const TITLES: [&str; 24] = [
    "Harbour Lights",
    "The Cartographer's Daughter",
    "Low Tide",
    "Ninety Metres Down",
    "A Winter in Orsk",
    "Glass Orchard",
    "The Longest Possible Title of a Restored Documentary About the People Who Built the Mountain Railway, Part Two: The Tunnel",
    "Signal Loss",
    "雪の灯台",
    "Paper Moons",
    "The Understudy",
    "Северный перрон",
    "Salt",
    "Nocturne for Two Cities",
    "منارة الصحراء",
    "Every Third Sunday",
    "Copper Hill",
    "The Quiet Engine",
    "नीली खिड़की",
    "Aftersound",
    "Halfway to Vesper",
    "Donaudampfschifffahrtsgesellschaftskapitän",
    "The Last Projectionist",
    "Marrow & Vine",
];
const EPISODES: [&str; 8] = [
    "The Ferry",
    "Low Water",
    "What the Keeper Wrote",
    "Fog Signal",
    "A Visitor from the Mainland",
    "Ice",
    "The Lamp",
    "Home Port",
];
pub const TEXT: &str = "A lighthouse keeper's log goes missing the night the ferry fails to arrive, and the only person who \
                        remembers what it said is nine years old. ";
pub const TRAILER: &str = "https://www.youtube.com/watch?v=aB-9_x";
/// The file that can't be read yet.
pub const UNREAD: &str = "Paper.Moons.2024.2160p.WEB-DL.HDR.HEVC-EXAMPLEGROUP.mkv";
/// The only root folder.
pub const ROOT: &str = "films";

pub struct Library {
    /// The films and the videos of unknown kind.
    pub films: Vec<Item>,
    /// Those that are only in their folder.
    pub others: Vec<Video>,
    pub series: Vec<Series>,
    /// The ids of the newest films, the newest first.
    pub added: Vec<String>,
    /// The numbers of the films with a folder of their own.
    foldered: Vec<u32>,
}

impl Library {
    pub fn empty() -> Self {
        Self {
            films: Vec::new(),
            others: Vec::new(),
            series: Vec::new(),
            added: Vec::new(),
            foldered: Vec::new(),
        }
    }

    /// With this many films, numbered from 0, whose ids are their numbers. Series `s1` has the episodes `e11` to `e38`.
    pub fn new(films: u32) -> Self {
        Self {
            films: (0..films).map(|number| Item::Film(film(number))).collect(),
            others: vec![unread()],
            series: [1].into_iter().chain(300..340).map(series).collect(),
            added: (20..60).map(|number| number.to_string()).collect(),
            foldered: (0..10).collect(),
        }
    }

    pub fn add(&mut self, number: u32) {
        self.films.insert(0, Item::Film(film(number)));
        self.added.insert(0, number.to_string());
        self.foldered.insert(0, number);
    }

    /// The file that couldn't be read turns out to be a film.
    pub fn read(&mut self) {
        let Video {
            mut file,
            title,
            art,
        } = self.others.pop().expect("such a file");
        file.readable = true;
        self.films.push(Item::Film(Film {
            file,
            title,
            art,
            ..film(9)
        }));
    }

    /// Takes away a video or a series.
    pub fn take(&mut self, id: &str) {
        self.films.retain(|item| file(item).id != id);
        self.others.retain(|video| video.file.id != id);
        self.foldered.retain(|number| number.to_string() != id);
        self.added.retain(|added| added != id);
        for series in &mut self.series {
            for season in &mut series.seasons {
                season.episodes.retain(|episode| episode.file.id != id);
            }
            series.seasons.retain(|season| !season.episodes.is_empty());
        }
        self.series
            .retain(|series| series.id != id && !series.seasons.is_empty());
    }

    pub fn item(&self, id: &str) -> Option<Item> {
        let films = self.films.iter().find(|item| file(item).id == id).cloned();
        let others = || self.others.iter().find(|video| video.file.id == id);
        let episodes = || {
            self.series
                .iter()
                .flat_map(|series| &series.seasons)
                .flat_map(|season| &season.episodes)
        };
        films
            .or_else(|| others().cloned().map(Item::Video))
            .or_else(|| {
                episodes()
                    .find(|episode| episode.file.id == id)
                    .cloned()
                    .map(Item::Episode)
            })
    }

    pub fn film(&mut self, id: &str) -> &mut Film {
        let found = self.films.iter_mut().find_map(|item| match item {
            Item::Film(film) if film.file.id == id => Some(film),
            _ => None,
        });
        found.expect("such a film")
    }

    pub fn tiles(&self) -> Vec<Tile> {
        self.films.iter().cloned().map(tile).collect()
    }

    pub fn series_tiles(&self) -> Vec<Tile> {
        let tile = |series: &Series| Tile {
            id: series.id.clone(),
            kind: TileKind::Series,
            title: Some(series.title.clone()),
            year: series.year,
            duration_seconds: None,
            badges: series.badges.clone(),
            art: series.art.clone(),
            available: series.available,
            text: series.text.clone(),
            episode: None,
        };
        self.series.iter().map(tile).collect()
    }

    pub fn home(&self) -> Home {
        let mut films = self.tiles();
        films.sort_by_key(|film| {
            let place = self.added.iter().position(|id| *id == film.id);
            place.unwrap_or(usize::MAX)
        });
        films.truncate(MOST_TILES);
        let mut series = self.series_tiles();
        series.truncate(MOST_TILES);
        Home { films, series }
    }

    pub fn tiles_of(&self, ids: &str) -> Vec<Tile> {
        ids.split(',')
            .filter_map(|id| self.item(id))
            .map(tile)
            .collect()
    }

    /// Everything with these words in its title; "a" finds some of each kind.
    pub fn search(&self, words: &str) -> Found {
        let words = words.to_lowercase();
        let fits = |tile: &Tile| {
            tile.title
                .as_ref()
                .is_some_and(|title| title.to_lowercase().contains(&words))
        };
        let episodes = self
            .series
            .iter()
            .take(1)
            .flat_map(|series| &series.seasons)
            .flat_map(|season| &season.episodes);
        Found {
            films: self.tiles().into_iter().filter(fits).take(13).collect(),
            series: self
                .series_tiles()
                .into_iter()
                .filter(fits)
                .take(3)
                .collect(),
            episodes: episodes
                .cloned()
                .map(Item::Episode)
                .map(tile)
                .filter(fits)
                .take(4)
                .collect(),
        }
    }

    pub fn folder(&self, path: &str) -> Option<Folder> {
        let subfolder = |number: &u32| {
            let film = film(*number);
            let name = format!("{} ({})", film.title, film.year.unwrap_or_default());
            Subfolder {
                path: format!("{ROOT}/{name}"),
                name,
                available: true,
                entries: 1,
            }
        };
        let folders: Vec<Subfolder> = self.foldered.iter().map(subfolder).collect();
        let video = |item: Item| {
            let file = file(&item);
            FolderVideo {
                id: file.id.clone(),
                kind: tile(item.clone()).kind,
                name: file.name.clone(),
                duration_seconds: file.duration_seconds,
                available: file.available,
                readable: file.readable,
            }
        };
        let (name, folders, videos) = match path {
            "" => {
                let root = Subfolder {
                    path: ROOT.to_owned(),
                    name: ROOT.to_owned(),
                    available: true,
                    entries: folders.len(),
                };
                (String::new(), vec![root], Vec::new())
            }
            ROOT => {
                let loose = ["50", "51", "7", "v7"]
                    .iter()
                    .filter_map(|id| self.item(id));
                (ROOT.to_owned(), folders, loose.map(video).collect())
            }
            path => {
                let folder = folders.iter().position(|folder| folder.path == path)?;
                let id = self.foldered[folder].to_string();
                let videos = self.item(&id).into_iter().map(video).collect();
                (folders[folder].name.clone(), Vec::new(), videos)
            }
        };
        Some(Folder {
            path: path.to_owned(),
            name,
            available: true,
            folders,
            videos,
        })
    }
}

pub fn file(item: &Item) -> &File {
    match item {
        Item::Film(film) => &film.file,
        Item::Episode(episode) => &episode.file,
        Item::Video(video) => &video.file,
    }
}

fn tile(item: Item) -> Tile {
    let (kind, title, year, text, art, episode) = match &item {
        Item::Film(film) => (
            TileKind::Film,
            Some(film.title.clone()),
            film.year,
            film.text.clone(),
            &film.art,
            None,
        ),
        Item::Episode(episode) => (
            TileKind::Episode,
            episode.title.clone(),
            None,
            episode.text.clone(),
            &episode.art,
            Some(episode.place.clone()),
        ),
        Item::Video(video) => (
            TileKind::Video,
            Some(video.title.clone()),
            None,
            None,
            &video.art,
            None,
        ),
    };
    let file = file(&item);
    Tile {
        id: file.id.clone(),
        kind,
        title,
        year,
        duration_seconds: file.duration_seconds,
        badges: file.badges.clone(),
        art: art.clone(),
        available: file.available,
        text,
        episode,
    }
}

fn track(language: &str, channels: Option<u32>) -> Track {
    Track {
        language: Some(language.to_owned()),
        title: None,
        codec: None,
        channels,
    }
}

fn file_of(id: String, name: String, folder: String, minutes: u64) -> File {
    File {
        // A link may hold anything that an address can.
        url: format!("https://films.example/media/{id}/A%20film;%20100%25%20(1).mkv"),
        id,
        mime: "video/x-matroska".to_owned(),
        name,
        folder,
        size_bytes: minutes * 500_000_000,
        available: true,
        readable: true,
        deletable: true,
        duration_seconds: Some(minutes * 60),
        badges: Vec::new(),
        width: Some(3840),
        height: Some(2160),
        video_codec: Some("hevc".to_owned()),
        hdr: Some("HDR10".to_owned()),
        audio: vec![
            track("eng", Some(8)),
            track("nor", Some(6)),
            track("eng", Some(8)),
        ],
        subtitles: ["eng", "nor", "jpn"]
            .map(|language| track(language, None))
            .into(),
    }
}

fn picture(is_tall: bool) -> Option<Picture> {
    Some(Picture {
        version: "1".to_owned(),
        is_tall,
    })
}

pub fn film(number: u32) -> Film {
    let count = TITLES.len() as u32;
    let mut title = TITLES[(number % count) as usize].to_owned();
    if number >= count {
        title = format!("{title} {}", number / count + 1);
    }
    let badges: &[&str] = match number % 5 {
        0 => &["4K", "HDR"],
        2 => &["4K"],
        _ => &[],
    };
    let is_away = number % 11 == 7;
    let folder = format!("{ROOT}/{title} ({})", 1961 + (number * 17) % 65);
    let minutes = u64::from(72 + (number * 37) % 110);
    Film {
        file: File {
            badges: badges.iter().map(|&badge| badge.to_owned()).collect(),
            available: !is_away,
            deletable: !is_away,
            ..file_of(number.to_string(), format!("{title}.mkv"), folder, minutes)
        },
        original_title: (number % 7 == 3).then(|| "Nittio meter ner".to_owned()),
        title,
        year: Some((1961 + (number * 17) % 65) as u16),
        text: Some(TEXT.repeat(if number == 9 { 30 } else { 5 })),
        genres: vec!["Drama".to_owned(), "Mystery".to_owned()],
        rating: (number % 4 != 3).then_some((55 + number % 40) as u8),
        directors: vec!["Mia Holm".to_owned()],
        actors: ["Anna Sjöberg", "Li Wei", "Ivan Petrov", "Fatima El Amrani"]
            .map(str::to_owned)
            .into(),
        trailer: (number % 4 == 2).then(|| TRAILER.to_owned()),
        art: match number % 9 {
            4 => Art::default(),
            // Only a frame of the film.
            8 => Art {
                poster: picture(false),
                wide: picture(false),
            },
            _ => Art {
                poster: picture(true),
                wide: picture(false),
            },
        },
    }
}

fn unread() -> Video {
    let mut file = file_of("v7".to_owned(), UNREAD.to_owned(), ROOT.to_owned(), 15);
    file.readable = false;
    file.duration_seconds = None;
    (file.width, file.height, file.video_codec, file.hdr) = (None, None, None, None);
    (file.audio, file.subtitles) = (Vec::new(), Vec::new());
    Video {
        file,
        title: UNREAD.to_owned(),
        art: Art::default(),
    }
}

/// Episode 6 of each season has no title of its own.
pub fn series(number: u32) -> Series {
    let alike = film(if number == 1 { 0 } else { number });
    let id = format!("s{number}");
    let season = |season: u16| {
        let episodes = EPISODES.iter().zip(1..).map(|(&title, at)| {
            let short = if number == 1 {
                "e".to_owned()
            } else {
                format!("e{number}x")
            };
            let name = format!("{}.S{season:02}E{at:02}.mkv", alike.title.replace(' ', "."));
            let folder = format!("{ROOT}/{}/Season {season}", alike.title);
            let mut file = file_of(
                format!("{short}{season}{at}"),
                name,
                folder,
                u64::from(40 + at),
            );
            file.available = (season, at) != (3, 8);
            file.badges = vec!["4K".to_owned()];
            Episode {
                file,
                place: Place {
                    series_id: id.clone(),
                    series: alike.title.clone(),
                    season,
                    episodes: vec![at],
                },
                title: (at != 6).then(|| title.to_owned()),
                text: Some(TEXT.to_owned()),
                aired: Some(format!("{}-03-{:02}", 2020 + season, 2 + at)),
                art: Art {
                    poster: None,
                    wide: picture(false),
                },
            }
        });
        Season {
            number: season,
            title: None,
            episodes: episodes.collect(),
        }
    };
    Series {
        id: id.clone(),
        original_title: None,
        year: Some(2021),
        text: Some(TEXT.repeat(2)),
        genres: alike.genres,
        rating: alike.rating,
        creators: alike.directors,
        actors: alike.actors,
        next_aired: (number == 1).then(|| "2999-03-14".to_owned()),
        has_ended: number != 1,
        badges: vec!["4K".to_owned()],
        art: alike.art,
        available: true,
        deletable: true,
        seasons: (1..=3).map(season).collect(),
        title: alike.title,
    }
}
