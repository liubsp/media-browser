//! Serves the files of a media library to external players, each under a permanent link.

pub mod api;
pub mod artwork;
mod disk;
pub mod library;
pub mod link;
pub mod metadata;
mod reads;
pub mod settings;
mod store;
pub mod stream;

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
pub use media_browser_program::{serve, tls};

use crate::stream::MediaFiles;

#[derive(Clone)]
pub struct AppState {
    pub files: Arc<dyn MediaFiles>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(StatusCode::OK))
        .route("/media/{id}/{file_name}", get(stream::media))
        .with_state(state)
}
