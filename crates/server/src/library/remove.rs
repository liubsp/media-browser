//! Deletes videos from the disk, with what belongs to them. Nothing else in the server deletes any file of the owner's.
//!
//! First a plan is made, which names every file that would go. It is carried out only as long as the disk still holds
//! just that. No path ever comes from a request: that names a video or a series, and the plan it answers.

mod carry;
mod disk;
mod emptied;
mod kinds;
mod survey;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use media_browser_names::Recognised;
use tokio::time::{Instant, timeout_at};

use self::carry::Carried;
use self::disk::Place;
pub(super) use self::emptied::{Emptied, keep_trying};
use self::survey::{Going, Known, Role, Survey, View, What, survey};
use super::catalogue::{Catalogue, Item, SeriesId};
use super::identity::Finished;
use super::{Inner, Library};
use crate::link::MediaId;

/// How long the disks may take to tell what would go. The pages wait for half a minute.
const SURVEY_LIMIT: Duration = Duration::from_secs(20);

/// How many names a question has room for on a TV.
const MOST_NAMES: usize = 3;

/// What is to be deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Video(MediaId),
    /// All of its episodes, or those of one season.
    Series(SeriesId, Option<u16>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// There is no such video.
    Missing,
    /// Its disk is away, or the server may not delete there.
    Forbidden,
    /// The disk holds something else than the plan says.
    Changed,
}

/// Exactly what a deletion takes.
pub struct Plan {
    target: Target,
    parts: Vec<Part>,
}

/// What lies in one root.
struct Part {
    root: usize,
    view: Arc<View>,
    survey: Survey,
}

/// What came of a deletion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    pub deleted: usize,
    /// The names of the files that stayed.
    pub refused: Vec<String>,
}

impl Plan {
    fn going(&self) -> impl Iterator<Item = (usize, &Going)> {
        let parts = self.parts.iter();
        parts.flat_map(|part| part.survey.files.iter().map(|going| (part.root, going)))
    }

    fn count(&self, what: What) -> usize {
        self.going().filter(|(_, going)| going.what == what).count()
    }

    /// How many of the videos that were asked for are there.
    pub fn videos(&self) -> usize {
        self.count(What::Asked)
    }

    pub fn subtitles(&self) -> usize {
        self.count(What::Subtitles)
    }

    /// Pictures, texts, samples and whatever else goes along.
    pub fn extras(&self) -> usize {
        self.count(What::Other)
    }

    /// The names of the first few extras: those first that are the least surely the video's.
    pub fn extra_names(&self) -> Vec<String> {
        let extras = self.going().filter(|(_, going)| going.what == What::Other);
        let mut extras: Vec<_> = extras
            .map(|(_, going)| {
                let is_own = !going.inside.starts_with(&going.behind);
                let place = kinds::place(&going.inside, is_own);
                let name = name(&going.inside);
                // `Coral.S01.1080p.WEB-GROUP.nfo` in the folder of that name.
                let folder = going.inside.parent().map(self::name).unwrap_or_default();
                (place, name.starts_with(&folder), name)
            })
            .collect();
        extras.sort();
        extras.truncate(MOST_NAMES);
        extras.into_iter().map(|(.., name)| name).collect()
    }

    pub fn bytes(&self) -> u64 {
        self.going().map(|(_, going)| going.stamp.size).sum()
    }

    /// Whether other files stay that no page shows, so that the question has to tell.
    pub fn others_stay(&self) -> bool {
        self.parts.iter().any(|p| !p.survey.staying.is_empty())
    }

    pub fn target(&self) -> Target {
        self.target
    }
}

impl Library {
    /// Whether the server may delete a video now, as far as the last scan tells.
    pub fn can_delete(&self, item: &Item) -> bool {
        self.0.read().can_delete(item)
    }

    /// What deleting this would take, as the disks tell now.
    pub async fn plan(&self, target: Target) -> Result<Plan, Refusal> {
        let plan = self.survey(target).await?;
        if plan.videos() > 0 {
            return Ok(plan);
        }
        for part in &plan.parts {
            self.0.scans[part.root].ask();
        }
        // Another version than the last scan's is for the next one.
        let is_missing = |part: &Part| part.survey.missing.len() == part.view.count_asked();
        Err(if plan.parts.iter().all(is_missing) {
            Refusal::Missing
        } else {
            Refusal::Forbidden
        })
    }

