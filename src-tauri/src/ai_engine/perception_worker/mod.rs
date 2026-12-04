//! S1.2：MediaPipe perception worker 的 Rust 客户端。
//!
//! 设计要点（与任务书一致）：
//! - **进程外**：MediaPipe 跑在打包好的 Python worker 进程里，Rust 只走
//!   stdin/stdout JSONL 协议；主进程崩溃/内存暴涨不会拖垮编辑会话。
//! - **不传 Base64**：图像由 Rust 解码并校正 EXIF 后，缩放到长边 ≤
//!   [`DEFAULT_MAX_EDGE`]，以 RGBA8 原始字节写入临时文件，JSON 里只放路径。
//! - **并发隔离**：`request_id` 由进程内自增序号生成，池里每个 slot 独立
//!   进程，响应按 `request_id` 匹配，晚到的旧响应被丢弃。
//! - **离线**：worker 只读本地模型文件；不加载远程 URL/graph（`task` 模型
//!   自带计算图）。`audit_network` 让 worker 在 stderr 记录网络访问审计。
//! - **冷启动**：spawn 时 `warmup=true`，ready 返回时已过一遍 256×256 推理；
//!   `cold_start_ms` 由 worker 回显，池对象暴露给状态查询。
//!
//! 坐标约定：worker 返回**发送图**上的归一化坐标（左上原点，0..1）。Rust
//! 侧按 source 尺寸还原像素坐标；因为 `fit_within` 等比缩放且不裁剪，
//! 归一化坐标在原始图与发送图上含义一致。

mod error;
mod pool;
mod process;
mod protocol;
mod runtime;

pub use error::*;
pub use pool::{PerceptionWorkerPool, PoolRuntimeInfo, WorkerSlotInfo};
pub use process::WorkerProcess;
pub use protocol::*;
pub use runtime::{
    spawn_background_startup, PerceptionCapability, PerceptionRuntime, WorkerSlotStatus,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use image::RgbaImage;

use crate::image_engine::buffer::{fit_within, to_rgba8, Image16};

/// 发送给 worker 的图像长边上限。2048 已覆盖 4K 人像的构图分析需求，
/// 同时把单帧传输成本控制在 ~16MB 以内。
pub const DEFAULT_MAX_EDGE: u32 = 2048;
/// 默认 worker 数量。face/pose 单请求 ~10ms 量级，2 个足以覆盖预览并发。
pub const DEFAULT_WORKERS: usize = 2;
/// 默认启动超时（首次加载 CoreML/模型冷启动）。
pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(120);
/// 默认单请求超时。
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// worker 的启动方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerCommand {
    /// 打包后的自包含可执行文件（正式运行路径）。
    Frozen { executable: PathBuf },
    /// 开发路径：直接用 Python 解释器跑 `perception_worker.main`。
    Python {
        python: PathBuf,
        project_root: PathBuf,
    },
}

impl WorkerCommand {
    /// 开发模式默认：仓库根目录的 `upstream/.venv/bin/python`。
    pub fn dev_python(project_root: impl Into<PathBuf>) -> Self {
        let project_root = project_root.into();
        Self::Python {
            python: project_root.join("upstream/.venv/bin/python"),
            project_root,
        }
    }

    pub fn executable_exists(&self) -> bool {
        match self {
            Self::Frozen { executable } => executable.is_file(),
            Self::Python {
                python,
                project_root,
            } => python.is_file() && project_root.join("perception_worker/main.py").is_file(),
        }
    }
}

/// 池与 worker 配置。
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub command: WorkerCommand,
    pub model_dir: PathBuf,
    pub workers: usize,
    pub warmup: bool,
    pub startup_timeout: Duration,
    pub request_timeout: Duration,
    pub log_level: String,
    pub audit_network: bool,
}

impl WorkerConfig {
    pub fn new(command: WorkerCommand, model_dir: impl Into<PathBuf>) -> Self {
        Self {
            command,
            model_dir: model_dir.into(),
            workers: DEFAULT_WORKERS,
            warmup: true,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            log_level: "INFO".to_string(),
            audit_network: false,
        }
    }

    pub fn with_workers(mut self, workers: usize) -> Self {
        self.workers = workers.max(1);
        self
    }

    pub fn with_warmup(mut self, warmup: bool) -> Self {
        self.warmup = warmup;
        self
    }

    pub fn with_audit_network(mut self, audit: bool) -> Self {
        self.audit_network = audit;
        self
    }

