use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    error::AppError,
    users::{
        encode_cursor, escape_like_pattern, CursorPage, UpdateProfileRequest, UserProfile,
        UserSummary,
    },
};

#[derive(Debug, sqlx::FromRow)]
struct FollowUserRow {
    id: Uuid,
    username: String,
    display_name: String,
    bio: String,
    avatar_url: Option<String>,
    created_at: DateTime<Utc>,
    follow_created_at: DateTime<Utc>,
}

impl From<FollowUserRow> for UserSummary {
    fn from(row: FollowUserRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            display_name: row.display_name,
            bio: row.bio,
            avatar_url: row.avatar_url,
            created_at: row.created_at,
        }
    }
}

pub async fn get_profile_by_id(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Option<UserProfile>, AppError> {
    let profile = sqlx::query_as::<_, UserProfile>(
        r#"
        SELECT
            u.id,
            u.username,
            u.display_name,
            u.bio,
            u.avatar_url,
            (SELECT COUNT(*) FROM follows f WHERE f.following_id = u.id) AS followers_count,
            (SELECT COUNT(*) FROM follows f WHERE f.follower_id = u.id) AS following_count,
            (SELECT COUNT(*) FROM posts p WHERE p.user_id = u.id AND p.deleted_at IS NULL) AS posts_count,
            u.created_at
        FROM users u
        WHERE u.id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(profile)
}

pub async fn get_profile_by_username(
    pool: &PgPool,
    username: &str,
) -> Result<Option<UserProfile>, AppError> {
    let profile = sqlx::query_as::<_, UserProfile>(
        r#"
        SELECT
            u.id,
            u.username,
            u.display_name,
            u.bio,
            u.avatar_url,
            (SELECT COUNT(*) FROM follows f WHERE f.following_id = u.id) AS followers_count,
            (SELECT COUNT(*) FROM follows f WHERE f.follower_id = u.id) AS following_count,
            (SELECT COUNT(*) FROM posts p WHERE p.user_id = u.id AND p.deleted_at IS NULL) AS posts_count,
            u.created_at
        FROM users u
        WHERE u.username = $1
        "#,
    )
    .bind(username)
    .fetch_optional(pool)
    .await?;

    Ok(profile)
}

pub async fn update_profile(
    pool: &PgPool,
    user_id: Uuid,
    req: &UpdateProfileRequest,
) -> Result<Option<UserProfile>, AppError> {
    let result = sqlx::query(
        r#"
        UPDATE users
        SET
            display_name = COALESCE($2, display_name),
            bio = COALESCE($3, bio),
            avatar_url = COALESCE($4, avatar_url)
        WHERE id = $1
        "#,
    )
    .bind(user_id)
    .bind(req.display_name.as_deref())
    .bind(req.bio.as_deref())
    .bind(req.avatar_url.as_deref())
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Ok(None);
    }

    get_profile_by_id(pool, user_id).await
}

pub async fn search_users(
    pool: &PgPool,
    query: &str,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<UserSummary>, AppError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(CursorPage {
            items: Vec::new(),
            next_cursor: None,
        });
    }

    let pattern = format!("%{}%", escape_like_pattern(trimmed));
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, UserSummary>(
                r#"
                SELECT id, username, display_name, bio, avatar_url, created_at
                FROM users
                WHERE (username ILIKE $1 ESCAPE '\' OR display_name ILIKE $1 ESCAPE '\')
                  AND (created_at < $2 OR (created_at = $2 AND id < $3))
                ORDER BY created_at DESC, id DESC
                LIMIT $4
                "#,
            )
            .bind(&pattern)
            .bind(cursor_ts)
            .bind(cursor_id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, UserSummary>(
                r#"
                SELECT id, username, display_name, bio, avatar_url, created_at
                FROM users
                WHERE username ILIKE $1 ESCAPE '\' OR display_name ILIKE $1 ESCAPE '\'
                ORDER BY created_at DESC, id DESC
                LIMIT $2
                "#,
            )
            .bind(&pattern)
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

pub async fn follow_user(
    pool: &PgPool,
    follower_id: Uuid,
    following_id: Uuid,
) -> Result<bool, AppError> {
    let target_exists = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS(SELECT 1 FROM users WHERE id = $1)
        "#,
    )
    .bind(following_id)
    .fetch_one(pool)
    .await?;

    if !target_exists {
        return Err(AppError::NotFound);
    }

    let result = sqlx::query(
        r#"
        INSERT INTO follows (follower_id, following_id)
        VALUES ($1, $2)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(follower_id)
    .bind(following_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected() > 0)
}

pub async fn unfollow_user(
    pool: &PgPool,
    follower_id: Uuid,
    following_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        r#"
        DELETE FROM follows
        WHERE follower_id = $1 AND following_id = $2
        "#,
    )
    .bind(follower_id)
    .bind(following_id)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn list_followers(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<UserSummary>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, FollowUserRow>(
                r#"
                SELECT
                    u.id,
                    u.username,
                    u.display_name,
                    u.bio,
                    u.avatar_url,
                    u.created_at,
                    f.created_at AS follow_created_at
                FROM follows f
                INNER JOIN users u ON u.id = f.follower_id
                WHERE f.following_id = $1
                  AND (f.created_at < $2 OR (f.created_at = $2 AND u.id < $3))
                ORDER BY f.created_at DESC, u.id DESC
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
            sqlx::query_as::<_, FollowUserRow>(
                r#"
                SELECT
                    u.id,
                    u.username,
                    u.display_name,
                    u.bio,
                    u.avatar_url,
                    u.created_at,
                    f.created_at AS follow_created_at
                FROM follows f
                INNER JOIN users u ON u.id = f.follower_id
                WHERE f.following_id = $1
                ORDER BY f.created_at DESC, u.id DESC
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
            .map(|last| encode_cursor(last.follow_created_at, last.id))
    } else {
        None
    };

    let items = rows.into_iter().map(UserSummary::from).collect();

    Ok(CursorPage { items, next_cursor })
}

pub async fn list_following(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<(DateTime<Utc>, Uuid)>,
    limit: i64,
) -> Result<CursorPage<UserSummary>, AppError> {
    let fetch_limit = limit + 1;

    let mut rows = match cursor {
        Some((cursor_ts, cursor_id)) => {
            sqlx::query_as::<_, FollowUserRow>(
                r#"
                SELECT
                    u.id,
                    u.username,
                    u.display_name,
                    u.bio,
                    u.avatar_url,
                    u.created_at,
                    f.created_at AS follow_created_at
                FROM follows f
                INNER JOIN users u ON u.id = f.following_id
                WHERE f.follower_id = $1
                  AND (f.created_at < $2 OR (f.created_at = $2 AND u.id < $3))
                ORDER BY f.created_at DESC, u.id DESC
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
            sqlx::query_as::<_, FollowUserRow>(
                r#"
                SELECT
                    u.id,
                    u.username,
                    u.display_name,
                    u.bio,
                    u.avatar_url,
                    u.created_at,
                    f.created_at AS follow_created_at
                FROM follows f
                INNER JOIN users u ON u.id = f.following_id
                WHERE f.follower_id = $1
                ORDER BY f.created_at DESC, u.id DESC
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
            .map(|last| encode_cursor(last.follow_created_at, last.id))
    } else {
        None
    };

    let items = rows.into_iter().map(UserSummary::from).collect();

    Ok(CursorPage { items, next_cursor })
}
