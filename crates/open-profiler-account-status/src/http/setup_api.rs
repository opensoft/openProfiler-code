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
        app.store.create_setup(&company, &actor, submission).await?,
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
    Ok(Json(app.store.setup(&company, id, &actor, reviewer).await?))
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
        app.store.review_setup(&company, id, &actor, review).await?,
    ))
}
