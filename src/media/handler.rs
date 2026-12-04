use axum::{extract::State, routing::post, Json, Router};

use crate::{
    auth::jwt::AuthUser,
    error::AppError,
    extract::AppJson,
    media::{s3, validate_presign_request, PresignRequest, PresignResponse},
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/presign", post(presign_handler))
}

async fn presign_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    AppJson(payload): AppJson<PresignRequest>,
) -> Result<Json<PresignResponse>, AppError> {
    let ext = validate_presign_request(&payload)?;
    let response = s3::create_presigned_upload(
        &state.s3,
        &state.config,
        auth.user_id,
        &payload.content_type,
        payload.size_bytes,
        ext,
    )
    .await?;

    Ok(Json(response))
}
