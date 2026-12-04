use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::error::AppError;

pub mod handler;
pub mod repo;

pub const MAX_MESSAGE_BODY_LEN: usize = 4000;
pub const MAX_MEDIA_URL_LEN: usize = 2048;

#[derive(Debug, Deserialize)]
pub struct CreateConversationRequest {
    pub participant_id: Uuid,
}

#[derive(Debug, Deserialize)]
pub struct SendMessageRequest {
    pub body: Option<String>,
    pub media_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct MessageResponse {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub sender_id: Uuid,
    pub body: Option<String>,
    pub media_url: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ParticipantSummary {
    pub user_id: Uuid,
    pub username: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub last_read_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationResponse {
    pub id: Uuid,
    pub participants: Vec<ParticipantSummary>,
    pub last_message: Option<MessageResponse>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub fn validate_message_content(
    body: Option<&str>,
    media_url: Option<&str>,
) -> Result<(Option<String>, Option<String>), AppError> {
    let cleaned_body = body
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let cleaned_media = media_url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if cleaned_body.is_none() && cleaned_media.is_none() {
        return Err(AppError::Validation(json!({
            "body": ["body or media_url must be provided"]
        })));
    }

    if let Some(ref text) = cleaned_body {
        if text.chars().count() > MAX_MESSAGE_BODY_LEN {
            return Err(AppError::Validation(json!({
                "body": [format!("message body must be at most {MAX_MESSAGE_BODY_LEN} characters")]
            })));
        }
    }

    if let Some(ref url) = cleaned_media {
        if url.len() > MAX_MEDIA_URL_LEN {
            return Err(AppError::Validation(json!({
                "media_url": [format!("media_url must be at most {MAX_MEDIA_URL_LEN} characters")]
            })));
        }
    }

    Ok((cleaned_body, cleaned_media))
}
