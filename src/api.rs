//! HTTP 测试接口、活动任务管理和操作日志。

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State as Extract},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use veydeck_suite_runtime::{
    OperationEvent, OperationImpact, OperationOutcome, OperationTarget, RuntimeClient,
};

use crate::{
    download::{Downloads, file_info},
    http::{
        HttpExecutor, RequestFailure, Variables, valid_variable, validate_http_url_template,
        validate_saved_credentials,
    },
    models::*,
    response_history::{self, HistorySettings},
    runner::{self, Metrics, Run, Step},
    store,
};

type Result<T> = std::result::Result<T, ApiError>;
type ActiveRun = Option<(String, Arc<Run>)>;
type ScenarioVerifications = HashMap<Uuid, Option<Vec<ScenarioStepResult>>>;

/// 节点允许的压测上限。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub concurrency: usize,
    pub duration_secs: u64,
    pub rps_limit: u64,
}

/// 套件 HTTP 服务状态。
#[derive(Clone)]
pub struct State(Arc<Inner>);

struct Inner {
    db: SqlitePool,
    executor: HttpExecutor,
    limits: Limits,
    shutdown: CancellationToken,
    audit: Option<RuntimeClient>,
    active: Mutex<ActiveRun>,
    verifications: Mutex<ScenarioVerifications>,
    downloads: Downloads,
    objects: Mutex<()>,
    pending_terminal_audits: AtomicUsize,
    idle: Notify,
}

impl State {
    /// 组装服务共享状态。
    pub fn new(
        db: SqlitePool,
        executor: HttpExecutor,
        limits: Limits,
        shutdown: CancellationToken,
        audit: Option<RuntimeClient>,
    ) -> Self {
        Self(Arc::new(Inner {
            db,
            executor,
            limits,
            shutdown,
            audit,
            active: Mutex::new(None),
            verifications: Mutex::new(HashMap::new()),
            downloads: Downloads::default(),
            objects: Mutex::new(()),
            pending_terminal_audits: AtomicUsize::new(0),
            idle: Notify::new(),
        }))
    }

    /// 恢复尚未上报给 Agent 的压测终态。
    pub async fn replay_terminal_audits(&self) {
        if self.0.audit.is_none() {
            return;
        }
        let pending = sqlx::query_as::<_, (String, String)>(
            "SELECT runs.id, runs.status FROM terminal_audits JOIN runs ON runs.id = terminal_audits.run_id WHERE delivered = 0"
        ).fetch_all(&self.0.db).await;
        match pending {
            Ok(pending) => {
                for (id, status) in pending {
                    terminal_audit(self, &id, &status, None).await;
                }
            }
            Err(error) => tracing::warn!(%error, "无法查询待上报的压测终态"),
        }
    }

    /// 停机时等待活动任务写入终态。
    pub async fn wait_for_idle(&self, duration: Duration) {
        let _ = tokio::time::timeout(duration, async {
            loop {
                let idle = self.0.idle.notified();
                tokio::pin!(idle);
                idle.as_mut().enable();
                if self.0.active.lock().await.is_none()
                    && self.0.pending_terminal_audits.load(Ordering::Acquire) == 0
                {
                    return;
                }
                idle.await;
            }
        })
        .await;
    }
}

struct ApiError {
    status: StatusCode,
    code: &'static str,
    missing: Option<MissingVariable>,
}
impl ApiError {
    fn new(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code,
            missing: None,
        }
    }
    fn bad(code: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code)
    }
    fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "notFound")
    }
    fn internal(error: impl std::fmt::Display) -> Self {
        tracing::error!(%error, "套件存储操作失败");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internalError")
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({"error":self.code});
        if let Some(detail) = self.missing {
            body["missingVariable"] = json!(detail);
        }
        (self.status, Json(body)).into_response()
    }
}

