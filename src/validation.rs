use serde::{Deserialize, Deserializer};
use serde_json::json;
use validator::Validate;

use crate::error::AppError;

pub const MAX_HTTP_URL_LEN: usize = 2048;

pub fn validate_request<T: Validate>(req: &T) -> Result<(), AppError> {
    req.validate().map_err(|errors| {
        let details = serde_json::to_value(errors).unwrap_or_else(|_| json!({}));
        AppError::Validation(details)
    })
}

pub fn deserialize_double_option<'de, T, D>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub fn validate_http_url(raw: &str) -> Result<(), &'static str> {
    if raw.is_empty()
        || raw != raw.trim()
        || raw.chars().any(char::is_whitespace)
        || raw.chars().count() > MAX_HTTP_URL_LEN
    {
        return Err("must be a non-empty http or https URL of at most 2048 characters");
    }

    let parsed = url::Url::parse(raw).map_err(|_| "must be a valid http or https URL")?;

    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err("URL scheme must be http or https"),
    }

    if !parsed.has_host() || parsed.host_str().is_none_or(str::is_empty) {
        return Err("URL must include a valid host");
    }

    Ok(())
}
