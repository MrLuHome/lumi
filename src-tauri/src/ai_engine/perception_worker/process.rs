//! 单个 worker 进程的生命周期与请求/响应匹配。
//!
//! 一个 [`WorkerProcess`] 独占一个子进程；stdout 由后台线程按行送进
//! channel，请求线程按 `request_id` 匹配响应。任何传输层故障（超时、
//! EOF、协议版本不符）都会标记 `fatal` 并杀掉进程，由池负责重建。

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use super::protocol::Envelope;
use super::{
    error::{
        E_WORKER_EXITED, E_WORKER_HANDSHAKE, E_WORKER_PROTOCOL, E_WORKER_REQUEST, E_WORKER_STARTUP,
        E_WORKER_TIMEOUT, E_WORKER_UNSUPPORTED,
    },
    FaceOptions, FaceResults, HelloMessage, ModelInfo, PoseOptions, PoseResults, PreparedImage,
    ReadyMessage, RequestMessage, WorkerCommand, WorkerConfig, WorkerError, WorkerResponse,
    WorkerResult, WorkerStatus, WorkerTask, PROTOCOL_VERSION,
};

const STDERR_RING_CAPACITY: usize = 200;

/// 每个 worker 进程的 stderr 环形缓冲（保留最近 200 行，便于崩溃定位）。
type StderrRing = Arc<Mutex<VecDeque<String>>>;

/// 单个 MediaPipe worker 子进程。
pub struct WorkerProcess {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Option<String>>,
    stderr: StderrRing,
    slot: usize,
    request_seq: u64,
    request_timeout: Duration,
    models: BTreeMap<String, ModelInfo>,
    mediapipe_version: Option<String>,
    cold_start_ms: Option<f64>,
    alive: bool,
}

impl WorkerProcess {
    /// 启动进程并完成 hello/ready 握手（含模型 SHA 校验与 warmup）。
    pub fn spawn(config: &WorkerConfig, slot: usize) -> WorkerResult<Self> {
        let (program, args, cwd) = match &config.command {
            WorkerCommand::Frozen { executable } => (
                executable.clone(),
                Vec::<String>::new(),
                executable.parent().map(PathBuf::from),
            ),
            WorkerCommand::Python {
                python,
                project_root,
            } => (
                python.clone(),
                vec![
                    "-u".to_string(),
                    "-m".to_string(),
                    "perception_worker.main".to_string(),
                ],
                Some(project_root.clone()),
            ),
        };

        let mut command = Command::new(&program);
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PYTHONUNBUFFERED", "1")
            .env("LUMI_WORKER_LOG_LEVEL", &config.log_level);
        if config.audit_network {
            command.env("LUMI_WORKER_NETWORK_AUDIT", "1");
        }
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }

        let mut child = command.spawn().map_err(|error| {
            WorkerError::fatal(
                E_WORKER_STARTUP,
                format!("启动 worker 失败（{}）：{error}", program.display()),
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| WorkerError::fatal(E_WORKER_STARTUP, "worker stdin 未建立"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| WorkerError::fatal(E_WORKER_STARTUP, "worker stdout 未建立"))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| WorkerError::fatal(E_WORKER_STARTUP, "worker stderr 未建立"))?;

        let (line_tx, line_rx): (Sender<Option<String>>, Receiver<Option<String>>) =
            mpsc::channel();
        thread::Builder::new()
            .name(format!("perception-worker-stdout-{slot}"))
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(text) => {
                            if line_tx.send(Some(text)).is_err() {
                                return;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let _ = line_tx.send(None);
            })
            .map_err(|error| {
                WorkerError::fatal(
                    E_WORKER_STARTUP,
                    format!("创建 stdout 读取线程失败：{error}"),
                )
            })?;

        let stderr_ring: StderrRing = Arc::new(Mutex::new(VecDeque::new()));
        let ring = Arc::clone(&stderr_ring);
        thread::Builder::new()
            .name(format!("perception-worker-stderr-{slot}"))
            .spawn(move || {
                let reader = BufReader::new(stderr_pipe);
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(mut ring) = ring.lock() {
                        if ring.len() == STDERR_RING_CAPACITY {
                            ring.pop_front();
                        }
                        ring.push_back(line);
                    }
                }
            })
            .map_err(|error| {
                WorkerError::fatal(
                    E_WORKER_STARTUP,
                    format!("创建 stderr 读取线程失败：{error}"),
                )
            })?;

        let mut process = Self {
            child,
            stdin,
            lines: line_rx,
            stderr: stderr_ring,
            slot,
            request_seq: 0,
            request_timeout: config.request_timeout,
            models: BTreeMap::new(),
            mediapipe_version: None,
            cold_start_ms: None,
            alive: true,
        };
        if let Err(error) = process.handshake(config) {
            let _ = process.terminate();
            return Err(error);
        }
        Ok(process)
    }

