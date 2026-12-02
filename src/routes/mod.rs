use axum::Router;

use crate::state::AppState;

pub mod health;

pub fn api_v1_router() -> Router<AppState> {
    Router::new()
        .nest("/auth", crate::auth::handler::router())
        .nest("/users", crate::users::handler::router())
}
