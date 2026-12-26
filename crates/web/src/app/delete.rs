//! Deleting: what of a series to delete, the question, and what the disk refused.
//!
//! Every form is answered by leading on to a page, so that going back or loading again never sends one twice.

use media_browser_api::{Item, Removal, Series, TileKind};
use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::cookie::{Cookie, Cookies, SameSite, cookies, time::Duration};
use topcoat::router::content::Form;
use topcoat::router::error::{SeeOther, bad_request, see_other};
use topcoat::router::header::{CACHE_CONTROL, HeaderValue};
use topcoat::router::{page as route_page, path_param, query_params, route};
use topcoat::view::{View, view};

use super::parts::{Line, address, list, message, page, up};
use super::video::item_address;
use super::{Outcome, Web, folders, words};
use crate::client::{Problem, Target};

path_param!(id);

/// The seasons of a series first, and all of it last.
#[route_page("/series/{id}/delete")]
pub async fn choice_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let series = web.client.series(id(cx)).await?;
    if !series.deletable {
        return Err(Problem::Refused.into());
    }
    let mut lines = Vec::new();
    let (mut all_episodes, mut all_bytes) = (0, 0);
    let note = |episodes, bytes| {
        let episodes = words::count(episodes, "episode", "episodes");
        format!("{episodes} · {}", words::size(bytes))
    };
    for season in &series.seasons {
        let bytes = season
            .episodes
            .iter()
            .map(|episode| episode.file.size_bytes)
            .sum();
        all_episodes += season.episodes.len();
        all_bytes += bytes;
        lines.push(Line {
            address: question_address(&Target::Season(series.id.clone(), season.number)),
            icon: "folder",
            name: words::season(season.number),
            note: note(season.episodes.len(), bytes),
            is_away: false,
        });
    }
    lines.push(Line {
        address: question_address(&Target::Series(series.id.clone())),
        icon: "series",
        name: "The whole series".to_owned(),
        note: note(all_episodes, all_bytes),
        is_away: false,
    });
    Ok(view! {
        page(
            title: "Delete",
            up(address: address(TileKind::Series, &series.id), name: series.title.clone())
            <main>
                <h1 class="head" dir="auto">"Delete from " (series.title)</h1>
                list(id: "choices", lines: lines)
            </main>
        )
    })
}

#[query_params(error = bad_request)]
struct Asked {
    item: Option<String>,
    series: Option<String>,
    season: Option<u16>,
}

fn target(cx: &Cx) -> Result<Target> {
    let asked = query_params::<Asked>(cx)?;
    match (&asked.item, &asked.series, asked.season) {
        (Some(id), None, None) => Ok(Target::Item(id.clone())),
        (None, Some(id), Some(season)) => Ok(Target::Season(id.clone(), season)),
        (None, Some(id), None) => Ok(Target::Series(id.clone())),
        _ => Err(bad_request("one of item and series has to be named").into()),
    }
}

/// How the question goes for what is to be deleted.
struct Subject {
    /// After "Delete".
    name: String,
    /// An episode's own title, before what goes.
    title: Option<String>,
    /// Where Keep leads.
    before: String,
    /// Where it is found, which the way out leads to.
    place: Place,
}

enum Place {
    Films,
    AllSeries,
    /// The series with this id.
    Series(String),
    /// The folder at this path.
    Folder(String),
}

impl Place {
    /// After "Back to".
    fn name(&self) -> &'static str {
        match self {
            Self::Films => "Films",
            Self::AllSeries => "Series",
            Self::Series(_) => "the series",
            Self::Folder(_) => "the folder",
        }
    }

    /// Its page, or the one above where it went away with the last thing in it.
    async fn page(&self, web: &Web) -> String {
        match self {
            Self::Films => "/films".to_owned(),
            Self::Series(id) if web.client.series(id).await != Err(Problem::Missing) => {
                address(TileKind::Series, id)
            }
            Self::AllSeries | Self::Series(_) => "/series".to_owned(),
            Self::Folder(path) => folders::nearest(web, path).await,
        }
    }
}

