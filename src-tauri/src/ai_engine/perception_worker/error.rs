//! perception worker 的错误类型与错误码。
//!
//! 错误码是 IPC 协议的一部分：同一错误必须让 Rust 调用方与 worker 日志
//! 都能定位。传输层/进程层错误由 Rust 产生；业务错误（无检测、不支持）
//! 来自 worker 响应的 `status`，由 [`super::process::WorkerProcess`] 转换。

use std::fmt;
use std::io;

/// 启动阶段失败：可执行文件缺失、hello/ready 超时、协议版本不符、模型校验失败。
pub const E_WORKER_STARTUP: &str = "E_WORKER_STARTUP";
/// hello 之后 worker 回 `error`（模型缺失/哈希不符等启动失败）。
pub const E_WORKER_HANDSHAKE: &str = "E_WORKER_HANDSHAKE";
/// 协议不兼容：版本号不符、响应缺字段、未知 `type`。
pub const E_WORKER_PROTOCOL: &str = "E_WORKER_PROTOCOL";
/// 请求超时：worker 未在 `request_timeout` 内返回。
pub const E_WORKER_TIMEOUT: &str = "E_WORKER_TIMEOUT";
/// worker 进程在请求期间退出/崩溃。
pub const E_WORKER_EXITED: &str = "E_WORKER_EXITED";
/// worker 返回 `unsupported`（任务或选项不被支持）。
pub const E_WORKER_UNSUPPORTED: &str = "E_WORKER_UNSUPPORTED";
/// worker 返回 `error`（单条请求业务错误，进程仍可用）。
pub const E_WORKER_REQUEST: &str = "E_WORKER_REQUEST";
/// 池繁忙：所有 worker 都在执行长请求。
pub const E_WORKER_POOL_BUSY: &str = "E_WORKER_POOL_BUSY";
/// 图像准备失败：缩放/编码/临时文件读写。
pub const E_WORKER_IMAGE: &str = "E_WORKER_IMAGE";
/// mask 相关失败（缺失/格式/大小/非有限值）。
pub const E_MASK_MISSING: &str = "E_MASK_MISSING";
pub const E_MASK_FORMAT: &str = "E_MASK_FORMAT";
pub const E_MASK_SIZE: &str = "E_MASK_SIZE";
pub const E_MASK_READ: &str = "E_MASK_READ";
pub const E_MASK_VALUE: &str = "E_MASK_VALUE";

/// worker 调用错误。
///
/// `fatal == true` 表示该 worker 进程已不可用（超时/退出/协议损坏），池必须
/// 重建；`fatal == false` 表示单次调用失败但进程仍可继续服务。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerError {
    pub code: String,
    pub message: String,
    pub fatal: bool,
}

impl WorkerError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            fatal: false,
        }
    }

    pub fn fatal(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            fatal: true,
        }
    }

    pub fn is_fatal(&self) -> bool {
        self.fatal
    }
}

impl fmt::Display for WorkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.fatal {
            write!(f, "{}（fatal）: {}", self.code, self.message)
        } else {
            write!(f, "{}: {}", self.code, self.message)
        }
    }
}

impl std::error::Error for WorkerError {}

/// worker 模块统一的 `Result` 别名。
pub type WorkerResult<T> = Result<T, WorkerError>;

impl From<io::Error> for WorkerError {
    fn from(error: io::Error) -> Self {
        Self::new(E_WORKER_STARTUP, format!("I/O 错误：{error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_marks_fatal() {
        let error = WorkerError::fatal(E_WORKER_TIMEOUT, "请求超时");
        assert!(error.is_fatal());
        assert_eq!(error.to_string(), "E_WORKER_TIMEOUT（fatal）: 请求超时");
        let error = WorkerError::new(E_WORKER_REQUEST, "无检测");
        assert!(!error.is_fatal());
        assert_eq!(error.to_string(), "E_WORKER_REQUEST: 无检测");
    }
}
