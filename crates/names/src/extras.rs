//! Which videos are samples, trailers and other bonus material.

use hunch::Property;

use crate::folders::film_in;
use crate::name::{
    Reading, after_title, ends_in_title, has_word, is_title, readable, same_title, season_folder,
};
use crate::{Video, patterns as pattern};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Bonus,
    /// It could be bonus material or a film of that name.
    Doubt,
    No,
}

impl Video<'_> {
    /// What the folders say. "Extras" beside a film holds extras; on a shelf it is a series or a shelf itself.
    pub fn by_folder(&self, own: &Reading) -> Verdict {
        let mut verdict = Verdict::No;
        for (at, folder) in self.folders.iter().enumerate() {
            let samples = pattern::SAMPLES_FOLDER.is_match(folder);
            let bonus = samples || pattern::BONUS_FOLDER.is_match(folder);
            if !bonus && !pattern::EXTRAS_FOLDER.is_match(folder) {
                continue;
            }
            let named_so = same_title(&own.title, folder);
            if named_so && pattern::NUMBERED.is_match(self.stem) {
                continue;
            }
            let above = &self.folders[..at];
            let parent = above
                .iter()
                .rfind(|parent| !pattern::is_quality(parent))
                .filter(|parent| !pattern::is_shelf(parent));
            let of_a_work = parent.is_some_and(|parent| {
                pattern::NUMBERED.is_match(parent) || film_in(parent).is_some_and(|film| film.sure)
            }) || above.iter().any(|folder| season_folder(folder).is_some());
            if of_a_work {
                return Verdict::Bonus;
            }
            if pattern::SHORTS_FOLDER.is_match(folder) {
                continue;
            }
            if self
                .folders
                .get(at + 1)
                .is_some_and(|next| season_folder(next).is_some())
            {
                if parent.is_some() {
                    verdict = Verdict::Doubt;
                }
                continue;
            }
            let on_its_own = named_so || own.year().is_some();
            match parent {
                None if bonus && named_so => verdict = Verdict::Doubt,
                None if bonus && !samples && on_its_own => {}
                _ if bonus => return Verdict::Bonus,
                _ if on_its_own => {}
                Some(_)
                    if pattern::MARK
                        .captures(self.stem)
                        .is_some_and(|found| found.name("rest").is_none()) =>
                {
                    return Verdict::Bonus;
                }
                _ => verdict = Verdict::Doubt,
            }
        }
        verdict
    }

    /// What the file's own name says, for a file that doesn't bear the title of its folder's film.
    pub fn by_name(&self, own: &Reading) -> Verdict {
        if pattern::ADVERT.is_match(self.stem)
            || pattern::SAMPLE_START.is_match(self.stem)
            || pattern::SAMPLE_OF_GROUP.is_match(self.stem)
        {
            return Verdict::Bonus;
        }
        let name = readable(self.stem);
        let season = self.folder_season().is_some();
        let folder = Beside {
            title: if season {
                self.folder_series().map(|series| series.title)
            } else {
                self.folder_title()
            }
            .unwrap_or_default(),
            season,
            sure_year: self
                .folder_film()
                .filter(|film| film.sure)
                .map(|film| film.year),
        };
        let numbered = pattern::NUMBERED.is_match(self.stem)
            || pattern::COUNTED.is_match(self.stem)
                && (season
                    || folder.sure_year.is_none()
                        && pattern::STARTS_WITH_COUNT.is_match(self.stem));

        // hunch's title is no help: it lacks some of these words.
        let undated = pattern::YEAR_END.replace(&name, "");
        let verdicts = [self.stem, &name, &undated].map(|name| folder.mark(name, own, numbered));
        if folder.has_tight_mark(self.stem, numbered) {
            return Verdict::Bonus;
        }
        if verdicts.contains(&Verdict::Bonus) {
            return Verdict::Bonus;
        }
        if !numbered
            && !folder.season
            && let Some(making) = pattern::MAKING_OF.find(&name)
            && !pattern::MAKING_OF.is_match(&folder.title)
        {
            let of = after_title(&name[making.end()..], &folder.title).is_some();
            if of || folder.holds(own) {
                return Verdict::Bonus;
            }
            if own.year().is_none() {
                return Verdict::Doubt;
            }
        }
        if !numbered && let Some(start) = pattern::MARK_START.captures(self.stem) {
            if is_title(&start["rest"], &folder.title) {
                return Verdict::Bonus;
            }
            if &start["separator"] == "-" {
                return Verdict::Doubt;
            }
        }
        if folder.holds(own) && pattern::BONUS_START.is_match(&name) {
            return Verdict::Bonus;
        }
        // Anywhere else in a name beside a film, such a word at least keeps it from passing for the film.
        let holds_mark = pattern::ANY_MARK.is_match(self.stem)
            && !pattern::ANY_MARK.is_match(&folder.title)
            && !numbered
            && folder.holds(own);
        if holds_mark || verdicts.contains(&Verdict::Doubt) {
            return Verdict::Doubt;
        }
        // hunch also calls an original video, a special or a "final" without a number an extra, and takes "PV" for a
        // preview outside the releases that use it so.
        match &*own.first(Property::EpisodeDetails) {
            _ if !own.is_extra() || numbered => Verdict::No,
            "NCOP" | "NCED" => Verdict::Bonus,
            "OP" | "ED" | "PV" | "CM" | "Menu" if self.stem.starts_with('[') => Verdict::Bonus,
            _ => Verdict::Doubt,
        }
    }
}