/// 注册套件代理可访问的 API 和容器健康检查。
pub fn routes() -> Router<State> {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/api/config", get(config))
        .route(
            "/api/environments",
            get(list_environments).post(create_environment),
        )
        .route(
            "/api/environments/{id}",
            axum::routing::put(update_environment).delete(delete_environment),
        )
        .route("/api/send", post(send))
        .route(
            "/api/downloads/{id}",
            get(take_download).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route(
            "/api/downloads/{id}/result",
            get(download_result).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route("/api/request-records", get(list_request_records))
        .route("/api/history", get(list_history))
        .route(
            "/api/history/settings",
            get(history_settings).put(save_history_settings),
        )
        .route(
            "/api/request-records/{id}",
            get(request_record).delete(delete_request_record),
        )
        .route("/api/requests", get(list_requests).post(create_request))
        .route(
            "/api/requests/{id}",
            axum::routing::put(update_request).delete(delete_request),
        )
        .route("/api/scenarios", get(list_scenarios).post(create_scenario))
        .route("/api/scenarios/verify", post(verify_scenario))
        .route(
            "/api/scenario-verifications/{id}",
            get(get_scenario_verification),
        )
        .route(
            "/api/scenarios/{id}",
            axum::routing::put(update_scenario).delete(delete_scenario),
        )
        .route("/api/runs", get(list_runs).post(start_run))
        .route("/api/runs/{id}", get(get_run).delete(delete_run))
        .route("/api/runs/preview", post(preview_run))
        .route("/api/runs/{id}/stop", post(stop_run))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
}

async fn config(Extract(state): Extract<State>) -> Json<serde_json::Value> {
    Json(
        json!({ "limits": state.0.limits, "node": std::env::var("HTTP_TEST_NODE_LABEL").unwrap_or_default() }),
    )
}

/// 构造请求前发现的输入错误，由客户端修正后再提交。
fn invalid_draft(error: RequestFailure) -> ApiError {
    let mut result = ApiError::bad(error.label());
    if let RequestFailure::Missing(detail) = error {
        result.missing = Some(detail);
    }
    result
}

/// 目标的 HTTP 状态和传输失败都属于测试结果，避免被代理当作套件故障。
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SendOutcome {
    Response(ResponsePreview),
    Failure { error: &'static str },
}

/// 使用同一次执行的结果生成响应和历史摘要，存储失败仍作为 API 错误返回。
async fn send(
    Extract(state): Extract<State>,
    Json(input): Json<SendRequest>,
) -> Result<Json<SendOutcome>> {
    let (environment_name, variables) =
        execution_environment(&state, input.environment_id.as_deref(), input.variables).await?;
    let policy = read_history_settings(&state).await?;
    let id = Uuid::now_v7();
    let started = Instant::now();
    let outcome = tokio::select! {
        () = state.0.shutdown.cancelled() => Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "shuttingDown")),
        outcome = send_preview(&state, &input.request, &variables, input.download) => outcome,
    };
    let (elapsed_ms, status, error) = match &outcome {
        Ok(SendOutcome::Response(preview)) => {
            (preview.elapsed_ms, Some(i64::from(preview.status)), None)
        }
        Ok(SendOutcome::Failure { error }) | Err(ApiError { code: error, .. }) => (
            started.elapsed().as_secs_f64() * 1000.0,
            None,
            Some((*error).to_owned()),
        ),
    };
    let method = Method::from_bytes(input.request.method.as_bytes())
        .ok()
        .filter(|method| method.as_str().len() <= 32);
    let url = validate_http_url_template(&input.request.url)
        .ok()
        .and_then(|()| {
            input
                .request
                .url
                .split('?')
                .next()
                .map(|url| url.chars().take(2048).collect())
        });
    response_history::record(
        &state.0.db,
        &RequestRecord {
            name: input
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(|n| n.chars().take(120).collect()),
            environment_name: Some(environment_name),
            id: id.to_string(),
            method: method.map_or_else(String::new, |method| method.to_string()),
            url,
            launched_at_ms: uuid_v7_millis(id).unwrap_or_default(),
            elapsed_ms,
            status,
            error,
        },
        policy,
        match &outcome {
            Ok(SendOutcome::Response(preview)) => Some(preview),
            _ => None,
        },
    )
    .await
    .map_err(ApiError::internal)?;
    outcome.map(Json)
}

/// 发送一次请求，按响应类型提供预览或一次性下载链接。
async fn send_preview(
    state: &State,
    spec: &RequestSpec,
    variables: &Variables,
    download: bool,
) -> Result<SendOutcome> {
    let request = state
        .0
        .executor
        .prepare(spec, variables)
        .map_err(invalid_draft)?;
    let started = Instant::now();
    let response = match HttpExecutor::open_response(request).await {
        Ok(response) => response,
        Err(error) => {
            return Ok(SendOutcome::Failure {
                error: error.label(),
            });
        }
    };
    let status = response.status();
    if status.is_success()
        && !matches!(status, StatusCode::NO_CONTENT | StatusCode::RESET_CONTENT)
        && !spec.method.eq_ignore_ascii_case("HEAD")
        && let Some(file) = file_info(&response, download)
    {
        let filename = file.name.clone();
        let mut preview = HttpExecutor::file_preview(&response, started, file);
        if download {
            let id = state
                .0
                .downloads
                .register(
                    response,
                    filename,
                    started + Duration::from_millis(spec.timeout_ms),
                )
                .await
                .map_err(download_error)?;
            preview.download_id = Some(id.to_string());
        }
        return Ok(SendOutcome::Response(preview));
    }
    Ok(
        match HttpExecutor::read_response(response, started, true, false).await {
            Ok(preview) => SendOutcome::Response(preview),
            Err(error) => SendOutcome::Failure {
                error: error.label(),
            },
        },
    )
}

/// 将已收到的文件响应流转交给浏览器。
async fn take_download(Extract(state): Extract<State>, Path(id): Path<String>) -> Result<Response> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::missing())?;
    state.0.downloads.take(id).await.map_err(download_error)
}

