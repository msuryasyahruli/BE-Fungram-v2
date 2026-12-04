use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::Response,
};
use tokio::sync::RwLock;

use crate::{error::AppError, state::AppState};

const REDIS_TIMEOUT: Duration = Duration::from_millis(200);
const FALLBACK_PRUNE_THRESHOLD: usize = 1024;

const RATE_LIMIT_LUA: &str = r#"
local c = redis.call('INCR', KEYS[1])
if c == 1 then
    redis.call('EXPIRE', KEYS[1], ARGV[1])
end
local ttl = redis.call('TTL', KEYS[1])
return {c, ttl}
"#;

pub struct RateLimiter {
    redis: redis::Client,
    conn: RwLock<Option<redis::aio::MultiplexedConnection>>,
    max_requests: u64,
    window_secs: u64,
    fallback: Mutex<HashMap<String, (u64, Instant)>>,
}

impl RateLimiter {
    pub fn new(redis: redis::Client, max_requests: u64, window_secs: u64) -> Self {
        Self {
            redis,
            conn: RwLock::new(None),
            max_requests,
            window_secs: window_secs.max(1),
            fallback: Mutex::new(HashMap::new()),
        }
    }

    pub async fn check(&self, route_group: &str, client_ip: &str) -> Result<(), AppError> {
        let key = format!("rl:{route_group}:{client_ip}");

        match self.check_redis(&key).await {
            Ok((count, ttl)) => {
                if count > self.max_requests {
                    let retry_after_secs = if ttl > 0 {
                        ttl as u64
                    } else {
                        self.window_secs
                    };
                    return Err(AppError::RateLimited { retry_after_secs });
                }
                Ok(())
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    key = %key,
                    "redis rate limiter unavailable, falling back to in-memory counter"
                );
                self.check_in_memory(&key)
            }
        }
    }

    async fn get_connection(&self) -> redis::RedisResult<redis::aio::MultiplexedConnection> {
        if let Some(conn) = self.conn.read().await.as_ref() {
            return Ok(conn.clone());
        }

        let mut guard = self.conn.write().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(conn.clone());
        }

        let conn = self.redis.get_multiplexed_async_connection().await?;
        *guard = Some(conn.clone());
        Ok(conn)
    }

    async fn check_redis(&self, key: &str) -> anyhow::Result<(u64, i64)> {
        let script = redis::Script::new(RATE_LIMIT_LUA);
        let fut = async {
            let mut conn = self.get_connection().await?;
            let result: redis::RedisResult<(u64, i64)> = script
                .key(key)
                .arg(self.window_secs)
                .invoke_async(&mut conn)
                .await;
            if result.is_err() {
                *self.conn.write().await = None;
            }
            result
        };

        match tokio::time::timeout(REDIS_TIMEOUT, fut).await {
            Ok(Ok(res)) => Ok(res),
            Ok(Err(err)) => Err(err.into()),
            Err(_) => {
                if let Ok(mut guard) = self.conn.try_write() {
                    *guard = None;
                }
                Err(anyhow::anyhow!("redis rate limit check timed out"))
            }
        }
    }

    fn check_in_memory(&self, key: &str) -> Result<(), AppError> {
        let mut map = self
            .fallback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let window = Duration::from_secs(self.window_secs);

        if map.len() >= FALLBACK_PRUNE_THRESHOLD {
            map.retain(|_, (_, expires_at)| *expires_at > now);
        }

        let (count, expires_at) = match map.get_mut(key) {
            Some((count, expires_at)) if *expires_at > now => {
                *count += 1;
                (*count, *expires_at)
            }
            _ => {
                let expires_at = now + window;
                map.insert(key.to_string(), (1, expires_at));
                (1, expires_at)
            }
        };

        if count > self.max_requests {
            let retry_after_secs = expires_at.saturating_duration_since(now).as_secs().max(1);
            return Err(AppError::RateLimited { retry_after_secs });
        }

        Ok(())
    }
}

pub fn extract_client_ip(req: &Request, trust_proxy_headers: bool) -> String {
    if trust_proxy_headers {
        if let Some(xff) = req
            .headers()
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
        {
            if let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty()) {
                return first.to_string();
            }
        }

        if let Some(real_ip) = req
            .headers()
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return real_ip.to_string();
        }
    }

    if let Some(ConnectInfo(addr)) = req.extensions().get::<ConnectInfo<SocketAddr>>() {
        return addr.ip().to_string();
    }

    "unknown".to_string()
}

pub async fn rate_limit_middleware(
    State((state, route_group)): State<(AppState, &'static str)>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let client_ip = extract_client_ip(&req, state.config.trust_proxy_headers);
    state.rate_limiter.check(route_group, &client_ip).await?;
    Ok(next.run(req).await)
}
