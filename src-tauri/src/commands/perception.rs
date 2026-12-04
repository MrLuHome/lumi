//! S1.2 perception worker 的命令边界。
//!
//! 启动是**异步**的：应用 setup 里只登记状态并起后台线程，worker 冷启动
//! （PyInstaller 解包 + MediaPipe 模型加载 + warmup，约 1–3s）不阻塞窗口。
//! 前端通过 `perception_capability` 轮询 `state`；`perception_self_test` 在
//! 真正需要诊断时同步等一次往返。
//!
//! 这里不做任何「找不到 worker 就换 tract/旧引擎」的静默回退：状态为
//! `failed` 时把错误原样返回，S1.3/S1.4 的正式调用链据此显式失败。

use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::Value;

use crate::ai_engine::perception_worker::{
    ModelInfo, PerceptionWorkerPool, PoolRuntimeInfo, WorkerConfig, WorkerError, PROTOCOL_VERSION,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerSlotStatus {
    slot: usize,
    alive: bool,
    mediapipe_version: Option<String>,
    cold_start_ms: Option<f64>,
}

/// `perception_capability` 的返回形状（camelCase，直接给前端）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionCapability {
    /// `starting` | `ready` | `failed`
    pub state: String,
    pub protocol: u32,
    pub workers: usize,
    pub mediapipe_version: Option<String>,
    pub cold_start_ms: Option<f64>,
    pub face_model: Option<ModelInfo>,
    pub pose_model: Option<ModelInfo>,
    pub slots: Vec<WorkerSlotStatus>,
    pub error: Option<String>,
}

enum StateInner {
    Starting,
    Ready(Arc<PerceptionWorkerPool>),
    Failed(String),
}

/// 由 Tauri 托管的 worker 池状态。
pub struct PerceptionWorkerState {
    inner: Mutex<StateInner>,
}

impl Default for PerceptionWorkerState {
    fn default() -> Self {
        Self::new()
    }
}

impl PerceptionWorkerState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(StateInner::Starting),
        }
    }

    /// 后台线程启动成功后安装池；同时唤醒所有等待中的 self_test。
    pub fn install(&self, pool: Arc<PerceptionWorkerPool>) {
        if let Ok(mut inner) = self.inner.lock() {
            *inner = StateInner::Ready(pool);
        }
    }

    /// 后台线程启动失败：记录错误，不做任何静默降级。
    pub fn fail(&self, message: String) {
        if let Ok(mut inner) = self.inner.lock() {
            *inner = StateInner::Failed(message);
        }
    }

    fn pool(&self) -> Result<Arc<PerceptionWorkerPool>, String> {
        match &*self
            .inner
            .lock()
            .map_err(|_| "perception worker 状态锁被污染".to_string())?
        {
            StateInner::Starting => Err("perception worker 正在启动".to_string()),
            StateInner::Ready(pool) => Ok(Arc::clone(pool)),
            StateInner::Failed(message) => Err(message.clone()),
        }
    }

    fn snapshot(&self) -> PerceptionCapability {
        let guard = match self.inner.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return PerceptionCapability {
                    state: "failed".to_string(),
                    protocol: PROTOCOL_VERSION,
                    workers: 0,
                    mediapipe_version: None,
                    cold_start_ms: None,
                    face_model: None,
                    pose_model: None,
                    slots: Vec::new(),
                    error: Some("perception worker 状态锁被污染".to_string()),
                }
            }
        };
        match &*guard {
            StateInner::Starting => PerceptionCapability {
                state: "starting".to_string(),
                protocol: PROTOCOL_VERSION,
                workers: 0,
                mediapipe_version: None,
                cold_start_ms: None,
                face_model: None,
                pose_model: None,
                slots: Vec::new(),
                error: None,
            },
            StateInner::Failed(message) => PerceptionCapability {
                state: "failed".to_string(),
                protocol: PROTOCOL_VERSION,
                workers: 0,
                mediapipe_version: None,
                cold_start_ms: None,
                face_model: None,
                pose_model: None,
                slots: Vec::new(),
                error: Some(message.clone()),
            },
            StateInner::Ready(pool) => {
                let info: PoolRuntimeInfo = pool.runtime_info();
                PerceptionCapability {
                    state: "ready".to_string(),
                    protocol: PROTOCOL_VERSION,
                    workers: info.workers,
                    mediapipe_version: info
                        .slots
                        .iter()
                        .find_map(|slot| slot.mediapipe_version.clone()),
                    cold_start_ms: info.slots.iter().find_map(|slot| slot.cold_start_ms),
                    face_model: info.face_model,
                    pose_model: info.pose_model,
                    slots: info
                        .slots
                        .into_iter()
                        .map(|slot| WorkerSlotStatus {
                            slot: slot.slot,
                            alive: slot.alive,
                            mediapipe_version: slot.mediapipe_version,
                            cold_start_ms: slot.cold_start_ms,
                        })
                        .collect(),
                    error: None,
                }
            }
        }
    }
}

/// 资源目录候选：与 `models`/`onnxruntime` 的约定保持一致。
pub fn resource_candidates(resource_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    vec![resource_dir.join("resources"), resource_dir.to_path_buf()]
}

/// 在后台线程里发现并启动 worker 池（由 `lib.rs::setup` 调用）。
pub fn spawn_background_startup(
    state: Arc<PerceptionWorkerState>,
    resource_dir: std::path::PathBuf,
    audit_network: bool,
) {
    std::thread::Builder::new()
        .name("lumi-perception-worker-start".into())
        .spawn(move || {
            let candidates = resource_candidates(&resource_dir);
            let mut errors = Vec::new();
            let mut config = None;
            for base in &candidates {
                match WorkerConfig::discover(base) {
                    Ok(discovered) => {
                        config = Some(discovered);
                        break;
                    }
                    Err(error) => errors.push(error.message),
                }
            }
            let Some(config) = config else {
                let message = format!("未找到打包的 perception worker：{}", errors.join("；"));
                eprintln!("[lumi-perception] {message}");
                state.fail(message);
                return;
            };
            let config = config.with_audit_network(audit_network);
            match PerceptionWorkerPool::new(config) {
                Ok(pool) => {
                    eprintln!(
                        "[lumi-perception] worker 池就绪：{} 个进程",
                        pool.worker_count()
                    );
                    state.install(Arc::new(pool));
                }
                Err(error) => {
                    let message = format!("perception worker 启动失败：{error}");
                    eprintln!("[lumi-perception] {message}");
                    state.fail(message);
                }
            }
        })
        .ok();
}

/// worker 能力/状态（前端轮询，不阻塞）。
#[tauri::command]
pub fn perception_capability(
    state: tauri::State<'_, Arc<PerceptionWorkerState>>,
) -> PerceptionCapability {
    state.snapshot()
}

/// 能力自检：真实经 IPC 问一次 worker，返回其 `self_test` 原始 JSON。
#[tauri::command]
pub async fn perception_self_test(
    state: tauri::State<'_, Arc<PerceptionWorkerState>>,
) -> Result<Value, String> {
    let pool = state.pool()?;
    tauri::async_runtime::spawn_blocking(move || {
        pool.self_test()
            .map_err(|error: WorkerError| error.to_string())
    })
    .await
    .map_err(|error| format!("self_test 任务失败：{error}"))?
}
