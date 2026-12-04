use std::sync::Arc;

use sqlx::PgPool;

use crate::{config::Config, middleware::rate_limit::RateLimiter};

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub redis: redis::Client,
    pub s3: aws_sdk_s3::Client,
    pub config: Arc<Config>,
    pub rate_limiter: Arc<RateLimiter>,
}

impl AppState {
    pub fn new(
        db: PgPool,
        redis: redis::Client,
        s3: aws_sdk_s3::Client,
        config: Arc<Config>,
    ) -> Self {
        let rate_limiter = Arc::new(RateLimiter::new(
            redis.clone(),
            config.rate_limit_max_requests,
            config.rate_limit_window_secs,
        ));
        Self {
            db,
            redis,
            s3,
            config,
            rate_limiter,
        }
    }
}
