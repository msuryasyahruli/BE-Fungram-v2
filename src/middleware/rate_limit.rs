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

use crate::{error::AppError, state::AppState};

const REDIS_TIMEOUT: Duration = Duration::from_millis(200);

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
    max_requests: u64,
    window_secs: u64,
    fallback: Mutex<HashMap<String, (u64, Instant)>>,
}

impl RateLimiter {
    pub fn new(redis: redis::Client, max_requests: u64, window_secs: u64) -> Self {
        Self {
            redis,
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

    async fn check_redis(&self, key: &str) -> anyhow::Result<(u64, i64)> {
        let script = redis::Script::new(RATE_LIMIT_LUA);
        let fut = async {
            let mut conn = self.redis.get_multiplexed_async_connection().await?;
            let result: (u64, i64) = script
                .key(key)
                .arg(self.window_secs)
                .invoke_async(&mut conn)
                .await?;
            Ok::<(u64, i64), redis::RedisError>(result)
        };

        match tokio::time::timeout(REDIS_TIMEOUT, fut).await {
            Ok(Ok(res)) => Ok(res),
            Ok(Err(err)) => Err(err.into()),
            Err(_) => Err(anyhow::anyhow!("redis rate limit check timed out")),
        }
    }

    fn check_in_memory(&self, key: &str) -> Result<(), AppError> {
        let mut map = self
            .fallback
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let window = Duration::from_secs(self.window_secs);

        let (count, started_at) = match map.get_mut(key) {
            Some((count, started_at)) if now.duration_since(*started_at) < window => {
                *count += 1;
                (*count, *started_at)
            }
            _ => {
                map.insert(key.to_string(), (1, now));
                (1, now)
            }
        };

        if count > self.max_requests {
            let elapsed = now.duration_since(started_at);
            let retry_after_secs = window.saturating_sub(elapsed).as_secs().max(1);
            return Err(AppError::RateLimited { retry_after_secs });
        }

        Ok(())
    }
}

pub fn extract_client_ip(req: &Request) -> String {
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
    let client_ip = extract_client_ip(&req);
    state.rate_limiter.check(route_group, &client_ip).await?;
    Ok(next.run(req).await)
}
