//! Which videos are samples, trailers and other bonus material.

use hunch::Property;

use crate::folders::film_in;
use crate::marks::is_numbered;
use crate::name::{
    Reading, after_title, behind_year, cut_edition, ends_in_title, has_word, is_title, readable,
    same_title, season_folder,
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
            if named_so && is_numbered(self.stem) {
                continue;
            }
            let above = &self.folders[..at];
            let parent = above.iter().rfind(|parent| !pattern::is_quality(parent));
            let parent = parent.filter(|parent| !pattern::is_shelf(parent));
            let is_work = |folder: &String| {
                is_numbered(folder) || film_in(folder).is_some_and(|film| film.sure)
            };
            let is_season = |folder: &String| season_folder(folder).is_some();
            let of_a_work = parent.is_some_and(is_work) || above.iter().any(is_season);
            if of_a_work {
                return Verdict::Bonus;
            }
            if pattern::SHORTS_FOLDER.is_match(folder) {
                continue;
            }
            if self.folders.get(at + 1).is_some_and(is_season) {
                if parent.is_some() {
                    verdict = Verdict::Doubt;
                }
                continue;
            }
            let on_its_own = named_so || own.year.is_some();
            // `Extras/Trailer.mkv`
            let mark = pattern::MARK.captures(self.stem);
            let only_mark = mark.is_some_and(|found| found.name("rest").is_none());
            match parent {
                None if bonus && named_so => verdict = Verdict::Doubt,
                None if bonus && !samples && on_its_own => {}
                _ if bonus => return Verdict::Bonus,
                _ if on_its_own => {}
                Some(_) if only_mark => return Verdict::Bonus,
                _ => verdict = Verdict::Doubt,
            }
        }
        verdict
    }

    /// What the file's own name says, for a file that doesn't bear the title of its folder's film.
    pub fn by_name(&self, own: &Reading) -> Verdict {
        if pattern::ADVERT.is_match(self.stem) || pattern::SAMPLE_START.is_match(self.stem) {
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
        let numbered = is_numbered(self.stem) || pattern::COUNTED.is_match(self.stem) && season;

        // hunch's title is no help: it lacks some of these words.
        let mut undated = pattern::YEAR_END.replace(&name, "").into_owned();
        cut_edition(&mut undated, true);
        let verdicts = [self.stem, &name, &undated].map(|name| folder.mark(name, own, numbered));
        if folder.has_tight_mark(self.stem, numbered) {
            return Verdict::Bonus;
        }
        if verdicts.contains(&Verdict::Bonus) || !numbered && self.is_marked_behind(own, &folder) {
            return Verdict::Bonus;
        }
        if !numbered
            && let Some(start) = pattern::MARK_START.captures(&name)
            && !pattern::MARK_BEHIND.is_match(&folder.title)
        {
            if folder.holds(own) || after_title(&start["rest"], &folder.title).is_some() {
                return Verdict::Bonus;
            }
            let making = start.name("making").is_some();
            if own.year.is_none() && (making || &start["separator"] == "-") {
                return Verdict::Doubt;
            }
        }
        if verdicts.contains(&Verdict::Doubt) {
            return Verdict::Doubt;
        }
        // hunch also calls an original video, a special or a "final" without a number an extra, and takes "PV" for a
        // preview outside the releases that use it so.
        let details = own.found.first(Property::EpisodeDetails);
        match details.unwrap_or_default() {
            _ if !own.found.is_extra() || numbered => Verdict::No,
            "NCOP" | "NCED" => Verdict::Bonus,
            "OP" | "ED" | "PV" | "CM" | "Menu" if self.stem.starts_with('[') => Verdict::Bonus,
            _ => Verdict::Doubt,
        }
    }

    /// Whether a mark stands anywhere behind the film's year or its folder's title: `Harbour (2019) Trailer HD`. Words
    /// that an ordinary title may hold count only where it surely is one film's.
    fn is_marked_behind(&self, own: &Reading, folder: &Beside) -> bool {
        let of_year = behind_year(self.stem, own.year);
        let of_title = after_title(self.stem, &folder.title);
        let sure =
            |clear: bool| clear || of_year.is_some() || folder.sure_year.is_some() || folder.season;
        let of_title = of_title.filter(|_| of_year.is_none() || folder.sure_year.is_some());
        of_year.into_iter().chain(of_title).any(|rest| {
            pattern::MARK_BEHIND
                .captures_iter(rest)
                .any(|found| found.name("with").is_none() && sure(found.name("clear").is_some()))
        })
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
            .is_some_and(|year| own.year.is_none() || own.year == year)
    }

    /// Whether the file is named like `Film-trailer`. Other words than that could be a title's, as in
    /// `the-last-interview`, unless there is something for them to belong to.
    fn has_tight_mark(&self, stem: &str, numbered: bool) -> bool {
        pattern::TIGHT_MARK.captures(stem).is_some_and(|found| {
            // `grp-the-free-sample`
            if has_word(&self.title, &found["word"]) && ends_in_title(stem, &self.title) {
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
        // `Free Sample` in "Free Sample"
        if has_word(&self.title, word) {
            return Verdict::No;
        }
        if rest.is_empty() {
            let alone = own.year.is_none() && pattern::SAMPLES_FOLDER.is_match(word);
            let of_season = self.season && pattern::CLEAR_MARK.is_match(word);
            return match own.year {
                _ if alone || of_season || self.holds(own) => Verdict::Bonus,
                Some(_) => Verdict::No,
                None => Verdict::Doubt,
            };
        }
        let small = word.chars().all(char::is_lowercase);
        if sample && small && matches!(separator, "." | "_")
            || separator.contains(['(', '['])
            || pattern::PHRASE_END.is_match(rest) && has_word("trailer", word)
        {
            return Verdict::Bonus;
        }
        let article = matches!(&*rest.to_lowercase(), "the" | "a" | "an");
        if own.year.is_some() || article {
            Verdict::No
        } else {
            Verdict::Doubt
        }
    }
}