/// 已消费和过期的领取地址都不再有效。
fn download_error(code: &'static str) -> ApiError {
    let status = match code {
        "downloadsBusy" => StatusCode::SERVICE_UNAVAILABLE,
        "downloadExpired" => StatusCode::GONE,
        _ => StatusCode::BAD_GATEWAY,
    };
    ApiError::new(status, code)
}

/// 浏览器使用原生下载，页面单独接收流的终态。
async fn download_result(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::missing())?;
    state.0.downloads.result(id).await.map_err(download_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// 返回单次请求的历史摘要。
async fn list_request_records(Extract(state): Extract<State>) -> Result<Json<Vec<RequestRecord>>> {
    store::list_request_records(&state.0.db)
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

/// 读取当前实例的报文保留策略。
async fn read_history_settings(state: &State) -> Result<HistorySettings> {
    let mut connection = state.0.db.acquire().await.map_err(ApiError::internal)?;
    response_history::settings(&mut connection)
        .await
        .map_err(ApiError::internal)
}

/// 配置页单独读取保存策略，避免阻塞请求工作区加载。
async fn history_settings(Extract(state): Extract<State>) -> Result<Json<HistorySettings>> {
    read_history_settings(&state).await.map(Json)
}

/// 校验策略边界，更新配置并清理超过期限和条数的报文。
async fn save_history_settings(
    Extract(state): Extract<State>,
    Json(settings): Json<HistorySettings>,
) -> Result<Json<HistorySettings>> {
    if !settings.valid() {
        return Err(ApiError::bad("invalidHistorySettings"));
    }
    response_history::update_settings(&state.0.db, settings)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(settings))
}

/// 历史正文可能包含敏感业务数据，禁止中间代理和浏览器缓存。
async fn request_record(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<Response> {
    let record = response_history::detail(&state.0.db, &id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::missing)?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(record),
    )
        .into_response())
}

