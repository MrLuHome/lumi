use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use lumi_retouch_lib::ai_engine::body::constraints::fold_report;
use lumi_retouch_lib::ai_engine::body::deformation::{
    build_field_with_pose, build_field_with_protection,
};
use lumi_retouch_lib::ai_engine::body::one_click::{
    plan_body_shape_with_auto_mask, plan_body_shape_with_pose,
};
use lumi_retouch_lib::ai_engine::body::pose::{MediaPipePoseProvider, PoseProvider};
use lumi_retouch_lib::ai_engine::perception_worker::{
    spawn_background_startup, PerceptionRuntime, PoseOptions,
};
use lumi_retouch_lib::ai_engine::segmentation;
use lumi_retouch_lib::face_reshape::ai_slim::SlimStyle;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BodyAdjust, SubjectMaskParams};
use lumi_retouch_lib::image_engine::PREVIEW_MAX_EDGE;

#[test]
fn real_body_photos_pose_vs_contour_benchmark() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().unwrap();
    let res_dir = manifest.join("resources");
    let worker_bin = res_dir.join("perception_worker/perception_worker");
    assert!(worker_bin.is_file(), "缺少 perception_worker 可执行文件");

    let runtime = Arc::new(PerceptionRuntime::new());
    spawn_background_startup(Arc::clone(&runtime), res_dir, false);
    for _ in 0..80 {
        if runtime.pool().is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    runtime.pool().expect("PerceptionRuntime 启动超时");
    let provider = MediaPipePoseProvider::new(Arc::clone(&runtime));

    for rel in [
        "test-assets/ai-suite/body_standing_01.jpg",
        "test-assets/ai-suite/body_rice_planting_01.jpg",
    ] {
        let photo_path = root.join(rel);
        assert!(photo_path.is_file(), "缺少真实身材测试图: {}", photo_path.display());
        let decoded = decoder::decode(&photo_path).unwrap();
        let working = fit_within(&decoded.image, PREVIEW_MAX_EDGE);
        let (w, h) = working.dimensions();
        let mask = SubjectMaskParams::default();

        // 1. Old contour-only plan
        let t_old = Instant::now();
        let old_plan = plan_body_shape_with_auto_mask(
            &working,
            &mask,
            "subject-0",
            SlimStyle::Refined,
            75.0,
            None,
        );
        let old_ms = t_old.elapsed().as_millis();

        // 2. New MediaPipe Pose + Segmentation plan
        let t_pose = Instant::now();
        let pose_out = provider
            .detect(
                &working,
                PoseOptions {
                    output_segmentation_mask: true,
                    ..PoseOptions::default()
                },
            )
            .expect("MediaPipe Pose 推理失败");
        let new_plan = plan_body_shape_with_pose(
            &working,
            &mask,
            "subject-0",
            SlimStyle::Refined,
            75.0,
            None,
            Some(&pose_out),
        );
        let new_ms = t_pose.elapsed().as_millis();

        let auto_mask = segmentation::build_auto_subject_mask(&working);
        let adjust = BodyAdjust {
            subject_id: "subject-0".into(),
            enabled: true,
            shape: new_plan.shape,
            anchors: vec![],
            strokes: vec![],
            mask_strokes: vec![],
        };
        let (old_field, _) = build_field_with_protection(w, h, &auto_mask.alpha, &adjust, None);
        let (new_field, _) = build_field_with_pose(
            w,
            h,
            &auto_mask.alpha,
            &adjust,
            None,
            pose_out.poses.first(),
        );
        let old_fold = fold_report(&old_field);
        let new_fold = fold_report(&new_field);

        eprintln!(
            "[BodyBenchmark] {} ({}x{}): old_skipped={} ({}ms, folds={}) | pose_status={:?}, pose_usable={:?}, new_skipped={} ({}ms, folds={})",
            rel,
            w,
            h,
            old_plan.skipped,
            old_ms,
            old_fold.folded_cells,
            pose_out.status,
            pose_out.poses.first().map(|p| p.usable_for_reshape),
            new_plan.skipped,
            new_ms,
            new_fold.folded_cells
        );
        assert_eq!(new_fold.folded_cells, 0, "Pose 形变场不应产生折叠");
    }
}
