//! Finds the film or series behind a video file at a metadata provider.
//!
//! The caller gives what it knows about a file as [`Clues`]. [`searches`] turns them into searches, [`score`] says how
//! well an entry fits them, and [`find`] asks a [`Provider`] until one entry convinces. [`Lookups`] does the same for a
//! whole library, from jobs the caller keeps, and never gives a job up.

mod clean;
mod clues;
mod find;
mod fit;
mod jobs;
mod polite;
mod provider;
mod score;
mod searches;
mod text;
mod tmdb;

pub use clues::{Clues, ExternalId, Kind, OtherReading};
pub use find::{Match, find};
pub use jobs::{
    Clock, Job, JobId, JobStore, Lookups, NextTry, Outcome, Settled, Source, SystemClock, Work,
};
pub use provider::{
    Candidate, Entry, EntryId, EntryKind, Episode, ErrorKind, Film, PictureId, PictureUse,
    Provider, ProviderError, Query, Season, Series,
};
pub use score::{Evidence, Score, score};
pub use searches::{MAX_SEARCHES, searches};
pub use tmdb::{TMDB_API, Tmdb};
