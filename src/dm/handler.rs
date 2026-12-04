use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, patch},
    Json, Router,
};
use serde_json::json;
use uuid::Uuid;

use crate::{
    auth::jwt::AuthUser,
    dm::{
        repo, validate_message_content, ConversationResponse, CreateConversationRequest,
        MessageResponse, SendMessageRequest,
    },
    error::AppError,
    extract::{AppJson, AppPath, AppQuery},
    state::AppState,
    users::{clamp_limit, decode_cursor, CursorPage, PaginationQuery},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/",
            get(list_conversations_handler).post(create_conversation_handler),
        )
        .route(
            "/{id}/messages",
            get(list_messages_handler).post(send_message_handler),
        )
        .route("/{id}/read", patch(mark_read_handler))
}

async fn list_conversations_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<ConversationResponse>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);

    let page = repo::list_conversations(&state.db, auth.user_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn create_conversation_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppJson(payload): AppJson<CreateConversationRequest>,
) -> Result<(StatusCode, Json<ConversationResponse>), AppError> {
    if payload.participant_id == auth.user_id {
        return Err(AppError::Validation(json!({
            "participant_id": ["cannot create a conversation with yourself"]
        })));
    }

    let (conversation, created) =
        repo::find_or_create_conversation(&state.db, auth.user_id, payload.participant_id).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(conversation)))
}

async fn list_messages_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(conversation_id): AppPath<Uuid>,
    AppQuery(params): AppQuery<PaginationQuery>,
) -> Result<Json<CursorPage<MessageResponse>>, AppError> {
    let cursor = params
        .cursor
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(decode_cursor)
        .transpose()?;
    let limit = clamp_limit(params.limit);

    let page = repo::list_messages(&state.db, conversation_id, auth.user_id, cursor, limit).await?;
    Ok(Json(page))
}

async fn send_message_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(conversation_id): AppPath<Uuid>,
    AppJson(payload): AppJson<SendMessageRequest>,
) -> Result<(StatusCode, Json<MessageResponse>), AppError> {
    let (body, media_url) =
        validate_message_content(payload.body.as_deref(), payload.media_url.as_deref())?;

    let message =
        repo::create_message(&state, conversation_id, auth.user_id, body, media_url).await?;
    Ok((StatusCode::CREATED, Json(message)))
}

async fn mark_read_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppPath(conversation_id): AppPath<Uuid>,
) -> Result<StatusCode, AppError> {
    repo::mark_conversation_read(&state, conversation_id, auth.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
