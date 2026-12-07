use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::ai_engine::face_frame::FaceFrame;
use crate::error::{AppError, AppResult};
use crate::face_reshape::FaceReshapeReport;
use crate::image_engine::buffer::fit_within;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::export::{self, ExportFormat, ExportSettings};
use crate::image_engine::params::EditParams;
use crate::image_engine::pipeline;
use crate::image_engine::preview::{encode_canvas, DETAIL_MAX_EDGE};
use crate::state::{FaceRepository, ImageCache};

/// 渲染任务注册表：只保留最新请求，旧请求在阶段边界主动退出。
#[derive(Default)]
pub struct RenderRegistry {
    sequence: AtomicU64,
    tasks: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl RenderRegistry {
    pub fn begin(&self, request_id: u64) -> CancelToken {
        let flag = Arc::new(AtomicBool::new(false));
        {
            let mut guard = self.tasks.lock().expect("渲染任务表锁失败");
            // 旧任务一律取消，避免旧结果覆盖新结果，也避免 CPU 堆积。
            for (id, previous) in guard.iter() {
                if *id != request_id {
                    previous.store(true, Ordering::Relaxed);
                }
            }
            guard.insert(request_id, flag.clone());
            if guard.len() > 16 {
                let current = request_id;
                guard.retain(|id, _| *id == current || *id + 8 > current);
            }
        }
        self.sequence.fetch_add(1, Ordering::Relaxed);
        CancelToken::new(flag)
    }

    pub fn cancel(&self, request_id: u64) {
        if let Ok(guard) = self.tasks.lock() {
            if let Some(flag) = guard.get(&request_id) {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// 相同原图 + 相同参数 + 相同尺寸直接复用结果（撤销/重做、对比切换很常见）。
#[derive(Clone, Default)]
pub struct RenderCache {
    inner: Arc<Mutex<RenderCacheInner>>,
}

#[derive(Default)]
struct RenderCacheInner {
    entries: VecDeque<(String, Arc<RenderResult>)>,
    bytes: usize,
}

const RENDER_CACHE_BUDGET: usize = 160 * 1024 * 1024;

impl RenderCache {
    fn get(&self, key: &str) -> Option<Arc<RenderResult>> {
        let mut guard = self.inner.lock().ok()?;
        let index = guard.entries.iter().position(|(stored, _)| stored == key)?;
        let entry = guard.entries.remove(index)?;
        let value = entry.1.clone();
        guard.entries.push_back(entry);
        Some(value)
    }

    fn put(&self, key: String, value: Arc<RenderResult>) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.bytes += value.preview_url.len();
            guard.entries.push_back((key, value));
            while guard.bytes > RENDER_CACHE_BUDGET && guard.entries.len() > 1 {
                if let Some((_, removed)) = guard.entries.pop_front() {
                    guard.bytes = guard.bytes.saturating_sub(removed.preview_url.len());
                }
            }
            while guard.entries.len() > 12 {
                if let Some((_, removed)) = guard.entries.pop_front() {
                    guard.bytes = guard.bytes.saturating_sub(removed.preview_url.len());
                }
            }
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RenderResult {
    pub request_id: u64,
    pub preview_url: String,
    pub width: u32,
    pub height: u32,
    pub elapsed_ms: u64,
    /// false 表示命中后端缓存，前端可跳过进度动画。
    pub computed: bool,
    /// 塑形质量报告：是否自动降强度、参与变形的控制点/三角面数量等。
    #[serde(default)]
    pub reshape: Vec<FaceReshapeReport>,
    /// 每张脸的美肤执行明细（是否跑通磨皮/去瑕、融合像素、跳过原因）。
    #[serde(default)]
    pub faces: Vec<crate::ai_engine::retouch::FaceRetouchReport>,
    /// 第五轮身材处理报告。
    #[serde(default)]
    pub body: Vec<crate::ai_engine::body::BodyReport>,
    /// 第五轮背景处理报告。
    #[serde(default)]
    pub background: Option<crate::ai_engine::background::BackgroundReport>,
    /// 第五轮手动蒙版报告。
    #[serde(default)]
    pub mask: Option<pipeline::MaskReport>,
    /// 阶段 2：AI 修复图层执行明细（去路人/祛纹身/去胡渣/消除穿帮）。
    #[serde(default)]
    pub repair: Vec<crate::ai_engine::repair::RepairLayerReport>,
    /// 阶段 3：补光执行明细（模式/强度/高光保护像素数）。
    #[serde(default)]
    pub relight: Option<crate::ai_engine::retouch::relight::RelightReport>,
    /// 阶段 5：AI 追色执行明细。
    #[serde(default)]
    pub color_match: Option<crate::ai_engine::color_match::ColorMatchReport>,
    /// 阶段 5：局部调色图层执行明细。
    #[serde(default)]
    pub local_adjust: Vec<crate::ai_engine::local_adjust::layers::LocalAdjustLayerReport>,
    /// 阶段 4：天空替换执行明细（真实执行方式/降级原因）。
    #[serde(default)]
    pub sky: Option<crate::ai_engine::sky::SkyReport>,
    /// 阶段 E：统一质量报告（结构指标 + 视觉质量代理指标）。
    /// `basis = structuralOnly`、`visualQualityAvailable = false`，
    /// 表示"只报告结构性度量、不产出视觉质量结论"；美肤未执行时为 `null`（未评估）。
    #[serde(default)]
    pub qc: Option<crate::image_engine::qc::QcReport>,
    /// 阶段 E：输入→输出的结构性伪影扫描（接缝/块状/过度抹平）。
    #[serde(default)]
    pub artifacts: Option<crate::image_engine::artifact::ArtifactReport>,
    /// 用户可见警告（低置信度、自动降强度、无脸等）。
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProgressPayload {
    request_id: u64,
    stage: String,
    progress: f32,
}

fn emit_progress(app: &AppHandle, request_id: u64, stage: &'static str, progress: f32) {
    let _ = app.emit(
        "lumi://render-progress",
        ProgressPayload {
            request_id,
            stage: stage.to_string(),
            progress,
        },
    );
}

fn cache_key(path: &Path, params: &EditParams, max_edge: u32, faces: &str) -> String {
    let serialized = serde_json::to_string(params).unwrap_or_default();
    format!(
        "{}|{}|{}|{}",
        path.to_string_lossy(),
        max_edge,
        faces,
        serialized
    )
}

/// 渲染画布预览。`maxEdge` 用于 100% / 200% 高清查看，
/// 未传则使用缓存中的 1800px 预览，保证滑杆实时性。
#[tauri::command]
pub async fn render_preview(
    app: AppHandle,
    state: State<'_, ImageCache>,
    repo: State<'_, FaceRepository>,
    render_cache: State<'_, RenderCache>,
    registry: State<'_, RenderRegistry>,
    compute: State<'_, crate::gpu::ComputeEngine>,
    request_id: u64,
    path: String,
    params: EditParams,
    max_edge: Option<u32>,
    raw_params: Option<crate::image_engine::raw::RawDevelopParams>,
) -> AppResult<RenderResult> {
    let cache = state.inner().clone();
    let repo = repo.inner().clone();
    let render_cache = render_cache.inner().clone();
    let compute = compute.inner().clone();
    let cancel = registry.begin(request_id);
    let max_edge = max_edge.unwrap_or(crate::image_engine::PREVIEW_MAX_EDGE);
    let max_edge = max_edge.clamp(320, DETAIL_MAX_EDGE);
    let signature = repo.signature(Path::new(&path));
    let raw_suffix = raw_params
        .as_ref()
        .map(|value| serde_json::to_string(value).unwrap_or_default())
        .unwrap_or_default();
    let key = format!(
        "{}|{}",
        cache_key(Path::new(&path), &params, max_edge, &signature),
        raw_suffix
    );

    if let Some(hit) = render_cache.get(&key) {
        return Ok(RenderResult {
            request_id,
            computed: false,
            ..(*hit).clone()
        });
    }

    tauri::async_runtime::spawn_blocking(move || {
        let started = Instant::now();
        let source = Path::new(&path);
        let is_raw = crate::image_engine::raw::is_raw_path(source);
        let (working, has_alpha) = if is_raw {
            let develop = raw_params.unwrap_or_default().sanitized();
            let developed = crate::image_engine::raw::develop_from_path(source, &develop)?;
            (fit_within(&developed.image, max_edge), false)
        } else {
            let cached = cache.load(source)?;
            let base = if max_edge > crate::image_engine::PREVIEW_MAX_EDGE {
                &cached.full
            } else {
                &cached.preview
            };
            (fit_within(base, max_edge), cached.has_alpha)
        };
        cancel.check()?;
        let faces: Vec<FaceFrame> = repo
            .get(source)
            .map(|entry| entry.faces)
            .unwrap_or_default();

        emit_progress(&app, request_id, "开始", 0.02);
        let rendered = pipeline::render_with_report_and_gpu(
            &working,
            &params,
            &faces,
            Some(&compute),
            &cancel,
            &mut |value, stage| {
                emit_progress(&app, request_id, stage, value);
            },
        )?;
        let (rendered, report) = rendered;
        let preview = encode_canvas(&rendered, has_alpha)?;
        cancel.check()?;
        // 管线内部最高只到 0.96（最后是"编码"），预览路径必须在这里补上 100%，
        // 否则前端进度条会永远停在 96%。
        emit_progress(&app, request_id, "完成", 1.0);

        let result = Arc::new(RenderResult {
            request_id,
            preview_url: preview.url,
            width: preview.width,
            height: preview.height,
            elapsed_ms: started.elapsed().as_millis() as u64,
            computed: true,
            reshape: report.reshape,
            faces: report.faces,
            body: report.body,
            background: report.background,
            mask: report.mask,
            repair: report.repair,
            relight: report.relight,
            local_adjust: report.local_adjust,
            color_match: report.color_match,
            sky: report.sky,
            qc: report.qc,
            artifacts: report.artifacts,
            warnings: report.warnings,
        });
        render_cache.put(key, result.clone());
        Ok((*result).clone())
    })
    .await
    .map_err(|error| AppError::Task(error.to_string()))?
}

#[tauri::command]
pub fn cancel_render(registry: State<'_, RenderRegistry>, request_id: u64) {
    registry.cancel(request_id);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    pub path: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub elapsed_ms: u64,
    /// 导出图的结构性伪影扫描（在预览等效分辨率上扫描，口径与预览一致）。
    #[serde(default)]
    pub artifacts: Option<crate::image_engine::artifact::ArtifactReport>,
    /// 结构性警告（接缝/块状/过度抹平），导出后提示用户放大检查。
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// 汇总导出结果里给用户看的提示：大图内存估算 + 结构伪影警告。
///
/// 抽成纯函数是为了能在无 Tauri 运行时的情况下单测「提示确实会出现在导出结果里」。
fn collect_export_warnings(
    width: u32,
    height: u32,
    artifacts: Option<&crate::image_engine::artifact::ArtifactReport>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Some(warning) = crate::image_engine::memory::memory_warning(width, height) {
        warnings.push(warning);
    }
    if let Some(report) = artifacts {
        warnings.extend(report.warnings.iter().cloned());
    }
    warnings
}

#[tauri::command]
pub async fn export_image(
    app: AppHandle,
    state: State<'_, ImageCache>,
    repo: State<'_, FaceRepository>,
    registry: State<'_, RenderRegistry>,
    color_engine: State<'_, crate::color_management::ColorEngine>,
    compute: State<'_, crate::gpu::ComputeEngine>,
    request_id: u64,
    path: String,
    params: EditParams,
    settings: Option<ExportSettings>,
    destination: Option<String>,
    raw_params: Option<crate::image_engine::raw::RawDevelopParams>,
) -> AppResult<ExportResult> {
    let cache = state.inner().clone();
    let repo = repo.inner().clone();
    let compute = compute.inner().clone();
    let cancel = registry.begin(request_id);
    let settings = settings.unwrap_or_default().clamped();
    let color = color_engine.settings();

    tauri::async_runtime::spawn_blocking(move || {
        let source = Path::new(&path);
        let is_raw = crate::image_engine::raw::is_raw_path(source);
        let original = PathBuf::from(&path);
        let (working, depth) = if is_raw {
            // RAW 导出：全尺寸重新解码 + 同一 develop 函数，参数不做降采样。
            let mut develop = raw_params.unwrap_or_default().sanitized();
            develop.max_edge = None;
            let developed = crate::image_engine::raw::develop_from_path(source, &develop)?;
            (
                Arc::new(developed.image),
                crate::image_engine::decoder::BitDepth::Sixteen,
            )
        } else {
            let cached = cache.load(source)?;
            (cached.full.clone(), cached.depth)
        };
        cancel.check()?;
        // 导出复用同一份归一化人脸结果，AI 检测不重跑；蒙版按全分辨率重建。
        let faces: Vec<FaceFrame> = repo
            .get(source)
            .map(|entry| entry.faces)
            .unwrap_or_default();

        let target = match destination {
            Some(value) if !value.trim().is_empty() => PathBuf::from(value),
            _ => {
                let suggested = export::suggested_name(&original, settings.format);
                let dialog = rfd::FileDialog::new()
                    .set_title("导出照片")
                    .set_file_name(&suggested)
                    .add_filter("JPEG", &["jpg", "jpeg"])
                    .add_filter("PNG", &["png"])
                    .add_filter("WebP", &["webp"])
                    .add_filter("TIFF 16-bit", &["tif", "tiff"]);
                match dialog.save_file() {
                    Some(mut path) => {
                        if ExportFormat::from_extension(&path).is_none() {
                            path.set_extension(settings.format.extension());
                        }
                        path
                    }
                    None => return Err(AppError::Cancelled),
                }
            }
        };

        // 计时从真正开始渲染算起：文件对话框里用户停留的时间不算导出耗时。
        let started = Instant::now();
        emit_progress(&app, request_id, "全尺寸渲染", 0.05);
        let (rendered, pipeline_report) = pipeline::render_with_report_and_gpu(
            &working,
            &params,
            &faces,
            Some(&compute),
            &cancel,
            &mut |value, stage| {
                emit_progress(&app, request_id, stage, 0.05 + value * 0.85);
            },
        )?;
        cancel.check()?;
        // 导出是最终产物：在预览等效分辨率上再扫一次结构伪影，
        // 让导出阶段的接缝/块状/抹平风险与预览使用同一口径并可见。
        // 与管线同一口径：把几何位移上限带进来，避免瘦脸/瘦身的轮廓平移被报成接缝。
        let displacement_hint =
            pipeline::displacement_hint_px(&pipeline_report, working.width(), working.height());
        let artifacts = crate::image_engine::artifact::scan_scaled_with_displacement(
            &working,
            &rendered,
            crate::image_engine::render_target::DEFAULT_PREVIEW_EDGE,
            displacement_hint,
            &cancel,
        )
        .ok();
        let export_warnings =
            collect_export_warnings(working.width(), working.height(), artifacts.as_ref());
        emit_progress(&app, request_id, "写出文件", 0.96);
        let outcome = export::write(&target, &original, &rendered, settings, depth, Some(&color))?;
        emit_progress(&app, request_id, "完成", 1.0);

        Ok(ExportResult {
            path: outcome.path.to_string_lossy().into_owned(),
            bytes: outcome.bytes,
            width: rendered.width(),
            height: rendered.height(),
            format: outcome.format,
            elapsed_ms: started.elapsed().as_millis() as u64,
            artifacts,
            warnings: export_warnings,
        })
    })
    .await
    .map_err(|error| AppError::Task(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact_report(warnings: Vec<String>) -> crate::image_engine::artifact::ArtifactReport {
        crate::image_engine::artifact::ArtifactReport {
            basis: "structuralOnly".to_string(),
            changed_pixels: 0,
            changed_ratio: 0.0,
            introduced_edge_pixels: 0,
            max_introduced_gradient: 0.0,
            displaced_edge_pixels: 0,
            blockiness_ratio: 1.0,
            flattened_ratio: 0.0,
            warnings,
            elapsed_ms: 0,
        }
    }

    #[test]
    fn export_warnings_include_artifact_warnings_for_normal_size() {
        let warnings = collect_export_warnings(
            1600,
            1067,
            Some(&artifact_report(vec!["检测到疑似接缝".to_string()])),
        );
        assert_eq!(warnings, vec!["检测到疑似接缝".to_string()]);
    }

    #[test]
    fn export_warnings_put_memory_hint_first_for_large_images() {
        let warnings = collect_export_warnings(
            7300,
            5480,
            Some(&artifact_report(vec!["块状差异".to_string()])),
        );
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("峰值内存"));
        assert_eq!(warnings[1], "块状差异");
    }

    #[test]
    fn export_warnings_without_artifact_report_are_empty_for_normal_size() {
        assert!(collect_export_warnings(1600, 1067, None).is_empty());
    }

    fn result(id: u64, url: &str) -> Arc<RenderResult> {
        Arc::new(RenderResult {
            request_id: id,
            preview_url: url.to_string(),
            width: 100,
            height: 100,
            elapsed_ms: 1,
            computed: true,
            reshape: Vec::new(),
            faces: Vec::new(),
            body: Vec::new(),
            background: None,
            mask: None,
            repair: Vec::new(),
            relight: None,
            local_adjust: Vec::new(),
            color_match: None,
            sky: None,
            qc: None,
            artifacts: None,
            warnings: Vec::new(),
        })
    }

    #[test]
    fn starting_new_request_cancels_previous() {
        let registry = RenderRegistry::default();
        let first = registry.begin(1);
        let second = registry.begin(2);
        assert!(first.is_cancelled(), "旧请求必须在阶段边界退出");
        assert!(!second.is_cancelled());

        registry.cancel(2);
        assert!(second.is_cancelled());
    }

    #[test]
    fn render_cache_hits_and_reuses_result() {
        let cache = RenderCache::default();
        assert!(cache.get("a|1").is_none());
        cache.put("a|1".into(), result(1, "data:image/jpeg;base64,AAA"));
        let hit = cache.get("a|1").unwrap();
        assert_eq!(hit.preview_url, "data:image/jpeg;base64,AAA");
        assert!(cache.get("a|2").is_none());
    }

    #[test]
    fn render_cache_respects_entry_limit() {
        let cache = RenderCache::default();
        for index in 0..20 {
            cache.put(format!("k{index}"), result(index as u64, "x"));
        }
        assert!(cache.get("k0").is_none(), "最旧条目应被淘汰");
        assert!(cache.get("k19").is_some());
    }
}
