//! 阶段 3 困难/失败场景取证：戴眼镜、强光、低光的真实照片。
//!
//! 运行：`cargo test --test stage3_failure_scenarios -- --nocapture`
//!
//! 素材来自 `test-assets/skin-v3/real/`（被 .gitignore 排除，缺失自动跳过）：
//! - `glasses-*.jpg`：戴眼镜，检验眼镜框/镜片反光是否被破坏，以及低覆盖率时的降级提示；
//! - `hardlight-06-rice.jpg`：强光，检验补光高光保护与结构伪影；
//! - `lowlight-profile-12-gnuckx.jpg`：暗光侧脸，检验逆光补光与低光下的美肤。
//!
//! 输出 `docs/assets/ai_suite/stage3/failure/<name>_orig_vs_effect.png`（2 联图）。
//! 这是结构指标 + 状态取证，**不是**人工视觉验收结论。

use std::path::PathBuf;

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{EditParams, RelightModeKind};
use lumi_retouch_lib::image_engine::pipeline;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn real_dir() -> PathBuf {
    repo_root().join("test-assets/skin-v3/real")
}

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/ai_suite/stage3/failure")
}

struct Loaded {
    name: String,
    image: Image16,
    faces: Vec<FaceFrame>,
}

fn load(file_name: &str) -> Option<Loaded> {
    let path = real_dir().join(file_name);
    if !path.is_file() {
        println!("跳过 {file_name}：素材缺失（{}）", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let detected = FaceEngine::default()
        .detect(&yunet_path(), &image, w, h, &mut |_, _| {})
        .ok()?;
    let faces: Vec<FaceFrame> = detected
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, w, h))
        .collect();
    if faces.is_empty() {
        println!("跳过 {file_name}：未检测到人脸");
        return None;
    }
    Some(Loaded {
        name: path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default(),
        image,
        faces,
    })
}

