//! Perception worker 运行时句柄（S1.3 起供 Provider 与命令层共享）。
//!
//! 把「worker 池启动状态」从 Tauri 命令层抽到运行时层，使
//! `face_intelligence` 的 MediaPipe Provider 可以直接取用同一个池，
//! 而不依赖 `commands` 模块。状态机只有三条路径：
//! `Starting` → `Ready(pool)` / `Failed(err)`。失败**绝不静默降级**。

use std::sync::{Arc, Mutex};

use serde::Serialize;

use super::{
    ModelInfo, PerceptionWorkerPool, PoolRuntimeInfo, WorkerConfig, WorkerError, PROTOCOL_VERSION,
};

/// 单个 worker slot 的对外状态（camelCase，直接给前端）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerSlotStatus {
    pub slot: usize,
    pub alive: bool,
    pub mediapipe_version: Option<String>,
    pub cold_start_ms: Option<f64>,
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

/// worker 池的共享运行时句柄。Tauri 托管一份（`Arc<PerceptionRuntime>`），
/// MediaPipe Provider 持有同一份以复用池。
pub struct PerceptionRuntime {
    inner: Mutex<StateInner>,
}

impl Default for PerceptionRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl PerceptionRuntime {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(StateInner::Starting),
        }
    }

    /// 后台线程启动成功后安装池。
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

    /// 取可用池；`Starting`/`Failed` 都返回错误（显式失败，不回退）。
    pub fn pool(&self) -> Result<Arc<PerceptionWorkerPool>, WorkerError> {
        match &*self
            .inner
            .lock()
            .map_err(|_| WorkerError::fatal("E_WORKER_STARTUP", "perception worker 状态锁被污染"))?
        {
            StateInner::Starting => Err(WorkerError::new(
                "E_WORKER_STARTUP",
                "perception worker 正在启动",
            )),
            StateInner::Ready(pool) => Ok(Arc::clone(pool)),
            StateInner::Failed(message) => {
                Err(WorkerError::fatal("E_WORKER_STARTUP", message.clone()))
            }
        }
    }

    /// 当前是否已就绪。
    pub fn ready(&self) -> bool {
        matches!(
            self.inner
                .lock()
                .map(|g| matches!(&*g, StateInner::Ready(_))),
            Ok(true)
        )
    }

    /// 供命令层生成前端状态快照。
    pub fn snapshot(&self) -> PerceptionCapability {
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
    runtime: Arc<PerceptionRuntime>,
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
                runtime.fail(message);
                return;
            };
            let config = config.with_audit_network(audit_network);
            match PerceptionWorkerPool::new(config) {
                Ok(pool) => {
                    eprintln!(
                        "[lumi-perception] worker 池就绪：{} 个进程",
                        pool.worker_count()
                    );
                    runtime.install(Arc::new(pool));
                }
                Err(error) => {
                    let message = format!("perception worker 启动失败：{error}");
                    eprintln!("[lumi-perception] {message}");
                    runtime.fail(message);
                }
            }
        })
        .ok();
}
