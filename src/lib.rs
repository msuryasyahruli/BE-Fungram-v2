use axum::{
    http::{header, Method, Request},
    routing::get,
    Router,
};
use tower_http::{
    cors::{Any, CorsLayer},
    trace::TraceLayer,
};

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
pub mod pagination;
pub mod posts;
pub mod routes;
pub mod state;
pub mod users;
pub mod validation;
pub mod ws;

pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::ACCEPT]);

    let trace = TraceLayer::new_for_http().make_span_with(|request: &Request<_>| {
        tracing::info_span!(
            "http_request",
            method = %request.method(),
            path = %request.uri().path()
        )
    });

    Router::new()
        .route("/health", get(routes::health::health_handler))
        .nest("/api/v2", routes::api_v2_router(state.clone()))
        .fallback(|| async { AppError::NotFound })
        .layer(cors)
        .layer(trace)
        .with_state(state)
}
