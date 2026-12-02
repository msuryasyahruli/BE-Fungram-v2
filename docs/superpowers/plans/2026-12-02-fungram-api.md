# Fungram API Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the Fungram social media REST + WebSocket API in Rust covering auth, user profiles, media presigned uploads, posts, feeds, social interactions, notifications, and real-time 1-on-1 DM.

**Architecture:** Modular monolith structured by domain (`auth`, `users`, `media`, `posts`, `interactions`, `notifications`, `dm`, `ws`) behind `axum` under `/api/v1`. PostgreSQL (`sqlx`) stores all relational state with cursor-based pagination, S3-compatible storage handles media via presigned URLs, and Redis Pub/Sub fans out real-time DM and notification events across WebSocket connections.

**Tech Stack:** Rust, `axum` (with `ws`), `tokio`, `tower-http`, `sqlx` (PostgreSQL + migrations), `redis`, `aws-sdk-s3`, `jsonwebtoken`, `argon2`, `serde`, `validator`, `tracing`.

**Spec:** [docs/PRD.md](../../../docs/PRD.md)

## Global Constraints

- All API routes live under `/api/v1/*` except `GET /health`.
- Standard JSON error envelope on all 4xx/5xx responses: `{"error": {"code": "<CODE>", "message": "<text>", "details": {...}}}`.
- All list/feed/message endpoints use cursor-based pagination (`cursor`, `limit`).
- Passwords hashed with `argon2`; auth uses short-lived JWT `access_token` + revocable `refresh_token`.
- Media uploads use S3-compatible presigned URLs with MIME type and file size validation.
- Ownership checks enforced on every mutating delete (`DELETE /posts/:id`, `DELETE /comments/:id`).

## Review Focus

- **Revoked/reused refresh token:** `POST /api/v1/auth/refresh` with a revoked or expired token must return `401 UNAUTHORIZED` and never issue a new access token (pinned in Task 3).
- **Duplicate/self social actions:** `POST /api/v1/users/:id/follow` on self returns `400 VALIDATION_ERROR`; duplicate follow or like is idempotent or returns `409 CONFLICT` without 500s (pinned in Task 4 & Task 6).
- **Cross-user delete authorization:** `DELETE /api/v1/posts/:id` or `DELETE /api/v1/comments/:id` by a non-owner must return `403 FORBIDDEN` (pinned in Task 5 & Task 6).
- **Disallowed media presign:** `POST /api/v1/media/presign` with unsupported MIME type (e.g. `application/x-msdownload`) or size > limit must return `400 VALIDATION_ERROR` (pinned in Task 5).
- **Unauthenticated WebSocket & non-participant DM access:** `GET /api/v1/ws` without valid JWT rejects upgrade with `401`; `GET /api/v1/conversations/:id/messages` by a non-participant returns `403 FORBIDDEN` (pinned in Task 7).

---

### Task 1: Project Scaffold, Config, Error Envelope & Health Check

**Files:**
- Create: `Cargo.toml`
- Create: `docker-compose.yml`
- Create: `.env.example`
- Create: `src/config.rs`
- Create: `src/error.rs`
- Create: `src/state.rs`
- Create: `src/routes/mod.rs`
- Create: `src/routes/health.rs`
- Create: `src/lib.rs`
- Create: `src/main.rs`
- Test: `tests/health_test.rs`

**Interfaces:**
- Produces:
  - `Config::from_env() -> Result<Config, anyhow::Error>` in `src/config.rs`
  - `AppError` enum implementing `axum::response::IntoResponse` in `src/error.rs` (variants: `Unauthorized`, `Forbidden`, `NotFound`, `Conflict`, `Validation(serde_json::Value)`, `Internal(anyhow::Error)`)
  - `AppState` struct (`db: PgPool`, `redis: redis::Client`, `s3: aws_sdk_s3::Client`, `config: Arc<Config>`) in `src/state.rs`
  - `build_router(state: AppState) -> axum::Router` in `src/lib.rs`

- [ ] **Step 1: Write the failing test**

