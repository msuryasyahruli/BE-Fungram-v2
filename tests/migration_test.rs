mod common;

use std::collections::HashSet;

use sqlx::postgres::PgPoolOptions;

const EXPECTED_TABLES: [&str; 11] = [
    "users",
    "refresh_tokens",
    "posts",
    "post_media",
    "follows",
    "likes",
    "comments",
    "notifications",
    "conversations",
    "conversation_participants",
    "messages",
];

const EXPECTED_INDEXES: [&str; 6] = [
    "idx_posts_user_created",
    "idx_follows_follower",
    "idx_follows_following",
    "idx_comments_post_created",
    "idx_messages_conv_created",
    "idx_notifications_recipient_created",
];

#[test]
fn migration_sql_contains_all_11_tables_and_indexes() {
    let migrator = sqlx::migrate!("./migrations");
    assert!(
        !migrator.migrations.is_empty(),
        "expected at least one embedded migration"
    );

    let combined_sql: String = migrator
        .migrations
        .iter()
        .map(|m| m.sql.as_ref())
        .collect::<Vec<_>>()
        .join("\n");
    let sql_lower = combined_sql.to_ascii_lowercase();

    for table in EXPECTED_TABLES {
        let create_if_not_exists = format!("create table if not exists {table}");
        let create_plain = format!("create table {table}");
        assert!(
            sql_lower.contains(&create_if_not_exists) || sql_lower.contains(&create_plain),
            "missing CREATE TABLE statement for `{table}` in migrations"
        );
    }

    for index in EXPECTED_INDEXES {
        assert!(
            sql_lower.contains(index),
            "missing index `{index}` in migrations"
        );
    }
}

#[tokio::test]
async fn migrations_apply_cleanly() {
    let database_url = match std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
    {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            eprintln!(
                "skipping migrations_apply_cleanly: neither TEST_DATABASE_URL nor DATABASE_URL is set"
            );
            return;
        }
    };

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("failed to connect to test Postgres database");

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("failed to run migrations");

    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public'",
    )
    .fetch_all(&pool)
    .await
    .expect("failed to query information_schema.tables");

    let existing_tables: HashSet<String> = rows.into_iter().map(|(name,)| name).collect();

    for table in EXPECTED_TABLES {
        assert!(
            existing_tables.contains(table),
            "expected table `{table}` to exist after migrations"
        );
    }
}
