use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::error::AppError;

pub mod handler;
pub mod repo;

pub const MAX_COMMENT_LEN: usize = 2000;

#[derive(Debug, Deserialize)]
pub struct CreateCommentRequest {
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CommentResponse {
    pub id: Uuid,
    pub post_id: Uuid,
    pub user_id: Uuid,
    pub body: String,
    pub created_at: DateTime<Utc>,
}

pub fn validate_comment_body(body: &str) -> Result<String, AppError> {
    let trimmed = body.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_COMMENT_LEN {
        return Err(AppError::Validation(json!({
            "body": [format!("must be between 1 and {MAX_COMMENT_LEN} characters")]
        })));
    }
    Ok(trimmed.to_string())
}