In `tests/health_test.rs`, add `health_returns_ok_and_json` calling `build_router` with a test `AppState` and asserting `GET /health` returns `200 OK` with `{"status":"ok"}`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test health_test`
Expected: FAIL (missing `Cargo.toml` / crate targets).

- [ ] **Step 3: Scaffold `Cargo.toml`, `docker-compose.yml`, `.env.example`, and core modules**

Create `Cargo.toml` with dependencies (`axum` with `ws`, `tokio`, `tower-http`, `sqlx`, `redis`, `aws-sdk-s3`, `jsonwebtoken`, `argon2`, `serde`, `serde_json`, `validator`, `uuid`, `chrono`, `tracing`, `tracing-subscriber`, `dotenvy`, `anyhow`, `thiserror`). Create `docker-compose.yml` for PostgreSQL 16, Redis 7, and MinIO. Implement `Config::from_env`, `AppError::into_response` emitting `{"error":{"code","message","details"}}`, `AppState`, `health_handler`, `build_router`, and `main.rs`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test health_test`
Expected: PASS (`1 passed; 0 failed`).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml docker-compose.yml .env.example src/ tests/health_test.rs
git commit -m "chore: scaffold fungram api with config, error envelope, and health check"
```

---

### Task 2: Database Migrations & Core Schema

**Files:**
- Create: `migrations/0001_init.sql`
- Create: `tests/common/mod.rs`
- Test: `tests/migration_test.rs`

**Interfaces:**
- Consumes: `AppState` from Task 1
- Produces:
  - `sqlx::migrate!("./migrations")` schema with tables: `users`, `refresh_tokens`, `posts`, `post_media`, `follows`, `likes`, `comments`, `notifications`, `conversations`, `conversation_participants`, `messages`
  - `tests/common/mod.rs::spawn_test_app() -> TestApp` helper for isolated DB integration tests

- [ ] **Step 1: Write the failing test**

In `tests/migration_test.rs`, add `migrations_apply_cleanly` that connects to the test Postgres database, runs `sqlx::migrate!("./migrations").run(&pool)`, and asserts all 11 tables exist in `information_schema.tables`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test migration_test`
Expected: FAIL (`./migrations` directory does not exist).

- [ ] **Step 3: Write `migrations/0001_init.sql` and `tests/common/mod.rs`**

Define all 11 tables from `docs/PRD.md` with UUID primary keys, foreign keys (`ON DELETE CASCADE`), composite PKs on `follows(follower_id, following_id)`, `likes(user_id, post_id)`, `conversation_participants(conversation_id, user_id)`, and indexes on `posts(user_id, created_at DESC)`, `comments(post_id, created_at)`, `messages(conversation_id, created_at DESC)`, and `notifications(recipient_id, created_at DESC)`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test migration_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add migrations/0001_init.sql tests/common/mod.rs tests/migration_test.rs
git commit -m "feat: add initial postgres schema migration and test harness"
```

---

### Task 3: Auth Module (Register, Login, Refresh, Logout & JWT Extractor)

**Files:**
- Create: `src/auth/mod.rs`
- Create: `src/auth/password.rs`
- Create: `src/auth/jwt.rs`
- Create: `src/auth/service.rs`
- Create: `src/auth/handler.rs`
- Modify: `src/routes/mod.rs`
- Test: `tests/auth_test.rs`

**Interfaces:**
- Consumes: `AppState`, `AppError`, `users` & `refresh_tokens` tables
- Produces:
  - `AuthUser { pub user_id: Uuid }` implementing `axum::extract::FromRequestParts<AppState>` in `src/auth/jwt.rs`
  - Routes: `POST /api/v1/auth/register`, `POST /api/v1/auth/login`, `POST /api/v1/auth/refresh`, `POST /api/v1/auth/logout`

- [ ] **Step 1: Write the failing tests**

In `tests/auth_test.rs`, write tests:
- `register_and_login_returns_tokens`: registers user, verifies `201`, logs in, asserts `access_token` and `refresh_token` returned.
- `refresh_with_revoked_token_returns_401`: logs out (revoking refresh token), calls `/api/v1/auth/refresh` with old token, asserts `401` with error code `UNAUTHORIZED`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test auth_test`
Expected: FAIL (404 Not Found on `/api/v1/auth/*`).

- [ ] **Step 3: Implement password hashing (`argon2`), JWT issue/verify (`jsonwebtoken`), token rotation, and `AuthUser` extractor**