impl Subject {
    async fn of(web: &Web, target: &Target) -> Result<Self, Problem> {
        match target {
            Target::Item(id) => Ok(Self::item(&web.client.item(id).await?)),
            Target::Season(id, season) => Self::season(&web.client.series(id).await?, *season),
            Target::Series(id) => Ok(Self::series(&web.client.series(id).await?)),
        }
    }

    fn item(item: &Item) -> Self {
        let (name, title, place) = match item {
            Item::Film(film) => (format!("the film {}", film.title), None, Place::Films),
            Item::Episode(episode) => {
                let place = &episode.place;
                let number = words::episode(place).to_lowercase();
                let name = match place.season {
                    0 => format!("{number} of {}", place.series),
                    season => format!("{number} of season {season} of {}", place.series),
                };
                let place = Place::Series(place.series_id.clone());
                (name, episode.title.clone(), place)
            }
            Item::Video(video) => (
                format!("the video {}", video.title),
                None,
                Place::Folder(video.file.folder.clone()),
            ),
        };
        Self {
            name,
            title,
            before: item_address(item),
            place,
        }
    }

    fn season(series: &Series, number: u16) -> Result<Self, Problem> {
        if !series.seasons.iter().any(|season| season.number == number) {
            return Err(Problem::Missing);
        }
        let name = match number {
            0 => "the specials".to_owned(),
            number => words::season(number),
        };
        Ok(Self {
            name: format!("{name} of {}", series.title),
            title: None,
            before: choice_address(series),
            place: Place::Series(series.id.clone()),
        })
    }

    fn series(series: &Series) -> Self {
        Self {
            name: format!("all of {}", series.title),
            title: None,
            before: choice_address(series),
            place: Place::AllSeries,
        }
    }
}

fn choice_address(series: &Series) -> String {
    format!("/series/{}/delete", series.id)
}

fn question_address(target: &Target) -> String {
    format!("/delete?{}", query(target))
}

fn query(target: &Target) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(target.query())
        .finish()
}

/// Tells the question that it is asked a second time. It goes with a cookie, which the question takes away again: in the
/// address it would tell the same each time the page is opened.
const AGAIN: &str = "asked-again";
const CHANGED: &str = "changed";
const UNSURE: &str = "unsure";

fn again(value: &'static str) -> Cookie<'static> {
    let cookie = Cookie::build((AGAIN, value))
        .path("/delete")
        .http_only(true);
    cookie
        .max_age(Duration::minutes(1))
        .same_site(SameSite::Lax)
        .build()
}

#[route_page("/delete")]
pub async fn question_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let target = target(cx)?;
    let found = tokio::try_join!(Subject::of(web, &target), web.client.removal(&target));
    let why = cookies(cx)
        .get(AGAIN)
        .and_then(|why| match why.value() {
            CHANGED => Some((CHANGED, "Nothing was deleted: the files changed meanwhile, or the question was open for too long.")),
            UNSURE => Some((UNSURE, "The server didn't say whether anything was deleted. This is what is there now.")),
            _ => None,
        });
    if let Some((why, _)) = why {
        // While the server is away, the question is still to come, however long that takes.
        if matches!(&found, Err(problem) if problem.leaves_open()) {
            cookies(cx).add(again(why));
        } else {
            cookies(cx).remove(again(""));
        }
    }
    let (subject, removal) = found?;
    let Removal {
        videos,
        subtitles,
        extras,
        extra_names,
        bytes,
        others_stay,
        token,
        ..
    } = removal;
    // Only the question knows what is there now. The library may have seen a file last that is gone.
    let kinds = [
        (videos, "video", "videos"),
        (subtitles, "subtitle", "subtitles"),
        (
            extras,
            "picture, text or extra",
            "pictures, texts and extras",
        ),
    ];
    let kinds = kinds.into_iter().filter(|(number, ..)| *number > 0);
    let kinds = kinds.map(|(number, one, many)| words::count(number, one, many));
    let amount: Vec<String> = subject
        .title
        .into_iter()
        .chain(kinds)
        .chain([words::size(bytes)])
        .collect();
    let more = extras.saturating_sub(extra_names.len());
    let out = subject.place.page(web).await;
    Ok(view! {
        ((CACHE_CONTROL, HeaderValue::from_static("no-store")))
        page(
            title: "Delete",
            is_question: true,
            <main class="message">
                <h1 dir="auto">"Delete " (subject.name) "?"</h1>
                <p class="amount" dir="auto">(amount.join(" · "))</p>
                if !extra_names.is_empty() {
                    <ul class="along">
                        for name in extra_names {
                            <li dir="auto">(name)</li>
                        }
                        if more > 0 {
                            <li>"and " (more) " more"</li>
                        }
                    </ul>
                }
                <p>
                    "This deletes the files from the disk. It can't be undone."
                    if others_stay {
                        " Some other files stay."
                    }
                </p>
                if let Some((_, why)) = why {
                    <p class="notice">(why)</p>
                }
                <form method="post" class="actions" data-row="" id="actions">
                    <input type="hidden" name="shown" value=(token)>
                    <a class="button button--main if-asked" data-start="always" data-up="" href=(subject.before)>"Keep"</a>
                    <button type="button" aria-disabled="true" class="button button--danger" data-icon="delete" data-danger="">
                        <span class="if-asked">"Delete"</span>
                        <span class="if-sent">"Deleting…"</span>
                    </button>
                    <a class="button if-sent" data-up="" href=(out)>"Back to " (subject.place.name())</a>
                </form>
            </main>
        )
    })
}

