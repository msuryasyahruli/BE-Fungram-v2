use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use uuid::Uuid;

use crate::{
    auth::jwt::AuthUser,
    error::AppError,
    extract::{AppJson, AppPath, AppQuery},
    posts::{repo, validate_create_post_request, CreatePostRequest, PostResponse},
    state::AppState,
    users::{clamp_limit, decode_cursor, CursorPage, PaginationQuery},
};

pub fn posts_router() -> Router<AppState> {
    Router::new()
        .route("/", post(create_post_handler))
        .route("/{id}", get(get_post_handler).delete(delete_post_handler))
}

pub fn feed_router() -> Router<AppState> {
    Router::new()
        .route("/home", get(home_feed_handler))
        .route("/explore", get(explore_feed_handler))
}

async fn create_post_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppJson(payload): AppJson<CreatePostRequest>,
) -> Result<(StatusCode, Json<PostResponse>), AppError> {
    validate_create_post_request(&payload)?;
    let post = repo::create_post(&state.db, auth.user_id, &payload).await?;
    Ok((StatusCode::CREATED, Json(post)))
}

async fn get_post_handler(
    State(state): State<AppState>,
    AppPath(post_id): AppPath<Uuid>,
) -> Result<Json<PostResponse>, AppError> {
    let post = repo::get_post_by_id(&state.db, post_id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(post))
}

async fn delete_post_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(post_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    repo::soft_delete_post(&state.db, post_id, auth.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn home_feed_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<PostResponse>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);

    let page = repo::get_home_feed(&state.db, auth.user_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn explore_feed_handler(
    State(state): State<AppState>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<PostResponse>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);

    let page = repo::get_explore_feed(&state.db, cursor, limit).await?;
    Ok(Json(page))
}
