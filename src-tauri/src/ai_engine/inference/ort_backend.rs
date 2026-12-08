//! ONNX Runtime 统一推理后端（S1.1）。
//!
//! 设计要点：
//! - **动态库随包分发**：用 `ort` 的 `load-dynamic` feature，启动时 dlopen
//!   随包 `libonnxruntime.1.32.0.dylib`；不要求用户安装 Python / ORT。
//! - **环境单例**：ONNX Runtime 要求进程内只创建一个 `Environment`；这里用
//!   `OnceLock` 缓存，dylib 只加载一次。
//! - **CPU 必选、CoreML 可选**：默认 `onnxruntime-cpu`；`LUMI_ORT_EP=coreml`
//!   （或 `auto`）时在 macOS 上启用 CoreML EP，失败会显式报错而不是静默回退。
//! - **真实 provider 证据**：`OrtRuntimeInfo` 报告 dylib 路径、ORT 版本字符串、
//!   CoreML 可用性、最终选择的 provider，供命令层与验收报告引用。
//! - **契约守卫**：加载前用只读 protobuf 解析比对登记契约；推理输出逐 head
//!   校验形状，任何不一致返回 `E_MODEL_CONTRACT`。
//! - **超时**：ORT 的 `RunOptions::terminate()` 可跨线程硬终止；超时后返回
//!   `E_TIMEOUT`（不依赖事后检查）。
//!
//! 本模块不依赖 Tauri、不访问网络。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use ort::ep;
use ort::session::Session;
use ort::value::Tensor;
use serde::Serialize;

use crate::ai_engine::model_registry::locate;
use crate::ai_engine::model_registry::spec::ModelSpec;
use crate::image_engine::cancel::CancelToken;

use super::backend::{
    BackendCapabilities, InferenceBackend, LoadedPlan, ModelIntrospection, PlanHandle, RunOptions,
};
use super::error::InferenceError;
use super::onnx_proto::{self, OnnxGraphInfo};
use super::tensor::{ChannelOrder, Dtype, TensorBatch, TensorSpec, ValueRange};

/// 随包分发的动态库文件名（按平台区分）。
#[cfg(target_os = "macos")]
pub const BUNDLED_DYLIB_NAME: &str = "libonnxruntime.1.32.0.dylib";
#[cfg(target_os = "windows")]
pub const BUNDLED_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const BUNDLED_DYLIB_NAME: &str = "libonnxruntime.so";
/// 动态库在资源目录下的相对位置。
pub const DYLIB_RELATIVE_DIR: &str = "models/onnxruntime";

/// 环境变量覆盖：显式指定 dylib 路径（诊断 / CI 用）。
pub const ENV_DYLIB: &str = "LUMI_ORT_DYLIB";
/// 兼容 S0 probe 的变量名。
pub const ENV_DYLIB_COMPAT: &str = "ORT_DYLIB_PATH";
/// 执行器选择：`cpu`（默认）/ `coreml` / `directml` / `auto`。
pub const ENV_PROVIDER: &str = "LUMI_ORT_EP";
/// 可选：intra-op 线程数。0（默认）= 交给 ORT 决定。
pub const ENV_THREADS: &str = "LUMI_ORT_THREADS";

/// 由 commands 层注入的资源候选目录（不在这里调用 `resource_dir()`）。
static EXTRA_DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
/// 进程级 ORT 环境（成功 / 失败都缓存：反复尝试只会重复打印错误）。
static ENVIRONMENT: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();

/// 选择哪个 ONNX Runtime 执行器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrtExecutionProvider {
    Cpu,
    CoreMl,
    DirectMl,
}

