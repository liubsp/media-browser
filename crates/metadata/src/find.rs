//! Asks a provider until one entry convinces.

use std::cmp::Reverse;

use tracing::{debug, info};

use crate::score::{ENOUGH, View, best_case, contradicts, score_views};
use crate::searches::{searches, views};
use crate::{Candidate, Clues, Entry, EntryId, ExternalId, Kind, Provider, ProviderError, Score};

/// Two entries closer than this are nearly equal.
const CLEARLY: i32 = 13;
/// Of two nearly equal entries one wins if this many times more people know it, and at least [`KNOWN`].
const FAR_BETTER_KNOWN: u32 = 100;
const KNOWN: u32 = 100;
/// How many entries are looked at closely for one video: about what two searches give.
const MAX_PAGES: usize = 40;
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
        views: views(clues),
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
        let found = provider.search(&query).await?;
        debug!("{what:?}: {} results for {query}", found.len());
        for candidate in found {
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
    info!(
        "nothing convincing for {what:?} among {} entries",
        hunt.seen.len()
    );
    hunt.explain_others(what);
    Ok(None)
}

struct Hunt<'a, P> {
    provider: &'a P,
    clues: &'a Clues,
    /// The ways to read the name.
    views: Vec<View>,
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
    /// The most points it may have once its page is known.
    promise: i32,
}

impl Seen {
    /// Whether it is so much better known than `rival` that a name both share means this one.
    fn outshines(&self, rival: &Self) -> bool {
        let (votes, of_rival) = (self.candidate.votes, rival.candidate.votes);
        votes >= KNOWN && of_rival.saturating_mul(FAR_BETTER_KNOWN) <= votes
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
            // TMDB numbers films and series apart, so the number alone may mean either.
            let is_vague = entries.len() > 1;
            let mut best: Option<(i32, Entry)> = None;
            for id in entries {
                if let Some(entry) = self.page(id).await? {
                    let candidate = entry.candidate();
                    let score = self.score(&candidate);
                    let is_wrong = if is_vague {
                        !score.has_title()
                    } else {
                        self.views
                            .iter()
                            .all(|(clues, names)| contradicts(clues, names, &candidate))
                    };
                    if is_wrong {
                        info!(
                            "the id {id:?} in a name is that of {:?}, passed over",
                            candidate.title
                        );
                        continue;
                    }
                    let points = score.points();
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
        score_views(&self.views, candidate)
    }

    fn add(&mut self, candidate: Candidate) {
        if self
            .seen
            .iter()
            .all(|seen| seen.candidate.id != candidate.id)
        {
            let score = self.score(&candidate);
            let promises = self
                .views
                .iter()
                .map(|(clues, names)| best_case(clues, names, &candidate).points());
            let promise = promises.max().unwrap_or(0);
            self.seen.push(Seen {
                promise,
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
        while self.pages < MAX_PAGES {
            // First those whose known title fits; their pages may settle it.
            let next = (0..self.seen.len())
                .filter(|at| self.may_matter(&self.seen[*at]))
                .max_by_key(|&at| (self.seen[at].score.points(), Reverse(at)));
            let Some(at) = next else { break };
            self.pages += 1;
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

    /// Whether an entry's page isn't known yet and could change which entry is taken.
    fn may_matter(&self, seen: &Seen) -> bool {
        if seen.entry.is_some() || seen.is_gone || seen.promise < ENOUGH {
            return false;
        }
        let Some(best) = self.best() else { return true };
        let lead = best.score.points() - seen.promise;
        // With one name only, both would be called by the same.
        let is_outshone = self.has_one_name() && best.outshines(seen) && lead > -CLEARLY;
        // Of two ways to read the name, each may lead to an entry of its own.
        (lead < CLEARLY || self.views.len() > 1) && !is_outshone
    }

    fn has_one_name(&self) -> bool {
        matches!(&self.views[..], [(_, names)] if names.len() == 1)
    }

    /// The entry with the most points of those that may be taken.
    fn best(&self) -> Option<&Seen> {
        self.seen
            .iter()
            .filter(|seen| seen.entry.is_some() && seen.score.is_enough())
            .max_by_key(|seen| seen.score.points())
    }

    fn verdict(&self, is_last: bool) -> Verdict {
        let Some(best) = self.best() else {
            return Verdict::Open;
        };
        // Another name that nothing explains yet may lead elsewhere.
        if !is_last && !best.score.is_backed && !self.has_one_name() {
            return Verdict::Open;
        }
        // Of two ways to read the name, neither is likelier, so there may be only one entry for both.
        if self.views.len() > 1 {
            let opened = self.seen.iter().filter(|seen| seen.entry.is_some());
            if !is_last || opened.filter(|seen| seen.score.is_enough()).count() > 1 {
                return Verdict::Open;
            }
        }
        if self.seen.iter().any(|seen| self.may_matter(seen)) {
            return Verdict::Open;
        }
        let points = best.score.points();
        let near = || {
            self.seen.iter().enumerate().filter(move |(_, seen)| {
                seen.entry.is_some() && points - seen.score.points() < CLEARLY
            })
        };
        let known = near()
            .filter(|(_, seen)| seen.score.is_enough())
            .max_by_key(|(_, seen)| seen.candidate.votes);
        match known {
            Some((at, known))
                if near().all(|(other, rival)| {
                    other == at
                        || rival.score.by_title == known.score.by_title && known.outshines(rival)
                }) =>
            {
                Verdict::Clear(at)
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
        self.explain_others(what);
        self.complete(entry, seen.score).await
    }

    async fn complete(&self, mut entry: Entry, score: Score) -> Result<Match, ProviderError> {
        if let Entry::Series(series) = &mut entry {
            fetch_episodes(self.provider, series).await?;
        }
        Ok(Match { entry, score })
    }

    /// Tells of the entries not taken: the nearest ones, and how many could have come close but were never looked at.
    fn explain_others(&self, what: &str) {
        let mut ranked: Vec<&Seen> = self.seen.iter().collect();
        ranked.sort_by_key(|seen| Reverse(seen.score.points()));
        for seen in ranked.iter().take(3) {
            let state = if seen.score.is_enough() {
                "convinces but for its rivals"
            } else {
                "doesn't convince"
            };
            debug!(
                "{what:?}: {:?} ({}) {state}, {}",
                seen.candidate.title,
                seen.candidate.year.unwrap_or_default(),
                seen.score
            );
        }
        let unseen = |seen: &&Seen| seen.entry.is_none() && !seen.is_gone && seen.promise >= ENOUGH;
        let unseen = self.seen.iter().filter(unseen).count();
        if unseen > 0 {
            debug!("{what:?}: {unseen} other results were not looked at closely");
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
