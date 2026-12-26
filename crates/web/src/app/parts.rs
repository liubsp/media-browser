//! What the pages are made of. The markup is described at the top of `assets/style.css`.

use media_browser_api::{Art, Picture, Tile, TileKind};
use topcoat::Result;
use topcoat::context::Cx;
use topcoat::router::request::uri;
use topcoat::view::{Child, View, class, component, view};

use super::{assets, words};
use crate::device::{Device, Visitor};

/// The browser skips parts that are out of sight. This many fill whole lines at every number of columns.
const PART: usize = 120;

#[component]
pub async fn page(
    cx: &Cx,
    #[into] title: String,
    /// What it was about is gone: coming back to it goes further back.
    #[default]
    is_gone: bool,
    /// It asks before deleting.
    #[default]
    is_question: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    let visitor = Visitor::of(cx);
    Ok(view! {
        <!DOCTYPE html>
        <html lang="en" data-screen=(visitor.is_tv.then_some("tv")) data-gone=(is_gone)>
            <head>
                <meta charset="utf-8">
                <title>(title) " – media-browser"</title>
                <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
                <meta name="theme-color" content="#0b0f0e">
                <link rel="icon" href="/icon.svg" type="image/svg+xml">
                <link rel="apple-touch-icon" href="/icon.png">
                <link rel="manifest" href="/manifest.webmanifest">
                <link rel="stylesheet" href=(assets::STYLE.address())>
                <script src=(assets::OPEN.address())></script>
                <script src=(assets::FOCUS.address()) defer=""></script>
                <script src=(assets::LIBRARY.address()) defer=""></script>
                if is_question {
                    <script src=(assets::QUESTION.address()) defer=""></script>
                }
            </head>
            <body data-device=(visitor.device.key())>(child)</body>
        </html>
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Home,
    Films,
    Series,
    Folders,
    Search,
    Settings,
}

impl Entry {
    fn all() -> [(Self, &'static str, &'static str, &'static str); 6] {
        [
            (Self::Home, "/", "home", "Home"),
            (Self::Films, "/films", "film", "Films"),
            (Self::Series, "/series", "series", "Series"),
            (Self::Folders, "/folders", "folder", "Folders"),
            (Self::Search, "/search", "search", "Search"),
            (Self::Settings, "/settings", "settings", "Settings"),
        ]
    }
}

/// `at` is the entry whose page this is.
#[component]
pub async fn menu(cx: &Cx, at: Entry) -> Result<impl View> {
    // Only there is a player to choose.
    let has_settings = Visitor::of(cx).device == Device::Android;
    let entries = Entry::all().into_iter();
    let entries = entries.filter(move |(entry, ..)| *entry != Entry::Settings || has_settings);
    let here = uri(cx).path_and_query().map_or("/", |here| here.as_str());
    Ok(view! {
        <header class="bar">
            <nav class="menu" data-row="" id="menu">
                for (entry, address, icon, name) in entries {
                    <a href=(address) data-icon=(icon) aria-current=((entry == at).then_some("page"))>(name)</a>
                }
                <form method="post" action="/refresh" data-refresh="">
                    <input type="hidden" name="page" value=(here)>
                    <button id="refresh" data-icon="refresh">
                        <span class="refresh-name">"Refresh"<span>" library"</span></span>
                        <span class="refresh-now" data-says=""></span>
                    </button>
                    <p class="refresh-said" role="status" data-says=""></p>
                </form>
            </nav>
        </header>
    })
}

/// The header of a page below those of the menu: the way back, and perhaps Delete.
#[component]
pub async fn up(
    cx: &Cx,
    #[into] address: String,
    #[into] name: String,
    #[default] delete: Option<String>,
    /// Whether the page has nothing better to begin with.
    #[default]
    is_start: bool,
) -> Result<impl View> {
    Ok(view! {
        <header class="bar" data-row="" id="bar">
            <a class="up" data-up="" data-start=(is_start) data-icon="back" href=(address)>(name)</a>
            if let Some(address) = delete {
                <a class="up" data-icon="delete" href=(address)>"Delete"</a>
            }
        </header>
    })
}

/// What a header says.
#[derive(Clone, Debug, Default)]
pub struct Heading {
    pub title: String,
    pub meta: String,
    pub text: String,
}

/// The header that tells of the focused tile, filled with the tile that has the focus first.
#[component]
pub async fn tile_heading(cx: &Cx, first: Heading) -> Result<impl View> {
    Ok(view! {
        <div class="spot" data-spot="" aria-hidden="true">
            <div class="spot-lines">
                <p class="spot-over"></p>
                <p class="spot-title" dir="auto">(first.title)</p>
                <p class="spot-meta">(first.meta)</p>
                <p class="spot-text">(first.text)</p>
            </div>
        </div>
    })
}

/// The heading of the page itself, which tells of a tile only while one has the focus, with `over` above that.
#[component]
pub async fn page_heading(cx: &Cx, own: Heading, #[default] over: String) -> Result<impl View> {
    Ok(view! {
        <div class="spot spot--page" data-spot="" data-over=(over)>
            <div class="spot-lines">
                <p class="spot-over"></p>
                <h1 class="spot-title" dir="auto">(own.title)</h1>
                <p class="spot-meta">(own.meta)</p>
                <p class="spot-text">(own.text)</p>
            </div>
        </div>
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Wide,
    Poster,
}

/// A tile as it is shown.
#[derive(Clone, Debug, Default)]
pub struct Card {
    pub address: String,
    pub title: String,
    /// Below the title.
    pub note: String,
    pub time: String,
    pub badges: Vec<String>,
    pub is_away: bool,
    pub text: String,
    /// Whose pictures.
    pub id: String,
    pub art: Art,
    /// For `data-start`, see `focus.js`.
    pub start: Option<&'static str>,
    /// For links to it from the same page.
    pub anchor: Option<String>,
}

impl Card {
    /// An episode goes by its series here.
    pub fn new(tile: Tile) -> Self {
        let own_title = tile.title.unwrap_or_default();
        let year = tile.year.map(|year| year.to_string()).unwrap_or_default();
        let (title, note) = match &tile.episode {
            Some(place) => (place.series.clone(), words::place(place)),
            None => (own_title, year),
        };
        Self {
            address: address(tile.kind, &tile.id),
            title,
            note,
            time: tile
                .duration_seconds
                .map(words::duration)
                .unwrap_or_default(),
            badges: tile.badges,
            is_away: !tile.available,
            text: tile.text.unwrap_or_default(),
            id: tile.id,
            art: tile.art,
            start: None,
            anchor: None,
        }
    }

    /// An episode that was found by its own title goes by that.
    pub fn found(tile: Tile) -> Self {
        let own = tile.title.clone().zip(tile.episode.clone());
        let mut card = Self::new(tile);
        if let Some((title, place)) = own {
            card.title = title;
            card.note = format!("{} · {}", place.series, words::place(&place));
        }
        card
    }

    /// What `focus.js` puts into the header for this tile.
    pub fn heading(&self) -> Heading {
        let away = if self.is_away { AWAY } else { "" };
        let badges = self.badges.join(" ");
        let meta = [away, &self.note, &self.time, &badges];
        Heading {
            title: self.title.clone(),
            meta: meta
                .into_iter()
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            text: self.text.clone(),
        }
    }

    /// The picture for this shape, and whether it is a wide one on a tall tile.
    fn picture(&self, shape: Shape) -> Option<(&'static str, &Picture, bool)> {
        let wide = self.art.wide.as_ref().map(|picture| ("wide", picture));
        let poster = self.art.poster.as_ref().map(|picture| ("poster", picture));
        let (kind, picture) = match shape {
            Shape::Wide => wide,
            Shape::Poster => poster.or(wide),
        }?;
        Some((kind, picture, shape == Shape::Poster && !picture.is_tall))
    }
}

pub const AWAY: &str = "Disk offline";

/// The address of the page about a video or a series.
pub fn address(kind: TileKind, id: &str) -> String {
    let kind = match kind {
        TileKind::Film => "film",
        TileKind::Series => "series",
        TileKind::Episode => "episode",
        TileKind::Video => "video",
    };
    format!("/{kind}/{id}")
}

/// The address of a picture this wide. With its version in it, the picture stays good for ever.
pub fn picture_address(id: &str, kind: &str, picture: &Picture, width: u32) -> String {
    format!("/art/{id}/{kind}?w={width}&v={}", picture.version)
}

#[component]
pub async fn tile(cx: &Cx, card: Card, shape: Shape) -> Result<impl View> {
    let picture = card.picture(shape);
    let is_frame = picture.is_some_and(|(_, _, is_frame)| is_frame);
    let sources = picture.map(|(kind, picture, _)| {
        let [small, large] =
            [320, 640].map(|width| picture_address(&card.id, kind, picture, width));
        let all = format!("{small} 320w, {large} 640w");
        (small, all)
    });
    // How wide a tile is at most, see the sizes in style.css.
    let width = if shape == Shape::Wide {
        "18rem"
    } else {
        "11rem"
    };
    Ok(view! {
        <a
            class=(class!("tile", "is-away" if card.is_away))
            href=(card.address)
            id=(card.anchor)
            data-start=(card.start)
            data-text=((!card.text.is_empty()).then_some(card.text))
        >
            <span class=(class!("tile-art", "tile-art--frame" if is_frame))>
                <span class="tile-name" dir="auto" aria-hidden="true">(card.title.clone())</span>
                if let Some((small, all)) = sources {
                    <img src=(small) srcset=(all) sizes=(width) alt="" loading="lazy" decoding="async">
                }
                if !card.badges.is_empty() {
                    <span class="tile-tags">badges(names: card.badges)</span>
                }
                if !card.time.is_empty() {
                    <span class="tile-time">(card.time)</span>
                }
                if card.is_away {
                    <span class="tile-away">(AWAY)</span>
                }
            </span>
            " "
            <span class="tile-title" dir="auto">(card.title)</span>
            if !card.note.is_empty() {
                " "
                <span class="tile-note">(card.note)</span>
            }
        </a>
    })
}

#[component]
pub async fn badges(cx: &Cx, names: Vec<String>) -> Result<impl View> {
    Ok(view! {
        for name in names {
            <span class="badge">(name)</span>
        }
    })
}

/// `all` leads to the page with those that didn't fit.
#[component]
pub async fn row(
    cx: &Cx,
    #[into] id: String,
    #[into] title: String,
    shape: Shape,
    cards: Vec<Card>,
    #[default] all: Option<(&'static str, &'static str)>,
) -> Result<impl View> {
    Ok(view! {
        <section class=(shape_class("row", shape)) data-row="" id=(id)>
            <h2 class="row-title" dir="auto">(title)</h2>
            <div class="track" data-track="">
                for card in cards {
                    tile(card: card, shape: shape)
                }
                if let Some((address, name)) = all {
                    tile(card: Card { address: address.to_owned(), title: name.to_owned(), ..Card::default() }, shape: shape)
                }
            </div>
        </section>
    })
}

#[component]
pub async fn grid(cx: &Cx, #[into] id: String, cards: Vec<Card>) -> Result<impl View> {
    Ok(view! {
        <div class=(shape_class("grid", Shape::Poster)) data-grid="" id=(id)>
            for part in parts(cards) {
                <div class="part">
                    for card in part {
                        tile(card: card, shape: Shape::Poster)
                    }
                </div>
            }
        </div>
    })
}

fn shape_class(kind: &str, shape: Shape) -> String {
    let shape = if shape == Shape::Wide {
        "wide"
    } else {
        "poster"
    };
    format!("{kind} tiles--{shape}")
}

/// A line of a list: a folder, a file, something to delete.
#[derive(Clone, Debug)]
pub struct Line {
    pub address: String,
    pub icon: &'static str,
    pub name: String,
    pub note: String,
    /// It can't be played now.
    pub is_away: bool,
}

#[component]
pub async fn list(cx: &Cx, #[into] id: String, lines: Vec<Line>) -> Result<impl View> {
    Ok(view! {
        <div class="list" data-grid="" id=(id)>
            for part in parts(lines) {
                <div class="part">
                    for line in part {
                        <a class=(class!("entry", "is-away" if line.is_away)) data-icon=(line.icon) href=(line.address)>
                            <span class="entry-name" dir="auto">(line.name)</span>
                            " "
                            <span class="entry-note">(line.note)</span>
                        </a>
                    }
                </div>
            }
        </div>
    })
}

fn parts<T>(all: Vec<T>) -> Vec<Vec<T>> {
    let mut all = all.into_iter();
    let part = || {
        let part: Vec<T> = all.by_ref().take(PART).collect();
        (!part.is_empty()).then_some(part)
    };
    std::iter::from_fn(part).collect()
}

/// A page with a message and nothing else. `child` holds what stands below it.
#[component]
pub async fn message(
    cx: &Cx,
    #[into] title: String,
    #[into] text: String,
    /// Asks again by itself until there is a better answer.
    #[default]
    is_retried: bool,
    #[default] child: Child<'_>,
) -> Result<impl View> {
    Ok(view! {
        <main class="message" data-retry=(is_retried)>
            <h1 dir="auto">(title)</h1>
            <p>(text)</p>
            (child)
        </main>
    })
}
