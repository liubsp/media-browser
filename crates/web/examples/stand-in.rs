//! Runs the stand-in for the server by itself, for the browser tests and for trying out the pages:
//! `stand-in [number of films] [folder with pictures]`. It says its address first and ends with its standard input.

#[path = "../tests/it/stand_in/mod.rs"]
mod stand_in;

use stand_in::StandIn;
use stand_in::library::Library;
use tokio::io::AsyncReadExt;

#[tokio::main]
async fn main() {
    let mut arguments = std::env::args().skip(1);
    let films = arguments
        .next()
        .map_or(200, |films| films.parse().expect("a number of films"));
    let mut stand_in = StandIn::new(Library::new(films));
    if let Some(pictures) = arguments.next() {
        stand_in = stand_in.with_pictures(pictures.into());
    }
    println!("http://{}", stand_in.start().await);
    _ = tokio::io::stdin().read_to_end(&mut Vec::new()).await;
}
