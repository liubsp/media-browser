//! The page of a film, an episode or a video of unknown kind.

use media_browser_api::{Art, File, Item, TileKind};
use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::error::redirect;
use topcoat::router::{page as route_page, path_param};
use topcoat::view::{View, class, component, view};

use super::folders;
use super::parts::{about, address, badges, page, picture_address, up};
use super::series::after;
use super::{Web, words};
use crate::client::Problem;
use crate::device::{Device, Visitor};
use crate::player::Player;

path_param!(pub id);

#[route_page("/film/{id}")]
pub async fn film_page(cx: &Cx) -> Result<impl View> {
    let item = item(cx, TileKind::Film).await?;
    Ok(view! { video(item: item) })
}

#[route_page("/episode/{id}")]
pub async fn episode_page(cx: &Cx) -> Result<impl View> {
    let item = item(cx, TileKind::Episode).await?;
    let next = next(cx, &item).await?;
    Ok(view! { video(item: item, next: next) })
}

#[route_page("/video/{id}")]
pub async fn other_page(cx: &Cx) -> Result<impl View> {
    let item = item(cx, TileKind::Video).await?;
    let web: &Web = context(cx);
    let folder = folders::place(web, &words::file(&item).folder).await?;
    Ok(view! { video(item: item, folder: folder) })
}

/// A video's kind may change once it can be read, or when more is known of it. Its old page then leads on to the new one.
async fn item(cx: &Cx, kind: TileKind) -> Result<Item> {
    let web: &Web = context(cx);
    let item = web.client.item(id(cx)).await?;
    let present = item_address(&item);
    if present != address(kind, id(cx)) {
        return Err(redirect(present).into());
    }
    Ok(item)
}

/// The page of the next episode, when the library holds one.
async fn next(cx: &Cx, item: &Item) -> Result<Option<String>, Problem> {
    let Item::Episode(episode) = item else {
        return Ok(None);
    };
    let web: &Web = context(cx);
    match web.client.series(&episode.place.series_id).await {
        Ok(series) => {
            Ok(after(&series, episode).map(|next| address(TileKind::Episode, &next.file.id)))
        }
        Err(Problem::Missing) => Ok(None),
        Err(problem) => Err(problem),
    }
}

pub fn item_address(item: &Item) -> String {
    let kind = match item {
        Item::Film(_) => TileKind::Film,
        Item::Episode(_) => TileKind::Episode,
        Item::Video(_) => TileKind::Video,
    };
    address(kind, &words::file(item).id)
}

/// What the page says of an item, whatever its kind.
struct Told {
    kind: &'static str,
    title: String,
    original_title: Option<String>,
    /// The year of a film or the season of an episode.
    when: Option<String>,
    /// The day an episode was first shown.
    aired: Option<String>,
    rating: Option<u8>,
    genres: Vec<String>,
    text: Option<String>,
    people: Option<String>,
    trailer: Option<String>,
    art: Art,
    file: File,
    /// One level up, and its name.
    above: (String, String),
}

impl Told {
    /// `folder` is the page of the folder it lies in, and its name. A video that is neither film nor episode leads there.
    fn new(item: Item, folder: (String, String)) -> Self {
        match item {
            Item::Film(film) => Self {
                kind: "film",
                title: film.title,
                original_title: film.original_title,
                when: film.year.map(|year| year.to_string()),
                aired: None,
                rating: film.rating,
                people: words::people("Directed by", &film.directors, &film.actors),
                trailer: film.trailer,
                genres: film.genres,
                text: film.text,
                art: film.art,
                file: film.file,
                above: ("/films".to_owned(), "Films".to_owned()),
            },
            Item::Episode(episode) => Self {
                kind: "episode",
                title: words::titled(&episode.place, episode.title.as_deref()),
                original_title: None,
                when: Some(words::season(episode.place.season)),
                aired: episode.aired.as_deref().and_then(words::date),
                rating: None,
                people: None,
                trailer: None,
                genres: Vec::new(),
                text: episode.text,
                art: episode.art,
                file: episode.file,
                above: (
                    address(TileKind::Series, &episode.place.series_id),
                    episode.place.series,
                ),
            },
            Item::Video(video) => Self {
                kind: "video",
                title: video.title,
                original_title: None,
                when: None,
                aired: None,
                rating: None,
                people: None,
                trailer: None,
                genres: Vec::new(),
                text: None,
                art: video.art,
                file: video.file,
                above: folder,
            },
        }
    }
}

