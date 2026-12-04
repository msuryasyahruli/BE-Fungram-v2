use axum::{extract::State, http::StatusCode, routing::post, Json, Router};

use crate::{
    auth::service::{
        self, AuthResponse, LoginRequest, LogoutRequest, RefreshRequest, RegisterRequest,
        TokenPairResponse,
    },
    error::AppError,
    extract::AppJson,
    state::AppState,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/register", post(register_handler))
        .route("/login", post(login_handler))
        .route("/refresh", post(refresh_handler))
        .route("/logout", post(logout_handler))
}

async fn register_handler(
    State(state): State<AppState>,
    AppJson(payload): AppJson<RegisterRequest>,
) -> Result<(StatusCode, Json<AuthResponse>), AppError> {
    let response = service::register(&state, payload).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn login_handler(
    State(state): State<AppState>,
    AppJson(payload): AppJson<LoginRequest>,
) -> Result<(StatusCode, Json<AuthResponse>), AppError> {
    let response = service::login(&state, payload).await?;
    Ok((StatusCode::OK, Json(response)))
}

async fn refresh_handler(
    State(state): State<AppState>,
    AppJson(payload): AppJson<RefreshRequest>,
) -> Result<(StatusCode, Json<TokenPairResponse>), AppError> {
    let response = service::refresh(&state, payload).await?;
    Ok((StatusCode::OK, Json(response)))
}

async fn logout_handler(
    State(state): State<AppState>,
    AppJson(payload): AppJson<LogoutRequest>,
) -> Result<StatusCode, AppError> {
    service::logout(&state, payload).await?;
    Ok(StatusCode::NO_CONTENT)
}