#[derive(serde::Deserialize)]
pub struct Answered {
    #[serde(default)]
    shown: String,
}

#[route(POST "/delete")]
pub async fn delete_route(cx: &Cx, Form(Answered { shown }): Form<Answered>) -> Result<SeeOther> {
    let web: &Web = context(cx);
    let target = target(cx)?;
    if shown.is_empty() {
        return Err(bad_request("the form doesn't say which files its page showed").into());
    }
    let asked = question_address(&target);
    let answered = async {
        let subject = Subject::of(web, &target).await?;
        Ok((subject, web.client.remove(&target, &shown).await?))
    };
    let (subject, removed) = match answered.await {
        Ok(answered) => answered,
        Err(Problem::Changed) => {
            cookies(cx).add(again(CHANGED));
            return Ok(see_other(asked));
        }
        // Nobody knows whether it was deleted. The question does, once the server answers.
        Err(problem) if problem.leaves_open() => {
            cookies(cx).add(again(UNSURE));
            return Ok(see_other(asked));
        }
        Err(problem) => return Err(problem.into()),
    };
    let after = subject.place.page(web).await;
    let key = query(&target);
    if removed.refused.is_empty() {
        web.outcomes.invalidate(&key);
        return Ok(see_other(after));
    }
    let left = format!("/delete/left?{key}");
    web.outcomes.insert(key, Outcome { removed, after });
    Ok(see_other(left))
}

/// The files that the disk didn't let go.
#[route_page("/delete/left")]
pub async fn left_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let target = target(cx)?;
    let Outcome { removed, after } = web.outcomes.get(&query(&target)).ok_or(Problem::Missing)?;
    let count = removed.refused.len();
    let title = if count == 1 {
        "1 file is still there".to_owned()
    } else {
        format!("{} are still there", words::count(count, "file", "files"))
    };
    let deleted = match removed.deleted {
        0 => "Nothing was deleted.".to_owned(),
        1 => "1 other was deleted.".to_owned(),
        others => format!("The other {others} were deleted."),
    };
    Ok(view! {
        ((CACHE_CONTROL, HeaderValue::from_static("no-store")))
        page(
            title: "Delete",
            up(address: after, name: "Back")
            message(
                title: title,
                text: format!("{deleted} The disk refused these:"),
                <ul class="files" id="files" tabindex="0">
                    for name in removed.refused {
                        <li dir="auto">(name)</li>
                    }
                </ul>
                <div class="actions" data-row="" id="actions">
                    <a class="button button--main" data-start="" href=(question_address(&target))>"Try again"</a>
                </div>
            )
        )
    })
}
