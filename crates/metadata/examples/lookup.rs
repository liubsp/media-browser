//! Looks names up at TMDB and tells what was found and why, to try the matching with a real key.
//!
//! ```text
//! TMDB_KEY=... cargo run -p media-browser-metadata --example lookup < names.txt
//! ```
//!
//! Each line holds a name as a file or folder has it, and maybe further ones, such as the title inside the file, after
//! a `;`. After a `|` may follow the length in minutes and, for a series, an episode that is there:
//! `Heat 1995 | 170`, `mtrx ; The Matrix | 136`, `The Office US | 22 3x17`.
//!
//! It shows every search with the number of its results, why the entry was taken, and what spoke against the others.

use std::io::stdin;
use std::time::Duration;

use media_browser_metadata::{Clues, ExternalId, Kind, TMDB_API, Tmdb, find};

fn clues(line: &str) -> Clues {
    let (name, facts) = line.split_once('|').unwrap_or((line, ""));
    let facts = facts.split_whitespace();
    let minutes: Option<u64> = facts.clone().find_map(|fact| fact.parse().ok());
    let episodes: Vec<(u16, u16)> = facts
        .filter_map(|fact| {
            let (season, episode) = fact.split_once('x')?;
            Some((season.parse().ok()?, episode.parse().ok()?))
        })
        .collect();
    Clues {
        titles: name
            .split(';')
            .map(|title| title.trim().to_owned())
            .collect(),
        year: None,
        kind: if episodes.is_empty() {
            Kind::Unsure
        } else {
            Kind::Series
        },
        running_time: minutes.map(|minutes| Duration::from_secs(60 * minutes)),
        episodes,
        may_be_films: false,
        country: None,
        ids: ExternalId::in_name(name),
        other: None,
        frame_rate: None,
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The reasons, also of entries not taken.
    tracing_subscriber::fmt()
        .with_env_filter("media_browser_metadata=debug")
        .without_time()
        .with_target(false)
        .init();
    let key = std::env::var("TMDB_KEY").map_err(|_| "set TMDB_KEY to your TMDB key")?;
    let tmdb = Tmdb::new(&key, "en", TMDB_API)?;
    for line in stdin().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        match find(&tmdb, &clues(&line)).await {
            Ok(Some(found)) => {
                let year = found.entry.year().unwrap_or_default();
                println!(
                    "{line}\n    -> {} ({year}), {:?}\n",
                    found.entry.title(),
                    found.entry.id()
                );
            }
            Ok(None) => println!("{line}\n    -> nothing\n"),
            Err(error) => println!("{line}\n    -> failed: {error}\n"),
        }
    }
    Ok(())
}