    async fn survey(&self, target: Target) -> Result<Plan, Refusal> {
        let limit = Instant::now() + SURVEY_LIMIT;
        let mut parts = Vec::new();
        for (root, view) in self.views(target)? {
            let path = view.place.root.clone();
            let look = move || {
                let view = view.with_new_rules()?;
                let survey = survey(&view)?;
                Ok((Arc::new(view), survey))
            };
            let looked = self.0.disks[root].run(path.clone(), look);
            let looked = timeout_at(limit, looked).await;
            let looked = looked.map_err(std::io::Error::from).flatten().flatten();
            let (view, survey) = looked.map_err(|error| {
                tracing::warn!("nothing can be deleted in {path:?}: {error}");
                self.0.scans[root].ask();
                Refusal::Forbidden
            })?;
            parts.push(Part { root, view, survey });
        }
        Ok(Plan { target, parts })
    }

    /// The roots in which something was asked for.
    fn views(&self, target: Target) -> Result<Vec<(usize, View)>, Refusal> {
        let asked: Vec<Arc<Item>> = match target {
            Target::Video(id) => self.item(&id).into_iter().collect(),
            Target::Series(id, only) => {
                let seasons = self.series_by_id(&id).into_iter().flat_map(|s| s.seasons);
                let seasons = seasons.filter(|s| only.is_none_or(|only| only == s.number));
                seasons.flat_map(|season| season.episodes).collect()
            }
        };
        if asked.is_empty() {
            return Err(Refusal::Missing);
        }
        let catalogue = self.0.read();
        if self.0.closing.load(Ordering::Relaxed)
            || !asked.iter().all(|item| catalogue.can_delete(item))
        {
            return Err(Refusal::Forbidden);
        }
        let with_extras = asked
            .iter()
            .all(|item| item.recognised != Recognised::Extra);
        let is_series = asked.iter().all(|item| item.series.is_some());
        let ids: HashSet<MediaId> = asked.iter().map(|item| item.id).collect();
        let mut views = BTreeMap::new();
        for item in &asked {
            let state = &catalogue.roots[item.root_index];
            let view = View {
                place: catalogue.place(item.root_index).ok_or(Refusal::Forbidden)?,
                options: Arc::clone(&self.0.options),
                known_rules: Arc::clone(&state.rules),
                rules: Arc::clone(&state.rules),
                videos: HashMap::new(),
                with_extras,
                is_series,
            };
            views.entry(item.root_index).or_insert(view);
        }
        for item in catalogue.items.values() {
            let role = if ids.contains(&item.id) {
                Role::Asked
            } else if item.recognised == Recognised::Extra {
                Role::Extra
            } else if self.can_play(item) {
                Role::Shown
            } else {
                Role::Unread
            };
            if let Some(view) = views.get_mut(&item.root_index) {
                let known = Known {
                    id: item.id,
                    version: item.version,
                    role,
                };
                view.videos.insert(item.inside.clone(), known);
            }
        }
        Ok(views.into_iter().collect())
    }

    /// Carries out a plan if it still fits. It has to run to its end, whoever asked for it.
    pub async fn remove(&self, plan: Plan) -> Result<Removed, Refusal> {
        // Closing waits for this.
        let _running = self.0.removing.read().await;
        let now = match self.survey(plan.target).await {
            // Another program may have deleted all of it, and a scan have seen that.
            Err(Refusal::Missing) => Plan {
                target: plan.target,
                parts: Vec::new(),
            },
            now => now?,
        };
        let vanished = self.compare(&plan, &now).await?;
        self.0.mark_leaving(&now)?;

        let mut done = Carried::default();
        for part in &now.parts {
            let (inner, view) = (Arc::clone(&self.0), Arc::clone(&part.view));
            let (root, survey) = (part.root, part.survey.clone());
            let gone = vanished.iter().filter(|(of, _)| *of == root);
            let gone: Vec<PathBuf> = gone.map(|(_, inside)| inside.clone()).collect();
            let work = move || carry::carry_out(&inner, root, &view, &survey, &gone);
            match self.0.disks[root]
                .run(part.view.place.root.clone(), work)
                .await
            {
                Ok(carried) => done.add(carried),
                Err(error) => tracing::error!("a deletion ended early: {error}"),
            }
        }
        self.0.catalogue_after(&now, &done.lost);
        done.log();
        Ok(Removed {
            deleted: done.deleted.len() + vanished.len(),
            refused: done.refused.iter().map(|(path, _)| name(path)).collect(),
        })
    }