impl OrtExecutionProvider {
    /// 从环境变量解析；默认 CPU（确定性优先，硬件加速需显式或 auto 开启）。
    pub fn from_env() -> Self {
        match std::env::var(ENV_PROVIDER)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "coreml" | "core-ml" | "core_ml" => Self::CoreMl,
            "directml" | "direct-ml" | "dml" => Self::DirectMl,
            "auto" => {
                #[cfg(target_os = "macos")]
                {
                    if coreml_available() {
                        return Self::CoreMl;
                    }
                }
                #[cfg(target_os = "windows")]
                {
                    if directml_available() {
                        return Self::DirectMl;
                    }
                }
                Self::Cpu
            }
            _ => Self::Cpu,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Cpu => "onnxruntime-cpu",
            Self::CoreMl => "onnxruntime-coreml",
            Self::DirectMl => "onnxruntime-directml",
        }
    }
}

/// 启动时由命令层注入资源目录（例如 `<resource_dir>/resources` 与 `<resource_dir>`）。
/// 必须在使用 [`OrtBackend`] 之前调用；重复调用只有第一次生效。
pub fn configure_dylib_search(dirs: Vec<PathBuf>) {
    let _ = EXTRA_DIRS.set(dirs);
}

/// 按优先级列出 dylib 候选位置。
pub fn dylib_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for key in [ENV_DYLIB, ENV_DYLIB_COMPAT] {
        if let Ok(path) = std::env::var(key) {
            if !path.trim().is_empty() {
                candidates.push(PathBuf::from(path));
            }
        }
    }
    let mut dirs = EXTRA_DIRS.get().cloned().unwrap_or_default();
    dirs.extend(locate::dev_base_dirs());
    if let Ok(executable) = std::env::current_exe() {
        if let Some(parent) = executable.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    for dir in dirs {
        candidates.push(dir.join(DYLIB_RELATIVE_DIR).join(BUNDLED_DYLIB_NAME));
        candidates.push(dir.join(BUNDLED_DYLIB_NAME));
    }
    candidates
}

/// 找到随包 / 指定路径的 ONNX Runtime 动态库。
pub fn resolve_dylib() -> Result<PathBuf, InferenceError> {
    let candidates = dylib_candidates();
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }
    Err(InferenceError::BackendUnsupported(format!(
        "找不到 ONNX Runtime 动态库 {BUNDLED_DYLIB_NAME}；已搜索：{}。\
         可通过环境变量 {ENV_DYLIB} 显式指定。",
        candidates
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("、")
    )))
}

#[cfg(target_os = "macos")]
fn coreml_available() -> bool {
    // `CoreML::is_available()` 会触发 ort 的全局 API 初始化；必须先让
    // `environment()` 用随包 dylib 完成 `init_from`，否则 ort 会尝试默认
    // 路径 `libonnxruntime.dylib` 并 panic（错误信息与真实原因不符）。
    if environment().is_err() {
        return false;
    }
    use ort::ep::ExecutionProvider as _;
    ep::CoreML::is_available().unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
fn coreml_available() -> bool {
    false
}

#[cfg(target_os = "windows")]
fn directml_available() -> bool {
    if environment().is_err() {
        return false;
    }
    use ort::ep::ExecutionProvider as _;
    ep::DirectML::is_available().unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
fn directml_available() -> bool {
    false
}

/// 进程级 ORT 环境。第一次调用时清点 dylib 并 dlopen。
fn environment() -> Result<&'static ort::environment::Environment, InferenceError> {
    let cached = ENVIRONMENT.get_or_init(|| {
        let dylib = resolve_dylib().map_err(|error| error.to_string())?;
        ort::init_from(&dylib)
            .map_err(|error| {
                format!(
                    "加载 ONNX Runtime 动态库失败（{}）：{error}",
                    dylib.display()
                )
            })?
            .with_name("lumi-retouch")
            .build()
            .map_err(|error| format!("初始化 ONNX Runtime 环境失败：{error}"))
    });
    match cached {
        Ok(environment) => Ok(environment),
        Err(detail) => Err(InferenceError::BackendUnsupported(detail.clone())),
    }
}

/// 运行时证据，供验收报告 / 命令层输出。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrtRuntimeInfo {
    pub provider: String,
    pub dylib_path: String,
    pub ort_info: String,
    pub coreml_ep_available: bool,
    pub directml_ep_available: bool,
    pub threads: usize,
}

