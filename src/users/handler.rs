use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde_json::json;
use uuid::Uuid;
use validator::Validate;

use crate::{
    auth::jwt::AuthUser,
    error::AppError,
    state::AppState,
    users::{
        clamp_limit, decode_cursor, repo, CursorPage, PaginationQuery, SearchQuery,
        UpdateProfileRequest, UserProfile, UserSummary,
    },
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/me", get(get_me_handler).patch(update_me_handler))
        .route("/search", get(search_users_handler))
        .route("/{user}", get(get_by_username_handler))
        .route("/{user}/follow", post(follow_handler).delete(unfollow_handler))
        .route("/{user}/followers", get(list_followers_handler))
        .route("/{user}/following", get(list_following_handler))
}

async fn get_me_handler(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<UserProfile>, AppError> {
    let profile = repo::get_profile_by_id(&state.db, auth.user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(profile))
}

async fn update_me_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(payload): Json<UpdateProfileRequest>,
) -> Result<Json<UserProfile>, AppError> {
    payload.validate().map_err(|errors| {
        let details = serde_json::to_value(errors).unwrap_or_else(|_| json!({}));
        AppError::Validation(details)
    })?;

    let profile = repo::update_profile(&state.db, auth.user_id, &payload)
        .await?
        .ok_or(AppError::NotFound)?;

    Ok(Json(profile))
}

async fn search_users_handler(
    State(state): State<AppState>,
    Query(params): Query<SearchQuery>,
) -> Result<Json<CursorPage<UserSummary>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);
    let query = params.q.unwrap_or_default();

    let page = repo::search_users(&state.db, &query, cursor, limit).await?;
    Ok(Json(page))
}

async fn get_by_username_handler(
    State(state): State<AppState>,
    Path(username): Path<String>,
) -> Result<Json<UserProfile>, AppError> {
    let profile = repo::get_profile_by_username(&state.db, &username)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(profile))
}

async fn follow_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(target_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    if auth.user_id == target_id {
        return Err(AppError::Validation(json!({
            "target_id": ["cannot follow yourself"]
        })));
    }

    repo::follow_user(&state.db, auth.user_id, target_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unfollow_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(target_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    repo::unfollow_user(&state.db, auth.user_id, target_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_followers_handler(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Query(params): Query<PaginationQuery>,
) -> Result<Json<CursorPage<UserSummary>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);

    let page = repo::list_followers(&state.db, user_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn list_following_handler(
    State(state): State<AppState>,
    Path(user_id): Path<Uuid>,
    Query(params): Query<PaginationQuery>,
) -> Result<Json<CursorPage<UserSummary>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);

    let page = repo::list_following(&state.db, user_id, cursor, limit).await?;
    Ok(Json(page))
}
