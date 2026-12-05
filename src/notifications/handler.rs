use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, patch},
    Json, Router,
};

use crate::{
    auth::jwt::AuthUser,
    error::AppError,
    extract::{AppJson, AppQuery},
    notifications::{repo, MarkNotificationsReadRequest, NotificationResponse},
    pagination::{CursorPage, PaginationQuery},
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_notifications_handler))
        .route("/read", patch(mark_notifications_read_handler))
}

async fn list_notifications_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<NotificationResponse>>, AppError> {
    let (cursor, limit) = params.parse()?;
    let page = repo::list_notifications(&state.db, auth.user_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn mark_notifications_read_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppJson(payload): AppJson<MarkNotificationsReadRequest>,
) -> Result<StatusCode, AppError> {
    repo::mark_notifications_read(&state.db, auth.user_id, payload.ids.as_deref()).await?;
    Ok(StatusCode::NO_CONTENT)
}
