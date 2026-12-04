//! worker 进程池：固定数量进程 + 请求级 `try_lock` 调度。
//!
//! 为什么用 `try_lock` 轮询而不是等待队列：worker 单请求是 CPU/GPU 密集的
//! 短任务（~10ms 量级），排队延迟远小于一次任务；轮询保证任一空闲 worker
//! 立即被占用，不会因为队头长任务阻塞其它线程。如果全部忙超过
//! `request_timeout`，返回 `E_WORKER_POOL_BUSY` 而不是无限等待。

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{
    error::{E_WORKER_POOL_BUSY, E_WORKER_STARTUP},
    FaceOptions, FaceResults, ModelInfo, PoseOptions, PoseResults, PreparedImage, WorkerConfig,
    WorkerError, WorkerProcess, WorkerResult,
};

/// 池中单个 worker 的可观测状态。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerSlotInfo {
    pub slot: usize,
    pub alive: bool,
    pub mediapipe_version: Option<String>,
    pub cold_start_ms: Option<f64>,
    pub stderr_tail: String,
}

/// 池状态快照（供 `perception_status` 命令/日志使用）。
#[derive(Debug, Clone, PartialEq)]
pub struct PoolRuntimeInfo {
    pub workers: usize,
    pub face_model: Option<ModelInfo>,
    pub pose_model: Option<ModelInfo>,
    pub slots: Vec<WorkerSlotInfo>,
}

/// MediaPipe worker 进程池。
pub struct PerceptionWorkerPool {
    config: WorkerConfig,
    workers: Vec<Mutex<WorkerProcess>>,
}

impl PerceptionWorkerPool {
    /// 启动全部 worker；任一失败则清理已启动进程并返回错误（不降级）。
    pub fn new(config: WorkerConfig) -> WorkerResult<Self> {
        let count = config.workers.max(1);
        let mut workers = Vec::with_capacity(count);
        for slot in 0..count {
            match WorkerProcess::spawn(&config, slot) {
                Ok(process) => workers.push(Mutex::new(process)),
                Err(error) => {
                    for worker in workers.drain(..) {
                        if let Ok(mut guard) = worker.lock() {
                            guard.shutdown();
                        }
                    }
                    return Err(WorkerError::fatal(
                        E_WORKER_STARTUP,
                        format!("池启动失败（worker {slot}）：{error}"),
                    ));
                }
            }
        }
        Ok(Self { config, workers })
    }

    /// 取一个空闲且存活的 worker；死进程就地重建。
    fn acquire(&self) -> WorkerResult<MutexGuard<'_, WorkerProcess>> {
        let deadline = Instant::now() + self.config.request_timeout;
        loop {
            for slot in 0..self.workers.len() {
                let Ok(mut guard) = self.workers[slot].try_lock() else {
                    continue;
                };
                if guard.is_alive() {
                    return Ok(guard);
                }
                // 上次致命错误后进程已退出：重建，失败则整体报错。
                *guard = WorkerProcess::spawn(&self.config, slot)?;
                return Ok(guard);
            }
            if Instant::now() >= deadline {
                return Err(WorkerError::new(
                    E_WORKER_POOL_BUSY,
                    format!(
                        "所有 {} 个 perception worker 在 {:?} 内均忙碌",
                        self.workers.len(),
                        self.config.request_timeout
                    ),
                ));
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn face_landmarks(
        &self,
        image: &PreparedImage,
        options: FaceOptions,
    ) -> WorkerResult<FaceResults> {
        let mut worker = self.acquire()?;
        worker.face_landmarks(image, options)
    }

    pub fn pose_landmarks(
        &self,
        image: &PreparedImage,
        options: PoseOptions,
    ) -> WorkerResult<PoseResults> {
        let mut worker = self.acquire()?;
        worker.pose_landmarks(image, options)
    }

    pub fn self_test(&self) -> WorkerResult<Value> {
        let mut worker = self.acquire()?;
        worker.self_test()
    }

    pub fn worker_count(&self) -> usize {
        self.workers.len()
    }

    pub fn config(&self) -> &WorkerConfig {
        &self.config
    }

    /// 非阻塞快照：正在执行请求的 worker 只记录 `alive=true` 之外的空值，
    /// 不会因为状态查询而阻塞业务线程。
    pub fn runtime_info(&self) -> PoolRuntimeInfo {
        let mut slots = Vec::with_capacity(self.workers.len());
        let mut face_model = None;
        let mut pose_model = None;
        for (slot, worker) in self.workers.iter().enumerate() {
            match worker.try_lock() {
                Ok(mut guard) => {
                    let models: BTreeMap<String, ModelInfo> = guard.models().clone();
                    if face_model.is_none() {
                        face_model = models.get("face_landmarker").cloned();
                    }
                    if pose_model.is_none() {
                        pose_model = models.get("pose_landmarker_full").cloned();
                    }
                    slots.push(WorkerSlotInfo {
                        slot,
                        alive: guard.is_alive(),
                        mediapipe_version: guard.mediapipe_version().map(str::to_string),
                        cold_start_ms: guard.cold_start_ms(),
                        stderr_tail: guard.stderr_tail(10),
                    });
                }
                Err(_) => slots.push(WorkerSlotInfo {
                    slot,
                    alive: true,
                    mediapipe_version: None,
                    cold_start_ms: None,
                    stderr_tail: String::new(),
                }),
            }
        }
        PoolRuntimeInfo {
            workers: self.workers.len(),
            face_model,
            pose_model,
            slots,
        }
    }

    /// 显式关闭全部 worker（Drop 也会做，但命令层可以在退出前调用）。
    pub fn shutdown(&mut self) {
        for worker in self.workers.drain(..) {
            if let Ok(mut guard) = worker.lock() {
                guard.shutdown();
            }
        }
    }
}

impl Drop for PerceptionWorkerPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}
