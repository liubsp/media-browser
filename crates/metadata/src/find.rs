//! Asks a provider until one entry convinces.

use tracing::{debug, info};

use crate::clean::Name;
use crate::score::{ENOUGH, score_names};
use crate::searches::{names, searches};
use crate::{
    Candidate, Clues, Entry, EntryId, EntryKind, ExternalId, Kind, Provider, ProviderError, Score,
};

/// Two entries closer than this are nearly equal.
const CLEARLY: i32 = 13;
/// Of two nearly equal entries one wins if this many times more people know it, and at least [`KNOWN`].
const FAR_BETTER_KNOWN: u32 = 20;
const KNOWN: u32 = 100;
/// How many entries are looked at closely for one film or series.
const MAX_PAGES: usize = 8;
/// How many of them, after one search, whose known titles don't fit. The search may have found them by another title.
const MAX_DOUBTFUL: usize = 3;
/// How many seasons are fetched at once.
const SEASONS_AT_ONCE: usize = 10;

/// The entry behind a film or series, and why it is that one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// A series comes with the episodes of all its seasons.
    pub entry: Entry,
    pub score: Score,
}

/// Looks for the entry the clues describe. `None` means that no entry convinces, or that two do.
pub async fn find(provider: &impl Provider, clues: &Clues) -> Result<Option<Match>, ProviderError> {
    let mut hunt = Hunt {
        provider,
        clues,
        names: names(clues),
        seen: Vec::new(),
        pages: 0,
    };
    let what = clues.titles.first().map_or("", String::as_str);
    if let Some(entry) = hunt.by_id().await? {
        let score = hunt.score(&entry.candidate());
        info!("{what:?} is {:?} by the id in its name", entry.title());
        return hunt.complete(entry, score).await.map(Some);
    }
    for query in searches(clues) {
        for candidate in provider.search(&query).await? {
            hunt.add(candidate);
        }
        hunt.look_closer().await?;
        if let Verdict::Clear(at) = hunt.verdict(false) {
            return hunt.take(at, what).await.map(Some);
        }
    }
    if let Verdict::Clear(at) = hunt.verdict(true) {
        return hunt.take(at, what).await.map(Some);
    }
    hunt.explain_nothing(what);
    Ok(None)
}

struct Hunt<'a, P> {
    provider: &'a P,
    clues: &'a Clues,
    names: Vec<(usize, Name)>,
    seen: Vec<Seen>,
    /// Entries looked at closely.
    pages: usize,
}

struct Seen {
    candidate: Candidate,
    score: Score,
    /// The entry's own page, once fetched.
    entry: Option<Entry>,
    is_gone: bool,
}

impl Seen {
    fn is_doubtful(&self) -> bool {
        self.score.evidence[0].points <= 0
    }
}

enum Verdict {
    Clear(usize),
    Open,
}

