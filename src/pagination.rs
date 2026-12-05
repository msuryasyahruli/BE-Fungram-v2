use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::error::AppError;

pub const DEFAULT_PAGE_LIMIT: i64 = 20;
pub const MAX_PAGE_LIMIT: i64 = 50;

#[derive(Debug, Serialize, Deserialize)]
pub struct CursorPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

pub type Cursor = (DateTime<Utc>, Uuid);

#[derive(Debug, Deserialize)]
pub struct PaginationQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

impl PaginationQuery {
    pub fn parse(&self) -> Result<(Option<Cursor>, i64), AppError> {
        let cursor = self
            .cursor
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(decode_cursor)
            .transpose()?;
        Ok((cursor, clamp_limit(self.limit)))
    }
}

pub fn clamp_limit(limit: Option<i64>) -> i64 {
    limit.unwrap_or(DEFAULT_PAGE_LIMIT).clamp(1, MAX_PAGE_LIMIT)
}

pub fn encode_cursor(created_at: DateTime<Utc>, id: Uuid) -> String {
    format!(
        "{}|{}",
        created_at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        id
    )
}

pub fn decode_cursor(cursor: &str) -> Result<(DateTime<Utc>, Uuid), AppError> {
    let (ts_part, id_part) = cursor
        .split_once('|')
        .ok_or_else(|| AppError::Validation(json!({ "cursor": ["invalid cursor format"] })))?;

    let created_at = DateTime::parse_from_rfc3339(ts_part)
        .map_err(|_| AppError::Validation(json!({ "cursor": ["invalid cursor timestamp"] })))?
        .with_timezone(&Utc);

    let id = Uuid::parse_str(id_part)
        .map_err(|_| AppError::Validation(json!({ "cursor": ["invalid cursor id"] })))?;

    Ok((created_at, id))
}

pub fn paginate_rows<T>(
    mut rows: Vec<T>,
    limit: i64,
    cursor_fn: impl FnOnce(&T) -> String,
) -> CursorPage<T> {
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }

    let next_cursor = if has_more {
        rows.last().map(cursor_fn)
    } else {
        None
    };

    CursorPage {
        items: rows,
        next_cursor,
    }
}
