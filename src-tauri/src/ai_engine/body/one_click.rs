//! 一键精修的瘦身计划（命令层与集成测试共用）。
//!
//! 没有手绘人物选区时，回退到阶段 4 的自动人物蒙版（整图人像近似解析），
//! 让「一键精修」不必先手动画整个人也能瘦身；并在 notes 里如实标注来源。

use serde::Serialize;

use crate::ai_engine::body::ai_slim::{plan_body_slim, precheck_body_plan};
use crate::ai_engine::body::analysis::analyze_body;
use crate::ai_engine::body::pose::{PoseDetectionOutput, PoseDetectionStatus, RegionGateLevel};
use crate::ai_engine::segmentation;
use crate::face_reshape::ai_slim::SlimStyle;
use crate::image_engine::buffer::Image16;
use crate::image_engine::params::{BodyShape, SubjectMaskParams};

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BodyShapePlan {
    pub subject_id: String,
    pub shape: BodyShape,
    pub confidence: f32,
    pub notes: Vec<String>,
    pub skipped: bool,
    #[serde(default)]
    pub ai_report: Option<crate::ai_engine::execution::AiExecutionReport>,
}

/// 画面构成提示（由人脸检测结果换算），用于判断「自动瘦身」是否可信。
///
/// 只影响**没有手绘人物选区**时的自动回退；用户手绘选区一律按用户意图执行。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyComposition {
    /// 检出的人脸数量。
    pub face_count: usize,
    /// 最大人脸占画面高度的比例（0..1）。
    pub max_face_height_ratio: f32,
}

/// 自动瘦身的安全上限：人物蒙版覆盖率超过该值，说明画面被人挡住大半，
/// 看不到足够的腰腿，自动瘦身容易把肩膀/胸口挤变形。
pub const AUTO_BODY_MAX_COVERAGE: f32 = 0.55;
/// 人脸占画面高度超过该值，视为近景人像（半身/大头照），不自动瘦身。
pub const AUTO_BODY_MAX_FACE_HEIGHT_RATIO: f32 = 0.32;

/// 由预览图 + 人物选区（可为空）生成瘦身计划。
///
/// `composition` 来自人脸检测；`None` 表示调用方拿不到检测结果，此时只做
/// 蒙版覆盖率检查（保持向后兼容）。
pub fn plan_body_shape_with_auto_mask(
    working: &Image16,
    mask: &SubjectMaskParams,
    subject_id: &str,
    style: SlimStyle,
    strength: f32,
    composition: Option<BodyComposition>,
) -> BodyShapePlan {
    plan_body_shape_with_pose(working, mask, subject_id, style, strength, composition, None)
}

fn pose_gate_multiplier(level: Option<RegionGateLevel>) -> f32 {
    match level {
        Some(RegionGateLevel::Full) | None => 1.0,
        Some(RegionGateLevel::Reduced) => 0.45,
        Some(RegionGateLevel::Skip) => 0.0,
    }
}