impl<P: Provider> Hunt<'_, P> {
    async fn by_id(&self) -> Result<Option<Entry>, ProviderError> {
        for id in &self.clues.ids {
            let entries = match id {
                ExternalId::Imdb(id) => self.provider.by_imdb(id).await?.into_iter().collect(),
                ExternalId::Tmdb(id) => match self.clues.kind {
                    Kind::Film => vec![EntryId::Film(*id)],
                    Kind::Series => vec![EntryId::Series(*id)],
                    Kind::Unsure => vec![EntryId::Film(*id), EntryId::Series(*id)],
                },
            };
            let mut best: Option<(i32, Entry)> = None;
            for id in entries {
                if let Some(entry) = self.page(id).await? {
                    let points = self.score(&entry.candidate()).points();
                    if best.as_ref().is_none_or(|(most, _)| points > *most) {
                        best = Some((points, entry));
                    }
                }
            }
            if let Some((_, entry)) = best {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    async fn page(&self, id: EntryId) -> Result<Option<Entry>, ProviderError> {
        Ok(match id {
            EntryId::Film(id) => self.provider.film(id).await?.map(Entry::Film),
            EntryId::Series(id) => self.provider.series(id).await?.map(Entry::Series),
        })
    }

    fn score(&self, candidate: &Candidate) -> Score {
        score_names(self.clues, &self.names, candidate)
    }

    fn add(&mut self, candidate: Candidate) {
        if self
            .seen
            .iter()
            .all(|seen| seen.candidate.id != candidate.id)
        {
            let score = self.score(&candidate);
            self.seen.push(Seen {
                candidate,
                score,
                entry: None,
                is_gone: false,
            });
        }
    }

    /// Fetches the pages of those entries that may win or stand in the way of the best one. Only a page tells the other
    /// titles, the length and the episodes.
    async fn look_closer(&mut self) -> Result<(), ProviderError> {
        let mut doubtful = 0;
        while self.pages < MAX_PAGES {
            let best = self
                .seen
                .iter()
                .filter(|seen| seen.entry.is_some())
                .map(|seen| seen.score.points())
                .max()
                .unwrap_or(0);
            let next = self
                .seen
                .iter()
                .enumerate()
                .filter(|(_, seen)| seen.entry.is_none() && !seen.is_gone)
                .filter(|(_, seen)| doubtful < MAX_DOUBTFUL || !seen.is_doubtful())
                .map(|(at, seen)| (self.promise(seen), at))
                .filter(|(promise, _)| *promise > best.max(ENOUGH) - CLEARLY)
                .max_by_key(|(promise, at)| (*promise, std::cmp::Reverse(*at)));
            let Some((_, at)) = next else { break };
            self.pages += 1;
            doubtful += usize::from(self.seen[at].is_doubtful());
            match self.page(self.seen[at].candidate.id).await? {
                Some(entry) => {
                    self.seen[at].candidate = entry.candidate();
                    self.seen[at].score = self.score(&self.seen[at].candidate);
                    self.seen[at].entry = Some(entry);
                }
                None => self.seen[at].is_gone = true,
            }
        }
        Ok(())
    }

    /// The points an entry may reach once its page is known.
    fn promise(&self, seen: &Seen) -> i32 {
        let length = if self.clues.running_time.is_some() {
            20
        } else {
            0
        };
        let episodes = match seen.candidate.id.kind() {
            EntryKind::Series if !self.clues.episodes.is_empty() => 15,
            _ => 0,
        };
        // The search found it by one of its titles, maybe by one it doesn't show.
        let title = 40 - seen.score.evidence[0].points.min(40);
        seen.score.points() + title + length + episodes
    }

    fn verdict(&self, is_last: bool) -> Verdict {
        let mut ranked: Vec<(usize, &Seen)> = self
            .seen
            .iter()
            .enumerate()
            .filter(|(_, seen)| seen.entry.is_some())
            .collect();
        ranked.sort_by_key(|(_, seen)| std::cmp::Reverse(seen.score.points()));
        let Some(&(first, best)) = ranked.first() else {
            return Verdict::Open;
        };
        if best.score.points() < ENOUGH {
            return Verdict::Open;
        }
        // Another name that nothing explains yet may lead elsewhere.
        if !is_last && !best.score.is_backed && self.names.len() > 1 {
            return Verdict::Open;
        }
        let near: Vec<(usize, &Seen)> = ranked
            .iter()
            .copied()
            .filter(|(_, other)| best.score.points() - other.score.points() < CLEARLY)
            .collect();
        if near.len() == 1 {
            return Verdict::Clear(first);
        }
        let known = near
            .iter()
            .filter(|(_, seen)| seen.score.points() >= ENOUGH)
            .max_by_key(|(_, seen)| seen.candidate.votes);
        match known {
            Some((at, seen))
                if seen.candidate.votes >= KNOWN
                    && near.iter().all(|(other, rival)| {
                        other == at
                            || rival.score.by_title == seen.score.by_title
                                && rival.candidate.votes.saturating_mul(FAR_BETTER_KNOWN)
                                    <= seen.candidate.votes
                    }) =>
            {
                Verdict::Clear(*at)
            }
            _ => Verdict::Open,
        }
    }

    async fn take(&mut self, at: usize, what: &str) -> Result<Match, ProviderError> {
        let seen = self.seen.swap_remove(at);
        let entry = seen.entry.expect("only entries with their page are taken");
        info!(
            "{what:?} is {:?} ({}): {}",
            entry.title(),
            entry.year().unwrap_or_default(),
            seen.score
        );
        self.complete(entry, seen.score).await
    }

    async fn complete(&self, mut entry: Entry, score: Score) -> Result<Match, ProviderError> {
        if let Entry::Series(series) = &mut entry {
            fetch_episodes(self.provider, series).await?;
        }
        Ok(Match { entry, score })
    }

    fn explain_nothing(&self, what: &str) {
        let mut ranked: Vec<&Seen> = self.seen.iter().collect();
        ranked.sort_by_key(|seen| std::cmp::Reverse(seen.score.points()));
        info!(
            "nothing convincing for {what:?} among {} entries",
            ranked.len()
        );
        for seen in ranked.iter().take(3) {
            debug!(
                "{what:?} may be {:?} ({}): {}",
                seen.candidate.title,
                seen.candidate.year.unwrap_or_default(),
                seen.score
            );
        }
    }
}

/// Fills in the episodes of all seasons.
pub(crate) async fn fetch_episodes(
    provider: &impl Provider,
    series: &mut crate::Series,
) -> Result<(), ProviderError> {
    let numbers: Vec<u16> = series.seasons.iter().map(|season| season.number).collect();
    for numbers in numbers.chunks(SEASONS_AT_ONCE) {
        for season in provider.seasons(series.id, numbers).await? {
            if let Some(kept) = series
                .seasons
                .iter_mut()
                .find(|kept| kept.number == season.number)
            {
                *kept = season;
            }
        }
    }
    Ok(())
}
