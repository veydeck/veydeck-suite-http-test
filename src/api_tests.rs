//! 用独立 SQLite 数据库与回环服务覆盖套件 API 及停机恢复。

use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::Value;
use tower::ServiceExt;

/// 测试间隔离数据目录，避免触碰用户的请求和运行记录。
struct Fixture {
    path: std::path::PathBuf,
    state: State,
}

impl Fixture {
    /// 使用真实迁移和 HTTP 执行器，不访问外部网络。
    async fn new() -> Self {
        let path = std::env::temp_dir().join(format!("http-test-{}", Uuid::new_v4()));
        let state = State::new(
            store::open(&path).await.unwrap(),
            HttpExecutor::new().unwrap(),
            Limits {
                concurrency: 4,
                duration_secs: 30,
                rps_limit: 20,
            },
            CancellationToken::new(),
            None,
        );
        Self { path, state }
    }

    /// 从路由层核对 HTTP 状态和序列化结果。
    async fn call(&self, method: &str, path: &str, body: Value, status: u16) -> Value {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = routes()
            .with_state(self.state.clone())
            .oneshot(request)
            .await
            .unwrap();
        let code = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert_eq!(code.as_u16(), status, "{bytes:?}");
        if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        }
    }

    /// 保存可供场景和压测引用的请求模板。
    async fn request(&self, url: &str) -> String {
        self.call(
            "POST",
            "/api/requests",
            json!({"name":"回环","request":{"method":"GET","url":url,"timeoutMs":1000}}),
            200,
        )
        .await["id"]
            .as_str()
            .unwrap()
            .into()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.state.0.shutdown.cancel();
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// 第二步必须同时拿到本轮提取值及优先级更高的临时变量。
#[tokio::test]
async fn scenario_forwards_extracted_and_temporary_values() {
    let fixture = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/first", get(|| async { Json(json!({"data":{"n":42}})) }))
        .route(
            "/next/42/override",
            get(|| async { StatusCode::NO_CONTENT }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let env = fixture
        .call(
            "POST",
            "/api/environments",
            json!({"name":"环境","variables":{"mode":"default"}}),
            200,
        )
        .await;
    let first = fixture.request(&format!("{base}/first")).await;
    let next = fixture
        .request(&format!("{base}/next/{{{{id}}}}/{{{{mode}}}}"))
        .await;
    let draft: VerifyScenario = serde_json::from_value(
        json!({"environmentId":env["id"],"variables":{"mode":"override"},"steps":[
            {"requestId":first,"extract":[{"name":"id","pointer":"/data/n"}]},{"requestId":next}
        ]}),
    )
    .unwrap();
    let state = &fixture.state;
    let variables = execution_variables(state, draft.environment_id.as_deref(), draft.variables)
        .await
        .ok()
        .unwrap();
    let steps = resolve_scenario_steps(state, draft.steps)
        .await
        .ok()
        .unwrap();
    let results = runner::verify(&state.0.executor, steps, variables).await;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].extracted["id"], "42");
    assert_eq!(results[1].status, Some(204));
    server.abort();
}

/// 一个实例只允许一个压测，停止后应释放占用并保留终态。
#[tokio::test]
async fn active_run_is_exclusive_and_stoppable() {
    let fixture = Fixture::new().await;
    let request = fixture.request("http://127.0.0.1:1/").await;
    let body = json!({"source":{"type":"request","requestId":request},"options":{"concurrency":1,"durationSecs":10,"rpsLimit":1}});
    let run = fixture.call("POST", "/api/runs", body.clone(), 202).await;
    let path = format!("/api/runs/{}", run["id"].as_str().unwrap());
    assert_eq!(
        fixture.call("POST", "/api/runs", body, 409).await["error"],
        "runActive"
    );
    fixture
        .call("POST", &format!("{path}/stop"), Value::Null, 202)
        .await;
    fixture.state.wait_for_idle(Duration::from_secs(2)).await;
    assert_eq!(
        fixture.call("GET", &path, Value::Null, 200).await["status"],
        "cancelled"
    );
    fixture
        .call("POST", &format!("{path}/stop"), Value::Null, 204)
        .await;
}

/// 重启将未结束的任务转为中断，无可用 Agent 时不能误标日志为已投递。
#[tokio::test]
async fn recovery_preserves_pending_audits_across_restarts() {
    let fixture = Fixture::new().await;
    let db = &fixture.state.0.db;
    for status in ["running", "stopping"] {
        sqlx::query("INSERT INTO runs(id,name,status,launched_at_ms) VALUES (?, 'test', ?, 1)")
            .bind(Uuid::now_v7().to_string())
            .bind(status)
            .execute(db)
            .await
            .unwrap();
    }
    for _ in 0..2 {
        store::open(&fixture.path).await.unwrap().close().await;
        fixture.state.replay_terminal_audits().await;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM terminal_audits JOIN runs ON run_id = id WHERE delivered = 0 AND status = 'interrupted'").fetch_one(db).await.unwrap();
        assert_eq!(count, 2);
    }
}

/// 用独立的 Unix socket 模拟 Agent 拒收后恢复，验证补交时使用同一事件 ID。
#[cfg(unix)]
#[tokio::test]
async fn replay_reuses_event_id_and_marks_delivery_only_after_success() {
    let mut fixture = Fixture::new().await;
    let dir = &fixture.path;
    let socket = dir.join("agent.sock");
    let descriptor = dir.join("runtime.json");
    std::fs::write(dir.join("test-token"), "fixture").unwrap();
    std::fs::write(&descriptor, json!({
        "schemaVersion":1,"platformVersion":"0.1.0-alpha.5","suiteId":"veydeck.http-test","instanceId":"test",
        "endpoint":{"kind":"unix","socketPath":socket,"baseUrl":"http://localhost"},
        "credential":{"tokenPath":dir.join("test-token")},"capabilities":["operation-logs.write"]
    }).to_string()).unwrap();
    let client = RuntimeClient::from_path(&descriptor, "operation-logs.write")
        .await
        .unwrap();
    Arc::get_mut(&mut fixture.state.0).unwrap().audit = Some(client);
    let state = &fixture.state;
    let id = Uuid::now_v7().to_string();
    sqlx::query(
        "INSERT INTO runs(id,name,status,launched_at_ms) VALUES (?, 'test', 'completed', 1)",
    )
    .bind(&id)
    .execute(&state.0.db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO terminal_audits(run_id) VALUES (?)")
        .bind(&id)
        .execute(&state.0.db)
        .await
        .unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let received = events.clone();
    let app = Router::new().route(
        "/api/v1/agent/suite-runtime/operation-events",
        post(move |Json(event): Json<Value>| {
            let received = received.clone();
            async move {
                let mut received = received.lock().await;
                received.push(event["eventId"].clone());
                if received.len() == 1 {
                    StatusCode::BAD_REQUEST
                } else {
                    StatusCode::NO_CONTENT
                }
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for expected in [0, 1, 1] {
        state.replay_terminal_audits().await;
        let delivered: i64 = sqlx::query_scalar("SELECT delivered FROM terminal_audits")
            .fetch_one(&state.0.db)
            .await
            .unwrap();
        assert_eq!(delivered, expected);
    }
    assert_eq!(*events.lock().await, vec![json!(id), json!(id)]);
    server.abort();
}
