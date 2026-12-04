use axum::{routing::get, Router};
use tower_http::trace::TraceLayer;

use crate::{error::AppError, state::AppState};

pub mod auth;
pub mod config;
pub mod dm;
pub mod error;
pub mod extract;
pub mod interactions;
pub mod media;
pub mod middleware;
pub mod notifications;
pub mod posts;
pub mod routes;
pub mod state;
pub mod users;
pub mod validation;
pub mod ws;

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(routes::health::health_handler))
        .nest("/api/v1", routes::api_v1_router(state.clone()))
        .fallback(|| async { AppError::NotFound })
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
