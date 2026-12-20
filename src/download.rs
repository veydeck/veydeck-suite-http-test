//! 识别附件，并将同一次上游响应交给浏览器下载。

use axum::{body::Body, http::HeaderValue, response::Response};
use futures_util::stream;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use reqwest::{Response as UpstreamResponse, header};
use std::time::Instant;
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

use crate::models::DownloadFile;

const MAX_WAITING_DOWNLOADS: usize = 32;
const DOWNLOAD_LINK_TTL: Duration = Duration::from_secs(30);

/// 浏览器原生下载无法向页面报告流错误，使用独立的一次性结果通知。
#[derive(Clone, Default)]
pub struct Downloads {
    pending: Arc<Mutex<HashMap<Uuid, PendingFile>>>,
}

/// 领取文件和等待传输结果允许以任意顺序发生。
struct PendingFile {
    file: Option<(UpstreamResponse, String, oneshot::Sender<TransferResult>)>,
    result: Option<oneshot::Receiver<TransferResult>>,
    expires: Instant,
}

/// 仅报告上游传输状态，不推断用户是否保存了文件。
pub type TransferResult = Result<(), &'static str>;

/// 在发送响应头之前区分过期与上游中断。
fn stream_error(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "downloadExpired"
    } else {
        "downloadInterrupted"
    }
}

impl Downloads {
    /// 领取窗口不能超过原请求剩余时间，清理任务不会持有响应流。
    pub async fn register(
        &self,
        response: UpstreamResponse,
        name: String,
        deadline: Instant,
    ) -> Result<Uuid, &'static str> {
        let mut pending = self.pending.lock().await;
        let now = Instant::now();
        if deadline <= now {
            return Err("downloadExpired");
        }
        // 旧客户端不查询结果，已领取的记录不能占用待下载名额。
        if pending
            .values()
            .filter(|entry| entry.file.is_some())
            .count()
            >= MAX_WAITING_DOWNLOADS
        {
            return Err("downloadsBusy");
        }
        let expires = deadline.min(now + DOWNLOAD_LINK_TTL);
        let id = Uuid::new_v4();
        let (tx, rx) = oneshot::channel();
        pending.insert(
            id,
            PendingFile {
                file: Some((response, name, tx)),
                result: Some(rx),
                expires,
            },
        );
        // 仅保留最近的未读回执，避免没有结果查询的客户端积累无界状态。
        if pending.len() > MAX_WAITING_DOWNLOADS * 2
            && let Some(oldest) = pending
                .iter()
                .filter(|(_, item)| item.file.is_none())
                .min_by_key(|(_, item)| item.expires)
                .map(|(key, _)| *key)
        {
            pending.remove(&oldest);
        }
        let pending = Arc::downgrade(&self.pending);
        tokio::spawn(async move {
            tokio::time::sleep_until(expires.into()).await;
            if let Some(pending) = pending.upgrade()
                && let Some(mut entry) = pending.lock().await.remove(&id)
                && let Some((_, _, tx)) = entry.file.take()
            {
                let _ = tx.send(Err("downloadExpired"));
            }
        });
        Ok(id)
    }

    /// 等待浏览器领取和上游传输完成，等待期间不占用下载表锁。
    pub async fn result(&self, id: Uuid) -> TransferResult {
        let rx = {
            let mut pending = self.pending.lock().await;
            let entry = pending.get_mut(&id).ok_or("downloadExpired")?;
            let rx = entry.result.take().ok_or("downloadExpired")?;
            if entry.file.is_none() {
                pending.remove(&id);
            }
            rx
        };
        rx.await.unwrap_or(Err("downloadInterrupted"))
    }

    /// 领取时重新核对截止时间，避免定时清理与用户请求之间的竞态。
    pub async fn take(&self, id: Uuid) -> Result<Response, &'static str> {
        let (mut response, name, tx) = {
            let mut pending = self.pending.lock().await;
            let entry = pending.get_mut(&id).ok_or("downloadExpired")?;
            let (response, name, tx) = entry.file.take().ok_or("downloadExpired")?;
            if Instant::now() >= entry.expires {
                let _ = tx.send(Err("downloadExpired"));
                return Err("downloadExpired");
            }
            if entry.result.is_none() {
                pending.remove(&id);
            }
            (response, name, tx)
        };
        let size = response.content_length();
        // 先读取首块，避免将已经失效的响应流作为成功附件交给主控。
        let first = match response.chunk().await {
            Ok(chunk) => chunk,
            Err(error) => {
                let code = stream_error(&error);
                let _ = tx.send(Err(code));
                return Err(code);
            }
        };
        let filename = utf8_percent_encode(&name, NON_ALPHANUMERIC);
        let disposition = format!("attachment; filename=\"response\"; filename*=UTF-8''{filename}");
        let tx = if first.is_none() {
            let _ = tx.send(Ok(()));
            None
        } else {
            Some(tx)
        };
        let chunks = stream::unfold(
            (response, first, tx, size),
            |(mut response, chunk, mut tx, remaining)| async move {
                let next = match chunk {
                    Some(bytes) => Ok(Some(bytes)),
                    None => response.chunk().await,
                };
                match next {
                    Ok(Some(bytes)) => {
                        let left = remaining.map(|n| n.saturating_sub(bytes.len() as u64));
                        // 对已知长度的响应，HTTP 层可能在收到最后一块后直接释放流。
                        if left == Some(0)
                            && let Some(sender) = tx.take()
                        {
                            let _ = sender.send(Ok(()));
                        }
                        Some((Ok(bytes), (response, None, tx, left)))
                    }
                    Ok(None) => {
                        if let Some(sender) = tx {
                            let _ = sender.send(Ok(()));
                        }
                        None
                    }
                    Err(error) => {
                        if let Some(sender) = tx {
                            let _ = sender.send(Err(stream_error(&error)));
                        }
                        Some((Err(error), (response, None, None, remaining)))
                    }
                }
            },
        );
        let mut output = Response::new(Body::from_stream(chunks));
        let headers = output.headers_mut();
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&disposition).map_err(|_| "downloadInterrupted")?,
        );
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        if let Some(size) = size {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
        }
        Ok(output)
    }
}

