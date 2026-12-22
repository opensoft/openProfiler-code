use super::{principal, App, Error};
use crate::store::{
    setup::{Review, Submission},
    Fault,
};
use axum::{
    extract::{rejection::JsonRejection, Path, State},
    http::HeaderMap,
    response::IntoResponse,
    Json,
};
use uuid::Uuid;

pub(super) async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Path(company): Path<String>,
    body: Result<Json<Submission>, JsonRejection>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    let Json(submission) = body.map_err(|_| Fault::Invalid)?;
    Ok(Json(
        app.store
            .create_setup(&company, &actor, submission)
            .await?
            .legacy(),
    ))
}

pub(super) async fn detail(
    State(app): State<App>,
    headers: HeaderMap,
    Path((company, request_id)): Path<(String, String)>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    let id = Uuid::parse_str(&request_id).map_err(|_| Fault::Invalid)?;
    let reviewer = app.auth.may_review_setup(&company, &actor);
    Ok(Json(
        app.store
            .setup(&company, id, &actor, reviewer)
            .await?
            .legacy(),
    ))
}

pub(super) async fn review(
    State(app): State<App>,
    headers: HeaderMap,
    Path((company, request_id)): Path<(String, String)>,
    body: Result<Json<Review>, JsonRejection>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    if !app.auth.may_review_setup(&company, &actor) {
        return Err(Fault::Action.into());
    }
    let id = Uuid::parse_str(&request_id).map_err(|_| Fault::Invalid)?;
    let Json(review) = body.map_err(|_| Fault::Invalid)?;
    Ok(Json(
        app.store
            .review_setup(&company, id, &actor, review)
            .await?
            .legacy(),
    ))
}

use crate::{model::Projection, store::setup::registration::Link};
use axum::http::StatusCode;
use opensoft_open_profiler_catalog::setup::RegistrationRequest;

pub(super) async fn mine(
    State(app): State<App>,
    headers: HeaderMap,
    Path(company): Path<String>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    Ok(Json(app.store.my_setups(&company, &actor).await?))
}

pub(super) async fn register(
    State(app): State<App>,
    headers: HeaderMap,
    Path((company, id)): Path<(String, Uuid)>,
    body: Result<Json<RegistrationRequest>, JsonRejection>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    let Json(proposal) = body.map_err(|_| Fault::Invalid)?;
    let manager = app.auth.may_review_access(&company, &actor);
    Ok(Json(
        app.store
            .registration(&company, &actor, id, Some(proposal), false, manager)
            .await?,
    ))
}

pub(super) async fn progress(
    State(app): State<App>,
    headers: HeaderMap,
    Path((company, id)): Path<(String, Uuid)>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    let reviewer = app.auth.may_review_setup(&company, &actor);
    Ok(Json(
        app.store
            .registration(&company, &actor, id, None, reviewer, false)
            .await?,
    ))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Publication {
    projection: Projection,
    link: Link,
}

pub(super) async fn publish(
    State(app): State<App>,
    headers: HeaderMap,
    Path(company): Path<String>,
    body: Result<Json<Publication>, JsonRejection>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    if !app.auth.may_publish(&company, &actor) {
        return Err(Fault::Action.into());
    }
    let Json(publication) = body.map_err(|_| Fault::Invalid)?;
    app.store
        .publish_registration(&company, publication.projection, Some(publication.link))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
