//! The server's tests, as its users meet it: over HTTP, through links and settings files.

mod api;
mod artwork;
mod belongings;
mod crowd;
mod doubts;
mod ignored;
mod kept;
mod lasting;
mod library;
mod links;
mod meanwhile;
mod metadata;
mod moves;
mod probing;
mod program;
mod random;
mod remove;
mod removing;
mod replaced;
mod settings;
mod shelf;
mod site;
mod streaming;
#[path = "../../../metadata/tests/it/stub.rs"]
#[allow(dead_code)]
mod stub;
mod support;
mod tls;
mod tmdb;
mod unreadable;
mod waiting;
