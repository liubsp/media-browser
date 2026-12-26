//! What is needed less often: looking at the disks again, the folders, and on some devices a choice.

use topcoat::Result;
use topcoat::context::Cx;
use topcoat::router::content::Form;
use topcoat::router::error::{SeeOther, bad_request, see_other};
use topcoat::router::{page as route_page, route};
use topcoat::view::{View, view};

use super::parts::{Entry, menu, page};
use crate::device::{Device, PLAYER_COOKIE, Visitor};
use crate::played::keep;
use crate::player::Player;

const WHAT_REFRESHING_DOES: &str = "Looks for new videos right now";

#[route_page("/more")]
pub async fn more_page(cx: &Cx) -> Result<impl View> {
    let visitor = Visitor::of(cx);
    Ok(view! {
        page(
            title: "More",
            menu(at: Entry::More)
            <main class="more">
                <h1 class="head">"More"</h1>
                <form method="post" action="/refresh" data-refresh="">
                    <button class="entry" id="refresh" data-icon="refresh">
                        <span class="entry-name">"Refresh library"</span>
                        <span class="entry-note" data-says=(WHAT_REFRESHING_DOES)>(WHAT_REFRESHING_DOES)</span>
                    </button>
                    <p class="unseen" role="status" data-says=""></p>
                </form>
                <a class="entry" id="folders" data-icon="folder" href="/folders">
                    <span class="entry-name">"Folders"</span>
                    " "
                    <span class="entry-note">"Every video where it lies on the disks"</span>
                </a>
                // Only there is a player to choose.
                if visitor.device == Device::Android {
                    <section class="setting" id="players">
                        <h2>"Player"</h2>
                        <p>"The app that videos open in on this device. VLC may start from the beginning instead of where you stopped."</p>
                        <form method="post" action="/more" class="actions" data-row="" id="player">
                            for player in Player::ALL {
                                <button class="button" id=(player.key()) name="player" value=(player.key()) aria-pressed=(if player == visitor.player { "true" } else { "false" })>(player.name())</button>
                            }
                        </form>
                    </section>
                }
                if visitor.is_app {
                    <section class="setting" id="address">
                        <h2>"Library"</h2>
                        <p>"The address this app opens."</p>
                        <div class="actions" data-row="" id="change">
                            <a class="button" href="mediabrowser:change-address">"Change address"</a>
                        </div>
                    </section>
                }
            </main>
        )
    })
}

#[derive(serde::Deserialize)]
pub struct Chosen {
    player: String,
}

#[route(POST "/more")]
pub async fn choose_route(cx: &Cx, Form(Chosen { player }): Form<Chosen>) -> Result<SeeOther> {
    let player = Player::from_key(&player).ok_or_else(|| bad_request("no such player"))?;
    keep(cx, PLAYER_COOKIE, player.key().to_owned());
    Ok(see_other("/more"))
}
