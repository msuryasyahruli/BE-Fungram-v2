use std::{future::Future, sync::Arc, time::Duration};

use sqlx::PgPool;
use tokio::sync::RwLock;

use crate::{config::Config, middleware::rate_limit::RateLimiter};

const REDIS_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub redis: redis::Client,
    pub redis_conn: Arc<RwLock<Option<redis::aio::MultiplexedConnection>>>,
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
            redis_conn: Arc::new(RwLock::new(None)),
            s3,
            config,
            rate_limiter,
        }
    }

    pub async fn get_redis_conn(&self) -> anyhow::Result<redis::aio::MultiplexedConnection> {
        if let Some(conn) = self.redis_conn.read().await.as_ref() {
            return Ok(conn.clone());
        }

        let mut guard = self.redis_conn.write().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(conn.clone());
        }

        let conn = tokio::time::timeout(
            REDIS_TIMEOUT,
            self.redis.get_multiplexed_async_connection(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("redis connection timed out"))??;

        *guard = Some(conn.clone());
        Ok(conn)
    }

    pub async fn reset_redis_conn(&self) {
        if let Ok(mut guard) = self.redis_conn.try_write() {
            *guard = None;
        } else {
            *self.redis_conn.write().await = None;
        }
    }

    pub async fn with_redis<T, F, Fut>(&self, op: F) -> anyhow::Result<T>
    where
        F: FnOnce(redis::aio::MultiplexedConnection) -> Fut,
        Fut: Future<Output = redis::RedisResult<T>>,
    {
        let fut = async {
            let conn = self.get_redis_conn().await?;
            match op(conn).await {
                Ok(val) => Ok(val),
                Err(err) => {
                    self.reset_redis_conn().await;
                    Err(err.into())
                }
            }
        };

        match tokio::time::timeout(REDIS_TIMEOUT, fut).await {
            Ok(res) => res,
            Err(_) => {
                if let Ok(mut guard) = self.redis_conn.try_write() {
                    *guard = None;
                }
                Err(anyhow::anyhow!("redis operation timed out"))
            }
        }
    }
}
