//! The choice of the player, on the devices that have one.

use topcoat::Result;
use topcoat::context::Cx;
use topcoat::router::content::Form;
use topcoat::router::error::{SeeOther, bad_request, see_other};
use topcoat::router::{page as route_page, route};
use topcoat::view::{View, view};

use super::parts::{Entry, menu, page};
use crate::client::Problem;
use crate::device::{Device, PLAYER_COOKIE, Visitor};
use crate::played::keep;
use crate::player::Player;

#[route_page("/settings")]
pub async fn settings_page(cx: &Cx) -> Result<impl View> {
    let visitor = Visitor::of(cx);
    if visitor.device != Device::Android {
        return Err(Problem::Missing.into());
    }
    Ok(view! {
        page(
            title: "Settings",
            menu(at: Entry::Settings)
            <main class="settings">
                <h1 class="head">"Settings"</h1>
                <section class="setting" id="players">
                    <h2>"Player"</h2>
                    <p>"The app that videos open in on this device. VLC may start from the beginning instead of where you stopped."</p>
                    <form method="post" action="/settings" class="actions" data-row="" id="player">
                        for player in Player::ALL {
                            <button class="button" id=(player.key()) name="player" value=(player.key()) aria-pressed=(if player == visitor.player { "true" } else { "false" })>(player.name())</button>
                        }
                    </form>
                </section>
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

#[route(POST "/settings")]
pub async fn choose_route(cx: &Cx, Form(Chosen { player }): Form<Chosen>) -> Result<SeeOther> {
    let player = Player::from_key(&player).ok_or_else(|| bad_request("no such player"))?;
    keep(cx, PLAYER_COOKIE, player.key().to_owned());
    Ok(see_other("/settings"))
}