fn save_strip(orig: &Image16, effect: &Image16, center: Option<(i32, i32)>, path: &PathBuf) {
    const CROP: i32 = 440;
    let (w, h) = orig.dimensions();
    let (cx, cy) = center.unwrap_or((w as i32 / 2, h as i32 / 2));
    let x0 = (cx - CROP / 2).clamp(0, (w as i32 - CROP).max(0));
    let y0 = (cy - CROP / 2).clamp(0, (h as i32 - CROP).max(0));
    let crop_w = CROP.min(w as i32).max(1) as u32;
    let crop_h = CROP.min(h as i32).max(1) as u32;
    let crop_w = crop_w.min(w - x0 as u32).max(1);
    let crop_h = crop_h.min(h - y0 as u32).max(1);
    let mut strip: Image16 =
        image::ImageBuffer::from_pixel(crop_w * 2, crop_h, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..crop_h {
        for x in 0..crop_w {
            strip.put_pixel(x, y, *orig.get_pixel(x0 as u32 + x, y0 as u32 + y));
            strip.put_pixel(
                crop_w + x,
                y,
                *effect.get_pixel(x0 as u32 + x, y0 as u32 + y),
            );
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create out dir");
    }
    image::DynamicImage::ImageRgba16(strip)
        .save(path)
        .expect("save strip");
}

fn face_center(faces: &[FaceFrame], w: u32, h: u32) -> Option<(i32, i32)> {
    let face = faces.first()?;
    let cx = ((face.x + face.width * 0.5) * w as f32).round() as i32;
    let cy = ((face.y + face.height * 0.55) * h as f32).round() as i32;
    Some((cx, cy))
}

struct Outcome {
    name: String,
    faces: usize,
    coverage: f32,
    coverage_scale: f32,
    face_notes: Vec<String>,
    teeth_detected: bool,
    teeth_pixels: usize,
    teeth_skipped: Option<String>,
    relight_highlights: Option<u64>,
    relight_skin_delta: Option<f32>,
    introduced_edges: u64,
    blockiness: f32,
    artifact_warnings: Vec<String>,
}

fn run_case(file_name: &str, params: &EditParams) -> Option<Outcome> {
    let loaded = load(file_name)?;
    let (rendered, report) = pipeline::render_with_report(
        &loaded.image,
        params,
        &loaded.faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("render");

    let (w, h) = loaded.image.dimensions();
    let face = report.faces.first();
    let artifacts = report.artifacts.as_ref().expect("非中性参数应产生伪影报告");

    let outcome = Outcome {
        name: loaded.name.clone(),
        faces: report.faces.len(),
        coverage: face.map(|f| f.skin_coverage).unwrap_or(0.0),
        coverage_scale: face.map(|f| f.coverage_scale).unwrap_or(1.0),
        face_notes: face.map(|f| f.notes.clone()).unwrap_or_default(),
        teeth_detected: face.map(|f| f.teeth_detected).unwrap_or(false),
        teeth_pixels: face.map(|f| f.teeth_pixels).unwrap_or(0),
        teeth_skipped: face.and_then(|f| f.teeth_skipped.clone()),
        relight_highlights: report
            .relight
            .as_ref()
            .map(|r| r.protected_highlights as u64),
        relight_skin_delta: report.relight.as_ref().map(|r| r.skin_mean_delta),
        introduced_edges: artifacts.introduced_edge_pixels,
        blockiness: artifacts.blockiness_ratio,
        artifact_warnings: artifacts.warnings.clone(),
    };

    println!(
        "{}: faces={} coverage={:.3} scale={:.3} teeth={} ({}px, skip={:?}) relight_highlights={:?} skinΔ={:?} introduced={} blockiness={:.3} warnings={:?}",
        outcome.name,
        outcome.faces,
        outcome.coverage,
        outcome.coverage_scale,
        outcome.teeth_detected,
        outcome.teeth_pixels,
        outcome.teeth_skipped,
        outcome.relight_highlights,
        outcome.relight_skin_delta,
        outcome.introduced_edges,
        outcome.blockiness,
        outcome.artifact_warnings,
    );
    if !outcome.face_notes.is_empty() {
        println!("   notes={:?}", outcome.face_notes);
    }

    let strip = out_dir().join(format!("{}_orig_vs_effect.png", outcome.name));
    save_strip(
        &loaded.image,
        &rendered,
        face_center(&loaded.faces, w, h),
        &strip,
    );
    Some(outcome)
}

/// 戴眼镜：不应被当成牙齿/被磨平镜框；覆盖率低时要如实降级并给出原因。
#[test]
fn glasses_scenarios_degrade_honestly_and_keep_structure() {
    let params = EditParams {
        neutral_gray: 60.0,
        teeth_whiten: 80.0,
        ..Default::default()
    };

    let frontal = run_case("glasses-frontal-11-bangladesh.jpg", &params);
    let elderly = run_case("glasses-elderly-16-rooster.jpg", &params);

    let mut checked = 0usize;
    for outcome in [frontal, elderly].into_iter().flatten() {
        checked += 1;
        // 眼镜框是强边缘：结构扫描不应把它当成「新接缝」。
        assert!(
            outcome.introduced_edges < 64,
            "{}: 新增强边缘过多 introduced={}",
            outcome.name,
            outcome.introduced_edges
        );
        assert!(
            outcome.blockiness < 1.35,
            "{}: 出现块状伪影 blockiness={}",
            outcome.name,
            outcome.blockiness
        );
        // 牙齿要么检出并有像素，要么明确给出跳过原因，不允许「检出但 0 像素」。
        if outcome.teeth_detected {
            assert!(
                outcome.teeth_pixels > 0,
                "{}: 检出牙齿但 0 像素",
                outcome.name
            );
        } else {
            assert!(
                outcome.teeth_skipped.is_some(),
                "{}: 未检出却没有原因",
                outcome.name
            );
        }
        // 覆盖率低时必须降级并写原因（眼镜/侧脸场景常见）。
        if outcome.coverage < 0.30 {
            assert!(
                outcome.coverage_scale < 0.999,
                "{}: 覆盖率 {:.3} 但未降级",
                outcome.name,
                outcome.coverage
            );
            assert!(
                outcome
                    .face_notes
                    .iter()
                    .any(|note| note.contains("皮肤区域占比较低")),
                "{}: 降级未写原因",
                outcome.name
            );
        }
    }
    assert!(checked > 0, "至少应验证一张戴眼镜真实照片");
}

/// 强光：补光要保护高光（有跳过/限幅计数），结构扫描不报接缝。
#[test]
fn hardlight_relight_protects_highlights() {
    let params = EditParams {
        neutral_gray: 40.0,
        relight_mode: RelightModeKind::Natural,
        relight_amount: 60.0,
        ..Default::default()
    };

    let Some(outcome) = run_case("hardlight-06-rice.jpg", &params) else {
        return;
    };
    let highlights = outcome.relight_highlights.expect("natural 补光应产生报告");
    assert!(highlights > 0, "强光照片应有高光保护计数");
    assert!(outcome.introduced_edges < 64, "强光补光不应产生硬接缝");
    assert!(
        outcome
            .artifact_warnings
            .iter()
            .all(|warning| !warning.contains("接缝")),
        "强光照片被判定为接缝：{:?}",
        outcome.artifact_warnings
    );
}

/// 暗光侧脸：逆光补光应真实执行且皮肤区改动受控；结构扫描不报接缝。
#[test]
fn lowlight_profile_backlight_is_controlled() {
    let params = EditParams {
        skin_smooth: 60.0,
        relight_mode: RelightModeKind::Backlight,
        relight_amount: 50.0,
        ..Default::default()
    };

    let Some(outcome) = run_case("lowlight-profile-12-gnuckx.jpg", &params) else {
        return;
    };
    let highlights = outcome
        .relight_highlights
        .expect("backlight 补光应产生报告");
    assert!(highlights > 0, "暗光照片应有高光保护计数");
    let skin_delta = outcome
        .relight_skin_delta
        .expect("backlight 应报告皮肤区变化");
    assert!(skin_delta <= 0.06, "逆光补光对皮肤区改动超限：{skin_delta}");
    assert!(outcome.introduced_edges < 64, "暗光补光不应产生硬接缝");
}