/// 删除一条请求记录。
async fn delete_request_record(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let result = sqlx::query("DELETE FROM request_records WHERE id = ?")
        .bind(id)
        .execute(&state.0.db)
        .await
        .map_err(ApiError::internal)?;
    if result.rows_affected() == 0 {
        return Err(ApiError::missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

/// 记录类型与上一页的末条记录。
#[derive(Deserialize)]
struct HistoryQuery {
    kind: Option<HistoryKind>,
    before: Option<String>,
}

/// 将游标还原为 SQL 使用的排序键。
fn parse_history_cursor(cursor: &str) -> Option<(i64, &str, &str)> {
    let (timestamp, cursor) = cursor.split_once(':')?;
    let (kind, id) = cursor.split_once(':')?;
    if !matches!(kind, "request" | "run") || id.is_empty() {
        return None;
    }
    Some((timestamp.parse().ok()?, id, kind))
}

/// 返回最近 30 条记录摘要与续页游标。
async fn list_history(
    Extract(state): Extract<State>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<serde_json::Value>> {
    const PAGE_SIZE: usize = 30;
    let before = match query.before.as_deref() {
        Some(cursor) => {
            parse_history_cursor(cursor).ok_or_else(|| ApiError::bad("invalidCursor"))?
        }
        None => (i64::MAX, "", ""),
    };
    let mut entries = store::list_history(&state.0.db, query.kind, before, PAGE_SIZE as i64 + 1)
        .await
        .map_err(ApiError::internal)?;
    let next_cursor = if entries.len() > PAGE_SIZE {
        entries.pop();
        entries.last().map(HistoryEntry::cursor)
    } else {
        None
    };
    Ok(Json(
        json!({ "entries": entries, "nextCursor": next_cursor }),
    ))
}

async fn list_requests(Extract(state): Extract<State>) -> Result<Json<Vec<Saved<RequestDraft>>>> {
    store::list(&state.0.db, "request")
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > 120 {
        return Err(ApiError::bad("invalidName"));
    }
    Ok(())
}

fn validate_draft(draft: &RequestDraft) -> Result<()> {
    validate_name(&draft.name)?;
    validate_saved_credentials(&draft.request).map_err(ApiError::bad)
}

async fn save<T: Serialize>(
    state: &State,
    kind: &str,
    id: Option<String>,
    value: T,
) -> Result<Json<Saved<T>>> {
    let replace = id.is_some();
    let id = id.unwrap_or_else(|| Uuid::new_v4().to_string());
    if !store::put(&state.0.db, kind, &id, &value, replace)
        .await
        .map_err(ApiError::internal)?
    {
        return Err(ApiError::missing());
    }
    Ok(Json(Saved { id, value }))
}

/// 返回当前套件实例保存的环境变量集。
async fn list_environments(
    Extract(state): Extract<State>,
) -> Result<Json<Vec<Saved<Environment>>>> {
    let mut environments = store::list::<Environment>(&state.0.db, "environment")
        .await
        .map_err(ApiError::internal)?;
    environments.sort_by_key(|environment| environment.id != DEFAULT_ENVIRONMENT_ID);
    Ok(Json(environments))
}

/// 检查环境名称和变量键。
fn validate_environment(environment: &Environment) -> Result<()> {
    validate_name(&environment.name)?;
    if environment
        .variables
        .keys()
        .any(|name| !valid_variable(name))
    {
        return Err(ApiError::bad("invalidEnvironmentVariables"));
    }
    Ok(())
}

/// 新建环境。
async fn create_environment(
    Extract(state): Extract<State>,
    Json(environment): Json<Environment>,
) -> Result<Json<Saved<Environment>>> {
    validate_environment(&environment)?;
    save(&state, "environment", None, environment).await
}

/// 保存已有环境的修改。
async fn update_environment(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
    Json(mut environment): Json<Environment>,
) -> Result<Json<Saved<Environment>>> {
    if id == DEFAULT_ENVIRONMENT_ID {
        environment.name = DEFAULT_ENVIRONMENT_NAME.into();
    }
    validate_environment(&environment)?;
    save(&state, "environment", Some(id), environment).await
}

/// 删除环境。已开始的任务继续使用启动时读取的变量。
async fn delete_environment(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if id == DEFAULT_ENVIRONMENT_ID {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "defaultEnvironmentRequired",
        ));
    }
    remove(&state, "environment", &id).await
}

/// 在执行前读取一份环境变量，同名临时变量优先。
async fn execution_variables(
    state: &State,
    environment_id: Option<&str>,
    temporary: Variables,
) -> Result<Variables> {
    Ok(execution_environment(state, environment_id, temporary)
        .await?
        .1)
}

/// 同一次读取取得环境名称和变量，避免执行期间改名导致历史快照错配。
async fn execution_environment(
    state: &State,
    environment_id: Option<&str>,
    mut temporary: Variables,
) -> Result<(String, Variables)> {
    let id = environment_id.unwrap_or(DEFAULT_ENVIRONMENT_ID);
    let environment = store::get::<Environment>(&state.0.db, "environment", id)
        .await
        .map_err(ApiError::internal)?
        .ok_or(ApiError::new(StatusCode::NOT_FOUND, "environmentNotFound"))?;
    let mut variables = environment
        .variables
        .into_iter()
        .map(|(name, value)| (name, serde_json::Value::String(value)))
        .collect::<Variables>();
    variables.append(&mut temporary);
    Ok((environment.name, variables))
}

async fn create_request(
    Extract(state): Extract<State>,
    Json(draft): Json<RequestDraft>,
) -> Result<Json<Saved<RequestDraft>>> {
    let _objects = state.0.objects.lock().await;
    validate_draft(&draft)?;
    save(&state, "request", None, draft).await
}

async fn update_request(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
    Json(draft): Json<RequestDraft>,
) -> Result<Json<Saved<RequestDraft>>> {
    let _objects = state.0.objects.lock().await;
    validate_draft(&draft)?;
    save(&state, "request", Some(id), draft).await
}

async fn delete_request(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let _objects = state.0.objects.lock().await;
    remove(&state, "request", &id).await
}

async fn list_scenarios(Extract(state): Extract<State>) -> Result<Json<Vec<Saved<Scenario>>>> {
    store::list(&state.0.db, "scenario")
        .await
        .map(Json)
        .map_err(ApiError::internal)
}

async fn validate_scenario(state: &State, scenario: &Scenario) -> Result<()> {
    validate_name(&scenario.name)?;
    validate_scenario_steps(&scenario.steps)?;
    for step in &scenario.steps {
        load_request(state, &step.request_id).await?;
    }
    Ok(())
}

/// 检查步骤数量及提取规则，供保存和草稿验证共用。
fn validate_scenario_steps(steps: &[StepSpec]) -> Result<()> {
    if steps.is_empty() || steps.len() > 32 {
        return Err(ApiError::bad("invalidSteps"));
    }
    for step in steps {
        if step.extract.len() > 32
            || step.extract.iter().any(|rule| {
                !valid_variable(&rule.name)
                    || (!rule.pointer.is_empty() && !rule.pointer.starts_with('/'))
            })
        {
            return Err(ApiError::bad("invalidExtraction"));
        }
    }
    Ok(())
}

/// 验证草稿一次，使用当前环境和已保存请求。
async fn verify_scenario(
    Extract(state): Extract<State>,
    Json(input): Json<VerifyScenario>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    validate_scenario_steps(&input.steps)?;
    let steps = {
        let _objects = state.0.objects.lock().await;
        resolve_scenario_steps(&state, input.steps).await?
    };
    let variables =
        execution_variables(&state, input.environment_id.as_deref(), input.variables).await?;
    let id = Uuid::new_v4();
    let mut verifications = state.0.verifications.lock().await;
    if state.0.shutdown.is_cancelled() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "shuttingDown",
        ));
    }
    if verifications.len() >= 32 {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "scenarioVerificationsBusy",
        ));
    }
    verifications.insert(id, None);
    drop(verifications);
    tokio::spawn(async move {
        tokio::select! {
            biased;
            () = state.0.shutdown.cancelled() => {},
            results = runner::verify(&state.0.executor, steps, variables) => {
                state.0.verifications.lock().await.insert(id, Some(results));
                tokio::select! {
                    () = state.0.shutdown.cancelled() => {},
                    () = tokio::time::sleep(Duration::from_secs(300)) => {},
                }
            },
        }
        state.0.verifications.lock().await.remove(&id);
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))))
}

