//! 重任务调度闸门（阶段 1 基础设施）。
//!
//! 场景：预览渲染（每次拖滑杆触发）与全分辨率修复/分割推理会同时抢 CPU。
//! 阶段 0 实测单脸磨皮引擎 1600px 约 13ms，但 40MP 修复可能是秒级；多个重任务
//! 并行会互相拖慢并放大峰值内存。这里提供一个进程级闸门：**同一时刻只允许一个
//! 重任务执行**，等待中的任务可被取消令牌打断。
//!
//! 不把预览渲染也塞进闸门 —— 轻量渲染保持并发，只有显式标注的重任务使用。

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::error::AppResult;
use crate::image_engine::cancel::CancelToken;

/// 调度统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SchedulerStats {
    /// 正在执行的重任务数（0 或 1）。
    pub active: u32,
    /// 正在排队等待的任务数。
    pub waiters: u32,
    /// 累计成功进入执行的任务数。
    pub acquisitions: u64,
}

/// 互斥的重任务闸门。
pub struct HeavyTaskGate {
    lock: Mutex<()>,
    active: AtomicU32,
    waiters: AtomicU32,
    acquisitions: AtomicU64,
}

impl Default for HeavyTaskGate {
    fn default() -> Self {
        Self::new()
    }
}

impl HeavyTaskGate {
    pub fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            active: AtomicU32::new(0),
            waiters: AtomicU32::new(0),
            acquisitions: AtomicU64::new(0),
        }
    }

    /// 在闸门内执行任务。
    ///
    /// - 排队前与真正开始前各检查一次取消：用户取消后不会在长时间等待后又启动；
    /// - 任务 panic 时会释放闸门（guard 析构）。
    pub fn run<T>(
        &self,
        cancel: &CancelToken,
        task: impl FnOnce() -> AppResult<T>,
    ) -> AppResult<T> {
        cancel.check()?;
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        // 排队期间可能已被取消。
        cancel.check()?;
        self.active.fetch_add(1, Ordering::SeqCst);
        self.acquisitions.fetch_add(1, Ordering::SeqCst);
        let result = task();
        self.active.fetch_sub(1, Ordering::SeqCst);
        drop(guard);
        result
    }

    pub fn stats(&self) -> SchedulerStats {
        SchedulerStats {
            active: self.active.load(Ordering::SeqCst),
            waiters: self.waiters.load(Ordering::SeqCst),
            acquisitions: self.acquisitions.load(Ordering::SeqCst),
        }
    }
}

static GLOBAL_GATE: OnceLock<HeavyTaskGate> = OnceLock::new();

/// 进程级共享闸门（命令层重任务默认用它）。
pub fn global() -> &'static HeavyTaskGate {
    GLOBAL_GATE.get_or_init(HeavyTaskGate::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;

    #[test]
    fn heavy_tasks_are_serialized() {
        let gate = Arc::new(HeavyTaskGate::new());
        let concurrent = Arc::new(AtomicU32::new(0));
        let max_concurrent = Arc::new(AtomicU32::new(0));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let gate = gate.clone();
            let concurrent = concurrent.clone();
            let max_concurrent = max_concurrent.clone();
            handles.push(std::thread::spawn(move || {
                let cancel = CancelToken::default();
                gate.run(&cancel, || {
                    let now = concurrent.fetch_add(1, Ordering::SeqCst) + 1;
                    max_concurrent.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    concurrent.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap();
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(
            max_concurrent.load(Ordering::SeqCst),
            1,
            "重任务必须串行执行"
        );
        assert_eq!(gate.stats().acquisitions, 4);
        assert_eq!(gate.stats().active, 0);
        assert_eq!(gate.stats().waiters, 0);
    }

    #[test]
    fn cancelled_task_never_starts() {
        let gate = HeavyTaskGate::new();
        let cancel = CancelToken::new(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            true,
        )));
        let ran = AtomicU32::new(0);
        let result: AppResult<()> = gate.run(&cancel, || {
            ran.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        assert_eq!(gate.stats().acquisitions, 0);
    }

    #[test]
    fn global_gate_is_shared() {
        let first = global() as *const HeavyTaskGate;
        let second = global() as *const HeavyTaskGate;
        assert_eq!(first, second);
    }
}