    fn handshake(&mut self, config: &WorkerConfig) -> WorkerResult<()> {
        let hello = HelloMessage::new(&config.model_dir, config.workers, config.warmup);
        let payload = serde_json::to_string(&hello).expect("hello 可序列化");
        self.write_line(&payload)?;

        let line = self.recv_line(config.startup_timeout, E_WORKER_STARTUP, "等待 hello/ready")?;
        let envelope: Envelope = serde_json::from_str(&line).map_err(|error| {
            WorkerError::fatal(
                E_WORKER_PROTOCOL,
                format!(
                    "hello 响应不是合法 JSON：{error}；原文：{}",
                    truncate(&line, 500)
                ),
            )
        })?;
        if envelope.protocol != PROTOCOL_VERSION {
            return Err(WorkerError::fatal(
                E_WORKER_PROTOCOL,
                format!(
                    "协议版本不兼容：worker={} rust={}",
                    envelope.protocol, PROTOCOL_VERSION
                ),
            ));
        }
        match envelope.kind.as_str() {
            "ready" => {
                let ready: ReadyMessage = serde_json::from_str(&line).map_err(|error| {
                    WorkerError::fatal(
                        E_WORKER_PROTOCOL,
                        format!("ready 解析失败：{error}；原文：{}", truncate(&line, 500)),
                    )
                })?;
                if ready.models.is_empty() {
                    return Err(WorkerError::fatal(
                        E_WORKER_HANDSHAKE,
                        "ready 未回显任何模型，拒绝使用",
                    ));
                }
                self.models = ready.models;
                self.mediapipe_version = ready.mediapipe_version;
                self.cold_start_ms = ready.cold_start_ms;
                Ok(())
            }
            "error" => {
                let message = envelope
                    .error
                    .map(|error| format!("{}: {}", error.code, error.message))
                    .unwrap_or_else(|| truncate(&line, 500));
                Err(WorkerError::fatal(
                    E_WORKER_HANDSHAKE,
                    format!("worker 启动失败：{message}"),
                ))
            }
            other => Err(WorkerError::fatal(
                E_WORKER_PROTOCOL,
                format!("hello 之后期望 ready，收到 type={other}"),
            )),
        }
    }

    /// 推理：face_landmarker。`no_detection` 返回空 `FaceResults`。
    pub fn face_landmarks(
        &mut self,
        image: &PreparedImage,
        options: FaceOptions,
    ) -> WorkerResult<FaceResults> {
        let options = serde_json::to_value(options).expect("FaceOptions 可序列化");
        let response = self.request(WorkerTask::FaceLandmarker, image, options)?;
        if response.status == WorkerStatus::NoDetection {
            return Ok(FaceResults::default());
        }
        response.face_results()
    }

    /// 推理：pose_landmarker。`no_detection` 返回空 `PoseResults`。
    pub fn pose_landmarks(
        &mut self,
        image: &PreparedImage,
        options: PoseOptions,
    ) -> WorkerResult<PoseResults> {
        let options = serde_json::to_value(options).expect("PoseOptions 可序列化");
        let response = self.request(WorkerTask::PoseLandmarker, image, options)?;
        if response.status == WorkerStatus::NoDetection {
            return Ok(PoseResults::default());
        }
        response.pose_results()
    }

    /// 能力自检（不依赖图像）。
    pub fn self_test(&mut self) -> WorkerResult<Value> {
        self.request_seq += 1;
        let request_id = format!("req-{}-{}", self.slot, self.request_seq);
        let message = RequestMessage::self_test(&request_id);
        let payload = serde_json::to_string(&message).expect("self_test 可序列化");
        self.write_line(&payload)?;
        let response = self.wait_for_response(&request_id)?;
        Ok(response.results)
    }

    fn request(
        &mut self,
        task: WorkerTask,
        image: &PreparedImage,
        options: Value,
    ) -> WorkerResult<WorkerResponse> {
        self.request_seq += 1;
        let request_id = format!("req-{}-{}", self.slot, self.request_seq);
        let image_path = image.path().to_string_lossy().into_owned();
        let message = RequestMessage::inference(
            &request_id,
            task,
            &image_path,
            image.width(),
            image.height(),
            options,
        );
        let payload = serde_json::to_string(&message).expect("request 可序列化");
        self.write_line(&payload)?;
        self.wait_for_response(&request_id)
    }

