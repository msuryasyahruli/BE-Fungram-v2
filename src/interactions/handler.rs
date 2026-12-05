use axum::{
    extract::State,
    http::StatusCode,
    routing::{delete, get, post},
    Json, Router,
};
use uuid::Uuid;

use crate::{
    auth::jwt::AuthUser,
    error::AppError,
    extract::{AppJson, AppPath, AppQuery},
    interactions::{repo, validate_comment_body, CommentResponse, CreateCommentRequest},
    notifications,
    pagination::{CursorPage, PaginationQuery},
    state::AppState,
};

pub fn post_interactions_router() -> Router<AppState> {
    Router::new()
        .route("/{id}/like", post(like_post_handler).delete(unlike_post_handler))
        .route(
            "/{id}/comments",
            get(list_comments_handler).post(create_comment_handler),
        )
}

pub fn comments_router() -> Router<AppState> {
    Router::new().route("/{id}", delete(delete_comment_handler))
}

async fn like_post_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(post_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    let post_owner_id = repo::get_active_post_owner(&state.db, post_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let newly_liked = repo::like_post(&state.db, auth.user_id, post_id).await?;
    if newly_liked {
        if let Err(err) = notifications::repo::create_and_publish(
            &state,
            post_owner_id,
            auth.user_id,
            "like",
            Some(post_id),
        )
        .await
        {
            tracing::warn!(error = %err, post_id = %post_id, "failed to create like notification");
        }
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn unlike_post_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(post_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    repo::unlike_post(&state.db, auth.user_id, post_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_comments_handler(
    State(state): State<AppState>,
    AppPath(post_id): AppPath<Uuid>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<CommentResponse>>, AppError> {
    let (cursor, limit) = params.parse()?;

    let exists = repo::get_active_post_owner(&state.db, post_id).await?;
    if exists.is_none() {
        return Err(AppError::NotFound);
    }

    let page = repo::list_comments(&state.db, post_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn create_comment_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(post_id): AppPath<Uuid>,
    AppJson(payload): AppJson<CreateCommentRequest>,
) -> Result<(StatusCode, Json<CommentResponse>), AppError> {
    let body = validate_comment_body(&payload.body)?;

    let post_owner_id = repo::get_active_post_owner(&state.db, post_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let comment = repo::create_comment(&state.db, post_id, auth.user_id, &body).await?;

    if let Err(err) = notifications::repo::create_and_publish(
        &state,
        post_owner_id,
        auth.user_id,
        "comment",
        Some(post_id),
    )
    .await
    {
        tracing::warn!(error = %err, post_id = %post_id, "failed to create comment notification");
    }

    Ok((StatusCode::CREATED, Json(comment)))
}

async fn delete_comment_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(comment_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    repo::soft_delete_comment(&state.db, comment_id, auth.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
