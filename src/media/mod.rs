use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::error::AppError;

pub mod handler;
pub mod s3;

pub const MAX_MEDIA_SIZE_BYTES: i64 = 50 * 1024 * 1024;
pub const PRESIGN_EXPIRES_IN_SECS: u64 = 900;
pub const ALLOWED_CONTENT_TYPES: [&str; 4] = [
    "image/jpeg",
    "image/png",
    "image/webp",
    "video/mp4",
];

#[derive(Debug, Deserialize)]
pub struct PresignRequest {
    pub content_type: String,
    pub size_bytes: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PresignResponse {
    pub upload_url: String,
    pub media_url: String,
    pub key: String,
    pub expires_in_secs: u64,
}

pub fn extension_for_content_type(content_type: &str) -> Option<&'static str> {
    match content_type {
        "image/jpeg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        "video/mp4" => Some("mp4"),
        _ => None,
    }
}

pub fn validate_presign_request(req: &PresignRequest) -> Result<&'static str, AppError> {
    let mut errors = Map::new();

    let ext = extension_for_content_type(req.content_type.as_str());
    if ext.is_none() {
        errors.insert(
            "content_type".to_string(),
            json!([format!(
                "must be one of: {}",
                ALLOWED_CONTENT_TYPES.join(", ")
            )]),
        );
    }

    if !(1..=MAX_MEDIA_SIZE_BYTES).contains(&req.size_bytes) {
        errors.insert(
            "size_bytes".to_string(),
            json!([format!(
                "must be between 1 and {} bytes",
                MAX_MEDIA_SIZE_BYTES
            )]),
        );
    }

    if !errors.is_empty() {
        return Err(AppError::Validation(Value::Object(errors)));
    }

    Ok(ext.expect("validated extension"))
}