    /// The files of a plan that aren't there any more, by their roots, if nothing else is different now.
    async fn compare(&self, before: &Plan, now: &Plan) -> Result<Vec<(usize, PathBuf)>, Refusal> {
        let known: HashMap<_, _> = before
            .going()
            .map(|(root, going)| ((root, &going.inside), going.stamp))
            .collect();
        let is_known = |(root, going): (usize, &Going)| {
            known.get(&(root, &going.inside)) == Some(&going.stamp)
        };
        let stay = |plan: &Plan| -> HashSet<(usize, PathBuf)> {
            let parts = plan.parts.iter();
            let staying = parts.flat_map(|p| p.survey.staying.iter().map(|s| (p.root, s.clone())));
            staying.collect()
        };
        if !now.going().all(is_known) || !stay(now).is_subset(&stay(before)) {
            return Err(Refusal::Changed);
        }

        let there: HashSet<_> = now.going().map(|(root, g)| (root, &g.inside)).collect();
        let mut vanished = Vec::new();
        for part in &before.parts {
            let files = part.survey.files.iter().map(|going| going.inside.clone());
            let gone: Vec<PathBuf> = files
                .filter(|inside| !there.contains(&(part.root, inside)))
                .collect();
            if gone.is_empty() {
                continue;
            }
            vanished.extend(gone.iter().map(|inside| (part.root, inside.clone())));
            let view = Arc::clone(&part.view);
            let is_gone = move || {
                let is_gone = |inside: &PathBuf| matches!(view.stamp(inside), Ok(None));
                gone.iter().all(is_gone) && view.place.check_root().is_ok()
            };
            let limit = Instant::now() + SURVEY_LIMIT;
            let looked = self.0.disks[part.root].run(part.view.place.root.clone(), is_gone);
            if !matches!(timeout_at(limit, looked).await, Ok(Ok(true))) {
                return Err(Refusal::Changed);
            }
        }
        Ok(vanished)
    }
}

impl Catalogue {
    /// Where a root is, if its disk was there at the last scan.
    fn place(&self, root: usize) -> Option<Place> {
        let state = &self.roots[root];
        let roots = self.roots.iter();
        Some(Place {
            root: PathBuf::from(&state.path),
            folder: state.folder.filter(|_| state.available)?,
            roots: roots
                .map(|root| (PathBuf::from(&root.path), root.folder))
                .collect(),
        })
    }
}

impl Inner {
    /// Keeps scans from deciding about the plan's videos, and other deletions from taking them.
    fn mark_leaving(&self, plan: &Plan) -> Result<(), Refusal> {
        let mut catalogue = self.write().ok_or(Refusal::Forbidden)?;
        let mut videos = Vec::new();
        for part in &plan.parts {
            for (going, id) in part.survey.files.iter().filter_map(|g| Some((g, g.video?))) {
                let is_same = |item: &Arc<Item>| {
                    item.root_index == part.root
                        && item.inside == going.inside
                        && part.view.videos[&going.inside].version == item.version
                };
                if catalogue.leaving.contains(&id) || !catalogue.items.get(&id).is_some_and(is_same)
                {
                    return Err(Refusal::Changed);
                }
                videos.push(id);
            }
        }
        catalogue.leaving.extend(videos);
        Ok(())
    }

    /// The videos that stayed are the scans' business again, and those another program took aren't shown any more. They
    /// may only have been moved, so they keep their links.
    fn catalogue_after(&self, plan: &Plan, lost: &[MediaId]) {
        let Some(mut catalogue) = self.write() else {
            return;
        };
        let mut done = Finished::default();
        for part in &plan.parts {
            for id in part.survey.files.iter().filter_map(|going| going.video) {
                catalogue.leaving.remove(&id);
            }
            done.ask.insert(part.root);
        }
        let missing = plan.parts.iter().flat_map(|part| &part.survey.missing);
        for id in missing.chain(lost) {
            if catalogue.items.contains_key(id) && !catalogue.leaving.contains(id) {
                catalogue.lose(*id, SystemTime::now(), &mut done);
            }
        }
        self.settle(catalogue, done);
    }
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}
