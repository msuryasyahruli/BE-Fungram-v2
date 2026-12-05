use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    auth::jwt::AuthUser,
    error::AppError,
    extract::{AppJson, AppPath, AppQuery},
    pagination::{clamp_limit, decode_cursor, CursorPage, PaginationQuery},
    state::AppState,
    users::{repo, SearchQuery, UpdateProfileRequest, UserProfile, UserSummary},
    validation::validate_request,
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
    AppJson(mut payload): AppJson<UpdateProfileRequest>,
) -> Result<Json<UserProfile>, AppError> {
    if let Some(ref mut name) = payload.display_name {
        *name = name.trim().to_string();
    }
    if let Some(ref mut bio) = payload.bio {
        *bio = bio.trim().to_string();
    }
    if let Some(Some(ref mut url)) = payload.avatar_url {
        *url = url.trim().to_string();
    }
    validate_request(&payload)?;

    let profile = repo::update_profile(&state.db, auth.user_id, &payload)
        .await?
        .ok_or(AppError::NotFound)?;

    Ok(Json(profile))
}

async fn search_users_handler(
    State(state): State<AppState>,
    AppQuery(params): AppQuery<SearchQuery>,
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
    AppPath(username): AppPath<String>,
) -> Result<Json<UserProfile>, AppError> {
    let profile = repo::get_profile_by_username(&state.db, &username)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(profile))
}

async fn follow_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(target_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    if auth.user_id == target_id {
        return Err(AppError::Validation(json!({
            "target_id": ["cannot follow yourself"]
        })));
    }

    let newly_followed = repo::follow_user(&state.db, auth.user_id, target_id).await?;
    if newly_followed {
        if let Err(err) = crate::notifications::repo::create_and_publish(
            &state,
            target_id,
            auth.user_id,
            "follow",
            None,
        )
        .await
        {
            tracing::warn!(error = %err, target_id = %target_id, "failed to create follow notification");
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn unfollow_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(target_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    repo::unfollow_user(&state.db, auth.user_id, target_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_followers_handler(
    State(state): State<AppState>,
    AppPath(user_id): AppPath<Uuid>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<UserSummary>>, AppError> {
    let (cursor, limit) = params.parse()?;
    let page = repo::list_followers(&state.db, user_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn list_following_handler(
    State(state): State<AppState>,
    AppPath(user_id): AppPath<Uuid>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<UserSummary>>, AppError> {
    let (cursor, limit) = params.parse()?;
    let page = repo::list_following(&state.db, user_id, cursor, limit).await?;
    Ok(Json(page))
}
