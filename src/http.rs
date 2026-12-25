//! 套件单次请求和场景步骤共用的 HTTP 执行器。

use crate::models::{DownloadFile, Field, MissingVariable, RequestSpec, ResponsePreview};
use reqwest::{Client, Method, Url, header};
use serde_json::Value;
use std::{
    cell::Cell,
    collections::BTreeMap,
    error::Error,
    io,
    time::{Duration, Instant},
};

/// 场景验证的单条报文预览字节上限。
pub const STEP_PREVIEW_LIMIT: usize = 16 * 1024;

const RESPONSE_LIMIT: usize = 1024 * 1024;

/// 一次执行中可用的临时变量。
pub type Variables = BTreeMap<String, Value>;

tokio::task_local! {
    /// 按请求跟踪连接阶段，区分总超时发生在建连还是等待响应时。
    static CONNECTING: Cell<bool>;
}

/// 共享单次请求与压测使用的 HTTP 客户端。
#[derive(Clone)]
pub struct HttpExecutor {
    client: Client,
    insecure_tls_client: Client,
}

/// HTTP 执行失败的类别与用户安全提示。
#[derive(Clone, Debug)]
pub enum RequestFailure {
    Missing(MissingVariable),
    Dns,
    Refused,
    ConnectTimeout,
    TlsHandshake,
    Invalid,
    Timeout,
    TlsCertificate,
    Transport,
}

impl RequestFailure {
    /// 返回不包含上游地址或凭据的错误分类。
    pub fn label(&self) -> &'static str {
        match self {
            Self::Missing(_) => "missingVariable",
            Self::Dns => "dnsError",
            Self::Refused => "connectionRefused",
            Self::ConnectTimeout => "connectTimeout",
            Self::TlsHandshake => "tlsHandshakeError",
            Self::Invalid => "invalidRequest",
            Self::Timeout => "timeout",
            Self::TlsCertificate => "tlsCertificateError",
            Self::Transport => "transportError",
        }
    }
}

impl HttpExecutor {
    /// 构造使用节点网络直接连接的 HTTP 客户端。
    pub fn new() -> Result<Self, reqwest::Error> {
        let client = || {
            Client::builder()
                .connector_layer(
                    tower::ServiceBuilder::new()
                        .map_request(|endpoint| {
                            let _ = CONNECTING.try_with(|flag| flag.set(true));
                            endpoint
                        })
                        .map_response(|connection| {
                            let _ = CONNECTING.try_with(|flag| flag.set(false));
                            connection
                        }),
                )
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
        };
        Ok(Self {
            client: client().build()?,
            insecure_tls_client: client()
                .https_only(true)
                .tls_danger_accept_invalid_certs(true)
                .build()?,
        })
    }

    /// 验证并构造已解析的请求。
    pub fn prepare(
        &self,
        spec: &RequestSpec,
        variables: &Variables,
    ) -> Result<reqwest::RequestBuilder, RequestFailure> {
        let method =
            Method::from_bytes(spec.method.as_bytes()).map_err(|_| RequestFailure::Invalid)?;
        if method == Method::CONNECT || !(100..=60_000).contains(&spec.timeout_ms) {
            return Err(RequestFailure::Invalid);
        }

        let mut url = render_http_url(&spec.url, variables)?;
        if !spec.query.is_empty() {
            let mut query = url.query_pairs_mut();
            for field in &spec.query {
                query.append_pair(
                    &render(&field.name, variables, false, "query")?,
                    &render(&field.value, variables, false, "query")?,
                );
            }
        }

        let client = if url.scheme() == "https" && spec.skip_tls_verification {
            &self.insecure_tls_client
        } else {
            &self.client
        };
        let mut request = client
            .request(method, url)
            .timeout(Duration::from_millis(spec.timeout_ms));
        if !spec.headers_configured
            && !spec
                .headers
                .iter()
                .any(|field| field.name.eq_ignore_ascii_case("user-agent"))
        {
            request = request.header(header::USER_AGENT, "Veydeck-HTTP-Test");
        }
        for field in &spec.headers {
            let name = header::HeaderName::from_bytes(field.name.as_bytes())
                .map_err(|_| RequestFailure::Invalid)?;
            if matches!(
                name.as_str(),
                "host"
                    | "content-length"
                    | "transfer-encoding"
                    | "connection"
                    | "upgrade"
                    | "proxy-authorization"
                    | "proxy-connection"
                    | "te"
                    | "trailer"
                    | "keep-alive"
                    | "expect"
            ) || name.as_str().starts_with("x-veydeck-")
            {
                return Err(RequestFailure::Invalid);
            }
            let value = render(&field.value, variables, false, "headers")?;
            let value =
                header::HeaderValue::from_str(&value).map_err(|_| RequestFailure::Invalid)?;
            request = request.header(name, value);
        }
        if let Some(body) = &spec.body {
            let body = if spec.json_body {
                let mut content: Value =
                    serde_json::from_str(body).map_err(|_| RequestFailure::Invalid)?;
                render_json(&mut content, variables)?;
                if !spec
                    .headers
                    .iter()
                    .any(|field| field.name.eq_ignore_ascii_case("content-type"))
                {
                    request = request.header(header::CONTENT_TYPE, "application/json");
                }
                content.to_string()
            } else {
                render(body, variables, false, "body")?
            };
            request = request.body(body);
        }

        Ok(request)
    }