/// 识别附件或常见文件类型，同时允许显式下载其他响应。
pub fn file_info(response: &UpstreamResponse, download: bool) -> Option<DownloadFile> {
    let disposition = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    let media_type = content_type
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let attachment = disposition
        .split(';')
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("attachment"));
    let binary = matches!(
        media_type.as_str(),
        "application/octet-stream"
            | "application/pdf"
            | "application/zip"
            | "application/gzip"
            | "application/x-gzip"
            | "application/x-tar"
            | "application/x-7z-compressed"
            | "application/vnd.rar"
            | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    ) || media_type.starts_with("image/")
        || media_type.starts_with("audio/")
        || media_type.starts_with("video/");
    if !download && !attachment && !binary {
        return None;
    }
    let url_name = response
        .url()
        .path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .and_then(|segment| percent_decode_str(segment).decode_utf8().ok())
        .map(|name| name.into_owned());
    let name = disposition_name(disposition)
        .or(url_name)
        .and_then(|name| safe_filename(&name))
        .unwrap_or_else(|| "response".into());
    Some(DownloadFile {
        name,
        content_type: content_type.map(str::to_owned),
        size: response.content_length(),
    })
}

/// 读取附件名，优先使用 RFC 5987 编码的 Unicode 参数。
fn disposition_name(value: &str) -> Option<String> {
    let mut quoted = false;
    let mut escaped = false;
    let mut fallback = None;
    for part in value.split(|character| {
        if escaped {
            escaped = false;
        } else if quoted && character == '\\' {
            escaped = true;
        } else if character == '"' {
            quoted = !quoted;
        } else if character == ';' && !quoted {
            return true;
        }
        false
    }) {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if key.trim().eq_ignore_ascii_case("filename*") {
            if let Some((charset, encoded)) = value.split_once('\'')
                && let Some((_, encoded)) = encoded.split_once('\'')
                && charset.eq_ignore_ascii_case("utf-8")
                && let Ok(decoded) = percent_decode_str(encoded).decode_utf8()
                && !decoded.is_empty()
            {
                return Some(decoded.into_owned());
            }
        } else if key.trim().eq_ignore_ascii_case("filename") && !value.is_empty() {
            fallback = Some(value.to_owned());
        }
    }
    fallback
}

