//! 单次请求的历史摘要、响应报文及保留策略。

use crate::models::{Field, RequestRecord, ResponsePreview};
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 实例级策略。正文按 KiB 限制，不能超出单次调试的预览预算。
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct HistorySettings {
    pub enabled: bool,
    pub max_body_kib: i64,
    pub max_records: i64,
    pub retention_days: i64,
}

impl HistorySettings {
    /// 限制磁盘占用，并在写入前拒绝无效设置。
    pub fn valid(&self) -> bool {
        (1..=1024).contains(&self.max_body_kib)
            && (1..=5000).contains(&self.max_records)
            && (1..=365).contains(&self.retention_days)
    }
}

/// 旧记录仅有摘要，新增列保持为空，不推测其环境或正文。
pub async fn migrate(db: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('request_records')")
            .fetch_all(&mut *db)
            .await?;
    if !columns.iter().any(|name| name == "body_state") {
        sqlx::raw_sql(
            "ALTER TABLE request_records ADD COLUMN name TEXT;
             ALTER TABLE request_records ADD COLUMN environment_name TEXT;
             ALTER TABLE request_records ADD COLUMN media_type TEXT;
             ALTER TABLE request_records ADD COLUMN response_bytes INTEGER;
             ALTER TABLE request_records ADD COLUMN file_name TEXT;
             ALTER TABLE request_records ADD COLUMN body_state TEXT;
             ALTER TABLE request_records ADD COLUMN preview_truncated INTEGER;",
        )
        .execute(&mut *db)
        .await?;
    }
    // 已运行过开发版的实例只移除废弃索引和列，不重建或清空历史报文表。
    if columns.iter().any(|name| name == "request_key") {
        sqlx::raw_sql(
            "DROP INDEX IF EXISTS request_previous;
             ALTER TABLE request_records DROP COLUMN request_key;
             ALTER TABLE request_records DROP COLUMN environment_id;",
        )
        .execute(&mut *db)
        .await?;
    }
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS history_settings (
            id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL,
            max_body_kib INTEGER NOT NULL, max_records INTEGER NOT NULL, retention_days INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO history_settings VALUES(1,0,1024,500,7);
         CREATE TABLE IF NOT EXISTS response_payloads (
            record_id TEXT PRIMARY KEY REFERENCES request_records(id) ON DELETE CASCADE,
            launched_at_ms INTEGER NOT NULL, body TEXT NOT NULL, headers TEXT NOT NULL,
            truncated INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS payload_retention ON response_payloads(launched_at_ms DESC, record_id DESC);"
    ).execute(&mut *db).await?;
    prune(db).await
}

/// 同一事务内读取生效策略，避免并发关闭保存后写入迟到的正文。
pub async fn settings(db: &mut SqliteConnection) -> Result<HistorySettings, sqlx::Error> {
    let row = sqlx::query("SELECT * FROM history_settings WHERE id=1")
        .fetch_one(db)
        .await?;
    Ok(HistorySettings {
        enabled: row.try_get("enabled")?,
        max_body_kib: row.try_get("max_body_kib")?,
        max_records: row.try_get("max_records")?,
        retention_days: row.try_get("retention_days")?,
    })
}

/// 缩短期限或降低条数时，同步清理不再保留的报文，摘要继续可用。
pub async fn update_settings(pool: &SqlitePool, value: HistorySettings) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // 延长期限前先兑现旧策略，避免刚过期尚未被定时回收的报文重新可见。
    prune(&mut tx).await?;
    sqlx::query("UPDATE history_settings SET enabled=?, max_body_kib=?, max_records=?, retention_days=? WHERE id=1")
        .bind(value.enabled).bind(value.max_body_kib).bind(value.max_records).bind(value.retention_days)
        .execute(&mut *tx).await?;
    prune(&mut tx).await?;
    tx.commit().await
}

