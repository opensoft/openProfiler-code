use super::{principal, App, Error};
use crate::store::{access::Action, Fault};
use axum::{
    extract::{rejection::JsonRejection, Path, State},
    http::HeaderMap,
    response::IntoResponse,
    Json,
};

fn supports_end(headers: &HeaderMap) -> bool {
    headers
        .get("openprofiler-access-history")
        .is_some_and(|v| v == "2")
}

pub(super) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Path(company): Path<String>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    let reviewer = app.auth.may_review_access(&company, &actor);
    Ok(Json(
        app.store
            .access(&company, &actor, reviewer, None)
            .await?
            .for_client(supports_end(&headers)),
    ))
}
pub(super) async fn apply(
    State(app): State<App>,
    headers: HeaderMap,
    Path(company): Path<String>,
    body: Result<Json<Action>, JsonRejection>,
) -> Result<impl IntoResponse, Error> {
    let actor = principal(&app, &headers).await?;
    let reviewer = app.auth.may_review_access(&company, &actor);
    let Json(action) = body.map_err(|_| Fault::Invalid)?;
    Ok(Json(
        app.store
            .access(&company, &actor, reviewer, Some(action))
            .await?
            .for_client(supports_end(&headers)),
    ))
}
