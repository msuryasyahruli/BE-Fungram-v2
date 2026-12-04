use axum::Router;

use crate::state::AppState;

pub mod health;

pub fn api_v1_router() -> Router<AppState> {
    Router::new()
        .nest("/auth", crate::auth::handler::router())
        .nest("/users", crate::users::handler::router())
        .nest("/media", crate::media::handler::router())
        .nest(
            "/posts",
            crate::posts::handler::posts_router()
                .merge(crate::interactions::handler::post_interactions_router()),
        )
        .nest("/comments", crate::interactions::handler::comments_router())
        .nest("/notifications", crate::notifications::handler::router())
        .nest("/feed", crate::posts::handler::feed_router())
        .nest("/conversations", crate::dm::handler::router())
        .nest("/ws", crate::ws::handler::router())
}