/// What a file lies beside, as far as its folder tells.
struct Beside {
    title: String,
    /// Whether it lies in a season's folder.
    season: bool,
    /// The film's year, for a folder that surely holds one film.
    sure_year: Option<Option<u16>>,
}

impl Beside {
    /// Whether the folder surely holds one film, and the file's name doesn't give another year.
    fn holds(&self, own: &Reading) -> bool {
        self.sure_year
            .is_some_and(|year| own.year().is_none() || own.year() == year)
    }

    /// Whether the file is named like `Film-trailer`. Other words than that could be a title's, as in
    /// `the-last-interview`, unless there is something for them to belong to.
    fn has_tight_mark(&self, stem: &str, numbered: bool) -> bool {
        let of_title = |word: &str| has_word(&self.title, word) && ends_in_title(stem, &self.title);
        pattern::TIGHT_MARK.captures(stem).is_some_and(|found| {
            if of_title(&found["word"]) {
                return false;
            }
            self.season
                || self.sure_year.is_some()
                || numbered
                || has_word("sample trailer", &found["word"])
                || is_title(&found["rest"], &self.title)
        })
    }

    /// Whether `name` ends in a word such as "sample" or "trailer", and what that means.
    fn mark(&self, name: &str, own: &Reading, numbered: bool) -> Verdict {
        let Some(found) = pattern::MARK.captures(name) else {
            return Verdict::No;
        };
        let group = |name| found.name(name).map_or("", |found| found.as_str());
        let (rest, separator, word) = (group("rest"), group("separator"), group("word"));
        let sample = has_word("sample", word);
        if numbered {
            // Any other word is the episode's title.
            let marked = sample && pattern::RELEASE_END.is_match(rest);
            return if marked { Verdict::Bonus } else { Verdict::No };
        }
        if !self.title.is_empty() {
            // `Amber Trailer` in "Amber"; `Free Sample` in "Free Sample" is no mark.
            let behind = after_title(rest, &self.title).is_some_and(|between| {
                between.is_empty() || self.season || self.sure_year.is_some()
            });
            if behind {
                return Verdict::Bonus;
            }
            if has_word(&self.title, word) {
                return Verdict::No;
            }
        }
        if rest.is_empty() {
            return if self.holds(own) {
                Verdict::Bonus
            } else if own.year().is_some() {
                Verdict::No
            } else if pattern::CLEAR_MARK.is_match(word) {
                Verdict::Bonus
            } else {
                Verdict::Doubt
            };
        }
        let small = word.chars().all(char::is_lowercase);
        if sample && small && matches!(separator, "." | "_")
            || sample && pattern::RELEASE_END.is_match(rest)
            || separator.contains(['(', '['])
            || pattern::YEAR_OR_TAG_END.is_match(rest)
            || pattern::PHRASE_END.is_match(rest) && has_word("trailer", word)
            || self.holds(own) && own.year().is_none() && pattern::CLEAR_MARK.is_match(word)
        {
            return Verdict::Bonus;
        }
        let article = matches!(&*rest.to_lowercase(), "the" | "a" | "an");
        if own.year().is_some() || article {
            Verdict::No
        } else {
            Verdict::Doubt
        }
    }
}
