//! The folders as they lie on the disks, from the root folders on.

use media_browser_api::Folder;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::error::redirect;
use topcoat::router::{page as route_page, path_param};
use topcoat::view::{View, component, view};

use super::parts::{AWAY, Line, address as video_address, list, message, page, up};
use super::{Web, words};
use crate::client::Problem;

const TOP: &str = "/folders";

const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The folder at this path, as the server names it; the only root folder is found at the top.
fn address(path: &str) -> String {
    let names = path
        .split('/')
        .map(|name| utf8_percent_encode(name, ENCODED).to_string());
    format!("{TOP}/{}", names.collect::<Vec<_>>().join("/"))
}

/// The page of the folder at this path, and its name.
pub async fn place(web: &Web, path: &str) -> Result<(String, String), Problem> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let is_top = path.is_empty() || !path.contains('/') && is_only_root(web, path).await?;
    Ok(match name {
        "" => (TOP.to_owned(), "Folders".to_owned()),
        name if is_top => (TOP.to_owned(), name.to_owned()),
        name => (address(path), name.to_owned()),
    })
}

async fn is_only_root(web: &Web, path: &str) -> Result<bool, Problem> {
    let roots = web.client.folder("").await?;
    Ok(only_root(&roots).as_deref() == Some(path))
}

/// The page of this folder, or of the nearest one above it that is there.
pub async fn nearest(web: &Web, path: &str) -> String {
    let mut path = path;
    while !path.is_empty() && web.client.folder(path).await == Err(Problem::Missing) {
        path = path.rsplit_once('/').map_or("", |(above, _)| above);
    }
    let place = place(web, path).await;
    place.map_or_else(|_| TOP.to_owned(), |(address, _)| address)
}

/// The root folders; the only one, where there is just one, shows what is in it right here.
#[route_page("/folders")]
pub async fn roots_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let mut folder = web.client.folder("").await?;
    if let Some(only) = only_root(&folder) {
        folder = web.client.folder(&only).await?;
    } else {
        folder.name = "Folders".to_owned();
    }
    let is_empty = folder.folders.is_empty() && folder.videos.is_empty();
    Ok(view! {
        page(
            title: "Folders",
            up(address: "/more", name: "More", is_start: is_empty)
            if is_empty {
                message(
                    title: "No videos yet",
                    text: "Add a folder with videos on the server, and they appear here by themselves.",
                )
            } else {
                content(folder: folder, way: None)
            }
        )
    })
}

path_param!(*path);

#[route_page("/folders/{*path}")]
pub async fn folder_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let path = path(cx)
        .map(|name| name.to_string())
        .collect::<Vec<_>>()
        .join("/");
    let folder = web.client.folder(&path).await?;
    if !path.contains('/') && is_only_root(web, &path).await? {
        return Err(redirect(TOP).into());
    }
    let above = path.rsplit_once('/').map_or("", |(above, _)| above);
    let (above, above_name) = place(web, above).await?;
    let way = path.contains('/').then(|| path.replace('/', " / "));
    Ok(view! {
        page(
            title: folder.name.clone(),
            up(address: above, name: above_name)
            content(folder: folder, way: way)
        )
    })
}

fn only_root(roots: &Folder) -> Option<String> {
    match &*roots.folders {
        [only] => Some(only.path.clone()),
        _ => None,
    }
}

#[component]
async fn content(cx: &Cx, folder: Folder, way: Option<String>) -> Result<impl View> {
    let items = |number| words::count(number, "item", "items");
    let folders = folder.folders.into_iter().map(|folder| Line {
        address: address(&folder.path),
        icon: "folder",
        name: folder.name,
        note: if folder.available {
            items(folder.entries)
        } else {
            AWAY.to_owned()
        },
        is_away: !folder.available,
    });
    let videos = folder.videos.into_iter().map(|video| Line {
        address: video_address(video.kind, &video.id),
        icon: "video",
        name: video.name,
        note: if !video.available {
            AWAY.to_owned()
        } else if !video.readable {
            "Can't be read yet".to_owned()
        } else {
            video
                .duration_seconds
                .map(words::duration)
                .unwrap_or_default()
        },
        is_away: !video.available || !video.readable,
    });
    let lines: Vec<Line> = folders.chain(videos).collect();
    Ok(view! {
        <main>
            <h1 class="head" dir="auto">(folder.name) " " <small>(items(lines.len()))</small></h1>
            if let Some(way) = way {
                <p class="path" dir="auto">(way)</p>
            }
            list(id: "entries", lines: lines)
        </main>
    })
}
