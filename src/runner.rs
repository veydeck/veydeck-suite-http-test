//! 线性场景执行器与压测指标归集。

use crate::{
    http::{HttpExecutor, RequestFailure, STEP_PREVIEW_LIMIT, Variables},
    models::{
        Extraction, Field, RequestSpec, ResponsePreview, RunOptions, ScenarioStepResult,
        StepMessage,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::Mutex as AsyncMutex,
    task::JoinSet,
    time::{Instant as TokioInstant, sleep_until},
};
use tokio_util::sync::CancellationToken;

/// 启动时解析的场景步骤。
#[derive(Clone)]
pub struct Step {
    pub name: String,
    pub request: RequestSpec,
    pub extract: Vec<Extraction>,
}

/// 请求和迭代的可持久化指标。
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Metrics {
    pub options: Option<RunOptions>,
    pub scenario: bool,
    pub active_users: u64,
    pub peak_users: u64,
    pub peak_requests: u64,
    pub interrupted_iterations: u64,
    pub average_ms: f64,
    pub elapsed_secs: f64,
    pub requests: u64,
    pub errors: u64,
    pub rps: f64,
    pub error_rate: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub statuses: BTreeMap<u16, u64>,
    pub error_kinds: BTreeMap<String, u64>,
    pub iterations: u64,
    pub successful_iterations: u64,
    pub iteration_success_rate: f64,
    pub steps: Vec<StepMetrics>,
}

/// 按步骤统计执行次数、错误和耗时。
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepMetrics {
    pub name: String,
    pub requests: u64,
    pub errors: u64,
    pub average_ms: f64,
    #[serde(default)]
    pub p95_ms: f64,
}

/// 单个运行任务的共享执行状态。
pub struct Run {
    pub cancel: CancellationToken,
    pub name: String,
    pub status: Mutex<&'static str>,
    started: Instant,
    counters: Mutex<Counters>,
}

struct Counters {
    metrics: Metrics,
    samples: Vec<u64>,
    dispatched: u64,
    step_total_ms: Vec<f64>,
    step_samples: Vec<Vec<u64>>,
    in_flight: u64,
}

impl Run {
    /// 创建一个尚未执行的压测状态。
    pub fn new(name: String, steps: &[Step], scenario: bool, options: RunOptions) -> Self {
        let summaries = steps
            .iter()
            .map(|step| StepMetrics {
                name: step.name.clone(),
                requests: 0,
                errors: 0,
                average_ms: 0.0,
                p95_ms: 0.0,
            })
            .collect();

        Self {
            cancel: CancellationToken::new(),
            name,
            status: Mutex::new("running"),
            started: Instant::now(),
            counters: Mutex::new(Counters {
                metrics: Metrics {
                    options: Some(options),
                    scenario,
                    steps: summaries,
                    ..Metrics::default()
                },
                samples: Vec::new(),
                dispatched: 0,
                step_total_ms: vec![0.0; steps.len()],
                step_samples: vec![Vec::new(); steps.len()],
                in_flight: 0,
            }),
        }
    }

    /// 取最近一批已完成请求的延迟样本及累计计数。
    pub fn snapshot(&self) -> Metrics {
        let mut result;
        let mut samples;
        let dispatched;
        let step_samples;
        {
            let counters = self.counters.lock().unwrap();
            result = counters.metrics.clone();
            samples = counters.samples.clone();
            dispatched = counters.dispatched;
            step_samples = counters.step_samples.clone();
            result.average_ms =
                counters.step_total_ms.iter().sum::<f64>() / result.requests.max(1) as f64;
        }
        for (step, mut values) in result.steps.iter_mut().zip(step_samples) {
            if !values.is_empty() {
                let index = (values.len() * 95).div_ceil(100) - 1;
                step.p95_ms = *values.select_nth_unstable(index).1 as f64 / 1000.0;
            }
        }
        samples.sort_unstable();
        result.elapsed_secs = self.started.elapsed().as_secs_f64();
        result.rps = dispatched as f64 / result.elapsed_secs.max(0.001);
        result.error_rate = result.errors as f64 / result.requests.max(1) as f64;
        result.iteration_success_rate =
            result.successful_iterations as f64 / result.iterations.max(1) as f64;
        [result.p50_ms, result.p95_ms, result.p99_ms] = [50, 95, 99].map(|p| {
            let index = (samples.len() * p).div_ceil(100).saturating_sub(1);
            samples.get(index).copied().unwrap_or_default() as f64 / 1000.0
        });
        result
    }

    /// 首个请求获准发送才算开始迭代，步骤间限速等待仍属于该用户的迭代。
    fn dispatch(&self, step: usize) {
        let mut counters = self.counters.lock().unwrap();
        counters.dispatched += 1;
        counters.in_flight += 1;
        counters.metrics.peak_requests = counters.metrics.peak_requests.max(counters.in_flight);
        if step == 0 {
            counters.metrics.active_users += 1;
            counters.metrics.peak_users = counters
                .metrics
                .peak_users
                .max(counters.metrics.active_users);
        }
    }

    /// 请求结果与所属迭代的结束状态一起提交，避免停止时重复计数。
    fn record(
        &self,
        step: usize,
        status: Option<u16>,
        elapsed_ms: f64,
        error: Option<&str>,
        dispatched: bool,
    ) {
        const SAMPLE_CAPACITY: usize = 8192;
        let mut counters = self.counters.lock().unwrap();
        if dispatched {
            counters.in_flight -= 1;
        }
        if error.is_some() || step + 1 == counters.metrics.steps.len() {
            if dispatched || step > 0 {
                counters.metrics.active_users -= 1;
            }
            counters.metrics.iterations += 1;
            counters.metrics.successful_iterations += u64::from(error.is_none());
        }
        if let Some(status) = status {
            *counters.metrics.statuses.entry(status).or_default() += 1;
        }
        if let Some(error) = error {
            counters.metrics.errors += 1;
            *counters
                .metrics
                .error_kinds
                .entry(error.to_owned())
                .or_default() += 1;
        }
        let sample = (elapsed_ms * 1000.0) as u64;
        let index = counters.metrics.requests as usize % SAMPLE_CAPACITY;
        if counters.samples.len() < SAMPLE_CAPACITY {
            counters.samples.push(sample);
        } else {
            counters.samples[index] = sample;
        }
        let index = counters.metrics.steps[step].requests as usize % SAMPLE_CAPACITY;
        let values = &mut counters.step_samples[step];
        if values.len() < SAMPLE_CAPACITY {
            values.push(sample);
        } else {
            values[index] = sample;
        }
        counters.metrics.requests += 1;
        counters.step_total_ms[step] += elapsed_ms;
        let total_ms = counters.step_total_ms[step];
        let summary = &mut counters.metrics.steps[step];
        summary.requests += 1;
        summary.errors += u64::from(error.is_some());
        summary.average_ms = total_ms / summary.requests as f64;
    }
}

/// 执行一轮或多轮场景，返回任务终态。
pub async fn execute(
    run: Arc<Run>,
    executor: HttpExecutor,
    steps: Vec<Step>,
    variables: Variables,
    options: RunOptions,
) -> &'static str {
    let steps: Arc<[Step]> = steps.into();
    let deadline = TokioInstant::now() + Duration::from_secs(options.duration_secs);
    let pacer = Arc::new(AsyncMutex::new(TokioInstant::now()));
    let interval = Duration::from_secs_f64(1.0 / options.rps_limit as f64);
    let mut workers = JoinSet::new();

    for _ in 0..options.concurrency {
        let run = run.clone();
        let executor = executor.clone();
        let steps = steps.clone();
        let initial = variables.clone();
        let pacer = pacer.clone();
        workers.spawn(async move {
            loop {
                if run.cancel.is_cancelled() || TokioInstant::now() >= deadline { return; }
                let mut variables = initial.clone();
                for (index, step) in steps.iter().enumerate() {
                    let request = match executor.prepare(&step.request, &variables) {
                        Ok(request) => request,
                        Err(error) => {
                            run.record(index, None, 0.0, Some(error.label()), false);
                            tokio::select! {
                                biased;
                                () = run.cancel.cancelled() => return,
                                () = sleep_until(deadline) => return,
                                () = tokio::time::sleep(interval) => {}
                            }
                            break;
                        }
                    };
                    let send_at = {
                        let mut next = pacer.lock().await;
                        let send_at = (*next).max(TokioInstant::now());
                        *next = send_at + interval;
                        send_at
                    };
                    tokio::select! {
                        biased;
                        () = run.cancel.cancelled() => return,
                        () = sleep_until(deadline) => return,
                        () = sleep_until(send_at) => {}
                    }
                    let started = Instant::now();
                    run.dispatch(index);
                    let outcome = tokio::select! {
                        biased;
                        () = run.cancel.cancelled() => return,
                        () = sleep_until(deadline) => return,
                        outcome = HttpExecutor::execute(request, false, !step.extract.is_empty()) => outcome,
                    };
                    let error = match step_variables(&outcome, &step.extract) {
                        Ok(extracted) => { variables.extend(extracted); None }
                        Err(error) => Some(error),
                    };
                    run.record(index, outcome.as_ref().ok().map(|response| response.status), started.elapsed().as_secs_f64() * 1000.0, error, true);
                    if error.is_some() {
                        break;
                    }
                }
            }
        });
    }

    let mut failed = false;
    while let Some(result) = workers.join_next().await {
        if result.is_err() {
            workers.abort_all();
            while workers.join_next().await.is_some() {}
            failed = true;
            break;
        }
    }
    let mut counters = run.counters.lock().unwrap();
    counters.metrics.interrupted_iterations = std::mem::take(&mut counters.metrics.active_users);
    if failed {
        "failed"
    } else if run.cancel.is_cancelled() {
        "cancelled"
    } else {
        "completed"
    }
}

