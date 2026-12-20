//! 套件的 SQLite 持久层。

use crate::models::{
    DEFAULT_ENVIRONMENT_ID, DEFAULT_ENVIRONMENT_NAME, HistoryEntry, HistoryKind, RequestRecord,
    Saved, uuid_v7_millis,
};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow},
};
use std::{path::Path, time::Duration};
use uuid::Uuid;

/// 初始化数据目录、表和重启恢复标记。
pub async fn open(path: &Path) -> Result<SqlitePool, Box<dyn std::error::Error>> {
    tokio::fs::create_dir_all(path).await?;
    let options = SqliteConnectOptions::new()
        .filename(path.join("http-test.db"))
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await?;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS objects (
            kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(kind, id)
        );
        CREATE TABLE IF NOT EXISTS runs (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, status TEXT NOT NULL,
            launched INTEGER NOT NULL DEFAULT (unixepoch()), metrics TEXT,
            deleted INTEGER NOT NULL DEFAULT 0, launched_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS request_records (
            id TEXT PRIMARY KEY, method TEXT NOT NULL, url TEXT,
            launched_at_ms INTEGER NOT NULL, elapsed_ms REAL NOT NULL, status INTEGER, error TEXT
        );
        CREATE INDEX IF NOT EXISTS request_records_launched
            ON request_records(launched_at_ms DESC, id DESC);
        CREATE TABLE IF NOT EXISTS terminal_audits (
            run_id TEXT PRIMARY KEY, delivered INTEGER NOT NULL DEFAULT 0
        );",
    )
    .execute(&pool)
    .await?;
    let mut transaction = pool.begin().await?;
    sqlx::query("INSERT OR IGNORE INTO objects(kind, id, value) VALUES ('environment', ?, ?)")
        .bind(DEFAULT_ENVIRONMENT_ID)
        .bind(serde_json::json!({"name": DEFAULT_ENVIRONMENT_NAME, "variables": {}}).to_string())
        .execute(&mut *transaction)
        .await?;
    let has_deleted_column: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name = 'deleted')",
    )
    .fetch_one(&mut *transaction)
    .await?;
    if !has_deleted_column {
        sqlx::query("ALTER TABLE runs ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0")
            .execute(&mut *transaction)
            .await?;
    }
    migrate_run_timestamps(&mut transaction).await?;
    sqlx::query("INSERT OR IGNORE INTO terminal_audits(run_id) SELECT id FROM runs WHERE status IN ('running', 'stopping')")
        .execute(&mut *transaction).await?;
    sqlx::query("UPDATE runs SET status = 'interrupted' WHERE status IN ('running', 'stopping')")
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(pool)
}

/// 为既有压测补齐可用于排序和范围查询的毫秒时间。
async fn migrate_run_timestamps(
    connection: &mut sqlx::SqliteConnection,
) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name = 'launched_at_ms')",
    )
    .fetch_one(&mut *connection)
    .await?;
    if !exists {
        sqlx::query("ALTER TABLE runs ADD COLUMN launched_at_ms INTEGER NOT NULL DEFAULT 0")
            .execute(&mut *connection)
            .await?;
        let runs = sqlx::query_as::<_, (String, i64)>("SELECT id, launched FROM runs")
            .fetch_all(&mut *connection)
            .await?;
        for (id, launched) in runs {
            let timestamp = Uuid::parse_str(&id)
                .ok()
                .and_then(uuid_v7_millis)
                .unwrap_or_else(|| launched.saturating_mul(1000));
            sqlx::query("UPDATE runs SET launched_at_ms = ? WHERE id = ?")
                .bind(timestamp)
                .bind(id)
                .execute(&mut *connection)
                .await?;
        }
    }
    sqlx::query(
        "CREATE INDEX IF NOT EXISTS runs_history ON runs(launched_at_ms DESC, id DESC)
         WHERE deleted = 0",
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// 保存单次请求的执行摘要。
pub async fn record_request(pool: &SqlitePool, record: &RequestRecord) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO request_records(id, method, url, launched_at_ms, elapsed_ms, status, error)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&record.id)
    .bind(&record.method)
    .bind(&record.url)
    .bind(record.launched_at_ms)
    .bind(record.elapsed_ms)
    .bind(record.status)
    .bind(&record.error)
    .execute(pool)
    .await?;
    Ok(())
}

