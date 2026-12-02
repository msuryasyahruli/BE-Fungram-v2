use axum::{routing::get, Router};
use tower_http::trace::TraceLayer;

use crate::state::AppState;

pub mod config;
pub mod error;
pub mod routes;
pub mod state;

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(routes::health::health_handler))
        .nest("/api/v1", routes::api_v1_router())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
