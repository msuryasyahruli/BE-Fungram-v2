use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    error::AppError,
    interactions::CommentResponse,
    users::{encode_cursor, CursorPage},
};

pub async fn get_active_post_owner(
    pool: &PgPool,
    post_id: Uuid,
) -> Result<Option<Uuid>, AppError> {
    let owner_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        SELECT user_id
        FROM posts
        WHERE id = $1 AND deleted_at IS NULL
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    Ok(owner_id)
}

pub async fn like_post(
    pool: &PgPool,
    user_id: Uuid,
    post_id: Uuid,
) -> Result<bool, AppError> {
    let result = sqlx::query(
        r#"
        INSERT INTO likes (user_id, post_id)
        VALUES ($1, $2)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(user_id)
    .bind(post_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected() > 0)
}

pub async fn unlike_post(
    pool: &PgPool,
    user_id: Uuid,
    post_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        DELETE FROM likes
        WHERE user_id = $1 AND post_id = $2
        "#,
    )
    .bind(user_id)
    .bind(post_id)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn create_comment(
    pool: &PgPool,
    post_id: Uuid,
    user_id: Uuid,
    body: &str,
) -> Result<CommentResponse, AppError> {
    let comment_id = Uuid::new_v4();
    let comment = sqlx::query_as::<_, CommentResponse>(
        r#"
        INSERT INTO comments (id, post_id, user_id, body)
        VALUES ($1, $2, $3, $4)
        RETURNING id, post_id, user_id, body, created_at
        "#,
    )
    .bind(comment_id)
    .bind(post_id)
    .bind(user_id)
    .bind(body)
    .fetch_one(pool)
    .await?;

    Ok(comment)
}

pub async fn list_comments(
    pool: &PgPool,
    post_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<CommentResponse>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, CommentResponse>(
                r#"
                SELECT id, post_id, user_id, body, created_at
                FROM comments
                WHERE post_id = $1
                  AND deleted_at IS NULL
                  AND (created_at < $2 OR (created_at = $2 AND id < $3))
                ORDER BY created_at DESC, id DESC
                LIMIT $4
                "#,
            )
            .bind(post_id)
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, CommentResponse>(
                r#"
                SELECT id, post_id, user_id, body, created_at
                FROM comments
                WHERE post_id = $1
                  AND deleted_at IS NULL
                ORDER BY created_at DESC, id DESC
                LIMIT $2
                "#,
            )
            .bind(post_id)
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

pub async fn soft_delete_comment(
    pool: &PgPool,
    comment_id: Uuid,
    requester_id: Uuid,
) -> Result<(), AppError> {
    let owner_id = sqlx::query_scalar::<_, Uuid>(
        r#"
        SELECT user_id
        FROM comments
        WHERE id = $1 AND deleted_at IS NULL
        "#,
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?;

    let Some(owner_id) = owner_id else {
        return Err(AppError::NotFound);
    };

    if owner_id != requester_id {
        return Err(AppError::Forbidden);
    }

    let result = sqlx::query(
        r#"
        UPDATE comments
        SET deleted_at = NOW()
        WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL
        "#,
    )
    .bind(comment_id)
    .bind(requester_id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    Ok(())
}
