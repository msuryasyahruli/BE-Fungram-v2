use anyhow::anyhow;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use validator::Validate;

use crate::{
    auth::{
        jwt::issue_access_token,
        password::{hash_password, verify_password},
    },
    error::AppError,
    state::AppState,
};

#[derive(Debug, Deserialize, Validate)]
pub struct RegisterRequest {
    #[validate(length(min = 3, max = 32), custom(function = "validate_username"))]
    pub username: String,
    #[validate(email)]
    pub email: String,
    #[validate(length(min = 8, max = 128))]
    pub password: String,
    #[validate(length(max = 100))]
    pub display_name: Option<String>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct LoginRequest {
    #[serde(alias = "email")]
    #[validate(length(min = 1))]
    pub email_or_username: String,
    #[validate(length(min = 1, max = 128))]
    pub password: String,
}

fn validate_username(username: &str) -> Result<(), validator::ValidationError> {
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        let mut err = validator::ValidationError::new("username_chars");
        err.message = Some("username may only contain ASCII letters, digits, and '_'".into());
        return Err(err);
    }

    let lower = username.to_ascii_lowercase();
    if lower == "me" || lower == "search" {
        let mut err = validator::ValidationError::new("reserved_username");
        err.message = Some("username is reserved".into());
        return Err(err);
    }

    Ok(())
}

#[derive(Debug, Deserialize, Validate)]
pub struct RefreshRequest {
    #[validate(length(min = 1))]
    pub refresh_token: String,
}