/// 读取最近的单次请求记录。
pub async fn list_request_records(pool: &SqlitePool) -> Result<Vec<RequestRecord>, sqlx::Error> {
    sqlx::query::<sqlx::Sqlite>(
        "SELECT id, method, url, launched_at_ms, elapsed_ms, status, error FROM request_records
         ORDER BY launched_at_ms DESC, id DESC LIMIT 100",
    )
    .try_map(|row| read_request_record(&row))
    .fetch_all(pool)
    .await
}

/// 从持久层记录读取请求摘要。
fn read_request_record(row: &SqliteRow) -> Result<RequestRecord, sqlx::Error> {
    Ok(RequestRecord {
        id: row.try_get("id")?,
        method: row.try_get("method")?,
        url: row.try_get("url")?,
        launched_at_ms: row.try_get("launched_at_ms")?,
        elapsed_ms: row.try_get("elapsed_ms")?,
        status: row.try_get("status")?,
        error: row.try_get("error")?,
    })
}

/// 通过游标读取合并时间线的一页摘要。
pub async fn list_history(
    pool: &SqlitePool,
    kind: Option<HistoryKind>,
    before: (i64, &str, &str),
    limit: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    sqlx::query(
        "SELECT * FROM (
            SELECT * FROM (
                SELECT 'request' AS kind, id, launched_at_ms, method, url, elapsed_ms, status, error,
                       NULL AS run_name, NULL AS run_status
                FROM request_records
                WHERE ?1 AND (launched_at_ms, id) <= (?3, ?4)
                      AND (launched_at_ms, id, 'request') < (?3, ?4, ?5)
                ORDER BY launched_at_ms DESC, id DESC LIMIT ?6
            )
            UNION ALL
            SELECT * FROM (
                SELECT 'run', id, launched_at_ms, NULL, NULL, NULL, NULL, NULL, name, status
                FROM runs
                WHERE ?2 AND deleted = 0 AND (launched_at_ms, id) <= (?3, ?4)
                      AND (launched_at_ms, id, 'run') < (?3, ?4, ?5)
                ORDER BY launched_at_ms DESC, id DESC LIMIT ?6
            )
        )
        ORDER BY launched_at_ms DESC, id DESC, kind DESC LIMIT ?6",
    )
    .bind(!matches!(kind, Some(HistoryKind::Run)))
    .bind(!matches!(kind, Some(HistoryKind::Request)))
    .bind(before.0)
    .bind(before.1)
    .bind(before.2)
    .bind(limit)
    .try_map(|row| {
        if row.try_get::<&str, _>("kind")? == "request" {
            return read_request_record(&row).map(HistoryEntry::Request);
        }
        Ok(HistoryEntry::Run {
            id: row.try_get("id")?,
            name: row.try_get("run_name")?,
            status: row.try_get("run_status")?,
            launched_at_ms: row.try_get("launched_at_ms")?,
        })
    })
    .fetch_all(pool)
    .await
}

/// 读取指定类型的保存对象。
pub async fn list<T: DeserializeOwned>(
    pool: &SqlitePool,
    kind: &str,
) -> Result<Vec<Saved<T>>, Box<dyn std::error::Error + Send + Sync>> {
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT id, value FROM objects WHERE kind = ? ORDER BY rowid",
    )
    .bind(kind)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(id, value)| {
            Ok(Saved {
                id,
                value: serde_json::from_str(&value)?,
            })
        })
        .collect()
}

/// 读取单个保存对象。
pub async fn get<T: DeserializeOwned>(
    pool: &SqlitePool,
    kind: &str,
    id: &str,
) -> Result<Option<T>, Box<dyn std::error::Error + Send + Sync>> {
    let value =
        sqlx::query_scalar::<_, String>("SELECT value FROM objects WHERE kind = ? AND id = ?")
            .bind(kind)
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(value
        .map(|value| serde_json::from_str(&value))
        .transpose()?)
}

/// 新增或更新保存对象。
pub async fn put<T: Serialize>(
    pool: &SqlitePool,
    kind: &str,
    id: &str,
    value: &T,
    replace: bool,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let serialized = serde_json::to_string(value)?;
    let result = if replace {
        sqlx::query("UPDATE objects SET value = ? WHERE kind = ? AND id = ?")
            .bind(serialized)
            .bind(kind)
            .bind(id)
            .execute(pool)
            .await?
    } else {
        sqlx::query("INSERT INTO objects(kind, id, value) VALUES (?, ?, ?)")
            .bind(kind)
            .bind(id)
            .bind(serialized)
            .execute(pool)
            .await?
    };
    Ok(result.rows_affected() > 0)
}