Hash passwords with `Argon2::default()`. Store SHA-256 hash of `refresh_token` in `refresh_tokens`. On `/refresh`, verify token is neither expired nor revoked, revoke old row, and issue new pair. Wire routes into `src/routes/mod.rs`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test auth_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/auth/ src/routes/mod.rs tests/auth_test.rs
git commit -m "feat: implement auth endpoints, argon2 hashing, and jwt extractor"
```

---

### Task 4: Users, Profile & Follow Social Graph

**Files:**
- Create: `src/users/mod.rs`
- Create: `src/users/repo.rs`
- Create: `src/users/handler.rs`
- Modify: `src/routes/mod.rs`
- Test: `tests/users_test.rs`

**Interfaces:**
- Consumes: `AuthUser` from Task 3, `AppState`, `AppError`
- Produces:
  - Routes: `GET /api/v1/users/me`, `PATCH /api/v1/users/me`, `GET /api/v1/users/:username`, `GET /api/v1/users/search`, `POST /api/v1/users/:id/follow`, `DELETE /api/v1/users/:id/follow`, `GET /api/v1/users/:id/followers`, `GET /api/v1/users/:id/following`

- [ ] **Step 1: Write the failing tests**

In `tests/users_test.rs`, write tests:
- `profile_update_and_search`: updates `bio`/`display_name` via `PATCH /api/v1/users/me`, fetches via `GET /api/v1/users/:username`, searches via `GET /api/v1/users/search?q=...`.
- `follow_unfollow_and_self_follow_rejected`: user A follows user B (`204`), follower count increments, user A following self returns `400 VALIDATION_ERROR`, duplicate follow is idempotent (`204`), unfollow decrements count.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test users_test`
Expected: FAIL.

- [ ] **Step 3: Implement `src/users/repo.rs` and `src/users/handler.rs`**

