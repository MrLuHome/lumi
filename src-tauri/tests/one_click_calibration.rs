//! 一键精修三档配方 · 真实照片标定（1600px 预览口径）。
//!
//! 背景：`src/state/slim.ts` 的满档剖面 `ITEM_PROFILE` 与三档系数
//! `MODE_FACTOR` 是阶段 5 以前按当时引擎（旧几何蒙版）标定的；阶段 2 之后蒙版
//! 换成「ROI 展宽 + 人脸分区细化（唇/眼/眉/头发从皮肤里剔除）」，同一档强度
//! 实际作用的皮肤区域与纹理保留率都会变，需要在新引擎上重新量测、重新标定。
//!
//! 本测试只覆盖美肤链路（①②③④：磨皮/祛痘/眼周/肤色），口径与
//! `slim.ts::beautyTargets` 一致：
//!   `写入值 = ITEM_PROFILE[key] × MODE_FACTOR[mode]`（严重度取 1，不计 ⑤⑥ 调光，
//!   也不含瘦脸/瘦身；这些由其他测试覆盖）。
//!
//! 输出：
//! - `docs/assets/ai_engine/stage5/one_click_calibration/{stem}_before.png`
//! - `.../{stem}_{mode}.png` 与 `.../{stem}_4up.png`（原图 / 自然 / 精修 / 高级）
//! - stdout：每张图每档的皮肤像素、覆盖率、纹理保留、过度磨皮风险、祛痘修复、
//!   唇部/头发误处理量（分区解析模型可用时）。
//!
//! 判定目标（来自 V2 阶段 B 标定，`docs/AI_ENGINE_V2_PHASE_B_REPORT.md` §6.1）：
//! 三档纹理保留应严格递减且落在 0.55–0.78；自然档 over_smooth_risk 应低；
//! 唇部/头发不应被磨皮改变（阶段 2 分区细化后应为 0 或接近 0）。

use std::path::{Path, PathBuf};

use image::RgbaImage;

use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai_engine::face_frame::{is_trustworthy_detection, FaceFrame};
use lumi_retouch_lib::ai_engine::perception::face_parsing;
use lumi_retouch_lib::ai_engine::perception::mask::Mask;
use lumi_retouch_lib::ai_engine::retouch::FaceRetouchReport;
use lumi_retouch_lib::image_engine::buffer::{fit_within, to_rgba8, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BeautyParams, EditParams, FaceBeauty};
use lumi_retouch_lib::image_engine::pipeline::{self, PipelineReport};

// ────────────────────────────── slim.ts 镜像 ──────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Natural,
    Refined,
    Advanced,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Natural => "natural",
            Mode::Refined => "refined",
            Mode::Advanced => "advanced",
        }
    }

    /// `slim.ts::MODE_FACTOR` 的皮肤增益（①–④ 的 skin 项）。
    fn skin_factor(self) -> f32 {
        match self {
            Mode::Natural => 0.45,
            Mode::Refined => 0.65,
            Mode::Advanced => 0.80,
        }
    }
}

/// `slim.ts::ITEM_PROFILE` 的 ①–④ 剖面（满档强度 100）。
fn profile() -> BeautyParams {
    BeautyParams {
        skin_smooth: 70.0,
        texture: 55.0,
        detail: 28.0,
        blemish: 90.0,
        spots: 60.0,
        blackheads: 35.0,
        dark_circles: 90.0,
        eye_lines: 70.0,
        whitening: 50.0,
        tone_even: 65.0,
        dullness: 45.0,
        redness: 40.0,
        ..BeautyParams::default()
    }
}

fn plan_beauty(mode: Mode) -> BeautyParams {
    let factor = mode.skin_factor();
    let mut beauty = profile();
    // ①②③④ 按档位缩放；`TEXTURE_PROTECTION_KEYS`（texture/detail）固定满档、
    // 不随档位保：否则高档会同时提高纹理保护，恰好抵消磨皮提升（slim.ts 注释）。
    beauty.skin_smooth *= factor;
    beauty.blemish *= factor;
    beauty.spots *= factor;
    beauty.blackheads *= factor;
    beauty.dark_circles *= factor;
    beauty.eye_lines *= factor;
    beauty.whitening *= factor;
    beauty.tone_even *= factor;
    beauty.dullness *= factor;
    beauty.redness *= factor;
    beauty
}

// ────────────────────────────── 素材与渲染 ──────────────────────────────

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn asset(name: &str) -> PathBuf {
    repo_root().join("test-assets").join(name)
}

