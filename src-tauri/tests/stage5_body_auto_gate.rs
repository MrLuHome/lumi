//! 阶段 5 补充验收：自动瘦身（无手绘人物选区时的回退）必须按画面构成把关。
//!
//! 真实问题：一键精修对「近景人像/大头照」也会套用自动瘦身计划，人物蒙版
//! 几乎占满画面时腰腿不可见，强行瘦会把肩膀/胸口挤变形。这里用真实照片验证：
//! - 全身照：自动瘦身正常生效；
//! - 近景人像（人脸占画面很高）：跳过并给出原因；
//! - 多人照片：自动瘦身只支持单人，跳过并提示手绘选区；
//! - 调用方拿不到人脸信息（`None`）时保持旧行为（只看蒙版覆盖率）。

use std::path::Path;

use lumi_retouch_lib::ai_engine::body::one_click::{
    plan_body_shape_with_auto_mask, BodyComposition,
};
use lumi_retouch_lib::face_reshape::ai_slim::SlimStyle;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::SubjectMaskParams;

fn load(relative: &str) -> Option<Image16> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../test-assets")
        .join(relative);
    if !path.is_file() {
        return None;
    }
    Some(fit_within(&decoder::decode(&path).ok()?.image, 1600))
}

#[test]
fn auto_body_gate_follows_photo_composition() {
    let Some(full_body) = load("ai-suite/body_standing_01.jpg") else {
        eprintln!("素材缺失，跳过");
        return;
    };
    let plan = plan_body_shape_with_auto_mask(
        &full_body,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        Some(BodyComposition {
            face_count: 1,
            // 全身照：人脸约占画面高度 9%（阶段 4 实测）。
            max_face_height_ratio: 0.094,
        }),
    );
    assert!(!plan.skipped, "全身照应允许自动瘦身");
    assert_eq!(plan.shape.shoulders, -3.0, "自然档肩膀 -3%");
    assert!(
        plan.notes.iter().any(|note| note.contains("自动生成")),
        "应如实标注自动人物选区"
    );

    let Some(portrait) = load("skin-v3/real/normal-frontal-01-rainer.jpg") else {
        eprintln!("素材缺失，跳过近景用例");
        return;
    };
    let close = plan_body_shape_with_auto_mask(
        &portrait,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        Some(BodyComposition {
            face_count: 1,
            // 半身近景：人脸约占画面高度 60%。
            max_face_height_ratio: 0.595,
        }),
    );
    assert!(close.skipped, "近景人像不应自动瘦身");
    assert!(
        close
            .notes
            .iter()
            .any(|note| note.contains("近景") && note.contains("手绘")),
        "近景跳过原因应说明避免上半身变形，并给出解决方式：{:?}",
        close.notes
    );

    let Some(crowd) = load("ai-suite/passerby_street_01.jpg") else {
        eprintln!("素材缺失，跳过多人的用例");
        return;
    };
    let many = plan_body_shape_with_auto_mask(
        &crowd,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        Some(BodyComposition {
            face_count: 15,
            max_face_height_ratio: 0.12,
        }),
    );
    assert!(many.skipped, "多人照片不应自动瘦身");
    assert!(
        many.notes.iter().any(|note| note.contains("多张人脸")),
        "多人跳过原因应说明只支持单人：{:?}",
        many.notes
    );

    // 拿不到人脸信息时保持旧行为：只看蒙版覆盖率，全身照仍可瘦。
    let fallback = plan_body_shape_with_auto_mask(
        &full_body,
        &SubjectMaskParams::default(),
        "subject-1",
        SlimStyle::Natural,
        100.0,
        None,
    );
    assert!(!fallback.skipped, "无构成信息时保持旧行为");
}
