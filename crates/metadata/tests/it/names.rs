//! The table of messy names: how many are found, and that nothing wrong is taken.

use std::time::Duration;

use media_browser_metadata::*;
use serde::Deserialize;

use crate::world::World;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub name: String,
    titles: Vec<String>,
    #[serde(default)]
    year: u16,
    #[serde(default)]
    m: u64,
    #[serde(default = "film")]
    kind: Kind,
    #[serde(default)]
    eps: Vec<(u16, u16)>,
    #[serde(default)]
    country: String,
    is: String,
    #[serde(default)]
    at: u16,
}

fn film() -> Kind {
    Kind::Film
}

impl Row {
    pub fn clues(&self) -> Clues {
        Clues {
            titles: self.titles.clone(),
            year: (self.year > 0).then_some(self.year),
            kind: self.kind,
            running_time: (self.m > 0).then(|| Duration::from_secs(self.m * 60)),
            episodes: self.eps.clone(),
            country: (!self.country.is_empty()).then(|| self.country.clone()),
            ids: Vec::new(),
            other: None,
        }
    }

    pub fn right(&self) -> Option<(&str, u16)> {
        (!self.is.is_empty()).then_some((self.is.as_str(), self.at))
    }
}

#[derive(Default)]
pub struct Tally {
    right: usize,
    missed: Vec<String>,
    wrong: Vec<String>,
    most_searches: usize,
}

impl Tally {
    async fn of(rows: &[Row], right_is_missing: bool) -> Self {
        Self::of_world(rows, right_is_missing, &|without| match without {
            Some((title, year)) => World::full().without(title, year),
            None => World::full(),
        })
        .await
    }

    pub async fn of_world(
        rows: &[Row],
        right_is_missing: bool,
        world: &dyn Fn(Option<(&str, u16)>) -> World,
    ) -> Self {
        let mut tally = Self::default();
        for row in rows {
            let (world, expected) = match row.right() {
                Some((title, year)) if right_is_missing => (world(Some((title, year))), None),
                right => (world(None), right),
            };
            let found = find(&world, &row.clues()).await.unwrap();
            let entry = found
                .as_ref()
                .map(|found| (found.entry.title(), found.entry.year().unwrap()));
            tally.most_searches = tally.most_searches.max(world.searches());
            match found.as_ref() {
                _ if entry == expected => tally.right += 1,
                None => tally
                    .missed
                    .push(format!("{}\n    {:#?}", row.name, world.asked())),
                Some(found) => {
                    tally
                        .wrong
                        .push(format!("{}: {entry:?} by {}", row.name, found.score));
                }
            }
        }
        tally
    }

    /// Prints the outcome and gives the share of right answers in percent.
    pub fn report(&self, what: &str) -> usize {
        let all = self.right + self.missed.len() + self.wrong.len();
        println!("{what}: {} of {all} right", self.right);
        for missed in &self.missed {
            println!("  missed {missed}");
        }
        for wrong in &self.wrong {
            println!("  WRONG {wrong}");
        }
        100 * self.right / all
    }
}

/// `at_least` guards the share reached. That nothing wrong is taken comes first and costs some of it: most names missed tell
/// no year, and the file is a few percent shorter than the film, as television in Europe shows films.
async fn check(rows: &str, at_least: usize) {
    let rows: Vec<Row> = ron::from_str(rows).expect("a table of names");
    let present = Tally::of(&rows, false).await;
    let missing = Tally::of(&rows, true).await;
    let share = present.report("the right entry is there");
    missing.report("the right entry is missing");
    assert!(
        present.wrong.is_empty() && missing.wrong.is_empty(),
        "wrong entries were taken"
    );
    assert!(share >= at_least, "only {share} % found");
    assert!(present.most_searches <= MAX_SEARCHES && missing.most_searches <= MAX_SEARCHES);
}

#[tokio::test]
async fn messy_names_lead_to_their_entries_and_never_to_wrong_ones() {
    check(include_str!("../names.ron"), 88).await;
}

#[tokio::test]
async fn names_not_used_for_tuning_do_nearly_as_well() {
    check(include_str!("../names_unseen.ron"), 80).await;
}