/// 返回一次验证的进度，完成后的结果暂存五分钟。
async fn get_scenario_verification(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::missing())?;
    let verifications = state.0.verifications.lock().await;
    let results = verifications.get(&id).ok_or_else(ApiError::missing)?;
    Ok(Json(json!({ "results": results })))
}

async fn create_scenario(
    Extract(state): Extract<State>,
    Json(scenario): Json<Scenario>,
) -> Result<Json<Saved<Scenario>>> {
    let _objects = state.0.objects.lock().await;
    validate_scenario(&state, &scenario).await?;
    save(&state, "scenario", None, scenario).await
}

async fn update_scenario(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
    Json(scenario): Json<Scenario>,
) -> Result<Json<Saved<Scenario>>> {
    let _objects = state.0.objects.lock().await;
    validate_scenario(&state, &scenario).await?;
    save(&state, "scenario", Some(id), scenario).await
}

async fn delete_scenario(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    let _objects = state.0.objects.lock().await;
    remove(&state, "scenario", &id).await
}

async fn remove(state: &State, kind: &str, id: &str) -> Result<StatusCode> {
    if kind == "request" {
        // 使用单条 SQL 将引用检查和删除放在同一个写操作中。
        let result = sqlx::query(
            "DELETE FROM objects WHERE kind = 'request' AND id = ? AND NOT EXISTS (
                SELECT 1 FROM objects AS scenario, json_each(scenario.value, '$.steps') AS step
                WHERE scenario.kind = 'scenario' AND json_extract(step.value, '$.requestId') = ?
            )",
        )
        .bind(id)
        .bind(id)
        .execute(&state.0.db)
        .await
        .map_err(ApiError::internal)?;
        if result.rows_affected() == 0 {
            return match store::get::<RequestDraft>(&state.0.db, kind, id)
                .await
                .map_err(ApiError::internal)?
            {
                Some(_) => Err(ApiError::new(StatusCode::CONFLICT, "requestInUse")),
                None => Err(ApiError::missing()),
            };
        }
    } else {
        let result = sqlx::query("DELETE FROM objects WHERE kind = ? AND id = ?")
            .bind(kind)
            .bind(id)
            .execute(&state.0.db)
            .await
            .map_err(ApiError::internal)?;
        if result.rows_affected() == 0 {
            return Err(ApiError::missing());
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn load_request(state: &State, id: &str) -> Result<RequestDraft> {
    store::get(&state.0.db, "request", id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(ApiError::missing)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunView {
    id: String,
    name: String,
    status: String,
    launched: i64,
    launched_at_ms: i64,
    metrics: Option<Metrics>,
}

type RunRow = (String, String, String, i64, i64, Option<String>);

impl RunView {
    fn from_row((id, name, status, launched, launched_at_ms, metrics): RunRow) -> Result<Self> {
        let metrics = metrics
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(ApiError::internal)?;
        Ok(Self {
            id,
            name,
            status,
            launched,
            launched_at_ms,
            metrics,
        })
    }
}

async fn list_runs(Extract(state): Extract<State>) -> Result<Json<Vec<RunView>>> {
    let rows = sqlx::query_as::<_, RunRow>("SELECT id, name, status, launched, launched_at_ms, metrics FROM runs WHERE deleted = 0 ORDER BY launched DESC, rowid DESC LIMIT 100")
        .fetch_all(&state.0.db).await.map_err(ApiError::internal)?;
    rows.into_iter()
        .map(RunView::from_row)
        .collect::<Result<_>>()
        .map(Json)
}

async fn get_run(Extract(state): Extract<State>, Path(id): Path<String>) -> Result<Json<RunView>> {
    let active = state.0.active.lock().await;
    let view = sqlx::query_as::<_, RunRow>(
        "SELECT id, name, status, launched, launched_at_ms, metrics FROM runs WHERE id = ? AND deleted = 0",
    )
    .bind(&id)
    .fetch_optional(&state.0.db)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(ApiError::missing)?;
    let mut view = RunView::from_row(view)?;
    if let Some((active_id, run)) = &*active
        && active_id == &id
    {
        view.status = (*run.status.lock().unwrap()).to_owned();
        view.metrics = Some(run.snapshot());
    }
    Ok(Json(view))
}

/// 删除已结束的压测记录，保留终态供审计补发。
async fn delete_run(Extract(state): Extract<State>, Path(id): Path<String>) -> Result<StatusCode> {
    let _active = state.0.active.lock().await;
    let result = sqlx::query(
        "UPDATE runs SET deleted = 1, name = '', metrics = NULL
         WHERE id = ? AND deleted = 0 AND status NOT IN ('running', 'stopping')",
    )
    .bind(&id)
    .execute(&state.0.db)
    .await
    .map_err(ApiError::internal)?;
    if result.rows_affected() == 0 {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM runs WHERE id = ? AND deleted = 0)")
                .bind(&id)
                .fetch_one(&state.0.db)
                .await
                .map_err(ApiError::internal)?;
        return Err(if exists {
            ApiError::new(StatusCode::CONFLICT, "runRecordActive")
        } else {
            ApiError::missing()
        });
    }
    Ok(StatusCode::NO_CONTENT)
}

/// 复用实际请求构造器校验变量，只返回地址，动态步骤保留模板。
fn preview_targets(state: &State, steps: &[Step], variables: &Variables) -> Result<Vec<RunTarget>> {
    let mut available = variables.clone();
    let mut targets = Vec::new();
    let mut dynamic = Vec::new();
    for step in steps {
        let request = state
            .0
            .executor
            .prepare(&step.request, &available)
            .map_err(invalid_draft)?
            .build()
            .map_err(|_| ApiError::bad("invalidRequest"))?;
        let runtime = dynamic.iter().any(|token: &String| {
            step.request.url.contains(token)
                || step
                    .request
                    .query
                    .iter()
                    .any(|f| f.name.contains(token) || f.value.contains(token))
        });
        let url = if runtime {
            let mut template = step.request.url.clone();
            if let Some((_, address)) = template.split_once("://") {
                let end = address.find(['/', '?']).unwrap_or(address.len());
                let (host, tail) = address.split_at(end);
                if !dynamic.iter().any(|token| host.contains(token)) {
                    template = format!("{}{tail}", request.url().origin().ascii_serialization());
                }
            }
            for field in &step.request.query {
                template.push(if template.contains('?') { '&' } else { '?' });
                template.push_str(&format!("{}={}", field.name, field.value));
            }
            template
        } else {
            request.url().to_string()
        };
        targets.push(RunTarget {
            name: step.name.clone(),
            method: step.request.method.clone(),
            url,
            runtime,
        });
        for rule in &step.extract {
            dynamic.push(format!("{{{{{}}}}}", rule.name));
            available.insert(rule.name.clone(), json!("1"));
        }
    }
    Ok(targets)
}

/// 获取启动前的只读目标摘要。
async fn preview_run(
    Extract(state): Extract<State>,
    Json(input): Json<PreviewRun>,
) -> Result<Json<RunSummary>> {
    let (name, steps) = {
        let _objects = state.0.objects.lock().await;
        resolve_source(&state, input.source).await?
    };
    let variables =
        execution_variables(&state, input.environment_id.as_deref(), input.variables).await?;
    Ok(Json(RunSummary {
        name,
        steps: preview_targets(&state, &steps, &variables)?,
    }))
}

async fn start_run(
    Extract(state): Extract<State>,
    headers: HeaderMap,
    Json(input): Json<StartRun>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    let limits = &state.0.limits;
    if !(1..=limits.concurrency).contains(&input.options.concurrency)
        || !(1..=limits.duration_secs).contains(&input.options.duration_secs)
        || !(1..=limits.rps_limit).contains(&input.options.rps_limit)
    {
        return Err(ApiError::bad("runLimits"));
    }
    let scenario = matches!(input.source, RunSource::Scenario { .. });
    let (name, steps) = {
        let _objects = state.0.objects.lock().await;
        resolve_source(&state, input.source).await?
    };
    for step in &steps {
        validate_http_url_template(&step.request.url).map_err(invalid_draft)?;
    }
    let variables =
        execution_variables(&state, input.environment_id.as_deref(), input.variables).await?;
    let targets = preview_targets(&state, &steps, &variables)?;
    if let Some(confirmed) = input.preview
        && (confirmed.name != name || confirmed.steps != targets)
    {
        return Err(ApiError::new(StatusCode::CONFLICT, "targetChanged"));
    }
    let mut active = state.0.active.lock().await;
    if state.0.shutdown.is_cancelled() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "shuttingDown",
        ));
    }
    if active.is_some() {
        return Err(ApiError::new(StatusCode::CONFLICT, "runActive"));
    }
    let run_id = Uuid::now_v7();
    let id = run_id.to_string();
    let launched_at_ms = uuid_v7_millis(run_id).unwrap_or_default();
    let run = Arc::new(Run::new(name, &steps, scenario, input.options.clone()));
    sqlx::query(
        "INSERT INTO runs(id, name, status, launched, launched_at_ms)
         VALUES (?, ?, 'running', ?, ?)",
    )
    .bind(&id)
    .bind(&run.name)
    .bind(launched_at_ms / 1000)
    .bind(launched_at_ms)
    .execute(&state.0.db)
    .await
    .map_err(ApiError::internal)?;
    *active = Some((id.clone(), run.clone()));
    drop(active);

    let task_id = id.clone();
    let operation = audit_context(&headers);
    tokio::spawn(async move {
        let shutdown = state.0.shutdown.clone();
        let cancel = run.cancel.clone();
        let shutdown_task = tokio::spawn(async move {
            shutdown.cancelled().await;
            cancel.cancel();
        });
        let audit_state = state.clone();
        let audit_id = task_id.clone();
        let audit_operation = operation.clone();
        tokio::spawn(async move {
            audit(
                &audit_state,
                &audit_id,
                "run_started",
                "启动压测",
                "Started load test",
                OperationOutcome::Success,
                audit_operation.as_deref(),
            )
            .await;
        });
        let terminal = runner::execute(
            run.clone(),
            state.0.executor.clone(),
            steps,
            variables,
            input.options,
        )
        .await;
        shutdown_task.abort();
        let terminal = if state.0.shutdown.is_cancelled() && terminal == "cancelled" {
            "interrupted"
        } else {
            terminal
        };
        let mut active = state.0.active.lock().await;
        let metrics = serde_json::to_string(&run.snapshot()).expect("指标可序列化");
        let result = async {
            let mut transaction = state.0.db.begin().await?;
            sqlx::query("UPDATE runs SET status = ?, metrics = ? WHERE id = ?")
                .bind(terminal)
                .bind(metrics)
                .bind(&task_id)
                .execute(&mut *transaction)
                .await?;
            if state.0.audit.is_some() {
                sqlx::query("INSERT INTO terminal_audits(run_id) VALUES (?)")
                    .bind(&task_id)
                    .execute(&mut *transaction)
                    .await?;
            }
            transaction.commit().await
        }
        .await;
        if let Err(error) = result {
            tracing::error!(%error, run_id = task_id, "压测终态写入失败");
            let _ = sqlx::query("UPDATE runs SET status = 'failed' WHERE id = ?")
                .bind(&task_id)
                .execute(&state.0.db)
                .await;
        }
        state
            .0
            .pending_terminal_audits
            .fetch_add(1, Ordering::Release);
        *active = None;
        drop(active);
        terminal_audit(&state, &task_id, terminal, operation.as_deref()).await;
        state
            .0
            .pending_terminal_audits
            .fetch_sub(1, Ordering::Release);
        state.0.idle.notify_waiters();
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id }))))
}