#[derive(Debug, Deserialize, Validate)]
pub struct LogoutRequest {
    #[validate(length(min = 1))]
    pub refresh_token: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct UserDto {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub display_name: String,
    pub bio: String,
    pub avatar_url: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct UserAuthRow {
    id: Uuid,
    username: String,
    email: String,
    password_hash: String,
    display_name: String,
    bio: String,
    avatar_url: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<UserAuthRow> for UserDto {
    fn from(row: UserAuthRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            email: row.email,
            display_name: row.display_name,
            bio: row.bio,
            avatar_url: row.avatar_url,
            created_at: row.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub user: UserDto,
    pub access_token: String,
    pub refresh_token: String,
}

#[derive(Debug, Serialize)]
pub struct TokenPairResponse {
    pub access_token: String,
    pub refresh_token: String,
}

fn validate_request<T: Validate>(req: &T) -> Result<(), AppError> {
    req.validate().map_err(|errors| {
        let details = serde_json::to_value(errors).unwrap_or_else(|_| json!({}));
        AppError::Validation(details)
    })
}

fn generate_refresh_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn hash_refresh_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    hex::encode(digest)
}

fn map_db_error(err: sqlx::Error) -> AppError {
    if let sqlx::Error::Database(db_err) = &err {
        if db_err.code().as_deref() == Some("23505") {
            return AppError::Conflict;
        }
    }
    AppError::from(err)
}

pub async fn register(state: &AppState, mut req: RegisterRequest) -> Result<AuthResponse, AppError> {
    req.username = req.username.trim().to_string();
    req.email = req.email.trim().to_lowercase();
    req.display_name = req.display_name.map(|name| name.trim().to_string());
    validate_request(&req)?;

    let username = req.username;
    let email = req.email;
    let display_name = req.display_name.unwrap_or_default();
    let password = req.password;

    let password_hash = tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|err| AppError::Internal(anyhow!("password hashing task panicked: {err}")))??;

    let user_id = Uuid::new_v4();
    let refresh_token = generate_refresh_token();
    let refresh_token_hash = hash_refresh_token(&refresh_token);
    let expires_at = Utc::now() + Duration::seconds(state.config.jwt_refresh_ttl_secs);

    let mut tx = state.db.begin().await?;

    let user = sqlx::query_as::<_, UserDto>(
        r#"
        INSERT INTO users (id, username, email, password_hash, display_name)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, username, email, display_name, bio, avatar_url, created_at
        "#,
    )
    .bind(user_id)
    .bind(&username)
    .bind(&email)
    .bind(&password_hash)
    .bind(&display_name)
    .fetch_one(&mut *tx)
    .await
    .map_err(map_db_error)?;

    sqlx::query(
        r#"
        INSERT INTO refresh_tokens (id, user_id, token_hash, expires_at)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(user.id)
    .bind(&refresh_token_hash)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    let access_token = issue_access_token(
        user.id,
        &state.config.jwt_secret,
        state.config.jwt_access_ttl_secs,
    )?;

    tx.commit().await?;

    Ok(AuthResponse {
        user,
        access_token,
        refresh_token,
    })
}

pub async fn login(state: &AppState, mut req: LoginRequest) -> Result<AuthResponse, AppError> {
    req.email_or_username = req.email_or_username.trim().to_string();
    validate_request(&req)?;

    let identifier = req.email_or_username;
    let password = req.password;

    let user_row = sqlx::query_as::<_, UserAuthRow>(
        r#"
        SELECT id, username, email, password_hash, display_name, bio, avatar_url, created_at
        FROM users
        WHERE LOWER(email) = LOWER($1) OR username = $1
        "#,
    )
    .bind(identifier)
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::Unauthorized)?;

    let stored_hash = user_row.password_hash.clone();
    let valid = tokio::task::spawn_blocking(move || verify_password(&password, &stored_hash))
        .await
        .map_err(|err| AppError::Internal(anyhow!("password verify task panicked: {err}")))??;

    if !valid {
        return Err(AppError::Unauthorized);
    }

    let user = UserDto::from(user_row);
    let refresh_token = generate_refresh_token();
    let refresh_token_hash = hash_refresh_token(&refresh_token);
    let expires_at = Utc::now() + Duration::seconds(state.config.jwt_refresh_ttl_secs);

    sqlx::query(
        r#"
        INSERT INTO refresh_tokens (id, user_id, token_hash, expires_at)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(user.id)
    .bind(&refresh_token_hash)
    .bind(expires_at)
    .execute(&state.db)
    .await?;

    let access_token = issue_access_token(
        user.id,
        &state.config.jwt_secret,
        state.config.jwt_access_ttl_secs,
    )?;

    Ok(AuthResponse {
        user,
        access_token,
        refresh_token,
    })
}

pub async fn refresh(
    state: &AppState,
    req: RefreshRequest,
) -> Result<TokenPairResponse, AppError> {
    validate_request(&req)?;

    let old_hash = hash_refresh_token(&req.refresh_token);

    let mut tx = state.db.begin().await?;

    let row = sqlx::query_scalar::<_, Uuid>(
        r#"
        UPDATE refresh_tokens
        SET revoked_at = NOW()
        WHERE token_hash = $1
          AND revoked_at IS NULL
          AND expires_at > NOW()
        RETURNING user_id
        "#,
    )
    .bind(&old_hash)
    .fetch_optional(&mut *tx)
    .await?;

    let user_id = row.ok_or(AppError::Unauthorized)?;

    let new_refresh_token = generate_refresh_token();
    let new_refresh_hash = hash_refresh_token(&new_refresh_token);
    let expires_at = Utc::now() + Duration::seconds(state.config.jwt_refresh_ttl_secs);

    sqlx::query(
        r#"
        INSERT INTO refresh_tokens (id, user_id, token_hash, expires_at)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(&new_refresh_hash)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    let access_token = issue_access_token(
        user_id,
        &state.config.jwt_secret,
        state.config.jwt_access_ttl_secs,
    )?;

    tx.commit().await?;

    Ok(TokenPairResponse {
        access_token,
        refresh_token: new_refresh_token,
    })
}

pub async fn logout(state: &AppState, req: LogoutRequest) -> Result<(), AppError> {
    validate_request(&req)?;

    let token_hash = hash_refresh_token(&req.refresh_token);

    sqlx::query(
        r#"
        UPDATE refresh_tokens
        SET revoked_at = NOW()
        WHERE token_hash = $1
          AND revoked_at IS NULL
        "#,
    )
    .bind(&token_hash)
    .execute(&state.db)
    .await?;

    Ok(())
}
