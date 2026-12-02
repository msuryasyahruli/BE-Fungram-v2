use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    error::AppError,
    posts::{CreatePostRequest, PostMediaResponse, PostResponse},
    users::{encode_cursor, CursorPage},
};

#[derive(Debug, sqlx::FromRow)]
struct PostRow {
    id: Uuid,
    user_id: Uuid,
    caption: String,
    created_at: DateTime<Utc>,
}

pub async fn create_post(
    pool: &PgPool,
    user_id: Uuid,
    req: &CreatePostRequest,
) -> Result<PostResponse, AppError> {
    let mut tx = pool.begin().await?;

    let post_id = Uuid::new_v4();
    let caption = req.caption.as_deref().unwrap_or("");

    let post = sqlx::query_as::<_, PostRow>(
        r#"
        INSERT INTO posts (id, user_id, caption)
        VALUES ($1, $2, $3)
        RETURNING id, user_id, caption, created_at
        "#,
    )
    .bind(post_id)
    .bind(user_id)
    .bind(caption)
    .fetch_one(&mut *tx)
    .await?;

    let mut media = Vec::with_capacity(req.media.len());
    for (idx, item) in req.media.iter().enumerate() {
        let media_id = Uuid::new_v4();
        let position = item.position.unwrap_or(idx as i32);

        let inserted = sqlx::query_as::<_, PostMediaResponse>(
            r#"
            INSERT INTO post_media (id, post_id, media_url, media_type, width, height, position)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING id, post_id, media_url, media_type, width, height, position
            "#,
        )
        .bind(media_id)
        .bind(post.id)
        .bind(&item.media_url)
        .bind(&item.media_type)
        .bind(item.width)
        .bind(item.height)
        .bind(position)
        .fetch_one(&mut *tx)
        .await?;

        media.push(inserted);
    }

    tx.commit().await?;

    media.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.id.cmp(&b.id)));

    Ok(PostResponse {
        id: post.id,
        user_id: post.user_id,
        caption: post.caption,
        media,
        created_at: post.created_at,
    })
}

pub async fn get_post_by_id(
    pool: &PgPool,
    post_id: Uuid,
) -> Result<Option<PostResponse>, AppError> {
    let post = sqlx::query_as::<_, PostRow>(
        r#"
        SELECT id, user_id, caption, created_at
        FROM posts
        WHERE id = $1 AND deleted_at IS NULL
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;

    let Some(post) = post else {
        return Ok(None);
    };

    let media = sqlx::query_as::<_, PostMediaResponse>(
        r#"
        SELECT id, post_id, media_url, media_type, width, height, position
        FROM post_media
        WHERE post_id = $1
        ORDER BY position ASC, id ASC
        "#,
    )
    .bind(post.id)
    .fetch_all(pool)
    .await?;

    Ok(Some(PostResponse {
        id: post.id,
        user_id: post.user_id,
        caption: post.caption,
        media,
        created_at: post.created_at,
    }))
}

pub async fn soft_delete_post(
    pool: &PgPool,
    post_id: Uuid,
    requester_id: Uuid,
) -> Result<(), AppError> {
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

    let Some(owner_id) = owner_id else {
        return Err(AppError::NotFound);
    };

    if owner_id != requester_id {
        return Err(AppError::Forbidden);
    }

    let result = sqlx::query(
        r#"
        UPDATE posts
        SET deleted_at = NOW()
        WHERE id = $1 AND user_id = $2 AND deleted_at IS NULL
        "#,
    )
    .bind(post_id)
    .bind(requester_id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    Ok(())
}

async fn attach_media(pool: &PgPool, posts: Vec<PostRow>) -> Result<Vec<PostResponse>, AppError> {
    if posts.is_empty() {
        return Ok(Vec::new());
    }

    let post_ids: Vec<Uuid> = posts.iter().map(|p| p.id).collect();
    let media_rows = sqlx::query_as::<_, PostMediaResponse>(
        r#"
        SELECT id, post_id, media_url, media_type, width, height, position
        FROM post_media
        WHERE post_id = ANY($1)
        ORDER BY position ASC, id ASC
        "#,
    )
    .bind(&post_ids)
    .fetch_all(pool)
    .await?;

    let mut media_by_post: HashMap<Uuid, Vec<PostMediaResponse>> =
        HashMap::with_capacity(posts.len());
    for item in media_rows {
        media_by_post.entry(item.post_id).or_default().push(item);
    }

    let items = posts
        .into_iter()
        .map(|post| {
            let media = media_by_post.remove(&post.id).unwrap_or_default();
            PostResponse {
                id: post.id,
                user_id: post.user_id,
                caption: post.caption,
                media,
                created_at: post.created_at,
            }
        })
        .collect();

    Ok(items)
}

pub async fn get_home_feed(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<PostResponse>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, PostRow>(
                r#"
                SELECT p.id, p.user_id, p.caption, p.created_at
                FROM posts p
                WHERE p.deleted_at IS NULL
                  AND (
                      p.user_id = $1
                      OR EXISTS (
                          SELECT 1
                          FROM follows f
                          WHERE f.follower_id = $1 AND f.following_id = p.user_id
                      )
                  )
                  AND (p.created_at < $2 OR (p.created_at = $2 AND p.id < $3))
                ORDER BY p.created_at DESC, p.id DESC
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
            sqlx::query_as::<_, PostRow>(
                r#"
                SELECT p.id, p.user_id, p.caption, p.created_at
                FROM posts p
                WHERE p.deleted_at IS NULL
                  AND (
                      p.user_id = $1
                      OR EXISTS (
                          SELECT 1
                          FROM follows f
                          WHERE f.follower_id = $1 AND f.following_id = p.user_id
                      )
                  )
                ORDER BY p.created_at DESC, p.id DESC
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
            .map(|last| encode_cursor(last.created_at, last.id))
    } else {
        None
    };

    let items = attach_media(pool, rows).await?;

    Ok(CursorPage { items, next_cursor })
}

pub async fn get_explore_feed(
    pool: &PgPool,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<PostResponse>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, PostRow>(
                r#"
                SELECT id, user_id, caption, created_at
                FROM posts
                WHERE deleted_at IS NULL
                  AND (created_at < $1 OR (created_at = $1 AND id < $2))
                ORDER BY created_at DESC, id DESC
                LIMIT $3
                "#,
            )
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, PostRow>(
                r#"
                SELECT id, user_id, caption, created_at
                FROM posts
                WHERE deleted_at IS NULL
                ORDER BY created_at DESC, id DESC
                LIMIT $1
                "#,
            )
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

    let items = attach_media(pool, rows).await?;

    Ok(CursorPage { items, next_cursor })
}
