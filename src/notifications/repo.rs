use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    error::AppError,
    notifications::{NotificationEvent, NotificationResponse},
    state::AppState,
    users::{encode_cursor, CursorPage},
};

pub fn user_events_channel(recipient_id: Uuid) -> String {
    format!("user:{recipient_id}:events")
}

pub fn build_notification_event(notification: NotificationResponse) -> NotificationEvent {
    NotificationEvent {
        event: "notification.new".to_string(),
        data: notification,
    }
}

pub async fn create_and_publish(
    state: &AppState,
    recipient_id: Uuid,
    actor_id: Uuid,
    kind: &str,
    target_id: Option<Uuid>,
) -> Result<Option<NotificationResponse>, AppError> {
    if recipient_id == actor_id {
        return Ok(None);
    }

    let notification_id = Uuid::new_v4();
    let notification = sqlx::query_as::<_, NotificationResponse>(
        r#"
        INSERT INTO notifications (id, recipient_id, actor_id, kind, target_id)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, recipient_id, actor_id, kind, target_id, read_at, created_at
        "#,
    )
    .bind(notification_id)
    .bind(recipient_id)
    .bind(actor_id)
    .bind(kind)
    .bind(target_id)
    .fetch_one(&state.db)
    .await?;

    let channel = user_events_channel(recipient_id);
    let event = build_notification_event(notification.clone());
    match serde_json::to_string(&event) {
        Ok(payload) => match state.redis.get_multiplexed_async_connection().await {
            Ok(mut conn) => {
                if let Err(err) =
                    redis::AsyncCommands::publish::<_, _, ()>(&mut conn, &channel, payload).await
                {
                    tracing::warn!(
                        channel = %channel,
                        error = %err,
                        "failed to publish notification event to redis"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(
                    channel = %channel,
                    error = %err,
                    "failed to connect to redis for notification publish"
                );
            }
        },
        Err(err) => {
            tracing::warn!(
                channel = %channel,
                error = %err,
                "failed to serialize notification event"
            );
        }
    }

    Ok(Some(notification))
}

pub async fn list_notifications(
    pool: &PgPool,
    recipient_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<NotificationResponse>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, NotificationResponse>(
                r#"
                SELECT id, recipient_id, actor_id, kind, target_id, read_at, created_at
                FROM notifications
                WHERE recipient_id = $1
                  AND (created_at < $2 OR (created_at = $2 AND id < $3))
                ORDER BY created_at DESC, id DESC
                LIMIT $4
                "#,
            )
            .bind(recipient_id)
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, NotificationResponse>(
                r#"
                SELECT id, recipient_id, actor_id, kind, target_id, read_at, created_at
                FROM notifications
                WHERE recipient_id = $1
                ORDER BY created_at DESC, id DESC
                LIMIT $2
                "#,
            )
            .bind(recipient_id)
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

pub async fn mark_notifications_read(
    pool: &PgPool,
    recipient_id: Uuid,
    ids: Option<&[Uuid]>,
) -> Result<(), AppError> {
    match ids {
        None => {
            sqlx::query(
                r#"
                UPDATE notifications
                SET read_at = NOW()
                WHERE recipient_id = $1 AND read_at IS NULL
                "#,
            )
            .bind(recipient_id)
            .execute(pool)
            .await?;
        }
        Some([]) => {}
        Some(target_ids) => {
            sqlx::query(
                r#"
                UPDATE notifications
                SET read_at = NOW()
                WHERE recipient_id = $1 AND id = ANY($2) AND read_at IS NULL
                "#,
            )
            .bind(recipient_id)
            .bind(target_ids)
            .execute(pool)
            .await?;
        }
    }

    Ok(())
}