Implement profile queries with follower/following/post counts, `ILIKE` search with cursor pagination, and follow/unfollow with self-follow guard (`user_id == target_id -> AppError::Validation`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test users_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/users/ src/routes/mod.rs tests/users_test.rs
git commit -m "feat: add user profiles, search, and follow social graph"
```

---

### Task 5: Media Presigned URL, Posts CRUD & Feeds (Home / Explore)

**Files:**
- Create: `src/media/mod.rs`
- Create: `src/media/s3.rs`
- Create: `src/media/handler.rs`
- Create: `src/posts/mod.rs`
- Create: `src/posts/repo.rs`
- Create: `src/posts/handler.rs`
- Modify: `src/routes/mod.rs`
- Test: `tests/posts_test.rs`

**Interfaces:**
- Consumes: `AuthUser` from Task 3, `follows` table from Task 4, `AppState`
- Produces:
  - Routes: `POST /api/v1/media/presign`, `POST /api/v1/posts`, `GET /api/v1/posts/:id`, `DELETE /api/v1/posts/:id`, `GET /api/v1/feed/home`, `GET /api/v1/feed/explore`

- [ ] **Step 1: Write the failing tests**

In `tests/posts_test.rs`, write tests:
- `presign_rejects_invalid_mime_and_oversized_file`: `POST /api/v1/media/presign` with `content_type: "application/x-msdownload"` or `size_bytes: 100_000_000` returns `400 VALIDATION_ERROR`; valid `image/jpeg` returns `200` with `upload_url` and `media_url`.
- `create_feed_and_owner_only_delete`: user B creates post, user A (following B) sees it in `GET /api/v1/feed/home`, user A calling `DELETE /api/v1/posts/:id` on B's post returns `403 FORBIDDEN`, user B deleting own post returns `204`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test posts_test`
Expected: FAIL.

- [ ] **Step 3: Implement `src/media/*` and `src/posts/*`**

Allow MIME types `image/jpeg`, `image/png`, `image/webp`, `video/mp4` up to 50 MB; generate S3 `PutObject` presigned URL (15-min expiry). Implement transactional post + `post_media` insert, soft-delete with `user_id` ownership check, and cursor-paginated home/explore feed queries.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test posts_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/media/ src/posts/ src/routes/mod.rs tests/posts_test.rs
git commit -m "feat: add media presigned uploads, posts CRUD, and home/explore feeds"
```

---

### Task 6: Social Interactions (Likes, Comments) & Notifications

**Files:**
- Create: `src/interactions/mod.rs`
- Create: `src/interactions/repo.rs`
- Create: `src/interactions/handler.rs`
- Create: `src/notifications/mod.rs`
- Create: `src/notifications/repo.rs`
- Create: `src/notifications/handler.rs`
- Modify: `src/routes/mod.rs`
- Test: `tests/interactions_test.rs`

**Interfaces:**
- Consumes: `AuthUser`, `posts` table, `Redis` client in `AppState`
- Produces:
  - `notifications::repo::create_and_publish(state, recipient_id, actor_id, kind, target_id)` used by Task 4/6/7
  - Routes: `POST/DELETE /api/v1/posts/:id/like`, `GET/POST /api/v1/posts/:id/comments`, `DELETE /api/v1/comments/:id`, `GET /api/v1/notifications`, `PATCH /api/v1/notifications/read`

- [ ] **Step 1: Write the failing tests**

In `tests/interactions_test.rs`, write tests:
- `like_unlike_and_comment_lifecycle`: user A likes & comments on user B's post; user B sees `like` and `comment` entries in `GET /api/v1/notifications`; `PATCH /api/v1/notifications/read` marks them read.
- `delete_comment_forbidden_for_non_owner`: user B trying to `DELETE /api/v1/comments/:id` authored by user A returns `403 FORBIDDEN`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test interactions_test`
Expected: FAIL.

- [ ] **Step 3: Implement `src/interactions/*` and `src/notifications/*`**

Insert likes idempotently (`ON CONFLICT DO NOTHING`), insert comments with `validator` non-empty check, enforce author ownership on comment deletion, and persist + publish notification events to Redis channel `user:{recipient_id}:events`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test interactions_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/interactions/ src/notifications/ src/routes/mod.rs tests/interactions_test.rs
git commit -m "feat: add likes, comments, and in-app notifications"
```

---

### Task 7: Real-Time WebSocket Gateway & Direct Messaging (DM)

**Files:**
- Create: `src/dm/mod.rs`
- Create: `src/dm/repo.rs`
- Create: `src/dm/handler.rs`
- Create: `src/ws/mod.rs`
- Create: `src/ws/pubsub.rs`
- Create: `src/ws/handler.rs`
- Modify: `src/routes/mod.rs`
- Test: `tests/dm_ws_test.rs`

**Interfaces:**
- Consumes: `AuthUser` & `jwt::verify_token` from Task 3, `AppState` (`db`, `redis`)
- Produces:
  - Routes: `GET /api/v1/ws`, `GET /api/v1/conversations`, `POST /api/v1/conversations`, `GET /api/v1/conversations/:id/messages`, `POST /api/v1/conversations/:id/messages`, `PATCH /api/v1/conversations/:id/read`
  - WebSocket JSON frames: `dm.message`, `dm.typing`, `dm.read`, `notification.new`

- [ ] **Step 1: Write the failing tests**

In `tests/dm_ws_test.rs`, write tests:
- `ws_rejects_unauthenticated_connection`: connecting to `GET /api/v1/ws` without valid JWT returns `401`.
- `dm_realtime_delivery_and_participant_isolation`: user A and B connect via WebSocket; user A creates 1-on-1 conversation and sends DM; user B receives `dm.message` frame over WS; user C calling `GET /api/v1/conversations/:id/messages` returns `403 FORBIDDEN`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test dm_ws_test`
Expected: FAIL.

- [ ] **Step 3: Implement `src/dm/*` and `src/ws/*`**

Implement deterministic 1-on-1 conversation lookup/creation, participant membership guard on all conversation endpoints, REST fallback message persistence + Redis `PUBLISH` to `user:{recipient_id}:events`, and `axum::extract::ws` gateway subscribing to the authenticated user's Redis Pub/Sub channel and tracking online presence keys (`presence:{user_id}` with TTL).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test dm_ws_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/dm/ src/ws/ src/routes/mod.rs tests/dm_ws_test.rs
git commit -m "feat: add 1-on-1 direct messaging and websocket real-time gateway"
```

---

### Task 8: Rate Limiting & Final Verification

**Files:**
- Create: `src/middleware/mod.rs`
- Create: `src/middleware/rate_limit.rs`
- Modify: `src/lib.rs`
- Test: `tests/rate_limit_test.rs`

**Interfaces:**
- Consumes: `AppState` (`redis`), `build_router` from Task 1
- Produces: Redis-backed sliding-window/token-bucket middleware applied to `/api/v1/auth/*` and `/api/v1/media/presign`

- [ ] **Step 1: Write the failing test**

In `tests/rate_limit_test.rs`, send `N + 1` rapid requests to `POST /api/v1/auth/login` and assert the `(N + 1)`-th request returns `429 TOO_MANY_REQUESTS` with standard `{"error":{"code":"RATE_LIMITED",...}}` JSON.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test rate_limit_test`
Expected: FAIL (returns `401`/`400` instead of `429`).

- [ ] **Step 3: Implement Redis rate-limiter middleware and attach to sensitive routes in `src/lib.rs`**

Use atomic Redis `INCR` + `EXPIRE` per IP/route key with configurable window and limit from `Config`.

- [ ] **Step 4: Run full test suite**

Run: `cargo test`
Expected: PASS across all unit and integration tests.

- [ ] **Step 5: Commit**

```bash
git add src/middleware/ src/lib.rs tests/rate_limit_test.rs
git commit -m "feat: add redis rate limiting for auth and media endpoints"
```