    /// 执行已验证的请求并读取有限长度的响应。
    pub async fn execute(
        request: reqwest::RequestBuilder,
        preview: bool,
        extract: bool,
    ) -> Result<ResponsePreview, RequestFailure> {
        let started = Instant::now();
        let response = Self::open_response(request).await?;
        Self::read_response(response, started, preview, extract).await
    }

    /// 发出一次上游请求，返回可逐段读取的响应。
    pub async fn open_response(
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, RequestFailure> {
        CONNECTING
            .scope(Cell::new(false), async move {
                request.send().await.map_err(classify)
            })
            .await
    }

    /// 提取文件的响应元信息，保持响应体可用于浏览器下载。
    pub fn file_preview(
        response: &reqwest::Response,
        started: Instant,
        file: DownloadFile,
    ) -> ResponsePreview {
        let mut preview = preview_response(
            response.status().as_u16(),
            started,
            response_headers(response),
            Vec::new(),
            false,
        );
        preview.file = Some(file);
        preview
    }

    /// 验证场景时附件只读元信息，带提取规则的文本保留完整解析预算。
    pub async fn verify_step(
        request: reqwest::RequestBuilder,
        extract: bool,
    ) -> Result<ResponsePreview, RequestFailure> {
        let started = Instant::now();
        let response = Self::open_response(request).await?;
        if !matches!(response.status().as_u16(), 204 | 205 | 304)
            && response.content_length() != Some(0)
            && let Some(file) = crate::download::file_info(&response, false)
        {
            return Ok(Self::file_preview(&response, started, file));
        }
        let limit = if extract {
            RESPONSE_LIMIT
        } else {
            STEP_PREVIEW_LIMIT
        };
        Self::read_limited(response, started, true, true, limit).await
    }

    /// 从已获得的响应生成有限长度的文本预览。
    pub async fn read_response(
        response: reqwest::Response,
        started: Instant,
        preview: bool,
        extract: bool,
    ) -> Result<ResponsePreview, RequestFailure> {
        Self::read_limited(
            response,
            started,
            preview,
            preview || extract,
            RESPONSE_LIMIT,
        )
        .await
    }

    /// 按本次执行需要收集头字段和正文，超限即停止读取。
    async fn read_limited(
        mut response: reqwest::Response,
        started: Instant,
        preview: bool,
        keep_body: bool,
        limit: usize,
    ) -> Result<ResponsePreview, RequestFailure> {
        let status = response.status().as_u16();
        let headers = if preview {
            response_headers(&response)
        } else {
            Vec::new()
        };

        let mut body = Vec::new();
        let mut received = 0;
        while let Some(chunk) = response.chunk().await.map_err(classify)? {
            let remaining = limit - received;
            if keep_body {
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            }
            if chunk.len() > remaining {
                return Ok(preview_response(status, started, headers, body, true));
            }
            received += chunk.len();
        }
        Ok(preview_response(status, started, headers, body, false))
    }
}

/// 取得用于响应查看器的响应头，保留重复字段。
fn response_headers(response: &reqwest::Response) -> Vec<Field> {
    response
        .headers()
        .iter()
        .map(|(name, value)| Field {
            name: name.to_string(),
            value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
        })
        .collect()
}

/// 拒绝在保存的模板中写入常见凭据头的明文。
pub fn validate_saved_credentials(spec: &RequestSpec) -> Result<(), &'static str> {
    for header in &spec.headers {
        if matches!(
            header.name.to_ascii_lowercase().as_str(),
            "authorization" | "cookie" | "x-api-key" | "api-key" | "x-auth-token"
        ) {
            let variable = header
                .value
                .strip_prefix("Bearer ")
                .or_else(|| header.value.strip_prefix("Basic "))
                .unwrap_or(&header.value);
            if !variable
                .strip_prefix("{{")
                .and_then(|value| value.strip_suffix("}}"))
                .is_some_and(valid_variable)
            {
                return Err("credentialRequiresVariable");
            }
        }
    }
    Ok(())
}

