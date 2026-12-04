//! S1.2 perception worker 的命令边界（S1.3 起为薄委托层）。
//!
//! 启动是**异步**的：应用 setup 里只登记状态并起后台线程，worker 冷启动
//! （PyInstaller 解包 + MediaPipe 模型加载 + warmup，约 1–3s）不阻塞窗口。
//! 前端通过 `perception_capability` 轮询状态；`perception_self_test` 在
//! 真正需要诊断时同步等一次往返。
//!
//! 状态机本体在 `ai_engine::perception_worker::PerceptionRuntime`，与
//! MediaPipe Provider 共享同一份 `Arc<PerceptionRuntime>`；这里只保留 Tauri
//! 命令序列化边界。**不做任何「找不到 worker 就换旧引擎」的静默回退。**

use std::sync::Arc;

use serde_json::Value;

use crate::ai_engine::perception_worker::{
    spawn_background_startup as runtime_spawn, PerceptionCapability, PerceptionRuntime, WorkerError,
};

/// worker 能力/状态（前端轮询，不阻塞）。
#[tauri::command]
pub fn perception_capability(
    state: tauri::State<'_, Arc<PerceptionRuntime>>,
) -> PerceptionCapability {
    state.snapshot()
}

/// 能力自检：真实经 IPC 问一次 worker，返回其 `self_test` 原始 JSON。
#[tauri::command]
pub async fn perception_self_test(
    state: tauri::State<'_, Arc<PerceptionRuntime>>,
) -> Result<Value, String> {
    let pool = state
        .pool()
        .map_err(|error: WorkerError| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        pool.self_test()
            .map_err(|error: WorkerError| error.to_string())
    })
    .await
    .map_err(|error| format!("self_test 任务失败：{error}"))?
}

/// 后台发现并启动 worker 池（由 `lib.rs::setup` 调用）。
pub fn spawn_background_startup(
    state: Arc<PerceptionRuntime>,
    resource_dir: std::path::PathBuf,
    audit_network: bool,
) {
    runtime_spawn(state, resource_dir, audit_network);
}