/// 读取运行时证据（会初始化 dylib，不应在 UI 热路径调用）。
pub fn runtime_info() -> Result<OrtRuntimeInfo, InferenceError> {
    environment()?;
    let dylib = resolve_dylib()?;
    Ok(OrtRuntimeInfo {
        provider: OrtExecutionProvider::from_env().id().to_string(),
        dylib_path: dylib.display().to_string(),
        ort_info: ort::info().to_string(),
        coreml_ep_available: coreml_available(),
        directml_ep_available: directml_available(),
        threads: configured_threads(),
    })
}

fn configured_threads() -> usize {
    std::env::var(ENV_THREADS)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

/// 统一的 ONNX Runtime 推理后端（CPU / CoreML 二选一，绝不静默回退）。
pub struct OrtBackend {
    environment: &'static ort::environment::Environment,
    provider: OrtExecutionProvider,
    /// 可选：ORT profiling JSON 输出路径。只在验收取「节点实际落在哪个 EP」
    /// 证据时启用，生产默认关闭（profiling 有额外开销）。
    profiling_path: Option<PathBuf>,
}

impl std::fmt::Debug for OrtBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrtBackend")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

impl Clone for OrtBackend {
    fn clone(&self) -> Self {
        Self {
            environment: self.environment,
            provider: self.provider,
            profiling_path: self.profiling_path.clone(),
        }
    }
}

impl OrtBackend {
    /// 显式 provider。CoreML 在非 macOS / EP 不可用时返回 `E_BACKEND`。
    pub fn new(provider: OrtExecutionProvider) -> Result<Self, InferenceError> {
        if provider == OrtExecutionProvider::CoreMl {
            if !cfg!(target_os = "macos") {
                return Err(InferenceError::BackendUnsupported(
                    "CoreML Execution Provider 仅支持 macOS".to_string(),
                ));
            }
            if !coreml_available() {
                return Err(InferenceError::BackendUnsupported(
                    "当前 ONNX Runtime 未报告 CoreML EP 可用".to_string(),
                ));
            }
        }
        if provider == OrtExecutionProvider::DirectMl {
            if !cfg!(target_os = "windows") {
                return Err(InferenceError::BackendUnsupported(
                    "DirectML Execution Provider 仅支持 Windows".to_string(),
                ));
            }
            if !directml_available() {
                return Err(InferenceError::BackendUnsupported(
                    "当前 ONNX Runtime 未报告 DirectML EP 可用".to_string(),
                ));
            }
        }
        Ok(Self {
            environment: environment()?,
            provider,
            profiling_path: None,
        })
    }

    /// 带 ORT profiling 的后端：`plan` 加载时开始记录，调用
    /// [`OrtBackend::end_profiling`] 落盘 JSON。仅验收 / 诊断使用。
    pub fn new_with_profiling(
        provider: OrtExecutionProvider,
        profiling_path: impl Into<PathBuf>,
    ) -> Result<Self, InferenceError> {
        let mut backend = Self::new(provider)?;
        backend.profiling_path = Some(profiling_path.into());
        Ok(backend)
    }

    /// 结束 profiling 并返回 ORT 报告的 JSON 路径（通常就是构造时给的路径）。
    pub fn end_profiling(&self, plan: &LoadedPlan) -> Result<String, InferenceError> {
        let PlanHandle::Ort(session) = &plan.handle else {
            return Err(InferenceError::BackendUnsupported(
                "plan 不属于 ONNX Runtime 后端，无法结束 profiling".to_string(),
            ));
        };
        let mut guard = session.lock().map_err(|_| {
            InferenceError::Runtime("ONNX Runtime 会话锁中毒（前一次推理 panic）".to_string())
        })?;
        guard
            .end_profiling()
            .map_err(|error| InferenceError::Runtime(format!("结束 ORT profiling 失败：{error}")))
    }

    /// 按 `LUMI_ORT_EP` 选择（默认 CPU）。
    pub fn from_env() -> Result<Self, InferenceError> {
        Self::new(OrtExecutionProvider::from_env())
    }

    pub fn cpu() -> Result<Self, InferenceError> {
        Self::new(OrtExecutionProvider::Cpu)
    }

    pub fn provider(&self) -> OrtExecutionProvider {
        self.provider
    }

    pub fn build_session(&self, path: &Path, model_id: &str) -> Result<Session, InferenceError> {
        let mut builder = Session::builder(self.environment).map_err(|error| {
            InferenceError::ModelLoadFailed {
                model_id: model_id.to_string(),
                detail: format!("创建 ONNX Runtime Session 失败：{error}"),
            }
        })?;
        let threads = configured_threads();
        if threads > 0 {
            builder = builder.with_intra_threads(threads).map_err(|error| {
                InferenceError::ModelLoadFailed {
                    model_id: model_id.to_string(),
                    detail: format!("设置 ONNX Runtime 线程数失败：{error}"),
                }
            })?;
        }
        if let Some(path) = &self.profiling_path {
            builder =
                builder
                    .with_profiling(path)
                    .map_err(|error| InferenceError::ModelLoadFailed {
                        model_id: model_id.to_string(),
                        detail: format!("启用 ONNX Runtime profiling 失败：{error}"),
                    })?;
        }
        if self.provider == OrtExecutionProvider::CoreMl {
            #[cfg(target_os = "macos")]
            {
                let coreml = ep::CoreML::default()
                    .with_compute_units(ep::coreml::ComputeUnits::All)
                    .build();
                builder = builder
                    .with_execution_providers([coreml])
                    .map_err(|error| InferenceError::ModelLoadFailed {
                        model_id: model_id.to_string(),
                        detail: format!("启用 CoreML Execution Provider 失败：{error}"),
                    })?;
            }
            #[cfg(not(target_os = "macos"))]
            {
                return Err(InferenceError::BackendUnsupported(
                    "CoreML Execution Provider 仅支持 macOS".to_string(),
                ));
            }
        } else if self.provider == OrtExecutionProvider::DirectMl {
            #[cfg(target_os = "windows")]
            {
                let dml = ep::DirectML::default().build();
                builder = builder
                    .with_execution_providers([dml])
                    .map_err(|error| InferenceError::ModelLoadFailed {
                        model_id: model_id.to_string(),
                        detail: format!("启用 DirectML Execution Provider 失败：{error}"),
                    })?;
            }
            #[cfg(not(target_os = "windows"))]
            {
                return Err(InferenceError::BackendUnsupported(
                    "DirectML Execution Provider 仅支持 Windows".to_string(),
                ));
            }
        }
        builder
            .commit_from_file(path)
            .map_err(|error| InferenceError::ModelLoadFailed {
                model_id: model_id.to_string(),
                detail: format!("ONNX Runtime 加载模型失败：{error}"),
            })
    }
}

/// 0 是通配维；其余必须逐一相等。
fn shape_matches(actual: &[usize], expected: &[usize]) -> bool {
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected.iter())
            .all(|(actual, expected)| *actual == 0 || actual == expected)
}

