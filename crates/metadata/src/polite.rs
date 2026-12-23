//! A provider asked no faster than it likes, and not twice for the same.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use crate::{
    Candidate, Clock, EntryId, Film, PictureId, PictureUse, Provider, ProviderError, Query, Season,
    Series,
};

/// The least time between two requests. TMDB allows about 40 a second.
const BETWEEN_REQUESTS: Duration = Duration::from_millis(50);

/// How long an answer serves for further files, less than the shortest time until a job without a match runs again.
const KEEP: Duration = Duration::from_secs(12 * 60 * 60);
const MOST_KEPT: usize = 500;

pub(crate) struct Polite<P, C> {
    provider: P,
    clock: C,
    /// When the next request may start.
    next: Mutex<SystemTime>,
    searches: Kept<Query, Vec<Candidate>>,
    films: Kept<u64, Option<Film>>,
    series: Kept<u64, Option<Series>>,
}

impl<P: Provider, C: Clock> Polite<P, C> {
    pub fn new(provider: P, clock: C) -> Self {
        Self {
            provider,
            clock,
            next: Mutex::new(SystemTime::UNIX_EPOCH),
            searches: Kept::default(),
            films: Kept::default(),
            series: Kept::default(),
        }
    }

    /// A series as it is now, not as it was kept.
    pub async fn latest_series(&self, id: u64) -> Result<Option<Series>, ProviderError> {
        self.turn().await;
        let series = self.provider.series(id).await?;
        self.series.keep(id, &series, self.clock.now());
        Ok(series)
    }

    async fn turn(&self) {
        let turn = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let now = self.clock.now();
            // A clock set back must not make the requests wait for the old time.
            let turn = if *next > now + Duration::from_secs(1) {
                now
            } else {
                (*next).max(now)
            };
            *next = turn + BETWEEN_REQUESTS;
            turn
        };
        self.clock.sleep_until(turn).await;
    }
}

impl<P: Provider, C: Clock> Provider for Polite<P, C> {
    async fn search(&self, query: &Query) -> Result<Vec<Candidate>, ProviderError> {
        if let Some(kept) = self.searches.get(query, self.clock.now()) {
            return Ok(kept);
        }
        self.turn().await;
        let found = self.provider.search(query).await?;
        self.searches.keep(query.clone(), &found, self.clock.now());
        Ok(found)
    }

    async fn by_imdb(&self, id: &str) -> Result<Option<EntryId>, ProviderError> {
        self.turn().await;
        self.provider.by_imdb(id).await
    }

    async fn film(&self, id: u64) -> Result<Option<Film>, ProviderError> {
        if let Some(kept) = self.films.get(&id, self.clock.now()) {
            return Ok(kept);
        }
        self.turn().await;
        let film = self.provider.film(id).await?;
        self.films.keep(id, &film, self.clock.now());
        Ok(film)
    }

    async fn series(&self, id: u64) -> Result<Option<Series>, ProviderError> {
        match self.series.get(&id, self.clock.now()) {
            Some(kept) => Ok(kept),
            None => self.latest_series(id).await,
        }
    }

    async fn seasons(&self, id: u64, numbers: &[u16]) -> Result<Vec<Season>, ProviderError> {
        self.turn().await;
        self.provider.seasons(id, numbers).await
    }

    async fn picture(
        &self,
        id: &PictureId,
        used_as: PictureUse,
    ) -> Result<Option<Vec<u8>>, ProviderError> {
        self.turn().await;
        self.provider.picture(id, used_as).await
    }
}

/// Recent answers.
struct Kept<K, V>(Mutex<HashMap<K, (SystemTime, V)>>);

impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Eq + Hash, V: Clone> Kept<K, V> {
    fn get(&self, key: &K, now: SystemTime) -> Option<V> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, value) = kept.get(key)?;
        is_recent(*at, now).then(|| value.clone())
    }

    fn keep(&self, key: K, value: &V, now: SystemTime) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= MOST_KEPT {
            kept.retain(|_, (at, _)| is_recent(*at, now));
        }
        if kept.len() >= MOST_KEPT {
            kept.clear();
        }
        kept.insert(key, (now, value.clone()));
    }
}

fn is_recent(at: SystemTime, now: SystemTime) -> bool {
    now.duration_since(at).is_ok_and(|age| age < KEEP)
}