    /// 从 Tauri `resource_dir` 发现正式 worker 与模型。找不到可执行文件时
    /// 返回错误而不是静默回退到开发路径——打包漏文件必须在启动时暴露。
    pub fn discover(resource_dir: &Path) -> WorkerResult<Self> {
        let executable = resource_dir
            .join("perception_worker")
            .join("perception_worker");
        let model_dir = resource_dir.join("models/mediapipe");
        if !executable.is_file() {
            return Err(WorkerError::new(
                E_WORKER_STARTUP,
                format!(
                    "找不到 perception worker 可执行文件：{}（请运行 scripts/build_perception_worker.sh 并重新打包）",
                    executable.display()
                ),
            ));
        }
        if !model_dir.is_dir() {
            return Err(WorkerError::new(
                E_WORKER_STARTUP,
                format!("找不到 MediaPipe 模型目录：{}", model_dir.display()),
            ));
        }
        Ok(Self::new(WorkerCommand::Frozen { executable }, model_dir))
    }
}

/// 已准备（解码 → EXIF 摆正 → 等比缩放 → RGBA8 raw 文件）的推理输入。
///
/// Drop 时删除临时文件；worker 读完后进程内即可释放。
pub struct PreparedImage {
    path: PathBuf,
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!("lumi-perception-{}", std::process::id()))
}

impl PreparedImage {
    /// 从 16-bit 编辑缓冲准备：长边缩到 `max_edge`，转 RGBA8。
    pub fn from_image16(image: &Image16, max_edge: u32) -> WorkerResult<Self> {
        let (source_width, source_height) = (image.width(), image.height());
        let fitted = fit_within(image, max_edge.max(1));
        let rgba = to_rgba8(&fitted);
        Self::from_rgba8_inner(rgba, source_width, source_height)
    }

    /// 测试/简单路径：直接给 RGBA8 图像（不做缩放，调用方负责长边）。
    pub fn from_rgba8(image: &RgbaImage) -> WorkerResult<Self> {
        Self::from_rgba8_inner(image.clone(), image.width(), image.height())
    }

    fn from_rgba8_inner(
        rgba: RgbaImage,
        source_width: u32,
        source_height: u32,
    ) -> WorkerResult<Self> {
        let width = rgba.width();
        let height = rgba.height();
        if width == 0 || height == 0 {
            return Err(WorkerError::new(E_WORKER_IMAGE, "图像尺寸为 0"));
        }
        let dir = temp_dir();
        fs::create_dir_all(&dir).map_err(|error| {
            WorkerError::new(
                E_WORKER_IMAGE,
                format!("创建临时目录失败 {}：{error}", dir.display()),
            )
        })?;
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("img-{seq}.rgba"));
        fs::write(&path, rgba.as_raw()).map_err(|error| {
            WorkerError::new(
                E_WORKER_IMAGE,
                format!("写 RGBA 临时文件失败 {}：{error}", path.display()),
            )
        })?;
        Ok(Self {
            path,
            width,
            height,
            source_width,
            source_height,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// 原始（缩放前）图像尺寸。
    pub fn source_size(&self) -> (u32, u32) {
        (self.source_width, self.source_height)
    }

    /// 把 worker 的归一化坐标映射回原始图坐标（保持等比缩放即可直接乘）。
    pub fn normalized_to_source(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.source_width as f32, y * self.source_height as f32)
    }
}

impl Drop for PreparedImage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn prepared_image_roundtrip_and_cleanup() {
        let mut rgba = RgbaImage::new(4, 3);
        rgba.put_pixel(1, 2, Rgba([10, 20, 30, 255]));
        let prepared = PreparedImage::from_rgba8(&rgba).unwrap();
        let bytes = fs::read(prepared.path()).unwrap();
        assert_eq!(bytes.len(), 4 * 3 * 4);
        assert_eq!(prepared.source_size(), (4, 3));
        assert_eq!(prepared.normalized_to_source(0.5, 0.5), (2.0, 1.5));
        let path = prepared.path().to_path_buf();
        drop(prepared);
        assert!(!path.exists(), "Drop 应删除临时文件");
    }

    #[test]
    fn from_image16_scales_long_edge() {
        let image: Image16 = image::ImageBuffer::from_pixel(4096, 2048, Rgba([0u16, 1, 2, 3]));
        let prepared = PreparedImage::from_image16(&image, DEFAULT_MAX_EDGE).unwrap();
        assert_eq!(prepared.width(), 2048);
        assert_eq!(prepared.height(), 1024);
        assert_eq!(prepared.source_size(), (4096, 2048));
    }

    #[test]
    fn discover_reports_missing_binary() {
        let error = WorkerConfig::discover(Path::new("/nonexistent/lumi/resources")).unwrap_err();
        assert_eq!(error.code, E_WORKER_STARTUP);
        assert!(error.message.contains("找不到 perception worker"));
    }
}
