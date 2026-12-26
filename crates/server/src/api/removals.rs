//! The question before a deletion, and its answer. A question's token is good for one answer to that question, so that
//! nothing is deleted by a press that came by itself, twice or long after.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use axum::response::IntoResponse;
use media_browser_api::{Removal, Removed};
use serde::Deserialize;
use tokio::time::Instant;

use super::Api;
use super::answers::title;
use crate::library::{Plan, Refusal, Target};

/// Nobody reads a question sooner: the second press of a double one comes in this time.
const TOO_EARLY: Duration = Duration::from_secs(1);

const TOO_LATE: Duration = Duration::from_secs(10 * 60);

/// More open questions than this push out the oldest.
const MOST_OPEN: usize = 100;

/// The questions that weren't answered yet, by their tokens.
#[derive(Default)]
pub struct Questions(Mutex<HashMap<String, (Instant, Plan)>>);

impl Questions {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, (Instant, Plan)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, plan: Plan) -> String {
        // The system's randomness seeds each of them.
        let random = || RandomState::new().hash_one(Instant::now());
        let token = format!("{:016x}{:016x}", random(), random());
        let mut open = self.lock();
        open.retain(|_, (asked, _)| asked.elapsed() < TOO_LATE);
        if open.len() >= MOST_OPEN {
            let oldest = open.iter().min_by_key(|(_, (asked, _))| *asked);
            let oldest = oldest.map(|(token, _)| token.clone());
            oldest.and_then(|token| open.remove(&token));
        }
        open.insert(token.clone(), (Instant::now(), plan));
        token
    }

    /// Every answer uses the token up, also one that doesn't count: of many quick presses one would come late enough.
    fn answer(&self, token: &str, target: Target) -> Option<Plan> {
        let (asked, plan) = self.lock().remove(token)?;
        let is_in_time = (TOO_EARLY..TOO_LATE).contains(&asked.elapsed());
        (is_in_time && plan.target() == target).then_some(plan)
    }
}

#[derive(Deserialize)]
pub struct Asked {
    item: Option<String>,
    series: Option<String>,
    season: Option<u16>,
}

impl Asked {
    fn target(&self) -> Result<Target, StatusCode> {
        let missing = |_| StatusCode::NOT_FOUND;
        match (&self.item, &self.series, self.season) {
            (Some(id), None, None) => Ok(Target::Video(id.parse().map_err(missing)?)),
            (None, Some(id), season) => Ok(Target::Series(id.parse().map_err(missing)?, season)),
            _ => Err(StatusCode::BAD_REQUEST),
        }
    }
}

pub async fn question(
    State(api): State<Api>,
    Query(asked): Query<Asked>,
) -> Result<impl IntoResponse, StatusCode> {
    let target = asked.target()?;
    let title = match target {
        Target::Video(id) => api.library.item(&id).map(|item| title(&item)),
        Target::Series(id, _) => api
            .library
            .series_by_id(&id)
            .map(|series| Some(series.name)),
    };
    let title = title.ok_or(StatusCode::NOT_FOUND)?;
    let plan = api.library.plan(target).await.map_err(status)?;
    let removal = Removal {
        title,
        videos: plan.videos(),
        subtitles: plan.subtitles(),
        extras: plan.extras(),
        extra_names: plan.extra_names(),
        bytes: plan.bytes(),
        others_stay: plan.others_stay(),
        token: api.questions.ask(plan),
    };
    Ok(([(CACHE_CONTROL, "no-store")], Json(removal)))
}

pub async fn answer(
    State(api): State<Api>,
    Path(token): Path<String>,
    Query(asked): Query<Asked>,
) -> Result<Json<Removed>, StatusCode> {
    let plan = api.questions.answer(&token, asked.target()?);
    let plan = plan.ok_or(StatusCode::CONFLICT)?;
    // Goes on if whoever asked goes away.
    let removing = tokio::spawn(async move { api.library.remove(plan).await });
    let removed = removing
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let removed = removed.map_err(status)?;
    Ok(Json(Removed {
        deleted: removed.deleted,
        refused: removed.refused,
    }))
}

fn status(refusal: Refusal) -> StatusCode {
    match refusal {
        Refusal::Missing => StatusCode::NOT_FOUND,
        Refusal::Forbidden => StatusCode::FORBIDDEN,
        Refusal::Changed => StatusCode::CONFLICT,
    }
}
