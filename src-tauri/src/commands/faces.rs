use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::ai::face::{DetectedFace, FaceDetectionResult, FaceModelStatus, FacePoint};
use crate::ai_engine::face_frame::{is_trustworthy_detection, FaceFrame, NormPoint};
use crate::ai_engine::perception_worker::PerceptionRuntime;
use crate::error::{AppError, AppResult};
use crate::face_intelligence::{dense, types::FaceResult, FaceIntelligence};
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::state::{FaceRepository, ImageCache};

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct FaceProgressPayload {
    stage: String,
    progress: f32,
}

fn emit_progress(app: &AppHandle, stage: &'static str, progress: f32) {
    let _ = app.emit(
        "lumi://face-progress",
        FaceProgressPayload {
            stage: stage.to_string(),
            progress,
        },
    );
}

/// 从 MediaPipe 478 点提取 5 个经典锚点（右眼、左眼、鼻尖、右嘴角、左嘴角，归一化坐标），
/// 供 `FaceGeometry` 与前端人脸框叠加层统一使用。
fn extract_five_anchors(face: &FaceResult) -> Vec<NormPoint> {
    if face.landmarks.len() >= 474 {
        return [468usize, 473, 1, 61, 291]
            .into_iter()
            .map(|idx| {
                let pt = &face.landmarks[idx];
                NormPoint {
                    x: pt.x.clamp(0.0, 1.0),
                    y: pt.y.clamp(0.0, 1.0),
                }
            })
            .collect();
    }
    let bb = face.bounding_box;
    vec![
        NormPoint {
            x: (bb.x + bb.width * 0.35).clamp(0.0, 1.0),
            y: (bb.y + bb.height * 0.38).clamp(0.0, 1.0),
        },
        NormPoint {
            x: (bb.x + bb.width * 0.65).clamp(0.0, 1.0),
            y: (bb.y + bb.height * 0.38).clamp(0.0, 1.0),
        },
        NormPoint {
            x: (bb.x + bb.width * 0.50).clamp(0.0, 1.0),
            y: (bb.y + bb.height * 0.58).clamp(0.0, 1.0),
        },
        NormPoint {
            x: (bb.x + bb.width * 0.38).clamp(0.0, 1.0),
            y: (bb.y + bb.height * 0.76).clamp(0.0, 1.0),
        },
        NormPoint {
            x: (bb.x + bb.width * 0.62).clamp(0.0, 1.0),
            y: (bb.y + bb.height * 0.76).clamp(0.0, 1.0),
        },
    ]
}

/// 通过 `FaceIntelligence`（正式 MediaPipe Face Landmarker 链）执行人脸检测，
/// 写入 `FaceRepository`（含 478 点稠密信息与 LEVEL 3 门控），并返回像素坐标结果。
pub(crate) fn detect_with_intelligence(
    fi: &FaceIntelligence,
    repo: &FaceRepository,
    path: &str,
    preview: &Image16,
    width: u32,
    height: u32,
) -> AppResult<FaceDetectionResult> {
    let (analysis, record) = fi
        .analyze(path, preview, &CancelToken::default())
        .map_err(|error| AppError::Unsupported(error.to_string()))?;

    let mut frames = Vec::with_capacity(analysis.faces.len());
    for (face, analyzed) in analysis.faces.iter().zip(record.faces.iter()) {
        let dense_face = dense::assemble_dense(face, &analysis);
        let frame = FaceFrame {
            id: 0,
            uuid: String::new(),
            score: face.confidence,
            x: face.bounding_box.x,
            y: face.bounding_box.y,
            width: face.bounding_box.width,
            height: face.bounding_box.height,
            landmarks: extract_five_anchors(face),
            dense: if dense_face.regions.is_empty() {
                None
            } else {
                Some(dense_face)
            },
            level3: Some(analyzed.gate.clone()),
        };
        if is_trustworthy_detection(&frame) {
            frames.push(frame);
        }
    }

    let stored = repo.store(Path::new(path), frames);
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let mut faces: Vec<DetectedFace> = stored
        .faces
        .iter()
        .map(|frame| DetectedFace {
            id: frame.id as usize,
            uuid: frame.uuid.clone(),
            score: frame.score,
            x: frame.x * w,
            y: frame.y * h,
            width: frame.width * w,
            height: frame.height * h,
            landmarks: frame
                .landmarks
                .iter()
                .map(|pt| FacePoint {
                    x: pt.x * w,
                    y: pt.y * h,
                })
                .collect(),
        })
        .collect();
    faces.sort_by_key(|face| face.id);

    Ok(FaceDetectionResult {
        faces,
        image_width: width,
        image_height: height,
        elapsed_ms: analysis.processing_time_ms,
        inference_ms: analysis.processing_time_ms,
        model: format!("{} ({})", record.provider_name, record.topology_id),
    })
}

/// 查询正式人脸感知模型（MediaPipe Face Landmarker）可用性与许可证信息。
#[tauri::command]
pub fn face_model_status(runtime: State<'_, Arc<PerceptionRuntime>>) -> FaceModelStatus {
    let cap = runtime.snapshot();
    let ready = cap.state == "ready";
    FaceModelStatus {
        available: ready,
        loaded: ready,
        name: "MediaPipe Face Landmarker".into(),
        version: cap.mediapipe_version.unwrap_or_else(|| "1.2.3".into()),
        license: "Apache-2.0".into(),
        source: "Google MediaPipe Tasks (face_landmarker.task)".into(),
        sha256: cap
            .face_model
            .as_ref()
            .map(|m| m.sha256.clone())
            .unwrap_or_default(),
        input: "RGBA8 图像".into(),
        outputs: "478 3D 关键点 + 52 blendshapes + 4×4 变换矩阵".into(),
        path: cap
            .face_model
            .map(|m| format!("resources/models/mediapipe/{}.task", m.id)),
        error: cap.error,
    }
}

/// 对当前照片执行 MediaPipe Face Landmarker 推理，返回原图像素坐标的人脸框与关键点。
#[tauri::command]
pub async fn detect_faces(
    app: AppHandle,
    state: State<'_, ImageCache>,
    repo: State<'_, FaceRepository>,
    fi: State<'_, Arc<FaceIntelligence>>,
    path: String,
) -> AppResult<FaceDetectionResult> {
    let cache = state.inner().clone();
    let repo = repo.inner().clone();
    let fi = Arc::clone(fi.inner());

    tauri::async_runtime::spawn_blocking(move || {
        let cached = cache.load(Path::new(&path))?;
        emit_progress(&app, "人脸检测", 0.15);
        let result = detect_with_intelligence(
            &fi,
            &repo,
            &path,
            &cached.preview,
            cached.width,
            cached.height,
        )?;
        emit_progress(&app, "完成", 1.0);
        Ok(result)
    })
    .await
    .map_err(|error| AppError::Task(error.to_string()))?
}