/// 由预览图 + 人物选区 + MediaPipe Pose 33 点关键点与人体分割生成瘦身计划。
pub fn plan_body_shape_with_pose(
    working: &Image16,
    mask: &SubjectMaskParams,
    subject_id: &str,
    style: SlimStyle,
    strength: f32,
    composition: Option<BodyComposition>,
    pose: Option<&PoseDetectionOutput>,
) -> BodyShapePlan {
    let mut notes: Vec<String> = Vec::new();
    let pose_body = pose.and_then(|p| {
        if p.status == PoseDetectionStatus::Detected {
            p.poses.first()
        } else {
            None
        }
    });

    if let Some(p) = pose {
        if !mask.has_content() && p.status == PoseDetectionStatus::LowConfidence {
            return BodyShapePlan {
                subject_id: subject_id.into(),
                shape: BodyShape::default(),
                confidence: 0.0,
                notes: vec!["人体姿态关键点置信度不足，已跳过自动瘦身以避免误伤背景".into()],
                skipped: true,
                ai_report: Some(crate::ai_engine::execution::AiExecutionReport::skipped(
                    "bodyShape",
                    Some("mediapipe-pose-landmarker-full"),
                    "人体姿态关键点置信度不足",
                    working.width(),
                    working.height(),
                )),
            };
        }
    }
    if let Some(body) = pose_body {
        if !mask.has_content() && !body.usable_for_reshape {
            return BodyShapePlan {
                subject_id: subject_id.into(),
                shape: BodyShape::default(),
                confidence: body.confidence,
                notes: vec![body
                    .unusable_reason
                    .clone()
                    .unwrap_or_else(|| "人体关键部位遮挡或裁切，已跳过自动瘦身".into())],
                skipped: true,
                ai_report: Some(crate::ai_engine::execution::AiExecutionReport::skipped(
                    "bodyShape",
                    Some("mediapipe-pose-landmarker-full"),
                    body.unusable_reason
                        .clone()
                        .unwrap_or_else(|| "人体关键部位遮挡或裁切".into()),
                    working.width(),
                    working.height(),
                )),
            };
        }
    }

    let subject = if mask.has_content() {
        segmentation::build_subject_mask(working, mask)
    } else if let Some(pose_mask) = pose_body.and_then(|b| b.mask.as_ref()) {
        let expected = (working.width() as usize) * (working.height() as usize);
        if pose_mask.alpha.len() == expected {
            notes.push("使用 MediaPipe Pose 人体分割与 33 点姿态关键点驱动".into());
            segmentation::SubjectMask {
                width: working.width(),
                height: working.height(),
                alpha: pose_mask.alpha.clone(),
                source: "mediapipe-pose-mask".into(),
                model_version: "pose_landmarker_full".into(),
                confidence: pose_body.map(|b| b.confidence).unwrap_or(0.8),
            }
        } else {
            segmentation::build_auto_subject_mask(working)
        }
    } else {
        let auto = segmentation::build_auto_subject_mask(working);
        if auto.alpha.iter().all(|value| *value <= 0.05) {
            return BodyShapePlan {
                subject_id: subject_id.into(),
                shape: BodyShape::default(),
                confidence: 0.0,
                notes: vec![
                    "未绘制人物选区，且自动人物识别未找到可用人物；请手绘人物选区后再试".into(),
                ],
                skipped: true,
                ai_report: None,
            };
        }
        if let Some(info) = composition {
            if info.face_count >= 2 {
                return BodyShapePlan {
                    subject_id: subject_id.into(),
                    shape: BodyShape::default(),
                    confidence: 0.0,
                    notes: vec![
                        "检测到多张人脸：自动瘦身只支持单人照片，已跳过；请手绘人物选区后在「瘦身」里手动调整"
                            .into(),
                    ],
                    skipped: true,
                    ai_report: None,
                };
            }
            if info.max_face_height_ratio > AUTO_BODY_MAX_FACE_HEIGHT_RATIO {
                return BodyShapePlan {
                    subject_id: subject_id.into(),
                    shape: BodyShape::default(),
                    confidence: 0.0,
                    notes: vec![
                        "近景人像（人脸占画面较大），身体不可见，已跳过自动瘦身（避免只拍到上半身时被挤变形）；如需瘦身请手绘人物选区"
                            .into(),
                    ],
                    skipped: true,
                    ai_report: None,
                };
            }
        }
        let pixels = (auto.alpha.len() as f32).max(1.0);
        let coverage = auto.alpha.iter().filter(|value| **value > 0.5).count() as f32 / pixels;
        if coverage > AUTO_BODY_MAX_COVERAGE {
            return BodyShapePlan {
                subject_id: subject_id.into(),
                shape: BodyShape::default(),
                confidence: 0.0,
                notes: vec![
                    "人物占满画面大部分区域，看不到足够的腰腿，已跳过自动瘦身（避免只拍到上半身时被挤变形）；如需瘦身请手绘人物选区"
                        .into(),
                ],
                skipped: true,
                ai_report: None,
            };
        }
        notes.push(
            "人物选区由整图人像近似解析自动生成（非手绘）；多人、小人物或复杂背景请改用手绘人物选区"
                .into(),
        );
        auto
    };
    let alpha = subject.alpha.clone();
    let analysis = analyze_body(subject_id, &alpha, working.width(), working.height(), &[]);
    if precheck_body_plan(&analysis, &BodyShape::default()).is_err() && !analysis.detected {
        let mut all = notes;
        all.extend(analysis.notes.iter().cloned());
        return BodyShapePlan {
            subject_id: analysis.subject_id.clone(),
            shape: BodyShape::default(),
            confidence: analysis.confidence,
            notes: all,
            skipped: true,
            ai_report: None,
        };
    }
    let (mut shape, mut plan_notes) = plan_body_slim(&analysis, style, strength);
    if let Some(body) = pose_body {
        let torso_mul = pose_gate_multiplier(body.region_gates.get("torso").map(|g| g.level));
        let arms_mul = pose_gate_multiplier(
            body.region_gates
                .get("leftArm")
                .or_else(|| body.region_gates.get("rightArm"))
                .map(|g| g.level),
        );
        let legs_mul = pose_gate_multiplier(
            body.region_gates
                .get("leftLeg")
                .or_else(|| body.region_gates.get("rightLeg"))
                .map(|g| g.level),
        );
        shape.waist *= torso_mul;
        shape.hips *= torso_mul;
        shape.shoulders *= arms_mul;
        shape.arms *= arms_mul;
        shape.thighs *= legs_mul;
        shape.calves *= legs_mul;
        shape.legs *= legs_mul;
    }
    notes.append(&mut plan_notes);
    if shape.is_neutral() {
        notes.extend(analysis.notes.iter().cloned());
    }
    let ai_report = if let Some(p) = pose {
        if p.status == PoseDetectionStatus::Detected {
            Some(crate::ai_engine::execution::AiExecutionReport::applied(
                "bodyShape",
                "mediapipe-pose-landmarker-full",
                "full-v1",
                p.elapsed_ms,
                working.width(),
                working.height(),
                (working.width() as u64) * (working.height() as u64),
            ))
        } else {
            Some(crate::ai_engine::execution::AiExecutionReport::skipped(
                "bodyShape",
                Some("mediapipe-pose-landmarker-full"),
                p.reason.clone().unwrap_or_else(|| "未检测到人体".into()),
                working.width(),
                working.height(),
            ))
        }
    } else {
        Some(crate::ai_engine::execution::AiExecutionReport::fallback(
            "bodyShape",
            None,
            "使用人物轮廓方案（未传入 Pose 结果）",
            working.width(),
            working.height(),
            (working.width() as u64) * (working.height() as u64),
        ))
    };
    BodyShapePlan {
        subject_id: analysis.subject_id.clone(),
        shape,
        confidence: analysis.confidence,
        notes,
        skipped: shape.is_neutral(),
        ai_report,
    }
}