    fn wait_for_response(&mut self, request_id: &str) -> WorkerResult<WorkerResponse> {
        loop {
            let line = self.recv_line(self.request_timeout, E_WORKER_TIMEOUT, "等待推理响应")?;
            let envelope: Envelope = serde_json::from_str(&line).map_err(|error| {
                WorkerError::fatal(
                    E_WORKER_PROTOCOL,
                    format!("响应不是合法 JSON：{error}；原文：{}", truncate(&line, 500)),
                )
            })?;
            if envelope.protocol != PROTOCOL_VERSION {
                return Err(WorkerError::fatal(
                    E_WORKER_PROTOCOL,
                    format!(
                        "响应协议版本不符：worker={} rust={}",
                        envelope.protocol, PROTOCOL_VERSION
                    ),
                ));
            }
            match envelope.kind.as_str() {
                "response" => {
                    let Some(id) = envelope.request_id.as_deref() else {
                        return Err(WorkerError::fatal(E_WORKER_PROTOCOL, "响应缺少 request_id"));
                    };
                    if id != request_id {
                        // 迟到的旧响应：丢弃，继续等当前请求。
                        continue;
                    }
                    let status = WorkerStatus::parse(envelope.status.as_deref().unwrap_or("error"));
                    if status == WorkerStatus::Error || status == WorkerStatus::Unsupported {
                        let (code, message) = envelope
                            .error
                            .map(|error| (error.code, error.message))
                            .unwrap_or_else(|| {
                                ("E_WORKER_UNKNOWN".to_string(), truncate(&line, 500))
                            });
                        let error_code = if status == WorkerStatus::Unsupported {
                            E_WORKER_UNSUPPORTED
                        } else {
                            E_WORKER_REQUEST
                        };
                        return Err(WorkerError::new(error_code, format!("{code}: {message}")));
                    }
                    return Ok(WorkerResponse {
                        request_id: id.to_string(),
                        task: envelope.task.unwrap_or_default(),
                        status,
                        elapsed_ms: envelope.elapsed_ms.unwrap_or(0.0),
                        model: envelope.model,
                        coordinate_space: envelope.coordinate_space,
                        image_size: envelope.image_size,
                        results: envelope.results.unwrap_or(Value::Null),
                    });
                }
                "error" => {
                    let message = envelope
                        .error
                        .map(|error| format!("{}: {}", error.code, error.message))
                        .unwrap_or_else(|| truncate(&line, 500));
                    return Err(WorkerError::fatal(
                        E_WORKER_HANDSHAKE,
                        format!("worker 返回错误：{message}"),
                    ));
                }
                other => {
                    // 非本请求的消息（例如启动日志以外的事件）不影响匹配。
                    eprintln!("[perception-worker] 忽略未知消息 type={other}");
                }
            }
        }
    }

    fn write_line(&mut self, line: &str) -> WorkerResult<()> {
        if !self.alive {
            return Err(WorkerError::fatal(
                E_WORKER_EXITED,
                "worker 已退出，无法写入",
            ));
        }
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|error| {
                self.alive = false;
                WorkerError::fatal(E_WORKER_EXITED, format!("写入 worker stdin 失败：{error}"))
            })
    }

    fn recv_line(
        &mut self,
        timeout: Duration,
        timeout_code: &str,
        what: &str,
    ) -> WorkerResult<String> {
        match self.lines.recv_timeout(timeout) {
            Ok(Some(line)) => Ok(line),
            Ok(None) => {
                self.alive = false;
                Err(WorkerError::fatal(
                    E_WORKER_EXITED,
                    format!("worker 在{what}时退出；stderr：\n{}", self.stderr_tail(20)),
                ))
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = self.terminate();
                Err(WorkerError::fatal(
                    timeout_code,
                    format!("{what}超时（{}ms）", timeout.as_millis()),
                ))
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.alive = false;
                Err(WorkerError::fatal(
                    E_WORKER_EXITED,
                    format!("worker stdout 通道断开（{what}）"),
                ))
            }
        }
    }

    pub fn is_alive(&mut self) -> bool {
        if !self.alive {
            return false;
        }
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn slot(&self) -> usize {
        self.slot
    }

    pub fn models(&self) -> &BTreeMap<String, ModelInfo> {
        &self.models
    }

    pub fn mediapipe_version(&self) -> Option<&str> {
        self.mediapipe_version.as_deref()
    }

    pub fn cold_start_ms(&self) -> Option<f64> {
        self.cold_start_ms
    }

    /// 最近 `n` 行 stderr（诊断用）。
    pub fn stderr_tail(&self, n: usize) -> String {
        match self.stderr.lock() {
            Ok(ring) => ring
                .iter()
                .skip(ring.len().saturating_sub(n))
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
            Err(_) => String::new(),
        }
    }

    /// 尽力优雅退出（shutdown→bye），超时则强杀。
    pub fn shutdown(&mut self) {
        if self.alive {
            let _ = self
                .stdin
                .write_all(b"{\"protocol\":1,\"type\":\"shutdown\"}\n")
                .and_then(|_| self.stdin.flush());
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            while std::time::Instant::now() < deadline {
                match self.child.try_wait() {
                    Ok(Some(_)) => {
                        self.alive = false;
                        return;
                    }
                    Ok(None) => thread::sleep(Duration::from_millis(10)),
                    Err(_) => break,
                }
            }
        }
        let _ = self.terminate();
    }

    fn terminate(&mut self) -> std::io::Result<()> {
        self.alive = false;
        let _ = self.child.kill();
        self.child.wait().map(|_| ())
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max).collect();
    format!("{truncated}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_keeps_short_and_cuts_long() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 3), "abc…");
    }
}