async fn resolve_source(state: &State, source: RunSource) -> Result<(String, Vec<Step>)> {
    match source {
        RunSource::Request { request_id } => {
            let saved = load_request(state, &request_id).await?;
            let step = Step {
                name: saved.name.clone(),
                request: saved.request,
                extract: Vec::new(),
            };
            Ok((saved.name, vec![step]))
        }
        RunSource::Scenario { scenario_id } => {
            let scenario = store::get::<Scenario>(&state.0.db, "scenario", &scenario_id)
                .await
                .map_err(ApiError::internal)?
                .ok_or_else(ApiError::missing)?;
            Ok((
                scenario.name,
                resolve_scenario_steps(state, scenario.steps).await?,
            ))
        }
    }
}

/// 以已保存请求的快照解析场景步骤。
async fn resolve_scenario_steps(state: &State, specs: Vec<StepSpec>) -> Result<Vec<Step>> {
    let mut steps = Vec::with_capacity(specs.len());
    for step in specs {
        let request = load_request(state, &step.request_id).await?;
        steps.push(Step {
            name: request.name,
            request: request.request,
            extract: step.extract,
        });
    }
    Ok(steps)
}

async fn stop_run(
    Extract(state): Extract<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let active = state.0.active.lock().await;
    if let Some((active_id, run)) = &*active
        && active_id == &id
    {
        let newly_stopped = !run.cancel.is_cancelled();
        *run.status.lock().unwrap() = "stopping";
        run.cancel.cancel();
        drop(active);
        if newly_stopped {
            let operation = audit_context(&headers);
            tokio::spawn(async move {
                audit(
                    &state,
                    &id,
                    "run_stopped",
                    "停止压测",
                    "Stopped load test",
                    OperationOutcome::Success,
                    operation.as_deref(),
                )
                .await;
            });
        }
        return Ok(StatusCode::ACCEPTED);
    }

    if sqlx::query_scalar::<_, i64>("SELECT 1 FROM runs WHERE id = ? AND deleted = 0")
        .bind(id)
        .fetch_optional(&state.0.db)
        .await
        .map_err(ApiError::internal)?
        .is_none()
    {
        return Err(ApiError::missing());
    }
    Ok(StatusCode::NO_CONTENT)
}