/// 按执行时间而非完成顺序淘汰，避免慢请求挤掉更新的结果。
async fn prune(db: &mut SqliteConnection) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM response_payloads WHERE launched_at_ms <= unixepoch('subsec')*1000 -
             (SELECT retention_days*86400000 FROM history_settings)
         OR record_id IN (SELECT record_id FROM response_payloads
             ORDER BY launched_at_ms DESC, record_id DESC LIMIT -1 OFFSET (SELECT max_records FROM history_settings))"
    ).execute(db).await?;
    Ok(())
}

/// 无人发请求时也回收过期内容，停机时随服务退出。
pub async fn cleanup_loop(pool: SqlitePool, shutdown: CancellationToken) {
    loop {
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = tokio::time::sleep(Duration::from_secs(60)) => {}
        }
        if let Err(error) = async {
            let mut connection = pool.acquire().await?;
            prune(&mut connection).await
        }
        .await
        {
            tracing::warn!(%error, "清理过期响应失败");
        }
    }
}

/// 只保留媒体类型，不存储 multipart 边界等参数。
fn media_type(preview: &ResponsePreview) -> Option<String> {
    preview
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-type"))
        .and_then(|h| h.value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty() && value.len() <= 256)
}

/// 只保存可识别的 UTF-8 文本，附件、压缩流和二进制错误响应均不入库。
fn is_text(preview: &ResponsePreview, media: Option<&str>) -> bool {
    if !preview.is_utf8
        || preview
            .body
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{c}'))
    {
        return false;
    }
    if preview.headers.iter().any(|h| {
        (h.name.eq_ignore_ascii_case("content-encoding")
            && !h.value.eq_ignore_ascii_case("identity"))
            || (h.name.eq_ignore_ascii_case("content-disposition")
                && h.value.to_ascii_lowercase().starts_with("attachment"))
    }) {
        return false;
    }
    media.is_none_or(|value| {
        value.starts_with("text/")
            || value.ends_with("+json")
            || value.ends_with("+xml")
            || matches!(
                value,
                "application/json"
                    | "application/xml"
                    | "application/javascript"
                    | "application/x-www-form-urlencoded"
                    | "application/yaml"
                    | "application/x-ndjson"
                    | "application/graphql"
            )
    })
}

/// 仅保留诊断所需的常规响应头，舍弃认证、会话、重定向和自定义字段。
fn safe_headers(preview: &ResponsePreview) -> Vec<&Field> {
    preview
        .headers
        .iter()
        .filter(|h| {
            h.value.len() <= 1024
                && matches!(
                    h.name.to_ascii_lowercase().as_str(),
                    "content-type"
                        | "content-length"
                        | "content-language"
                        | "content-encoding"
                        | "cache-control"
                        | "date"
                        | "expires"
                        | "last-modified"
                        | "etag"
                        | "vary"
                        | "accept-ranges"
                        | "allow"
                        | "retry-after"
                )
        })
        .take(32)
        .collect()
}

