use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    dm::{ConversationResponse, MessageResponse, ParticipantSummary},
    error::AppError,
    state::AppState,
    users::{encode_cursor, CursorPage},
    ws::{pubsub, DmReadData, WsServerEvent},
};

#[derive(Debug, sqlx::FromRow)]
struct ConversationRow {
    id: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct MembershipCheck {
    conv_exists: bool,
    is_participant: bool,
}

pub async fn verify_participant(
    pool: &PgPool,
    conversation_id: Uuid,
    user_id: Uuid,
) -> Result<(), AppError> {
    let check = sqlx::query_as::<_, MembershipCheck>(
        r#"
        SELECT
            EXISTS(SELECT 1 FROM conversations WHERE id = $1) AS conv_exists,
            EXISTS(
                SELECT 1
                FROM conversation_participants
                WHERE conversation_id = $1 AND user_id = $2
            ) AS is_participant
        "#,
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    if !check.conv_exists {
        return Err(AppError::NotFound);
    }
    if !check.is_participant {
        return Err(AppError::Forbidden);
    }

    Ok(())
}

pub async fn get_other_participants(
    pool: &PgPool,
    conversation_id: Uuid,
    user_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    let ids = sqlx::query_scalar::<_, Uuid>(
        r#"
        SELECT user_id
        FROM conversation_participants
        WHERE conversation_id = $1 AND user_id != $2
        "#,
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    Ok(ids)
}

async fn hydrate_conversation(
    pool: &PgPool,
    row: ConversationRow,
) -> Result<ConversationResponse, AppError> {
    let participants = sqlx::query_as::<_, ParticipantSummary>(
        r#"
        SELECT
            cp.user_id,
            u.username,
            u.display_name,
            u.avatar_url,
            cp.last_read_at
        FROM conversation_participants cp
        JOIN users u ON u.id = cp.user_id
        WHERE cp.conversation_id = $1
        ORDER BY cp.user_id ASC
        "#,
    )
    .bind(row.id)
    .fetch_all(pool)
    .await?;

    let last_message = sqlx::query_as::<_, MessageResponse>(
        r#"
        SELECT id, conversation_id, sender_id, body, media_url, created_at
        FROM messages
        WHERE conversation_id = $1 AND deleted_at IS NULL
        ORDER BY created_at DESC, id DESC
        LIMIT 1
        "#,
    )
    .bind(row.id)
    .fetch_optional(pool)
    .await?;

    Ok(ConversationResponse {
        id: row.id,
        participants,
        last_message,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

pub async fn find_or_create_conversation(
    pool: &PgPool,
    user_id: Uuid,
    participant_id: Uuid,
) -> Result<(ConversationResponse, bool), AppError> {
    let target_exists = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)"#,
    )
    .bind(participant_id)
    .fetch_one(pool)
    .await?;

    if !target_exists {
        return Err(AppError::NotFound);
    }

    let (first, second) = if user_id < participant_id {
        (user_id, participant_id)
    } else {
        (participant_id, user_id)
    };
    let lock_key = format!("dm:{first}:{second}");

    let mut tx = pool.begin().await?;

    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(&lock_key)
        .execute(&mut *tx)
        .await?;

    let existing = sqlx::query_as::<_, ConversationRow>(
        r#"
        SELECT c.id, c.created_at, c.updated_at
        FROM conversations c
        JOIN conversation_participants p1
          ON p1.conversation_id = c.id AND p1.user_id = $1
        JOIN conversation_participants p2
          ON p2.conversation_id = c.id AND p2.user_id = $2
        WHERE (
            SELECT COUNT(*)
            FROM conversation_participants cp
            WHERE cp.conversation_id = c.id
        ) = 2
        ORDER BY c.created_at ASC, c.id ASC
        LIMIT 1
        "#,
    )
    .bind(first)
    .bind(second)
    .fetch_optional(&mut *tx)
    .await?;

    let (row, created) = if let Some(row) = existing {
        (row, false)
    } else {
        let conv_id = Uuid::new_v4();
        let row = sqlx::query_as::<_, ConversationRow>(
            r#"
            INSERT INTO conversations (id)
            VALUES ($1)
            RETURNING id, created_at, updated_at
            "#,
        )
        .bind(conv_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO conversation_participants (conversation_id, user_id)
            VALUES ($1, $2), ($1, $3)
            "#,
        )
        .bind(conv_id)
        .bind(first)
        .bind(second)
        .execute(&mut *tx)
        .await?;

        (row, true)
    };

    tx.commit().await?;

    let response = hydrate_conversation(pool, row).await?;
    Ok((response, created))
}

pub async fn list_conversations(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<ConversationResponse>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, ConversationRow>(
                r#"
                SELECT c.id, c.created_at, c.updated_at
                FROM conversations c
                JOIN conversation_participants cp
                  ON cp.conversation_id = c.id AND cp.user_id = $1
                WHERE (c.updated_at < $2 OR (c.updated_at = $2 AND c.id < $3))
                ORDER BY c.updated_at DESC, c.id DESC
                LIMIT $4
                "#,
            )
            .bind(user_id)
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, ConversationRow>(
                r#"
                SELECT c.id, c.created_at, c.updated_at
                FROM conversations c
                JOIN conversation_participants cp
                  ON cp.conversation_id = c.id AND cp.user_id = $1
                ORDER BY c.updated_at DESC, c.id DESC
                LIMIT $2
                "#,
            )
            .bind(user_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }

    let next_cursor = if has_more {
        rows.last()
            .map(|last| encode_cursor(last.updated_at, last.id))
    } else {
        None
    };

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(hydrate_conversation(pool, row).await?);
    }

    Ok(CursorPage { items, next_cursor })
}

pub async fn list_messages(
    pool: &PgPool,
    conversation_id: Uuid,
    user_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<MessageResponse>, AppError> {
    verify_participant(pool, conversation_id, user_id).await?;

    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, MessageResponse>(
                r#"
                SELECT id, conversation_id, sender_id, body, media_url, created_at
                FROM messages
                WHERE conversation_id = $1
                  AND deleted_at IS NULL
                  AND (created_at < $2 OR (created_at = $2 AND id < $3))
                ORDER BY created_at DESC, id DESC
                LIMIT $4
                "#,
            )
            .bind(conversation_id)
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, MessageResponse>(
                r#"
                SELECT id, conversation_id, sender_id, body, media_url, created_at
                FROM messages
                WHERE conversation_id = $1
                  AND deleted_at IS NULL
                ORDER BY created_at DESC, id DESC
                LIMIT $2
                "#,
            )
            .bind(conversation_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }

    let next_cursor = if has_more {
        rows.last()
            .map(|last| encode_cursor(last.created_at, last.id))
    } else {
        None
    };

    Ok(CursorPage {
        items: rows,
        next_cursor,
    })
}

pub async fn create_message(
    state: &AppState,
    conversation_id: Uuid,
    sender_id: Uuid,
    body: Option<String>,
    media_url: Option<String>,
) -> Result<MessageResponse, AppError> {
    verify_participant(&state.db, conversation_id, sender_id).await?;

    let msg_id = Uuid::new_v4();
    let mut tx = state.db.begin().await?;

    let message = sqlx::query_as::<_, MessageResponse>(
        r#"
        INSERT INTO messages (id, conversation_id, sender_id, body, media_url)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, conversation_id, sender_id, body, media_url, created_at
        "#,
    )
    .bind(msg_id)
    .bind(conversation_id)
    .bind(sender_id)
    .bind(body)
    .bind(media_url)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        UPDATE conversations
        SET updated_at = $2
        WHERE id = $1
        "#,
    )
    .bind(conversation_id)
    .bind(message.created_at)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let recipients = get_other_participants(&state.db, conversation_id, sender_id).await?;
    let event = WsServerEvent::DmMessage(message.clone());
    for recipient_id in recipients {
        pubsub::publish_user_event(&state.redis, recipient_id, &event).await;
    }

    Ok(message)
}

pub async fn mark_conversation_read(
    state: &AppState,
    conversation_id: Uuid,
    user_id: Uuid,
) -> Result<DateTime<Utc>, AppError> {
    verify_participant(&state.db, conversation_id, user_id).await?;

    let read_at = sqlx::query_scalar::<_, DateTime<Utc>>(
        r#"
        UPDATE conversation_participants
        SET last_read_at = NOW()
        WHERE conversation_id = $1 AND user_id = $2
        RETURNING last_read_at
        "#,
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_one(&state.db)
    .await?;

    let recipients = get_other_participants(&state.db, conversation_id, user_id).await?;
    let event = WsServerEvent::DmRead(DmReadData {
        conversation_id,
        user_id,
        read_at,
    });
    for recipient_id in recipients {
        pubsub::publish_user_event(&state.redis, recipient_id, &event).await;
    }

    Ok(read_at)
}
