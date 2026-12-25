//! 请求模板、场景和运行记录的 HTTP 数据契约。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

/// 使用键值行保留重复的查询参数和 HTTP 头。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Field {
    pub name: String,
    pub value: String,
}

/// HTTP 请求模板，执行变量与模板分开传递。
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSpec {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub query: Vec<Field>,
    #[serde(default)]
    pub headers: Vec<Field>,
    /// 新版编辑器保存的请求头已包含初始值。
    #[serde(default)]
    pub headers_configured: bool,
    pub body: Option<String>,
    #[serde(default)]
    pub json_body: bool,
    /// 由用户按请求显式设定，用于可信测试环境。
    #[serde(default)]
    pub skip_tls_verification: bool,
    pub timeout_ms: u64,
}

/// 已保存的请求。
#[derive(Clone, Deserialize, Serialize)]
pub struct RequestDraft {
    pub name: String,
    pub request: RequestSpec,
}

/// 单次调试请求及临时变量。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    pub name: Option<String>,
    pub request: RequestSpec,
    pub environment_id: Option<String>,
    #[serde(default)]
    pub download: bool,
    #[serde(default)]
    pub variables: BTreeMap<String, Value>,
}

/// 持久保存的环境变量集。
#[derive(Deserialize, Serialize)]
pub struct Environment {
    pub name: String,
    pub variables: BTreeMap<String, String>,
}

/// 内置默认环境的固定标识。
pub const DEFAULT_ENVIRONMENT_ID: &str = "default";
/// 内置环境存储的显示名称。
pub const DEFAULT_ENVIRONMENT_NAME: &str = "默认环境";

/// 单次请求的执行摘要。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRecord {
    pub name: Option<String>,
    pub environment_name: Option<String>,
    pub id: String,
    pub method: String,
    pub url: Option<String>,
    pub launched_at_ms: i64,
    pub elapsed_ms: f64,
    pub status: Option<i64>,
    pub error: Option<String>,
}

/// 侧栏支持的记录类型。
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryKind {
    Request,
    Run,
}

/// 记录列表中的请求摘要或压测摘要。
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HistoryEntry {
    Request(RequestRecord),
    Run {
        id: String,
        name: String,
        status: String,
        launched_at_ms: i64,
    },
}

impl HistoryEntry {
    /// 将末条记录的排序键转换为下一页游标。
    pub fn cursor(&self) -> String {
        match self {
            Self::Request(record) => format!("{}:request:{}", record.launched_at_ms, record.id),
            Self::Run {
                id, launched_at_ms, ..
            } => format!("{launched_at_ms}:run:{id}"),
        }
    }
}

/// 读取 UUIDv7 中的创建时间，用毫秒比较两类记录的顺序。
pub fn uuid_v7_millis(id: Uuid) -> Option<i64> {
    if id.get_version_num() != 7 {
        return None;
    }
    let (seconds, nanos) = id.get_timestamp()?.to_unix();
    i64::try_from(seconds.checked_mul(1000)?)
        .ok()?
        .checked_add(i64::from(nanos / 1_000_000))
}

/// 将响应中的 JSON Pointer 赋给本轮变量。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Extraction {
    pub name: String,
    pub pointer: String,
}

/// 场景步骤使用保存的请求 ID。
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepSpec {
    pub request_id: String,
    #[serde(default)]
    pub extract: Vec<Extraction>,
}

/// 已保存的线性场景。
#[derive(Deserialize, Serialize)]
pub struct Scenario {
    pub name: String,
    pub steps: Vec<StepSpec>,
}

/// 单次验证所需的场景草稿和当前环境变量。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyScenario {
    pub steps: Vec<StepSpec>,
    pub environment_id: Option<String>,
    #[serde(default)]
    pub variables: BTreeMap<String, Value>,
}

/// 场景验证时保留的报文预览。
#[derive(Serialize)]
pub struct StepMessage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<DownloadFile>,
    pub headers: Vec<Field>,
    pub body: String,
    pub truncated: bool,
}

/// 缺失变量的定位信息，不携带变量值。
#[derive(Clone, Debug, Serialize)]
pub struct MissingVariable {
    pub name: String,
    pub field: &'static str,
}

/// 单次验证的步骤结果，未执行时无耗时与状态码。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioStepResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_variable: Option<MissingVariable>,
    pub method: String,
    pub url: String,
    pub request: Option<StepMessage>,
    pub response: Option<StepMessage>,
    pub references: Vec<String>,
    pub rules: Vec<Extraction>,
    pub name: String,
    pub status: Option<u16>,
    pub elapsed_ms: Option<f64>,
    pub error: Option<&'static str>,
    pub extracted: BTreeMap<String, String>,
}

/// 持久化对象及其唯一标识。
#[derive(Deserialize, Serialize)]
pub struct Saved<T> {
    pub id: String,
    #[serde(flatten)]
    pub value: T,
}

/// 选择本次压测的请求或场景。
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RunSource {
    Request { request_id: String },
    Scenario { scenario_id: String },
}

/// 压测任务的参数及临时变量。
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOptions {
    pub concurrency: usize,
    pub duration_secs: u64,
    pub rps_limit: u64,
}

/// 启动前展示的方法和地址快照。
#[derive(Serialize, Deserialize, PartialEq)]
pub struct RunTarget {
    pub name: String,
    pub method: String,
    pub url: String,
    pub runtime: bool,
}

/// 启动确认与实际执行使用同一份目标摘要。
#[derive(Serialize, Deserialize, PartialEq)]
pub struct RunSummary {
    pub name: String,
    pub steps: Vec<RunTarget>,
}

/// 预览压测目标时仅解析请求，不发送请求。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRun {
    pub source: RunSource,
    pub environment_id: Option<String>,
    #[serde(default)]
    pub variables: BTreeMap<String, Value>,
}

/// 压测提交参数。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRun {
    pub preview: Option<RunSummary>,
    pub source: RunSource,
    pub options: RunOptions,
    pub environment_id: Option<String>,
    #[serde(default)]
    pub variables: BTreeMap<String, Value>,
}

/// 单次调试的响应预览。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponsePreview {
    pub status: u16,
    /// 正文解码前实际保留的字节数，截断时只计入预览部分。
    pub body_bytes: usize,
    /// 在有损解码前判断原始响应是否可作为文本留存。
    #[serde(skip)]
    pub is_utf8: bool,
    pub elapsed_ms: f64,
    pub headers: Vec<Field>,
    pub body: String,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<DownloadFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
}

/// 在响应面板展示的文件信息。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadFile {
    pub name: String,
    pub content_type: Option<String>,
    pub size: Option<u64>,
}