fn format_shape(shape: &[usize]) -> String {
    if shape.is_empty() {
        "标量".to_string()
    } else {
        shape
            .iter()
            .map(|dim| {
                if *dim == 0 {
                    "?".to_string()
                } else {
                    dim.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("×")
    }
}

/// 用只读 protobuf 视图与登记契约比对（与 tract 准入链同语义）。
fn check_contract(info: &OnnxGraphInfo, spec: &ModelSpec) -> Result<(), InferenceError> {
    if info.inputs.len() != 1 {
        return Err(InferenceError::ModelVersionMismatch {
            model_id: spec.id.to_string(),
            expected: "1 个输入张量".into(),
            actual: format!("{} 个输入张量", info.inputs.len()),
        });
    }
    if !shape_matches(&info.inputs[0].shape, &spec.input.shape) {
        return Err(InferenceError::ModelVersionMismatch {
            model_id: spec.id.to_string(),
            expected: format_shape(&spec.input.shape),
            actual: format_shape(&info.inputs[0].shape),
        });
    }
    if info.outputs.len() != spec.outputs.len() {
        return Err(InferenceError::ModelVersionMismatch {
            model_id: spec.id.to_string(),
            expected: format!("{} 个输出 head", spec.outputs.len()),
            actual: format!("{} 个输出 head", info.outputs.len()),
        });
    }
    for (index, head) in spec.outputs.iter().enumerate() {
        if !shape_matches(&info.outputs[index].shape, head.shape) {
            return Err(InferenceError::ModelVersionMismatch {
                model_id: spec.id.to_string(),
                expected: format!("{}:{}", head.name, format_shape(head.shape)),
                actual: format!(
                    "{}:{}",
                    info.outputs[index].name,
                    format_shape(&info.outputs[index].shape)
                ),
            });
        }
    }
    Ok(())
}

fn introspect(info: &OnnxGraphInfo) -> ModelIntrospection {
    let mut introspection = ModelIntrospection {
        ir_version: info.ir_version,
        opset: info.opset,
        inputs: Vec::new(),
        outputs: Vec::new(),
        operator_count: info.operator_count,
        declarations: info.declarations.clone(),
    };
    for value in &info.inputs {
        if value.elem_type == Some(1) {
            introspection.inputs.push(TensorSpec::observed(
                value.shape.clone(),
                ValueRange::ZeroOne,
                ChannelOrder::Rgb,
            ));
        }
    }
    for value in &info.outputs {
        if value.elem_type == Some(1) {
            introspection.outputs.push(TensorSpec::observed(
                value.shape.clone(),
                ValueRange::ZeroOne,
                ChannelOrder::Rgb,
            ));
        }
    }
    introspection
}

fn map_cancel(cancel: &CancelToken) -> Result<(), InferenceError> {
    cancel.check().map_err(|_| InferenceError::Cancelled)
}

impl InferenceBackend for OrtBackend {
    fn id(&self) -> &'static str {
        self.provider.id()
    }

    fn capabilities(&self) -> BackendCapabilities {
        match resolve_dylib() {
            Ok(_) => BackendCapabilities {
                available: true,
                unavailable_reason: None,
                dtypes: &[Dtype::F32],
                max_batch: 1,
                gpu: self.provider == OrtExecutionProvider::CoreMl,
            },
            Err(error) => BackendCapabilities {
                available: false,
                unavailable_reason: Some(error.to_string()),
                dtypes: &[Dtype::F32],
                max_batch: 1,
                gpu: false,
            },
        }
    }

    fn inspect(
        &self,
        path: &Path,
        cancel: &CancelToken,
    ) -> Result<ModelIntrospection, InferenceError> {
        map_cancel(cancel)?;
        let info = onnx_proto::parse_file(path, "")?;
        Ok(introspect(&info))
    }

    fn load(
        &self,
        spec: &ModelSpec,
        path: &Path,
        cancel: &CancelToken,
    ) -> Result<LoadedPlan, InferenceError> {
        map_cancel(cancel)?;
        let info = onnx_proto::parse_file(path, spec.id)?;
        check_contract(&info, spec)?;
        map_cancel(cancel)?;
        let session = self.build_session(path, spec.id)?;
        // Session 实际输入名必须与登记契约一致（不依赖硬编码 "input"）。
        if session.inputs().len() != 1 {
            return Err(InferenceError::ContractMismatch {
                model_id: spec.id.to_string(),
                detail: format!(
                    "ONNX Runtime 识别到 {} 个输入，登记契约要求 1 个",
                    session.inputs().len()
                ),
            });
        }
        if session.inputs()[0].name() != info.inputs[0].name {
            return Err(InferenceError::ContractMismatch {
                model_id: spec.id.to_string(),
                detail: format!(
                    "ONNX Runtime 输入名 `{}` 与文件声明 `{}` 不一致",
                    session.inputs()[0].name(),
                    info.inputs[0].name
                ),
            });
        }
        Ok(LoadedPlan {
            model_id: spec.id.to_string(),
            sha256: spec.sha256.to_string(),
            backend: self.provider.id(),
            input_spec: spec.input.clone(),
            output_spec: spec
                .outputs
                .iter()
                .map(|head| TensorSpec {
                    dtype: Dtype::F32,
                    layout: spec.input.layout,
                    shape: std::borrow::Cow::Borrowed(head.shape),
                    value_range: ValueRange::ZeroOne,
                    channel_order: spec.input.channel_order,
                })
                .collect(),
            handle: PlanHandle::Ort(Arc::new(Mutex::new(session))),
        })
    }

    fn run(
        &self,
        plan: &LoadedPlan,
        input: &TensorBatch,
        options: &RunOptions,
        cancel: &CancelToken,
    ) -> Result<Vec<TensorBatch>, InferenceError> {
        map_cancel(cancel)?;
        let PlanHandle::Ort(session) = &plan.handle else {
            return Err(InferenceError::BackendUnsupported(format!(
                "plan 属于后端 `{}`，不能交给 `{}` 执行",
                plan.backend,
                self.provider.id()
            )));
        };
        if !plan.input_spec.same_as(&input.spec) {
            return Err(InferenceError::ContractMismatch {
                model_id: plan.model_id.clone(),
                detail: format!(
                    "输入契约不符：期望 {} / {:?} / {:?}，实际 {} / {:?} / {:?}",
                    format_shape(&plan.input_spec.shape),
                    plan.input_spec.value_range,
                    plan.input_spec.channel_order,
                    format_shape(&input.spec.shape),
                    input.spec.value_range,
                    input.spec.channel_order
                ),
            });
        }
        if input.data.len() != plan.input_spec.shape.iter().product::<usize>() {
            return Err(InferenceError::InvalidInput(format!(
                "输入元素数 {} 与形状 {} 不符",
                input.data.len(),
                format_shape(&plan.input_spec.shape)
            )));
        }
        let mut guard = session.lock().map_err(|_| {
            InferenceError::Runtime("ONNX Runtime 会话锁中毒（前一次推理 panic）".to_string())
        })?;
        let session = &mut *guard;
        let input_name = session.inputs()[0].name().to_string();
        let output_names: Vec<String> = session
            .outputs()
            .iter()
            .map(|output| output.name().to_string())
            .collect();
        if output_names.len() != plan.output_spec.len() {
            return Err(InferenceError::ContractMismatch {
                model_id: plan.model_id.clone(),
                detail: format!(
                    "输出 head 数不符：登记契约 {}，会话 {}",
                    plan.output_spec.len(),
                    output_names.len()
                ),
            });
        }
        let shape: Vec<i64> = plan
            .input_spec
            .shape
            .iter()
            .map(|&dim| dim as i64)
            .collect();
        let tensor = Tensor::from_array((shape, input.data.clone())).map_err(|error| {
            InferenceError::InvalidInput(format!("构造 ONNX Runtime 输入张量失败：{error}"))
        })?;
        let run_options = Arc::new(ort::session::RunOptions::new().map_err(|error| {
            InferenceError::Runtime(format!("创建 ONNX Runtime 运行选项失败：{error}"))
        })?);
        let timeout = options.timeout;
        let timer = timeout.and_then(|timeout| {
            let flag = Arc::clone(&run_options);
            let (sender, receiver) = std::sync::mpsc::channel::<()>();
            std::thread::Builder::new()
                .name("lumi-ort-timeout".into())
                .spawn(move || {
                    if receiver.recv_timeout(timeout).is_err() {
                        let _ = flag.terminate();
                    }
                })
                .ok()
                .map(|handle| (sender, handle))
        });
        let started = Instant::now();
        let result = session.run_with_options(ort::inputs![input_name => tensor], &run_options);
        if let Some((sender, handle)) = timer {
            let _ = sender.send(());
            let _ = handle.join();
        }
        let elapsed = started.elapsed();
        let outputs = match result {
            Ok(outputs) => outputs,
            Err(error) => {
                map_cancel(cancel)?;
                if timeout.is_some_and(|timeout| elapsed >= timeout) {
                    return Err(InferenceError::Timeout {
                        ms: elapsed.as_millis() as u64,
                    });
                }
                return Err(InferenceError::Runtime(format!(
                    "ONNX Runtime 推理失败：{error}"
                )));
            }
        };
        map_cancel(cancel)?;
        let mut batches = Vec::with_capacity(plan.output_spec.len());
        for (index, name) in output_names.iter().enumerate() {
            let (shape, data) =
                outputs[name.as_str()]
                    .try_extract_tensor::<f32>()
                    .map_err(|error| {
                        InferenceError::Runtime(format!(
                            "提取第 {index} 个输出 `{name}` 失败：{error}"
                        ))
                    })?;
            let actual: Vec<usize> = shape.iter().map(|dim| *dim as usize).collect();
            let declared = &plan.output_spec[index];
            if !shape_matches(&actual, &declared.shape) {
                return Err(InferenceError::ContractMismatch {
                    model_id: plan.model_id.clone(),
                    detail: format!(
                        "输出 `{name}` 形状 {} 与契约 {} 不符",
                        format_shape(&actual),
                        format_shape(&declared.shape)
                    ),
                });
            }
            batches.push(TensorBatch {
                spec: declared.clone(),
                data: data.to_vec(),
            });
        }
        Ok(batches)
    }

    fn unload(&self, plan: LoadedPlan) -> Result<(), InferenceError> {
        // 句柄是 Arc<Mutex<Session>>；drop 后引用归零即释放。
        drop(plan);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::model_registry::builtin;

    fn dev_dirs() -> Vec<PathBuf> {
        locate::dev_base_dirs()
    }

    #[test]
    fn resolves_bundled_dylib_in_dev_tree() {
        configure_dylib_search(dev_dirs());
        let path = resolve_dylib().expect("随包 dylib 必须存在于 src-tauri/resources");
        assert!(path.ends_with(BUNDLED_DYLIB_NAME));
        assert!(path.is_file());
    }

    #[test]
    fn capabilities_available_when_dylib_exists() {
        configure_dylib_search(dev_dirs());
        let backend = OrtBackend::cpu().expect("初始化 CPU backend");
        let capabilities = backend.capabilities();
        assert!(
            capabilities.available,
            "{}",
            capabilities.unavailable_reason.unwrap_or_default()
        );
        assert!(!capabilities.gpu);
        assert_eq!(capabilities.max_batch, 1);
        assert_eq!(backend.id(), "onnxruntime-cpu");
    }

    #[test]
    fn inspect_selfie_matches_registered_contract() {
        configure_dylib_search(dev_dirs());
        let backend = OrtBackend::cpu().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/models/skin/selfie_multiclass_256x256.onnx");
        let introspection = backend.inspect(&path, &CancelToken::default()).unwrap();
        assert_eq!(introspection.input_shapes(), vec![vec![1, 3, 256, 256]]);
        assert_eq!(introspection.output_shapes(), vec![vec![1, 6, 256, 256]]);
        assert!(introspection.opset.unwrap_or_default() >= 11);
        assert!(!introspection.declarations.is_empty());
    }

    #[test]
    fn loads_selfie_and_runs_real_inference_on_cpu() {
        configure_dylib_search(dev_dirs());
        let dirs = dev_dirs();
        let path = crate::ai_engine::model_registry::locate::locate(
            &dirs,
            builtin::SELFIE_SKIN.dir,
            builtin::SELFIE_SKIN.file_name,
        )
        .expect("selfie 权重必须存在于 resources");
        let backend = OrtBackend::cpu().unwrap();
        let plan = backend
            .load(&builtin::SELFIE_SKIN, &path, &CancelToken::default())
            .expect("加载 selfie");
        assert_eq!(plan.backend, "onnxruntime-cpu");
        assert_eq!(plan.output_count(), 1);
        let input = TensorBatch::new(
            builtin::SELFIE_SKIN.input.clone(),
            vec![0.0f32; 3 * 256 * 256],
        )
        .unwrap();
        let outputs = backend
            .run(
                &plan,
                &input,
                &RunOptions::cpu_default(),
                &CancelToken::default(),
            )
            .expect("CPU 推理");
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].data.len(), 6 * 256 * 256);
        assert!(outputs[0].data.iter().all(|value| value.is_finite()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn coreml_and_cpu_agree_on_real_selfie_model() {
        configure_dylib_search(dev_dirs());
        if !coreml_available() {
            eprintln!("CoreML EP 不可用，跳过一致性测试");
            return;
        }
        let dirs = dev_dirs();
        let path = crate::ai_engine::model_registry::locate::locate(
            &dirs,
            builtin::SELFIE_SKIN.dir,
            builtin::SELFIE_SKIN.file_name,
        )
        .expect("selfie 权重");
        let mut data = vec![0f32; 3 * 256 * 256];
        // 构造一个确定性的「类皮肤」输入，避免全零导致 CoreML 走常数折叠。
        for (index, value) in data.iter_mut().enumerate() {
            *value = ((index % 255) as f32 / 127.5) - 1.0;
        }
        let input = TensorBatch::new(builtin::SELFIE_SKIN.input.clone(), data).unwrap();
        let cpu = OrtBackend::new(OrtExecutionProvider::Cpu).unwrap();
        let coreml = OrtBackend::new(OrtExecutionProvider::CoreMl).unwrap();
        let cpu_plan = cpu
            .load(&builtin::SELFIE_SKIN, &path, &CancelToken::default())
            .unwrap();
        let coreml_plan = coreml
            .load(&builtin::SELFIE_SKIN, &path, &CancelToken::default())
            .unwrap();
        let cpu_out = cpu
            .run(
                &cpu_plan,
                &input,
                &RunOptions::cpu_default(),
                &CancelToken::default(),
            )
            .unwrap();
        let coreml_out = coreml
            .run(
                &coreml_plan,
                &input,
                &RunOptions::cpu_default(),
                &CancelToken::default(),
            )
            .unwrap();
        // S0 报告实测：Selfie 在 CoreML NeuralNetwork 上与 CPU 的 max|Δ| 约 0.19
        // （fp16 / 融合导致），属已知数值差异，验收口径必须是「语义一致」：
        // 逐像素 argmax 类别一致率。这里用构造性输入做下限保护，真实照片
        // 一致性在 `tests/s1_1_ort_selfie.rs` 里单独取证。
        let classes = 6usize;
        let pixels = cpu_out[0].data.len() / classes;
        let mut agree = 0usize;
        let mut max_diff = 0f32;
        for pixel in 0..pixels {
            let mut cpu_best = (0usize, f32::MIN);
            let mut coreml_best = (0usize, f32::MIN);
            for class in 0..classes {
                let index = class * pixels + pixel;
                let cpu_value = cpu_out[0].data[index];
                let coreml_value = coreml_out[0].data[index];
                max_diff = max_diff.max((cpu_value - coreml_value).abs());
                if cpu_value > cpu_best.1 {
                    cpu_best = (class, cpu_value);
                }
                if coreml_value > coreml_best.1 {
                    coreml_best = (class, coreml_value);
                }
            }
            if cpu_best.0 == coreml_best.0 {
                agree += 1;
            }
        }
        let agreement = agree as f64 / pixels as f64;
        eprintln!("CoreML vs CPU: max_abs_diff={max_diff:.6}, top1_agreement={agreement:.6}");
        assert!(
            max_diff < 0.25,
            "CoreML 与 CPU 输出差异超过 S0 实测上限：max_abs_diff={max_diff}"
        );
        assert!(
            agreement >= 0.995,
            "CoreML 与 CPU 语义不一致：top1_agreement={agreement}"
        );
    }
}