/// 限制每步缓存的正文和头字段，提取变量仍使用原始响应。
fn step_message(mut headers: Vec<Field>, body: &str, truncated: bool) -> StepMessage {
    for field in &mut headers {
        let key = field.name.to_ascii_lowercase();
        if key.contains("authorization")
            || key.contains("cookie")
            || key.contains("token")
            || key.contains("api-key")
            || key.contains("secret")
        {
            field.value = "••••••".into();
        } else if field.value.len() > 1024 {
            field.value.truncate(field.value.floor_char_boundary(1024));
            field.value.push('…');
        }
    }
    StepMessage {
        file: None,
        headers,
        body: body[..body.floor_char_boundary(STEP_PREVIEW_LIMIT)].to_owned(),
        truncated: truncated || body.len() > STEP_PREVIEW_LIMIT,
    }
}

/// 收集本步骤使用的占位符名称，避免把环境中的凭据作为变量值回传。
fn step_references(spec: &RequestSpec) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for template in std::iter::once(&spec.url)
        .chain(spec.query.iter().flat_map(|f| [&f.name, &f.value]))
        .chain(spec.headers.iter().map(|f| &f.value))
        .chain(&spec.body)
    {
        for token in template.split("{{").skip(1) {
            if let Some((name, _)) = token.split_once("}}") {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

/// 按顺序验证一轮场景，失败后将剩余步骤标为未执行。
pub async fn verify(
    executor: &HttpExecutor,
    steps: Vec<Step>,
    mut variables: Variables,
) -> Vec<ScenarioStepResult> {
    let mut results = Vec::with_capacity(steps.len());
    let mut failed = false;
    for step in steps {
        let mut result = ScenarioStepResult {
            missing_variable: None,
            method: step.request.method.clone(),
            url: step.request.url.clone(),
            request: None,
            response: None,
            references: step_references(&step.request),
            rules: step.extract.clone(),
            name: step.name,
            status: None,
            elapsed_ms: None,
            error: None,
            extracted: BTreeMap::new(),
        };
        if !failed {
            let started = Instant::now();
            let outcome = match executor.prepare(&step.request, &variables) {
                Ok(request) => {
                    if let Some(prepared) =
                        request.try_clone().and_then(|builder| builder.build().ok())
                    {
                        result.url = prepared.url().to_string();
                        let headers = prepared
                            .headers()
                            .iter()
                            .map(|(key, value)| Field {
                                name: key.to_string(),
                                value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
                            })
                            .collect();
                        let body = prepared
                            .body()
                            .and_then(reqwest::Body::as_bytes)
                            .unwrap_or_default();
                        result.request =
                            Some(step_message(headers, &String::from_utf8_lossy(body), false));
                    }
                    HttpExecutor::verify_step(request, !step.extract.is_empty()).await
                }
                Err(error) => Err(error),
            };
            result.elapsed_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
            result.status = outcome.as_ref().ok().map(|response| response.status);
            match step_variables(&outcome, &step.extract) {
                Ok(extracted) => {
                    result.extracted = extracted
                        .iter()
                        .map(|(name, value)| (name.clone(), extraction_preview(value)))
                        .collect();
                    variables.extend(extracted);
                }
                Err(error) => {
                    result.error = Some(error);
                    failed = true;
                }
            }
            if let Err(RequestFailure::Missing(detail)) = &outcome {
                result.missing_variable = Some(detail.clone());
            }
            if let Ok(response) = outcome {
                let mut message =
                    step_message(response.headers, &response.body, response.truncated);
                message.file = response.file;
                result.response = Some(message);
            }
        }
        results.push(result);
    }
    results
}

/// 共用 HTTP 成功判定与 JSON Pointer 提取规则。
fn step_variables(
    outcome: &Result<ResponsePreview, RequestFailure>,
    rules: &[Extraction],
) -> Result<Variables, &'static str> {
    let response = outcome.as_ref().map_err(|error| error.label())?;
    if !(200..300).contains(&response.status) {
        return Err("httpStatus");
    }
    if rules.is_empty() {
        return Ok(Variables::new());
    }
    if response.truncated {
        return Err("extractionFailed");
    }
    extract(&response.body, rules).ok_or("extractionFailed")
}

/// 限制界面上的变量预览，后续请求仍使用完整变量值。
fn extraction_preview(value: &serde_json::Value) -> String {
    let serialized = value.to_string();
    let mut chars = serialized.chars();
    let mut preview: String = chars.by_ref().take(256).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

fn extract(body: &str, rules: &[Extraction]) -> Option<Variables> {
    let body: serde_json::Value = serde_json::from_str(body).ok()?;
    rules
        .iter()
        .map(|rule| Some((rule.name.clone(), body.pointer(&rule.pointer)?.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 跨步骤等待时用户仍活跃，失败与停止中的迭代互不重复。
    #[tokio::test]
    async fn counts_overlapping_iterations() {
        let step = Step {
            name: "test".into(),
            request: serde_json::from_value(
                json!({"method":"GET","url":"http://localhost","timeoutMs":1000}),
            )
            .unwrap(),
            extract: Vec::new(),
        };
        let options = RunOptions {
            concurrency: 2,
            duration_secs: 1,
            rps_limit: 10,
        };
        let steps = vec![step.clone(), step];
        let run = Arc::new(Run::new("test".into(), &steps, true, options.clone()));
        run.dispatch(0);
        run.dispatch(0);
        run.record(0, Some(200), 1.0, None, true);
        run.record(0, Some(200), 2.0, None, true);
        run.dispatch(1);
        run.record(1, Some(400), 3.0, Some("httpStatus"), true);
        assert_eq!(run.snapshot().active_users, 1);
        run.cancel.cancel();
        assert_eq!(
            execute(
                run.clone(),
                HttpExecutor::new().unwrap(),
                steps,
                Variables::new(),
                options
            )
            .await,
            "cancelled"
        );
        let metrics = run.snapshot();
        assert_eq!(
            (
                metrics.active_users,
                metrics.peak_users,
                metrics.peak_requests
            ),
            (0, 2, 2)
        );
        assert_eq!(
            (
                metrics.iterations,
                metrics.successful_iterations,
                metrics.interrupted_iterations
            ),
            (1, 0, 1)
        );
        assert_eq!(metrics.steps[0].p95_ms, 2.0);
        assert_eq!(metrics.average_ms, 2.0);
    }

    #[test]
    fn extracts_nested_json_and_reports_missing_fields() {
        let rule = Extraction {
            name: "item".into(),
            pointer: "/data/id".into(),
        };
        let first = extract(r#"{"data":{"id":1}}"#, std::slice::from_ref(&rule)).unwrap();
        let second = extract(r#"{"data":{"id":2}}"#, std::slice::from_ref(&rule)).unwrap();

        assert_eq!(first["item"], json!(1));
        assert_eq!(second["item"], json!(2));
        assert!(extract(r#"{"data":{}}"#, &[rule]).is_none());
    }
}