/// 校验变量名称。
pub fn valid_variable(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// 解析 HTTP(S) 地址并拒绝 URL 内嵌凭据或片段。
pub fn parse_http_url(input: &str) -> Result<Url, RequestFailure> {
    let url = Url::parse(input).map_err(|_| RequestFailure::Invalid)?;
    if matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
    {
        return Ok(url);
    }
    Err(RequestFailure::Invalid)
}

/// 分开读取协议、主机和剩余路径，保留模板与转义原文。
fn url_parts(input: &str) -> Result<(&str, &str, &str), RequestFailure> {
    let (scheme, address) = input.split_once("://").ok_or(RequestFailure::Invalid)?;
    let split = address.find(['/', '?', '#']).unwrap_or(address.len());
    let (host, path) = address.split_at(split);
    Ok((scheme, host, path))
}

/// 校验替换后的主机，避免变量改变 URL 的路径、查询或凭据。
fn validate_host(host: &str) -> Result<(), RequestFailure> {
    if host.is_empty()
        || host.chars().any(|character| {
            character.is_whitespace()
                || character.is_control()
                || matches!(character, '/' | '\\' | '?' | '#' | '@')
        })
    {
        return Err(RequestFailure::Invalid);
    }
    Ok(())
}

/// 在主机中保留端口和 IPv6 分隔符，在路径及查询中转义变量。
fn render_http_url(input: &str, variables: &Variables) -> Result<Url, RequestFailure> {
    let (scheme, host, path) = url_parts(input)?;
    let host = render(host, variables, false, "host")?;
    validate_host(&host)?;
    let path = match path.split_once('?') {
        Some((path, query)) => format!(
            "{}?{}",
            render(path, variables, true, "path")?,
            render(query, variables, true, "query")?
        ),
        None => render(path, variables, true, "path")?,
    };
    parse_http_url(&format!("{scheme}://{host}{path}"))
}

/// 检查保存的 URL 模板结构，允许场景执行时才取得变量值。
pub fn validate_http_url_template(input: &str) -> Result<(), RequestFailure> {
    let (scheme, host, path) = url_parts(input)?;
    let mut placeholders = Variables::new();
    for token in host.split("{{").skip(1) {
        let (name, _) = token.split_once("}}").ok_or(RequestFailure::Invalid)?;
        if !valid_variable(name) {
            return Err(RequestFailure::Invalid);
        }
        placeholders.insert(name.to_owned(), Value::String("1".into()));
    }
    let host = render(host, &placeholders, false, "host")?;
    validate_host(&host)?;
    parse_http_url(&format!("{scheme}://{host}{path}")).map(|_| ())
}

fn preview_response(
    status: u16,
    started: Instant,
    headers: Vec<Field>,
    body: Vec<u8>,
    truncated: bool,
) -> ResponsePreview {
    // 预览边界可能切开最后一个 UTF-8 字符，不能因此将整份文本判成二进制。
    let text = match std::str::from_utf8(&body) {
        Ok(value) => std::borrow::Cow::Borrowed(value),
        Err(error) if truncated && error.error_len().is_none() => {
            String::from_utf8_lossy(&body[..error.valid_up_to()])
        }
        Err(_) => String::from_utf8_lossy(&body),
    };
    ResponsePreview {
        status,
        is_utf8: matches!(text, std::borrow::Cow::Borrowed(_)),
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        headers,
        body_bytes: body.len(),
        body: text.into_owned(),
        truncated,
        file: None,
        download_id: None,
    }
}

fn classify(error: reqwest::Error) -> RequestFailure {
    if error.is_dns() {
        return RequestFailure::Dns;
    }
    if error.is_timeout() {
        return if error.is_connect() || CONNECTING.try_with(Cell::get).unwrap_or(false) {
            RequestFailure::ConnectTimeout
        } else {
            RequestFailure::Timeout
        };
    }
    let mut cause: Option<&(dyn Error + 'static)> = Some(&error);
    while let Some(current) = cause {
        if let Some(tls) = current.downcast_ref::<rustls::Error>() {
            return match tls {
                rustls::Error::InvalidCertificate(_) => RequestFailure::TlsCertificate,
                _ => RequestFailure::TlsHandshake,
            };
        }
        if let Some(io) = current.downcast_ref::<io::Error>() {
            match io.kind() {
                io::ErrorKind::ConnectionRefused => return RequestFailure::Refused,
                io::ErrorKind::TimedOut if error.is_connect() => {
                    return RequestFailure::ConnectTimeout;
                }
                _ => {}
            }
        }
        cause = if let Some(inner) = current
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
        {
            Some(inner)
        } else {
            current.source()
        };
    }
    RequestFailure::Transport
}

/// 仅对合法占位符提供变量名，避免把无效模板内容带入诊断。
fn missing(name: &str, field: &'static str) -> RequestFailure {
    if valid_variable(name) {
        RequestFailure::Missing(MissingVariable {
            name: name.to_owned(),
            field,
        })
    } else {
        RequestFailure::Invalid
    }
}

fn render(
    template: &str,
    variables: &Variables,
    encode: bool,
    field: &'static str,
) -> Result<String, RequestFailure> {
    let mut out = String::new();
    let mut remaining = template;
    while let Some((prefix, rest)) = remaining.split_once("{{") {
        let (name, suffix) = rest.split_once("}}").ok_or(RequestFailure::Invalid)?;
        let value = variables.get(name).ok_or_else(|| missing(name, field))?;
        let rendered = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| value.to_string());
        out.push_str(prefix);
        if encode {
            for byte in rendered.bytes() {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~') {
                    out.push(char::from(byte));
                } else {
                    use std::fmt::Write;
                    let _ = write!(out, "%{byte:02X}");
                }
            }
        } else {
            out.push_str(&rendered);
        }
        remaining = suffix;
    }
    out.push_str(remaining);
    Ok(out)
}

