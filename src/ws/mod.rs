use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{dm::MessageResponse, notifications::NotificationResponse};

pub mod handler;
pub mod pubsub;

pub const PRESENCE_TTL_SECS: u64 = 60;

pub fn presence_key(user_id: Uuid) -> String {
    format!("presence:{user_id}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DmTypingData {
    pub conversation_id: Uuid,
    pub user_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DmReadData {
    pub conversation_id: Uuid,
    pub user_id: Uuid,
    pub read_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", content = "data")]
pub enum WsServerEvent {
    #[serde(rename = "dm.message")]
    DmMessage(MessageResponse),
    #[serde(rename = "dm.typing")]
    DmTyping(DmTypingData),
    #[serde(rename = "dm.read")]
    DmRead(DmReadData),
    #[serde(rename = "notification.new")]
    NotificationNew(NotificationResponse),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event")]
pub enum WsClientFrame {
    #[serde(rename = "dm.message")]
    DmMessage {
        conversation_id: Uuid,
        body: Option<String>,
        media_url: Option<String>,
    },
    #[serde(rename = "dm.typing")]
    DmTyping { conversation_id: Uuid },
    #[serde(rename = "dm.read")]
    DmRead { conversation_id: Uuid },
}
