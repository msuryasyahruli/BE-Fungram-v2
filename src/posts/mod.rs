use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::error::AppError;

pub mod handler;
pub mod repo;

pub const MAX_CAPTION_LEN: usize = 2200;
pub const MIN_POST_MEDIA: usize = 1;
pub const MAX_POST_MEDIA: usize = 10;

#[derive(Debug, Deserialize)]
pub struct CreatePostMediaItem {
    pub media_url: String,
    pub media_type: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub position: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct CreatePostRequest {
    pub caption: Option<String>,
    pub media: Vec<CreatePostMediaItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PostMediaResponse {
    pub id: Uuid,
    pub post_id: Uuid,
    pub media_url: String,
    pub media_type: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub position: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostResponse {
    pub id: Uuid,
    pub user_id: Uuid,
    pub caption: String,
    pub media: Vec<PostMediaResponse>,
    pub created_at: DateTime<Utc>,
}

pub fn validate_create_post_request(req: &CreatePostRequest) -> Result<(), AppError> {
    let mut errors = Map::new();

    if let Some(caption) = &req.caption {
        if caption.chars().count() > MAX_CAPTION_LEN {
            errors.insert(
                "caption".to_string(),
                json!([format!("must be at most {MAX_CAPTION_LEN} characters")]),
            );
        }
    }

    if !(MIN_POST_MEDIA..=MAX_POST_MEDIA).contains(&req.media.len()) {
        errors.insert(
            "media".to_string(),
            json!([format!(
                "must contain between {MIN_POST_MEDIA} and {MAX_POST_MEDIA} items"
            )]),
        );
    } else {
        for (idx, item) in req.media.iter().enumerate() {
            if item.media_url.trim().is_empty() || item.media_url.len() > 2048 {
                errors.insert(
                    format!("media.{idx}.media_url"),
                    json!(["must be a non-empty URL of at most 2048 characters"]),
                );
            }
            if item.media_type.trim().is_empty() || item.media_type.len() > 100 {
                errors.insert(
                    format!("media.{idx}.media_type"),
                    json!(["must be a non-empty string of at most 100 characters"]),
                );
            }
            if let Some(width) = item.width {
                if width <= 0 {
                    errors.insert(
                        format!("media.{idx}.width"),
                        json!(["must be greater than 0"]),
                    );
                }
            }
            if let Some(height) = item.height {
                if height <= 0 {
                    errors.insert(
                        format!("media.{idx}.height"),
                        json!(["must be greater than 0"]),
                    );
                }
            }
        }
    }

    if !errors.is_empty() {
        return Err(AppError::Validation(Value::Object(errors)));
    }

    Ok(())
}