fn render_json(value: &mut Value, variables: &Variables) -> Result<(), RequestFailure> {
    match value {
        Value::String(template) => {
            if let Some(name) = template
                .strip_prefix("{{")
                .and_then(|part| part.strip_suffix("}}"))
                .filter(|name| valid_variable(name))
            {
                *value = variables
                    .get(name)
                    .cloned()
                    .ok_or_else(|| missing(name, "body"))?;
            } else {
                *template = render(template, variables, false, "body")?;
            }
        }
        Value::Array(items) => {
            for item in items {
                render_json(item, variables)?;
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                render_json(field, variables)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 区分地址、查询串和 JSON 正文中的缺失变量。
    #[test]
    fn locates_missing_variables() {
        let vars = Variables::new();
        for (url, field) in [
            ("http://{{v}}/", "host"),
            ("http://example.org/{{v}}", "path"),
            ("http://example.org/?q={{v}}", "query"),
        ] {
            assert!(
                matches!(render_http_url(url,&vars),Err(RequestFailure::Missing(detail)) if detail.field==field && detail.name=="v")
            );
        }
        let mut body = json!({"id":"{{id}}"});
        assert!(
            matches!(render_json(&mut body,&vars),Err(RequestFailure::Missing(detail)) if detail.field=="body" && detail.name=="id")
        );
    }

    #[test]
    fn renders_url_components_and_typed_json() {
        let variables =
            Variables::from([("item".into(), json!("a/b?c")), ("count".into(), json!(4))]);
        assert_eq!(
            render("/{{item}}", &variables, true, "path").unwrap(),
            "/a%2Fb%3Fc"
        );
        let mut body = json!({"count": "{{count}}", "text": "item {{item}}"});
        render_json(&mut body, &variables).unwrap();
        assert_eq!(body, json!({"count": 4, "text": "item a/b?c"}));
    }

    #[test]
    fn accepts_http_urls_and_rejects_unsupported_urls() {
        assert!(parse_http_url("https://example.com:8443/items/{{id}}").is_ok());
        assert!(parse_http_url("http://127.0.0.1:8080").is_ok());
        assert!(parse_http_url("https://user:pass@example.com").is_err());
        assert!(parse_http_url("file:///tmp/example").is_err());
    }

    #[test]
    fn renders_authority_variables_without_escaping_port_or_ipv6() {
        let template = "http://{{host}}/items/{{item}}";
        assert!(validate_http_url_template(template).is_ok());
        let mut variables = Variables::from([
            ("host".into(), json!("[::1]:18080")),
            ("item".into(), json!("a/b")),
        ]);
        assert_eq!(
            render_http_url(template, &variables).unwrap().as_str(),
            "http://[::1]:18080/items/a%2Fb"
        );
        for host in ["example.com/path", "user@example.com", "other.test?x=1"] {
            variables.insert("host".into(), json!(host));
            assert!(render_http_url(template, &variables).is_err());
        }
    }
}
