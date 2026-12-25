//! A TMDB of a few films and series, on this machine.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use url::Url;

use crate::stub::{Reply, Stub};

#[derive(Default)]
struct Held {
    films: Vec<Value>,
    series: Vec<Value>,
    /// The status of every answer, in place of what it holds.
    fails: Option<u16>,
}

pub struct Tmdb {
    stub: Stub,
    held: Arc<Mutex<Held>>,
}

impl Tmdb {
    pub async fn new() -> Self {
        let held: Arc<Mutex<Held>> = Arc::default();
        let stub = Stub::new(|_| None).await;
        let (address, answers) = (stub.address.clone(), Arc::clone(&held));
        stub.now(move |path| answers.lock().unwrap().answer(&address, path));
        Self { stub, held }
    }

    pub fn address(&self) -> String {
        format!("{}/3", self.stub.address)
    }

    /// Adds a film, or a new state of one.
    pub fn film(&self, id: u64, title: &str, year: u16, minutes: u64, more: Value) {
        let film = json!({
            "id": id, "title": title, "original_title": title, "release_date": format!("{year}-03-01"),
            "runtime": minutes, "overview": format!("About {title}."),
        });
        put(&mut self.held.lock().unwrap().films, id, merged(film, more));
    }

    /// Adds a series, or a new state of one, with so many episodes in each season from the first.
    pub fn series(
        &self,
        id: u64,
        name: &str,
        year: u16,
        minutes: u64,
        seasons: &[u16],
        more: Value,
    ) {
        let numbered = || {
            seasons
                .iter()
                .enumerate()
                .map(|(index, count)| (index + 1, *count))
        };
        let mut series = json!({
            "id": id, "name": name, "original_name": name, "first_air_date": format!("{year}-03-01"),
            "episode_run_time": [minutes], "overview": format!("About {name}."),
            "seasons": numbered().map(|(season, count)| json!({
                "season_number": season, "episode_count": count, "name": format!("Season {season}"),
            })).collect::<Vec<_>>(),
        });
        for (season, count) in numbered() {
            let episodes = (1..=count).map(|number| {
                json!({
                    "episode_number": number, "name": format!("Tale {season}.{number}"),
                    "overview": format!("What happens in {season}.{number}."),
                    "still_path": format!("/still-{id}-{season}-{number}.png"),
                })
            });
            series[format!("season/{season}")] = json!({
                "season_number": season, "name": format!("Season {season}"),
                "episodes": episodes.collect::<Vec<_>>(),
            });
        }
        put(
            &mut self.held.lock().unwrap().series,
            id,
            merged(series, more),
        );
    }

    /// The paths and queries it was asked since the last call.
    pub fn take_asked(&self) -> Vec<String> {
        self.stub
            .take_asked()
            .into_iter()
            .map(|asked| asked.path)
            .collect()
    }

    /// From now on it answers every request with this status, or as ever.
    pub fn fails(&self, status: Option<u16>) {
        self.held.lock().unwrap().fails = status;
    }
}

fn put(all: &mut Vec<Value>, id: u64, entry: Value) {
    all.retain(|known| known["id"] != id);
    all.push(entry);
}

fn merged(mut entry: Value, more: Value) -> Value {
    for (key, value) in more.as_object().unwrap() {
        entry[key] = value.clone();
    }
    entry
}

/// A picture of one colour, as different from others as its name.
pub fn picture(name: &str) -> Vec<u8> {
    let (width, height) = if name.contains("poster") {
        (780, 1170)
    } else {
        (1280, 720)
    };
    let colour = blake3::hash(name.as_bytes()).as_bytes()[..3]
        .try_into()
        .unwrap();
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb(colour));
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

impl Held {
    fn answer(&self, address: &str, path: &str) -> Option<Reply> {
        if let Some(status) = self.fails {
            return Some(Reply::failure(status));
        }
        let url = Url::parse(address).unwrap().join(path).unwrap();
        let parts: Vec<&str> = url.path_segments().unwrap().collect();
        let page = |all: &[Value], id: &str| {
            let found = all
                .iter()
                .find(|entry| entry["id"].as_u64() == id.parse().ok());
            found.map_or(Reply::failure(404), Reply::json)
        };
        Some(match parts[..] {
            ["3", "configuration"] => Reply::json(&json!({ "images": {
                "secure_base_url": format!("{address}/t/p/"),
                "poster_sizes": ["w780", "original"], "backdrop_sizes": ["w1280", "original"],
                "still_sizes": ["original"],
            } })),
            ["3", "search", kind] => {
                let query = url
                    .query_pairs()
                    .find(|(name, _)| name == "query")
                    .unwrap()
                    .1;
                let all = if kind == "movie" {
                    &self.films
                } else {
                    &self.series
                };
                let found: Vec<&Value> = all.iter().filter(|e| is_named(e, &query)).collect();
                Reply::json(&json!({ "results": found }))
            }
            ["3", "movie", id] => page(&self.films, id),
            ["3", "tv", id] => page(&self.series, id),
            ["t", "p", _, name] => Reply::picture(picture(name)),
            _ => Reply::failure(404),
        })
    }
}

/// Whether one of its names holds every word asked for.
fn is_named(entry: &Value, query: &str) -> bool {
    let mut names = Vec::new();
    names_in(entry, &mut names);
    let words = query.to_lowercase();
    let words: Vec<&str> = words.split_whitespace().collect();
    names.iter().any(|name| {
        words
            .iter()
            .all(|word| name.split_whitespace().any(|n| n == *word))
    })
}

fn names_in(value: &Value, names: &mut Vec<String>) {
    for key in ["title", "original_title", "name", "original_name"] {
        names.extend(value[key].as_str().map(str::to_lowercase));
    }
    for list in ["titles", "results"] {
        for other in value["alternative_titles"][list]
            .as_array()
            .into_iter()
            .flatten()
        {
            names_in(other, names);
        }
    }
}