/// 以单次事务写入摘要和可选报文，关闭期间发出的请求不会在重新开启时补存。
pub async fn record(
    pool: &SqlitePool,
    record: &RequestRecord,
    policy: HistorySettings,
    preview: Option<&ResponsePreview>,
) -> Result<(), sqlx::Error> {
    let media = preview.and_then(media_type);
    let file = preview.and_then(|p| p.file.as_ref());
    let size = preview.and_then(|p| match &p.file {
        Some(file) => file.size.and_then(|n| i64::try_from(n).ok()),
        None => Some(p.body_bytes as i64),
    });
    // 文本识别在获取写锁之前完成，不阻塞其他请求的 SQLite 写入。
    let mut state = match preview {
        None => "failed",
        Some(_) if file.is_some() => "file",
        Some(p) if !is_text(p, media.as_deref()) => "binary",
        Some(p) if p.body.is_empty() => "empty",
        Some(_) => "stored",
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = settings(&mut tx).await?;
    let enabled = policy.enabled && current.enabled;
    if !enabled && state == "stored" {
        state = "disabled";
    }
    sqlx::query(
        "INSERT INTO request_records(id,method,url,launched_at_ms,elapsed_ms,status,error,
            name,environment_name,media_type,response_bytes,file_name,body_state,preview_truncated)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(&record.id)
    .bind(&record.method)
    .bind(&record.url)
    .bind(record.launched_at_ms)
    .bind(record.elapsed_ms)
    .bind(record.status)
    .bind(&record.error)
    .bind(&record.name)
    .bind(&record.environment_name)
    .bind(media)
    .bind(size)
    .bind(file.map(|f| &f.name))
    .bind(state)
    .bind(preview.is_some_and(|p| p.truncated))
    .execute(&mut *tx)
    .await?;
    if let Some(preview) = preview.filter(|_| enabled && matches!(state, "stored" | "empty")) {
        let limit = current.max_body_kib.min(policy.max_body_kib) as usize * 1024;
        let body = &preview.body[..preview.body.floor_char_boundary(limit)];
        let headers = serde_json::to_string(&safe_headers(preview))
            .map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
        sqlx::query("INSERT INTO response_payloads(record_id,launched_at_ms,body,headers,truncated) VALUES (?,?,?,?,?)")
            .bind(&record.id).bind(record.launched_at_ms).bind(body).bind(headers)
            .bind(preview.truncated || body.len() < preview.body.len()).execute(&mut *tx).await?;
        prune(&mut tx).await?;
    }
    tx.commit().await
}

/// 详情按需加载，过期或已删除的报文不再随摘要返回。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordDetail {
    #[serde(flatten)]
    record: RequestRecord,
    media_type: Option<String>,
    response_bytes: Option<i64>,
    file_name: Option<String>,
    preview_truncated: bool,
    body_state: String,
    payload: Option<Payload>,
}

/// 历史预览仅含可展示的正文片段和经过筛选的响应头。
#[derive(Serialize)]
struct Payload {
    body: String,
    headers: Vec<Field>,
    truncated: bool,
}

/// 仅在打开指定记录时读取正文，过期内容在下次清理前也不可见。
pub async fn detail(pool: &SqlitePool, id: &str) -> Result<Option<RecordDetail>, sqlx::Error> {
    sqlx::query(
        "SELECT r.*, p.body, p.headers, p.truncated FROM request_records r
         LEFT JOIN response_payloads p ON p.record_id=r.id AND p.launched_at_ms > unixepoch('subsec')*1000 -
          (SELECT retention_days*86400000 FROM history_settings)
         WHERE r.id=?"
    )
    .bind(id)
    .try_map(read_detail)
    .fetch_optional(pool)
    .await
}

/// 从左连接区分旧记录、未保存、已清理和仍可查看的报文。
fn read_detail(row: sqlx::sqlite::SqliteRow) -> Result<RecordDetail, sqlx::Error> {
    let payload = match row.try_get::<Option<String>, _>("body")? {
        Some(body) => Some(Payload {
            body,
            headers: serde_json::from_str(row.try_get("headers")?)
                .map_err(|e| sqlx::Error::Decode(Box::new(e)))?,
            truncated: row.try_get("truncated")?,
        }),
        None => None,
    };
    let mut body_state = row
        .try_get::<Option<String>, _>("body_state")?
        .unwrap_or_else(|| "legacy".into());
    if body_state == "stored" && payload.is_none() {
        body_state = "expired".into();
    }
    Ok(RecordDetail {
        record: crate::store::read_request_record(&row)?,
        media_type: row.try_get("media_type")?,
        response_bytes: row.try_get("response_bytes")?,
        file_name: row.try_get("file_name")?,
        preview_truncated: row
            .try_get::<Option<bool>, _>("preview_truncated")?
            .unwrap_or_default(),
        body_state,
        payload,
    })
}