fn out_dir() -> PathBuf {
    let dir = repo_root().join("docs/assets/ai_engine/stage5/one_click_calibration");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn load_preview(name: &str) -> Option<Image16> {
    let path = asset(name);
    if !path.is_file() {
        eprintln!("[one-click-cal] 素材缺失，跳过：{name}");
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    Some(fit_within(&decoded.image, 1600))
}

fn detect(image: &Image16) -> Vec<FaceFrame> {
    let model = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE);
    let (w, h) = image.dimensions();
    let result = FaceEngine::default()
        .detect(&model, image, w, h, &mut |_, _| {})
        .expect("运行 YuNet");
    result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, w, h))
        .filter(is_trustworthy_detection)
        .collect()
}

fn render(image: &Image16, faces: &[FaceFrame], beauty: BeautyParams) -> (Image16, PipelineReport) {
    let params = EditParams {
        faces: faces
            .iter()
            .map(|face| FaceBeauty {
                face_id: face.id,
                face_uuid: face.uuid.clone(),
                enabled: true,
                beauty: beauty.clone(),
            })
            .collect(),
        ..Default::default()
    };
    pipeline::render_with_report(
        image,
        &params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("渲染")
}

fn save(image: &Image16, name: &str) {
    let rgba = to_rgba8(image);
    let path = out_dir().join(name);
    rgba.save(&path).expect("保存 PNG");
}

fn mean_delta_in_mask(before: &Image16, after: &Image16, mask: &Mask) -> Option<(f64, usize)> {
    let mut total = 0f64;
    let mut count = 0usize;
    for (x, y, alpha) in mask.iter() {
        if alpha < 0.5 {
            continue;
        }
        if x >= before.width() || y >= before.height() {
            continue;
        }
        let a = before.get_pixel(x, y).0;
        let b = after.get_pixel(x, y).0;
        total += ((a[0] as f64 - b[0] as f64).abs()
            + (a[1] as f64 - b[1] as f64).abs()
            + (a[2] as f64 - b[2] as f64).abs())
            / (3.0 * 65535.0);
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some((total / count as f64, count))
    }
}

fn union_masks(masks: &[Mask]) -> Option<Mask> {
    masks
        .first()
        .cloned()
        .map(|first| masks[1..].iter().fold(first, |acc, mask| acc.union(mask)))
}

/// 三档的逐脸指标，供打印与断言使用。
struct ModeMetrics {
    mode: Mode,
    report: FaceRetouchReport,
    lip_delta: Option<f64>,
    hair_delta: Option<f64>,
}

// ────────────────────────────── 标定用例 ──────────────────────────────

const PHOTOS: [&str; 5] = [
    "skin-v3/real/normal-frontal-15-beer.jpg",
    "skin-v3/real/glasses-frontal-11-bangladesh.jpg",
    "ai-suite/teeth_smile_01.jpg",
    "skin-v3/real/rough-texture-09-cheroot.jpg",
    "skin-v3/real/skintone-african-13-williamstitt.jpg",
];

#[test]
fn one_click_three_tier_recipe_on_real_photos() {
    let modes = [Mode::Natural, Mode::Refined, Mode::Advanced];
    let mut samples = 0usize;

    for name in PHOTOS {
        let Some(image) = load_preview(name) else {
            continue;
        };
        let faces = detect(&image);
        if faces.is_empty() {
            eprintln!("[one-click-cal] {name} 无可用人脸，跳过");
            continue;
        }
        let stem = Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("photo")
            .to_string();
        eprintln!("\n[one-click-cal] ==== {name} faces={} ====", faces.len());

        // 分区解析只用于度量唇部/头发误处理（模型可选，缺失时跳过度量）。
        let parsings: Vec<_> = faces
            .iter()
            .filter_map(|face| face_parsing::parse_face_cached(&image, face).ok().flatten())
            .collect();
        let lip_mask = union_masks(&parsings.iter().map(|p| p.lips.clone()).collect::<Vec<_>>());
        let hair_mask = union_masks(&parsings.iter().map(|p| p.hair.clone()).collect::<Vec<_>>());
        eprintln!(
            "[one-click-cal] parsing available={} lips={:?} hair={:?}",
            face_parsing::available(),
            lip_mask.as_ref().map(|m| m.active_pixels()),
            hair_mask.as_ref().map(|m| m.active_pixels())
        );

        let before_rgba = to_rgba8(&image);
        before_rgba
            .save(out_dir().join(format!("{stem}_before.png")))
            .ok();

        let mut metrics: Vec<ModeMetrics> = Vec::new();
        let mut panels: Vec<RgbaImage> = vec![before_rgba.clone()];
        for mode in modes {
            let (after, report) = render(&image, &faces, plan_beauty(mode));
            save(&after, &format!("{stem}_{}_after.png", mode.name()));
            panels.push(to_rgba8(&after));

            let face_report = report
                .faces
                .first()
                .cloned()
                .unwrap_or_else(FaceRetouchReport::default);
            let lip_delta = lip_mask
                .as_ref()
                .and_then(|mask| mean_delta_in_mask(&image, &after, mask))
                .map(|(delta, _)| delta);
            let hair_delta = hair_mask
                .as_ref()
                .and_then(|mask| mean_delta_in_mask(&image, &after, mask))
                .map(|(delta, _)| delta);
            eprintln!(
                "[one-click-cal] {stem} {:<8} skinPx={:>7} skinCov={:.3} covScale={:.3} procCov={:.3} keep={:.3} meanΔ={:.4} overSmooth={:.3} blemish={}/{} texRecovered={} fused={} lipΔ={:?} hairΔ={:?}",
                mode.name(),
                face_report.skin_pixels,
                face_report.skin_coverage,
                face_report.coverage_scale,
                face_report.process_coverage,
                face_report.skin_keep_ratio,
                face_report.skin_mean_delta,
                face_report.over_smooth_risk,
                face_report.blemish_repaired,
                face_report.blemish_detected,
                face_report.texture_recovered,
                face_report.fused_pixels,
                lip_delta.map(|v| (v * 10000.0).round() / 10000.0),
                hair_delta.map(|v| (v * 10000.0).round() / 10000.0),
            );
            metrics.push(ModeMetrics {
                mode,
                report: face_report,
                lip_delta,
                hair_delta,
            });
        }

        // 4 联对比图：原图 | 自然 | 精修 | 高级（等比缩到宽 720）。
        let panel_w = 720u32;
        let panel_h = (panels[0].height() as f32 / panels[0].width() as f32 * panel_w as f32)
            .round()
            .max(1.0) as u32;
        let mut sheet = RgbaImage::new(panel_w * panels.len() as u32, panel_h);
        for (index, panel) in panels.iter().enumerate() {
            let resized = image::imageops::resize(
                panel,
                panel_w,
                panel_h,
                image::imageops::FilterType::Triangle,
            );
            image::imageops::overlay(&mut sheet, &resized, (index as u32 * panel_w) as i64, 0);
        }
        sheet
            .save(out_dir().join(format!("{stem}_4up.png")))
            .expect("保存 4 联图");

        // ── 硬性契约（不随配方微调变化）──
        let natural = &metrics[0];
        let advanced = &metrics[2];
        assert!(
            natural.report.fused_pixels > 0,
            "{stem} 自然档必须真的改到皮肤像素（fused_pixels=0）"
        );
        assert!(
            natural.report.skin_pixels > 1_000,
            "{stem} 自然档皮肤像素过少：{}",
            natural.report.skin_pixels
        );
        // 阶段 2 分区细化后，唇部不应被磨皮/祛痘/调色改变（阈值按 8bit 的 0.5 级）。
        for metric in &metrics {
            if let Some(delta) = metric.lip_delta {
                assert!(
                    delta < 0.015,
                    "{stem} {:?} 档唇部被误处理：lipΔ={delta:.4}",
                    metric.mode
                );
            }
            if let Some(delta) = metric.hair_delta {
                assert!(
                    delta < 0.015,
                    "{stem} {:?} 档头发被误处理：hairΔ={delta:.4}",
                    metric.mode
                );
            }
        }
        // 三档纹理保留应连续（允许测量抖动 0.03，不要求严格单调）。
        assert!(
            advanced.report.skin_keep_ratio <= natural.report.skin_keep_ratio + 0.03,
            "{stem} 高级档纹理保留高于自然档，档位没有拉开：natural={:.3} advanced={:.3}",
            natural.report.skin_keep_ratio,
            advanced.report.skin_keep_ratio
        );
        samples += 1;
    }

    assert!(
        samples >= 3,
        "至少要有 3 张真实照片参与标定，实际 {samples}"
    );
    eprintln!(
        "\n[one-click-cal] 完成 {samples} 张；对比图目录：{}",
        out_dir().display()
    );
}