#[component]
async fn video(
    cx: &Cx,
    item: Item,
    #[default] folder: (String, String),
    #[default] next: Option<String>,
) -> Result<impl View> {
    let told = Told::new(item, folder);
    let file = told.file;
    let can_play = file.available && file.readable;
    let notice = if !file.available {
        let kind = told.kind;
        Some((
            "offline",
            format!("The disk with this {kind} is offline. It plays again once the disk is back."),
        ))
    } else if !file.readable {
        let words = "This video can't be read yet. It may still be on its way; the server tries again by itself.";
        Some(("later", words.to_owned()))
    } else {
        None
    };
    let delete = file.deletable.then(|| format!("/delete?item={}", file.id));
    let trailer = told.trailer.filter(|_| Visitor::of(cx).opens_trailers);
    let has_actions = can_play || next.is_some() || trailer.is_some() || delete.is_some();
    let delete_class = if can_play {
        "button button--quiet"
    } else {
        "button"
    };
    let title_class = class!("video-title", "video-title--long" if words::is_long(&told.title));
    let time = file.duration_seconds.map(words::duration);
    let genres = (!told.genres.is_empty()).then(|| told.genres.join(", "));
    let has_meta =
        file.readable && (told.when.is_some() || time.is_some() || !file.badges.is_empty());
    let facts = [
        ("Video", words::picture(&file)),
        ("Audio", words::sound(&file.audio)),
        ("Subtitles", words::subtitles(&file.subtitles)),
        // An episode without a title of its own is told apart by it.
        ("File", (told.kind == "episode").then(|| file.name.clone())),
    ];
    let facts: Vec<_> = facts
        .into_iter()
        .filter_map(|(name, fact)| Some((name, fact?)))
        .collect();
    let facts = if file.readable { facts } else { Vec::new() };
    Ok(view! {
        page(
            title: told.title.clone(),
            up(address: told.above.0, name: told.above.1, is_start: !can_play)
            <main class="video">
                picture(id: file.id.clone(), title: told.title.clone(), art: told.art)
                <div class="video-words">
                    <h1 class=(title_class) dir="auto">(told.title)</h1>
                    if let Some(original) = told.original_title {
                        <p class="video-original" dir="auto">(original)</p>
                    }
                    if has_meta {
                        <p class="video-meta">
                            if let Some(when) = told.when {
                                <span>(when)</span>
                            }
                            if let Some(time) = time {
                                " "
                                <span>(time)</span>
                            }
                            " "
                            badges(names: file.badges)
                            if let Some(rating) = told.rating {
                                " "
                                <span>(words::rating(rating))</span>
                            }
                            if let Some(aired) = told.aired {
                                " "
                                <span>(aired)</span>
                            }
                            if let Some(genres) = genres {
                                " "
                                <span>(genres)</span>
                            }
                        </p>
                    }
                    if let Some((icon, words)) = notice {
                        <p class="notice" data-icon=(icon)>(words)</p>
                    }
                    if has_actions {
                        <div class="actions" data-row="" id="actions">
                            if can_play {
                                <a class="button button--main" data-start="" data-play="" data-icon="play" href=(format!("/play/{}", file.id))>"Play"</a>
                            }
                            if let Some(next) = next {
                                <a class="button" data-next="" href=(next)>"Next episode"</a>
                            }
                            if let Some(trailer) = trailer {
                                <a class="button" href=(trailer) target="_blank" rel="noreferrer">"Trailer"</a>
                            }
                            if let Some(delete) = delete {
                                <a class=(delete_class) data-icon="delete" href=(delete)>"Delete"</a>
                            }
                        </div>
                    }
                    if can_play {
                        about_player()
                    }
                    about(text: told.text, more: told.people)
                </div>
                if !facts.is_empty() {
                    <section class="facts" id="facts" tabindex="0">
                        <h2>"Picture and sound"</h2>
                        <dl>
                            for (name, fact) in facts {
                                <dt>(name)</dt>
                                <dd>(fact)</dd>
                            }
                        </dl>
                    </section>
                }
            </main>
        )
    })
}

#[component]
async fn picture(cx: &Cx, id: String, title: String, art: Art) -> Result<impl View> {
    let (kind, picture) = match (art.wide, art.poster) {
        (Some(wide), _) => ("wide", Some(wide)),
        (None, poster) => ("poster", poster),
    };
    let sources = picture.map(|picture| {
        let [small, large] = [640, 1280].map(|width| picture_address(&id, kind, &picture, width));
        let all = format!("{small} 640w, {large} 1280w");
        (large, all)
    });
    let is_wide = kind == "wide";
    // How wide it is at most, see style.css.
    let width = if is_wide {
        "(orientation: landscape) 70vw, 100vw"
    } else {
        "14rem"
    };
    Ok(view! {
        <div class=(class!("video-art", if is_wide { "video-art--wide" } else { "video-art--poster" }))>
            <span class="tile-name" aria-hidden="true" dir="auto">(title)</span>
            if let Some((large, all)) = sources {
                <img src=(large) srcset=(all) sizes=(width) alt="">
            }
        </div>
    })
}

/// Under Play: how it goes on a computer, and the place for what `open.js` says when nothing opened.
#[component]
async fn about_player(cx: &Cx) -> Result<impl View> {
    let visitor = Visitor::of(cx);
    let on_computer = match visitor.device {
        Device::Android | Device::Ios => None,
        Device::Mac => Some(
            "Play downloads a small file that VLC opens, so VLC must be installed. On a Mac, VLC always starts from the \
             beginning: it remembers places only in files on the Mac itself.",
        ),
        Device::Windows | Device::Linux => {
            Some("Play downloads a small file that VLC opens, so VLC must be installed.")
        }
    };
    let other = match (visitor.device, visitor.player) {
        (Device::Android, Player::JustPlayer) => " More has VLC to choose instead.",
        (Device::Android, Player::Vlc) => " More has Just Player to choose instead.",
        _ => "",
    };
    // A page can't tell whether a downloaded file was opened.
    let no_player = on_computer.is_none().then(|| {
        let player = visitor.player.name();
        format!("{player} didn't open. Is it installed on this device?{other}")
    });
    Ok(view! {
        if let Some(words) = on_computer {
            <p class="video-player">(words)</p>
        }
        <p
            class="notice"
            role="status"
            data-no-player=(no_player)
            data-no-answer="The library can't be reached now. Try again in a moment."
            hidden=""
        ></p>
    })
}
