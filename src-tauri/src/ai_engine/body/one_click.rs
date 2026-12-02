//! 一键精修的瘦身计划（命令层与集成测试共用）。
//!
//! 没有手绘人物选区时，回退到阶段 4 的自动人物蒙版（整图人像近似解析），
//! 让「一键精修」不必先手动画整个人也能瘦身；并在 notes 里如实标注来源。

use serde::Serialize;

use crate::ai_engine::body::ai_slim::{plan_body_slim, precheck_body_plan};
use crate::ai_engine::body::analysis::analyze_body;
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
}

/// 由预览图 + 人物选区（可为空）生成瘦身计划。
pub fn plan_body_shape_with_auto_mask(
    working: &Image16,
    mask: &SubjectMaskParams,
    subject_id: &str,
    style: SlimStyle,
    strength: f32,
) -> BodyShapePlan {
    let mut notes: Vec<String> = Vec::new();
    let subject = if mask.has_content() {
        segmentation::build_subject_mask(working, mask)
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
        };
    }
    let (shape, mut plan_notes) = plan_body_slim(&analysis, style, strength);
    notes.append(&mut plan_notes);
    if shape.is_neutral() {
        notes.extend(analysis.notes.iter().cloned());
    }
    BodyShapePlan {
        subject_id: analysis.subject_id.clone(),
        shape,
        confidence: analysis.confidence,
        notes,
        skipped: shape.is_neutral(),
    }
}
