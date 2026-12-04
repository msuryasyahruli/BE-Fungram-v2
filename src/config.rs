use std::env;

use anyhow::{Context, Result};

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub redis_url: String,
    pub jwt_secret: String,
    pub jwt_access_ttl_secs: i64,
    pub jwt_refresh_ttl_secs: i64,
    pub s3_endpoint: String,
    pub s3_bucket: String,
    pub s3_region: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,
    pub rate_limit_max_requests: u64,
    pub rate_limit_window_secs: u64,
    pub trust_proxy_headers: bool,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let host = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let port = env::var("PORT")
            .unwrap_or_else(|_| "8080".to_string())
            .parse::<u16>()
            .context("PORT must be a valid u16")?;

        let database_url = env::var("DATABASE_URL").context("DATABASE_URL is required")?;
        let redis_url = env::var("REDIS_URL").context("REDIS_URL is required")?;
        let jwt_secret = env::var("JWT_SECRET").context("JWT_SECRET is required")?;

        let jwt_access_ttl_secs = env::var("JWT_ACCESS_TTL_SECS")
            .unwrap_or_else(|_| "900".to_string())
            .parse::<i64>()
            .context("JWT_ACCESS_TTL_SECS must be a valid i64")?;

        let jwt_refresh_ttl_secs = env::var("JWT_REFRESH_TTL_SECS")
            .unwrap_or_else(|_| "604800".to_string())
            .parse::<i64>()
            .context("JWT_REFRESH_TTL_SECS must be a valid i64")?;

        let s3_endpoint = env::var("S3_ENDPOINT").context("S3_ENDPOINT is required")?;
        let s3_bucket = env::var("S3_BUCKET").context("S3_BUCKET is required")?;
        let s3_region = env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".to_string());
        let s3_access_key = env::var("S3_ACCESS_KEY").context("S3_ACCESS_KEY is required")?;
        let s3_secret_key = env::var("S3_SECRET_KEY").context("S3_SECRET_KEY is required")?;

        let rate_limit_max_requests = env::var("RATE_LIMIT_MAX_REQUESTS")
            .unwrap_or_else(|_| "60".to_string())
            .parse::<u64>()
            .context("RATE_LIMIT_MAX_REQUESTS must be a valid u64")?;

        let rate_limit_window_secs = env::var("RATE_LIMIT_WINDOW_SECS")
            .unwrap_or_else(|_| "60".to_string())
            .parse::<u64>()
            .context("RATE_LIMIT_WINDOW_SECS must be a valid u64")?;

        let trust_proxy_headers = env::var("TRUST_PROXY_HEADERS")
            .unwrap_or_else(|_| "false".to_string())
            .trim()
            .to_ascii_lowercase()
            .parse::<bool>()
            .context("TRUST_PROXY_HEADERS must be a valid boolean (true or false)")?;

        Ok(Self {
            host,
            port,
            database_url,
            redis_url,
            jwt_secret,
            jwt_access_ttl_secs,
            jwt_refresh_ttl_secs,
            s3_endpoint,
            s3_bucket,
            s3_region,
            s3_access_key,
            s3_secret_key,
            rate_limit_max_requests,
            rate_limit_window_secs,
            trust_proxy_headers,
        })
    }
}
