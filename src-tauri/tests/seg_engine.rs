//! Segmentation Engine 集成测试（阶段 1 基础设施）。
//!
//! 这些测试只验证「能力诚实性」与「真实可用任务」：
//! - 缺失任务必须返回显式降级与空蒙版，禁止伪造分割结果；
//! - 皮肤解析必须真的产出非空蒙版，且在模型缺失时如实标注 degraded；
//! - 人脸检测在缺少引擎/模型时给出降级而不是 panic 或假框。

use std::path::PathBuf;

use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, NormPoint};
use lumi_retouch_lib::ai_engine::segmentation::engine::{
    capabilities, run, SegContext, SegDegrade, SegProvider, SegTask,
};
use lumi_retouch_lib::ai_engine::skin_segmentation;
use lumi_retouch_lib::image_engine::buffer::Image16;
use lumi_retouch_lib::image_engine::cancel::CancelToken;

fn skin_image(width: u32, height: u32) -> Image16 {
    let mut image = Image16::new(width, height);
    for y in 0..height {
        for x in 0..width {
            // 典型肤色（sRGB 230/190/170），避免灰底被几何肤色门控整片拒绝。
            let pixel = image::Rgba([59110u16, 48830u16, 43690u16, 65535u16]);
            image.put_pixel(x, y, pixel);
        }
    }
    image
}

/// 320×240 上的合成人脸：5 点按 YuNet 顺序（右眼/左眼/鼻尖/右嘴角/左嘴角）。
fn synthetic_face(width: u32, height: u32) -> FaceFrame {
    let _ = (width, height);
    FaceFrame {
        id: 1,
        uuid: "test-face".into(),
        score: 0.95,
        x: 0.25,
        y: 0.15,
        width: 0.5,
        height: 0.65,
        landmarks: vec![
            NormPoint { x: 0.36, y: 0.34 },
            NormPoint { x: 0.64, y: 0.34 },
            NormPoint { x: 0.50, y: 0.45 },
            NormPoint { x: 0.43, y: 0.56 },
            NormPoint { x: 0.57, y: 0.56 },
        ],
        dense: None,
        level3: None,
    }
}

#[test]
fn capability_table_is_honest() {
    let caps = capabilities();
    assert_eq!(caps.len(), 6);
    for cap in &caps {
        match cap.task {
            SegTask::FaceDetect | SegTask::SkinParsing => {
                assert!(cap.available, "{:?} 应该可用", cap.task);
                assert!(cap.reason.is_none());
                assert!(!cap.providers.is_empty());
            }
            SegTask::Person | SegTask::Sky | SegTask::Teeth | SegTask::Object => {
                assert!(!cap.available, "{:?} 不得标记为可用", cap.task);
                let reason = cap.reason.expect("缺失任务必须说明原因");
                assert!(!reason.is_empty());
            }
        }
    }
}

#[test]
fn missing_tasks_degrade_without_fake_masks() {
    let image = skin_image(160, 120);
    let cancel = CancelToken::default();
    let ctx = SegContext {
        image: &image,
        faces: None,
        manual: None,
        face_engine: None,
        face_model_path: None,
        cancel: &cancel,
    };
    for task in [
        SegTask::Person,
        SegTask::Sky,
        SegTask::Teeth,
        SegTask::Object,
    ] {
        let output = run(task, &ctx).expect("缺失任务应返回 Ok + 降级，而不是报错");
        assert_eq!(output.task, task);
        assert!(
            matches!(output.degraded, Some(SegDegrade::ModelUnavailable { .. })),
            "{:?} 必须显式降级",
            task
        );
        assert_eq!(
            output.quality.active_pixels, 0,
            "{:?} 不得返回伪造蒙版",
            task
        );
        assert!(output.boxes.is_empty());
        assert!(output.provider.is_none(), "缺失任务不得标注 provider");
    }
}

#[test]
fn face_detect_without_engine_degrades() {
    let image = skin_image(160, 120);
    let cancel = CancelToken::default();
    let ctx = SegContext {
        image: &image,
        faces: None,
        manual: None,
        face_engine: None,
        face_model_path: None,
        cancel: &cancel,
    };
    let output = run(SegTask::FaceDetect, &ctx).unwrap();
    assert!(matches!(
        output.degraded,
        Some(SegDegrade::ModelUnavailable {
            task: SegTask::FaceDetect,
            ..
        })
    ));
    assert!(output.boxes.is_empty());
}

#[test]
fn skin_parsing_requires_face_geometry() {
    let image = skin_image(160, 120);
    let cancel = CancelToken::default();
    let ctx = SegContext {
        image: &image,
        faces: None,
        manual: None,
        face_engine: None,
        face_model_path: None,
        cancel: &cancel,
    };
    let error = run(SegTask::SkinParsing, &ctx).unwrap_err();
    let text = error.to_string();
    assert!(text.contains("皮肤解析需要人脸"), "实际错误：{text}");
}

#[test]
fn skin_parsing_returns_real_mask_and_reports_model_state() {
    let image = skin_image(320, 240);
    let cancel = CancelToken::default();
    let faces = vec![synthetic_face(320, 240)];
    let ctx = SegContext {
        image: &image,
        faces: Some(&faces),
        manual: None,
        face_engine: None,
        face_model_path: None,
        cancel: &cancel,
    };
    let output = run(SegTask::SkinParsing, &ctx).expect("皮肤解析应成功");
    assert_eq!(output.task, SegTask::SkinParsing);
    assert!(
        output.quality.active_pixels > 0,
        "皮肤解析必须产出非空蒙版（实际 coverage={}）",
        output.quality.coverage
    );
    assert!(output.quality.coverage > 0.0);
    assert!(output.quality.components >= 1);
    assert!(output.mask.width > 0 && output.mask.height > 0);
    // 语义模型可用时 provider 必须是真实的 MediaPipe；否则必须显式降级为几何近似。
    match output.degraded {
        None => assert_eq!(output.provider, Some(SegProvider::MediaPipeSelfie)),
        Some(SegDegrade::ModelUnavailable { hint, .. }) => {
            assert!(hint.contains("几何近似"), "降级说明必须如实：{hint}");
            assert!(output.provider.is_none());
        }
        Some(other) => panic!("意外降级：{other:?}"),
    }
    // 本机模型状态必须与降级标注一致。
    assert_eq!(
        skin_segmentation::model_available(),
        output.degraded.is_none()
    );
}

#[test]
fn context_reports_paths_without_touching_files() {
    // 冒烟：把不存在的模型路径传进去，FaceDetect 必须给降级而不是 panic。
    let image = skin_image(64, 64);
    let cancel = CancelToken::default();
    let missing = PathBuf::from("/nonexistent/yunet.onnx");
    let ctx = SegContext {
        image: &image,
        faces: None,
        manual: None,
        face_engine: None,
        face_model_path: Some(&missing),
        cancel: &cancel,
    };
    let output = run(SegTask::FaceDetect, &ctx).unwrap();
    assert!(output.degraded.is_some());
    let _ = SegTask::FaceDetect.id();
}
