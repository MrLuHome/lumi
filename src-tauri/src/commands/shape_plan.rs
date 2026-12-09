//! G14 · 一键精修的瘦脸 / 瘦身计划命令。
//!
//! 返回保守的 `FaceShapePlan` / `BodyShapePlan`，由前端写入既有
//! `FaceReshape` / `BodyAdjust` 参数（非破坏，可撤销）。

use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use tauri::State;

use crate::ai_engine::body::one_click::BodyShapePlan;
use crate::ai_engine::body::pose::{MediaPipePoseProvider, PoseProvider};
use crate::ai_engine::face_frame::FaceFrame;
use crate::ai_engine::perception_worker::{PerceptionRuntime, PoseOptions};
use crate::error::{AppError, AppResult};
use crate::face_reshape::ai_slim::{plan_face_slim, SlimStyle};
use crate::face_reshape::contour::analyze_face_contour;
use crate::image_engine::buffer::fit_within;
use crate::image_engine::params::{FaceShape, SubjectMaskParams};
use crate::image_engine::PREVIEW_MAX_EDGE;
use crate::state::ImageCache;

fn parse_style(style: &str) -> SlimStyle {
    match style {
        "refined" => SlimStyle::Refined,
        "advanced" => SlimStyle::Advanced,
        _ => SlimStyle::Natural,
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FaceShapePlan {
    pub face_id: u32,
    pub face_uuid: String,
    pub face: FaceShape,
    pub confidence: f32,
    pub allow_aggressive: bool,
    pub notes: Vec<String>,
    pub skipped: bool,
}

/// 由人脸检测结果 + 档位/强度生成瘦脸计划。
///
/// 兼容两种入参坐标：归一化 `0..1`（`FaceFrame`）或原图像素（`DetectedFace`）；
/// 若任一坐标超过 `1.5`，自动按 `image_width/image_height` 归一化，避免错配畸变。
#[tauri::command]
pub fn plan_face_shape(
    mut face: FaceFrame,
    image_width: u32,
    image_height: u32,
    style: String,
    strength: f32,
) -> AppResult<FaceShapePlan> {
    let w = image_width.max(1) as f32;
    let h = image_height.max(1) as f32;
    let is_pixel_coords = face.x > 1.5
        || face.y > 1.5
        || face.width > 1.5
        || face.height > 1.5
        || face
            .landmarks
            .iter()
            .any(|point| point.x > 1.5 || point.y > 1.5);
    if is_pixel_coords {
        face.x /= w;
        face.y /= h;
        face.width /= w;
        face.height /= h;
        for point in &mut face.landmarks {
            point.x /= w;
            point.y /= h;
        }
    }
    let style = parse_style(&style);
    let contour = match analyze_face_contour(&face, image_width.max(1), image_height.max(1)) {
        Ok(value) => value,
        Err(error) => {
            return Ok(FaceShapePlan {
                face_id: face.id,
                face_uuid: face.uuid.clone(),
                face: FaceShape::default(),
                confidence: 0.0,
                allow_aggressive: false,
                notes: vec![error.to_string()],
                skipped: true,
            });
        }
    };
    let (shape, notes) = plan_face_slim(&contour, style, strength);
    Ok(FaceShapePlan {
        face_id: contour.face_id,
        face_uuid: contour.face_uuid.clone(),
        face: shape,
        confidence: contour.confidence,
        allow_aggressive: contour.allow_aggressive,
        notes,
        skipped: shape.is_neutral(),
    })
}

/// 由照片 + 人物蒙版生成瘦身计划（与锚点建议同一套蒙版构建）。
#[tauri::command]
pub async fn plan_body_shape(
    state: State<'_, ImageCache>,
    runtime: State<'_, Arc<PerceptionRuntime>>,
    path: String,
    mask: SubjectMaskParams,
    subject_id: String,
    style: String,
    strength: f32,
    face_count: Option<usize>,
    max_face_height_ratio: Option<f32>,
) -> AppResult<BodyShapePlan> {
    let composition = match (face_count, max_face_height_ratio) {
        (Some(count), Some(ratio)) => Some(crate::ai_engine::body::one_click::BodyComposition {
            face_count: count,
            max_face_height_ratio: ratio,
        }),
        _ => None,
    };
    let style = parse_style(&style);
    let cache = state.inner().clone();
    let runtime = Arc::clone(runtime.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let cached = cache.load(Path::new(&path))?;
        let working = fit_within(&cached.preview, PREVIEW_MAX_EDGE);
        let pose_res = MediaPipePoseProvider::new(runtime).detect(
            &working,
            PoseOptions {
                output_segmentation_mask: !mask.has_content(),
                ..PoseOptions::default()
            },
        );
        match pose_res {
            Ok(pose) => Ok(
                crate::ai_engine::body::one_click::plan_body_shape_with_pose(
                    &working,
                    &mask,
                    &subject_id,
                    style,
                    strength,
                    composition,
                    Some(&pose),
                ),
            ),
            Err(err) => {
                if !mask.has_content() {
                    return Err(AppError::Unsupported(format!(
                        "MediaPipe Pose 推理失败：{err}"
                    )));
                }
                let mut plan = crate::ai_engine::body::one_click::plan_body_shape_with_pose(
                    &working,
                    &mask,
                    &subject_id,
                    style,
                    strength,
                    composition,
                    None,
                );
                plan.ai_report = Some(crate::ai_engine::execution::AiExecutionReport::fallback(
                    "bodyShape",
                    Some("mediapipe-pose-landmarker-full"),
                    format!("Pose 推理失败（已按手绘蒙版执行）：{err}"),
                    working.width(),
                    working.height(),
                    (working.width() as u64) * (working.height() as u64),
                ));
                Ok(plan)
            }
        }
    })
    .await
    .map_err(|error| AppError::Unsupported(error.to_string()))?
}
