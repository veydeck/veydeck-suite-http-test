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
        "endpoint":{"kind":"unix","socketPath":socket,"baseUrl":"http://local"},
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

/// 目标确实返回 502 时保留报文，等待响应超时则只提供脱敏的执行诊断。
#[tokio::test]
async fn send_distinguishes_http_status_from_transport_failure() {
    let fixture = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/gateway",
            get(|| async { (StatusCode::BAD_GATEWAY, "upstream") }),
        )
        .route(
            "/slow",
            get(|| async { std::future::pending::<()>().await }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let draft = |path: &str, timeout: u64| json!({"request":{"method":"GET","url":format!("{base}/{path}"),"timeoutMs":timeout}});
    let response = fixture
        .call("POST", "/api/send", draft("gateway", 2000), 200)
        .await;
    assert_eq!(response["kind"], "response");
    assert_eq!(response["status"], 502);
    assert_eq!(response["body"], "upstream");
    assert_eq!(response["bodyBytes"], 8);
    let failure = fixture
        .call("POST", "/api/send", draft("slow", 150), 200)
        .await;
    assert_eq!(failure, json!({"kind":"failure","error":"timeout"}));
    let history = fixture
        .call("GET", "/api/request-records", Value::Null, 200)
        .await;
    assert_eq!(history[0]["error"], "timeout");
    assert!(history[0]["status"].is_null());
    assert_eq!(history[1]["status"], 502);
    assert!(history[1]["error"].is_null());
    let invalid = fixture
        .call("POST", "/api/send", draft("{{missing}}", 1000), 400)
        .await;
    assert_eq!(invalid["error"], "missingVariable");
    assert_eq!(invalid["missingVariable"]["field"], "path");
    server.abort();
}

/// 启用前不留正文，启用后保存错误响应，列表仍只返回不含敏感字段的摘要。
#[tokio::test]
async fn history_keeps_opt_in_responses_out_of_the_summary_list() {
    let fixture = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/data?key=private", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/data",
        get(|| async {
            (
                StatusCode::BAD_GATEWAY,
                [
                    ("content-type", "application/problem+json"),
                    ("set-cookie", "session=secret"),
                    ("authorization", "private"),
                    ("x-api-key", "private"),
                ],
                r#"{"data":"history-body"}"#,
            )
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let env = fixture
        .call(
            "POST",
            "/api/environments",
            json!({"name":"环境","variables":{}}),
            200,
        )
        .await;
    let mut body = json!({"name":"模板","request":{"method":"GET","url":url,"timeoutMs":2000}});
    let settings = fixture
        .call("GET", "/api/history/settings", Value::Null, 200)
        .await;
    assert_eq!(
        settings,
        json!({"enabled":false,"maxBodyKib":1024,"maxRecords":500,"retentionDays":7})
    );
    fixture.call("POST", "/api/send", body.clone(), 200).await;
    let mut enabled = settings;
    enabled["enabled"] = json!(true);
    fixture
        .call("PUT", "/api/history/settings", enabled.clone(), 200)
        .await;
    fixture.call("POST", "/api/send", body.clone(), 200).await;
    body["environmentId"] = env["id"].clone();
    body["name"] = json!("模板改名");
    fixture.call("POST", "/api/send", body, 200).await;
    let page = fixture.call("GET", "/api/history", Value::Null, 200).await;
    let rows = page["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(!page.to_string().contains("history-body"));
    assert!(!page.to_string().contains("private"));
    let path = |i: usize| format!("/api/request-records/{}", rows[i]["id"].as_str().unwrap());
    let first = fixture.call("GET", &path(2), Value::Null, 200).await;
    assert_eq!(first["bodyState"], "disabled");
    assert!(first["payload"].is_null());
    let detail = fixture.call("GET", &path(1), Value::Null, 200).await;
    assert_eq!(detail["id"], rows[1]["id"]);
    assert_eq!(detail["name"], "模板");
    assert_eq!(detail["status"], 502);
    assert_eq!(detail["environmentName"], DEFAULT_ENVIRONMENT_NAME);
    assert_eq!(detail["payload"]["body"], r#"{"data":"history-body"}"#);
    assert!(!detail.to_string().contains("secret"));
    assert!(!detail.to_string().contains("private"));
    assert_eq!(rows[0]["name"], "模板改名");
    assert_eq!(rows[0]["environmentName"], "环境");
    enabled["maxRecords"] = json!(1);
    fixture
        .call("PUT", "/api/history/settings", enabled.clone(), 200)
        .await;
    assert_eq!(
        fixture.call("GET", &path(1), Value::Null, 200).await["bodyState"],
        "expired"
    );
    enabled["maxBodyKib"] = json!(1025);
    fixture
        .call("PUT", "/api/history/settings", enabled, 400)
        .await;
    fixture.call("DELETE", &path(0), Value::Null, 204).await;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM response_payloads")
        .fetch_one(&fixture.state.0.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
    server.abort();
}

/// 正文上限以字节计且不拆开多字节字符，二进制与附件在失败状态下也不得误存。
#[tokio::test]
async fn history_limits_bytes_and_expires_without_losing_summaries() {
    let fixture = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/text", get(|| async { "中".repeat(500) }))
        .route("/file", get(|| async { vec![0, 1, 2] }))
        .route(
            "/bad",
            get(|| async {
                (
                    StatusCode::NOT_FOUND,
                    [("content-type", "text/plain")],
                    vec![0xff, 1],
                )
            }),
        )
        .route(
            "/attachment",
            get(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    [("content-disposition", "attachment")],
                    "hidden",
                )
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let settings = json!({"enabled":true,"maxBodyKib":1,"maxRecords":10,"retentionDays":1});
    fixture
        .call("PUT", "/api/history/settings", settings.clone(), 200)
        .await;
    for (route, state) in [
        ("text", "stored"),
        ("file", "file"),
        ("bad", "binary"),
        ("attachment", "binary"),
    ] {
        fixture.call("POST","/api/send",json!({"request":{"method":"GET","url":format!("{base}/{route}"),"timeoutMs":2000}}),200).await;
        let entries = fixture
            .call("GET", "/api/request-records", Value::Null, 200)
            .await;
        let path = format!(
            "/api/request-records/{}",
            entries[0]["id"].as_str().unwrap()
        );
        let detail = fixture.call("GET", &path, Value::Null, 200).await;
        assert_eq!(detail["bodyState"], state);
        if route == "text" {
            assert_eq!(detail["payload"]["body"], "中".repeat(341));
            assert_eq!(detail["payload"]["truncated"], true);
            assert_eq!(detail["responseBytes"], 1500);
        } else {
            assert!(detail["payload"].is_null());
        }
    }
    sqlx::query("UPDATE response_payloads SET launched_at_ms=1")
        .execute(&fixture.state.0.db)
        .await
        .unwrap();
    let pool = store::open(&fixture.path).await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM response_payloads")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    assert_eq!(store::list_request_records(&pool).await.unwrap().len(), 4);
    assert_eq!(
        fixture
            .call("GET", "/api/history/settings", Value::Null, 200)
            .await,
        settings
    );
    pool.close().await;
    server.abort();
}

/// 使用旧版实际表结构升级，确认历史摘要不丢失，未保存的报文保持为空。
#[tokio::test]
async fn history_migration_preserves_old_summaries() {
    let path = std::env::temp_dir().join(format!("http-history-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&path).unwrap();
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(path.join("http-test.db"))
        .create_if_missing(true);
    let db = SqlitePool::connect_with(options).await.unwrap();
    sqlx::raw_sql("CREATE TABLE request_records (
        id TEXT PRIMARY KEY, method TEXT NOT NULL, url TEXT, launched_at_ms INTEGER NOT NULL, elapsed_ms REAL NOT NULL, status INTEGER, error TEXT
    );
    INSERT INTO request_records VALUES('old','GET','https://test/',10,13.5,201,NULL);").execute(&db).await.unwrap();
    db.close().await;
    let db = store::open(&path).await.unwrap();
    let detail =
        serde_json::to_value(response_history::detail(&db, "old").await.unwrap().unwrap()).unwrap();
    assert_eq!(detail["status"], 201);
    assert_eq!(detail["bodyState"], "legacy");
    assert!(detail["payload"].is_null());
    db.close().await;
    std::fs::remove_dir_all(path).unwrap();
}