fn audit_context(headers: &HeaderMap) -> Option<String> {
    veydeck_suite_runtime::operation_context_from_header(
        headers
            .get(veydeck_suite_runtime::OPERATION_CONTEXT_HEADER)
            .and_then(|value| value.to_str().ok()),
    )
}

/// 上报可重试、可去重的终态事件。
async fn terminal_audit(state: &State, id: &str, status: &str, context: Option<&str>) {
    let (zh, en, outcome) = match status {
        "completed" => ("压测完成", "Load test completed", OperationOutcome::Success),
        "cancelled" => (
            "压测已取消",
            "Load test cancelled",
            OperationOutcome::Canceled,
        ),
        "interrupted" => (
            "压测已中断",
            "Load test interrupted",
            OperationOutcome::Failure,
        ),
        _ => ("压测失败", "Load test failed", OperationOutcome::Failure),
    };
    if audit(state, id, "run_finished", zh, en, outcome, context).await
        && let Err(error) = sqlx::query("UPDATE terminal_audits SET delivered = 1 WHERE run_id = ?")
            .bind(id)
            .execute(&state.0.db)
            .await
    {
        tracing::warn!(%error, run_id = id, "无法标记压测终态日志已送达");
    }
}

async fn audit(
    state: &State,
    id: &str,
    code: &str,
    zh: &str,
    en: &str,
    outcome: OperationOutcome,
    context: Option<&str>,
) -> bool {
    let Some(runtime) = &state.0.audit else {
        return false;
    };
    let mut event = OperationEvent::builder(code, zh, en, outcome, OperationImpact::Info)
        .target(OperationTarget {
            kind: "http_run".into(),
            id: id.into(),
            display_name: None,
            ownership: None,
        })
        .task_id(id);
    if let Some(context) = context {
        event = event.operation_context_id(context);
    }
    if let Ok(mut event) = event.build() {
        if code == "run_finished" && Uuid::parse_str(id).is_ok_and(|id| id.get_version_num() == 7) {
            event.event_id = id.to_owned();
        }
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            runtime.submit_operation_event(&event),
        )
        .await;
        if matches!(result, Ok(Ok(_))) {
            return true;
        }
        tracing::warn!(run_id = id, "Agent 未接受压测操作日志");
    }
    false
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
