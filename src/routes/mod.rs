use axum::{middleware::from_fn_with_state, Router};

use crate::{middleware::rate_limit::rate_limit_middleware, state::AppState};

pub mod health;

pub fn api_v2_router(state: AppState) -> Router<AppState> {
    let auth_router = crate::auth::handler::router().route_layer(from_fn_with_state(
        (state.clone(), "auth"),
        rate_limit_middleware,
    ));

    let media_router = crate::media::handler::router().route_layer(from_fn_with_state(
        (state, "media"),
        rate_limit_middleware,
    ));

    Router::new()
        .nest("/auth", auth_router)
        .nest("/users", crate::users::handler::router())
        .nest("/media", media_router)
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