/// 清理路径分隔符、控制字符和文件系统保留字符。
fn safe_filename(name: &str) -> Option<String> {
    let name = name.rsplit(['/', '\\']).next()?.trim_matches(['.', ' ']);
    let name: String = name
        .chars()
        .take(180)
        .map(|character| {
            if character.is_control()
                || matches!(character, ':' | '*' | '?' | '"' | '<' | '>' | '|')
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_accepts_utf8_and_quoted_names() {
        assert_eq!(
            disposition_name(
                "attachment; filename=\"plain.bin\"; filename*=UTF-8''%E6%B5%8B%E8%AF%95.bin"
            )
            .as_deref(),
            Some("测试.bin")
        );
        assert_eq!(
            disposition_name("attachment; filename=\"report; final.csv\"").as_deref(),
            Some("report; final.csv")
        );
        assert_eq!(
            safe_filename("../../report.csv").as_deref(),
            Some("report.csv")
        );
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::*;
    use axum::body::to_bytes;

    /// 构造内存响应，避免时间边界测试依赖外部网络。
    async fn register(downloads: &Downloads, body: reqwest::Body) -> Uuid {
        let response = axum::http::Response::new(body).into();
        downloads
            .register(
                response,
                "附件.bin".into(),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap()
    }

    /// 模拟清理任务还未调度，但用户的原请求已经超时。
    #[tokio::test]
    async fn expired_link_never_returns_a_stream() {
        let downloads = Downloads::default();
        let id = register(&downloads, "abc".into()).await;
        downloads.pending.lock().await.get_mut(&id).unwrap().expires = Instant::now();
        assert_eq!(downloads.take(id).await.unwrap_err(), "downloadExpired");
        assert_eq!(downloads.result(id).await, Err("downloadExpired"));
    }

    /// 浏览器先领取时，后到的结果查询仍能得到完整传输状态。
    #[tokio::test]
    async fn transfer_is_complete_and_single_use() {
        let downloads = Downloads::default();
        for data in [vec![], vec![0x5a; 2_097_169]] {
            let id = register(&downloads, data.clone().into()).await;
            let response = downloads.take(id).await.unwrap();
            assert_eq!(downloads.take(id).await.unwrap_err(), "downloadExpired");
            assert_eq!(
                to_bytes(response.into_body(), data.len()).await.unwrap(),
                data
            );
            assert_eq!(downloads.result(id).await, Ok(()));
        }
    }

    /// 首块前断开应返回结构化错误，传输中断则通过结果接口通知页面。
    #[tokio::test]
    async fn broken_stream_notifies_page_before_or_after_headers() {
        for after_headers in [false, true] {
            let downloads = Downloads::default();
            let chunks = after_headers
                .then_some(Ok("first"))
                .into_iter()
                .chain([Err(std::io::Error::other("closed"))]);
            let id = register(&downloads, reqwest::Body::wrap_stream(stream::iter(chunks))).await;
            let read = async {
                let result = downloads.take(id).await;
                if after_headers {
                    assert!(to_bytes(result.unwrap().into_body(), 1024).await.is_err());
                } else {
                    assert_eq!(result.unwrap_err(), "downloadInterrupted");
                }
            };
            let (status, ()) = tokio::join!(downloads.result(id), read);
            assert_eq!(status, Err("downloadInterrupted"));
        }
    }
}
