//! HTTP 测试套件的 Web 服务入口。

mod api;
mod download;
mod http;
mod models;
mod response_history;
mod runner;
mod store;

use std::{env, path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;
use tower_http::services::ServeDir;
use veydeck_suite_runtime::RuntimeClient;

mod entry;

/// 初始化服务，在容器停用时等待运行任务写入终态。
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let data = PathBuf::from(env::var("VEYDECK_SUITE_DATA_DIR").unwrap_or_else(|_| "data".into()));
    let frontend = env::var("VEYDECK_FRONTEND_DIR").unwrap_or_else(|_| "frontend/dist".into());
    let port = env::var("PORT")
        .unwrap_or_else(|_| "8080".into())
        .parse::<u16>()?;
    let limits = api::Limits {
        concurrency: env_limit("HTTP_TEST_MAX_CONCURRENCY", 32)?,
        duration_secs: env_limit("HTTP_TEST_MAX_DURATION_SECS", 300)?,
        rps_limit: env_limit("HTTP_TEST_MAX_RPS", 100)?,
    };
    let shutdown = CancellationToken::new();
    let audit = match RuntimeClient::from_environment("operation-logs.write").await {
        Ok(client) => Some(client),
        Err(error) => {
            tracing::debug!(%error, "Agent 操作日志未连接");
            None
        }
    };
    let db = store::open(&data).await?;
    tokio::spawn(response_history::cleanup_loop(db.clone(), shutdown.clone()));
    let state = api::State::new(
        db,
        http::HttpExecutor::new()?,
        limits,
        shutdown.clone(),
        audit,
    );
    let recovery = state.clone();
    tokio::spawn(async move { recovery.replay_terminal_audits().await });
    let app = api::routes()
        .fallback_service(ServeDir::new(frontend))
        .with_state(state.clone());
    entry::serve(([0, 0, 0, 0], port).into(), app, async move {
        wait_for_shutdown().await;
        shutdown.cancel();
    })
    .await?;
    state.wait_for_idle(Duration::from_secs(8)).await;
    Ok(())
}

fn env_limit<T: std::str::FromStr>(
    key: &str,
    fallback: T,
) -> Result<T, Box<dyn std::error::Error>> {
    match env::var(key) {
        Ok(value) => value
            .parse()
            .map_err(|_| format!("{key} 必须使用整数").into()),
        Err(env::VarError::NotPresent) => Ok(fallback),
        Err(error) => Err(error.into()),
    }
}

async fn wait_for_shutdown() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        if let Ok(mut terminate) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! { _ = ctrl_c => {}, _ = terminate.recv() => {} }
            return;
        }
    }
    let _ = ctrl_c.await;
}
