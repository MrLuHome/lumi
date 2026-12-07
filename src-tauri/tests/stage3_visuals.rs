//! 阶段 3（人像美化）真实照片视觉样本生成器。
//!
//! 运行：
//! ```text
//! cargo test --test stage3_visuals -- --nocapture --test-threads=1
//! ```
//!
//! 素材来自 `test-assets/`（被 `.gitignore` 排除，缺失时自动跳过）：
//! - `test-assets/ai-suite/*.jpg`：阶段 2/3 的真实照片（路人、纹身、胡渣、杂物、街景、室内）；
//! - `test-assets/skin-v3/real/*.jpg`：16 张授权人像，用于牙齿/补光等需要正脸的场景。
//!
//! 输出 `docs/assets/ai_suite/stage3/<名字>_<效果>_orig_vs_effect.png`（并排 2 联图），
//! 并在 stdout 打印每张图的真实执行状态（执行/跳过/原因/像素数），供人工视觉验收引用。
//! 本测试只做「真实素材 + 真实管线 + 结构数据」取证，**不是**人工验收结论。

use std::path::{Path, PathBuf};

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

fn out_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/ai_suite/stage3")
}

fn jpgs(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .map(|x| x == "jpg" || x == "JPG" || x == "jpeg")
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

struct Loaded {
    name: String,
    image: Image16,
    faces: Vec<FaceFrame>,
}

fn load(path: &Path, engine: &FaceEngine) -> Option<Loaded> {
    let decoded = decoder::decode(path).ok()?;
    let image = fit_within(&decoded.image, 1600);
    let (w, h) = image.dimensions();
    let detected = engine
        .detect(&yunet_path(), &image, w, h, &mut |_, _| {})
        .ok()?;
    let faces: Vec<FaceFrame> = detected
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, w, h))
        .collect();
    if faces.is_empty() {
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

fn render(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
) -> (Image16, pipeline::PipelineReport) {
    pipeline::render_with_report(
        image,
        params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
    .expect("render")
}

/// 输出 2 联对比条：原图 | 效果图，宽 2×CROP，高 CROP。
fn save_strip(orig: &Image16, effect: &Image16, center: Option<(i32, i32)>, path: &Path) {
    const CROP: i32 = 440;
    let (w, h) = orig.dimensions();
    let (cx, cy) = center.unwrap_or((w as i32 / 2, h as i32 / 2));
    let x0 = (cx - CROP / 2).clamp(0, w as i32 - CROP).max(0);
    let y0 = (cy - CROP / 2).clamp(0, h as i32 - CROP).max(0);
    let crop_w = CROP.min(w as i32).min(w as i32 - x0).max(1) as u32;
    let crop_h = CROP.min(h as i32).min(h as i32 - y0).max(1) as u32;
    let mut strip: Image16 =
        image::ImageBuffer::from_pixel(crop_w * 2, crop_h, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..crop_h {
        for x in 0..crop_w {
            let p = orig.get_pixel(x0 as u32 + x, y0 as u32 + y);
            strip.put_pixel(x, y, *p);
            let q = effect.get_pixel(x0 as u32 + x, y0 as u32 + y);
            strip.put_pixel(crop_w + x, y, *q);
        }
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

#[test]
fn stage3_real_photo_visual_samples() {
    let suite_dir = repo_root().join("test-assets/ai-suite");
    let real_dir = repo_root().join("test-assets/skin-v3/real");
    let files: Vec<PathBuf> = if suite_dir.is_dir() {
        jpgs(&suite_dir)
    } else if real_dir.is_dir() {
        jpgs(&real_dir)
    } else {
        println!(
            "跳过：真实照片目录不存在（{} / {}）",
            suite_dir.display(),
            real_dir.display()
        );
        return;
    };
    if files.is_empty() {
        println!("跳过：真实照片目录为空");
        return;
    }

    let assets = out_dir();
    std::fs::create_dir_all(&assets).expect("create out dir");
    let engine = FaceEngine::default();

    let mut processed = 0usize;
    let mut rows: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();

    for file in &files {
        let Some(loaded) = load(file, &engine) else {
            skipped.push(format!(
                "{}: 未检测到人脸/解码失败（跳过）",
                file.file_name().unwrap_or_default().to_string_lossy()
            ));
            continue;
        };
        let (w, h) = loaded.image.dimensions();
        let center = face_center(&loaded.faces, w, h);
        let mut entry = format!("{:<28}", loaded.name);

        // 1) 中性灰磨皮
        {
            let params = EditParams {
                neutral_gray: 75.0,
                ..Default::default()
            };
            let (effect, report) = render(&loaded.image, &params, &loaded.faces);
            let face = report.faces.first();
            entry.push_str(&format!(
                " | 中性灰: executed={} px={}",
                face.map(|f| f.neutral_gray_executed).unwrap_or(false),
                face.map(|f| f.neutral_gray_pixels).unwrap_or(0)
            ));
            save_strip(
                &loaded.image,
                &effect,
                center,
                &assets.join(format!("{}_neutralgray.png", loaded.name)),
            );
        }

        // 2) 牙齿美白（真实识别门控）
        {
            let params = EditParams {
                teeth_whiten: 80.0,
                ..Default::default()
            };
            let (effect, report) = render(&loaded.image, &params, &loaded.faces);
            let face = report.faces.first();
            let detected = face.map(|f| f.teeth_detected).unwrap_or(false);
            entry.push_str(&format!(
                " | 牙齿: detected={} px={} skipped={:?}",
                detected,
                face.map(|f| f.teeth_pixels).unwrap_or(0),
                face.and_then(|f| f.teeth_skipped.clone())
            ));
            save_strip(
                &loaded.image,
                &effect,
                center,
                &assets.join(format!("{}_teeth.png", loaded.name)),
            );
        }

        // 3) 四种补光
        for (mode, id) in [
            (RelightModeKind::Natural, "natural"),
            (RelightModeKind::Dramatic, "dramatic"),
            (RelightModeKind::Soft, "soft"),
            (RelightModeKind::Backlight, "backlight"),
        ] {
            let params = EditParams {
                relight_mode: mode,
                relight_amount: 70.0,
                ..Default::default()
            };
            let (effect, report) = render(&loaded.image, &params, &loaded.faces);
            let relight = report.relight;
            entry.push_str(&format!(
                " | relight/{id}: mode={:?} px={} skinΔ={:.4}",
                relight.as_ref().map(|r| r.mode).unwrap_or("-"),
                relight.as_ref().map(|r| r.processed_pixels).unwrap_or(0),
                relight.as_ref().map(|r| r.skin_mean_delta).unwrap_or(0.0)
            ));
            save_strip(
                &loaded.image,
                &effect,
                center,
                &assets.join(format!("{}_relight_{id}.png", loaded.name)),
            );
        }

        rows.push(entry);
        processed += 1;
    }

    println!(
        "\n=== 阶段 3 真实照片视觉样本（{} 张候选，{} 张有脸可处理） ===",
        files.len(),
        processed
    );
    for row in &rows {
        println!("{row}");
    }
    for skip in &skipped {
        println!("skip: {skip}");
    }
    println!("\n输出目录：{}", assets.display());
    assert!(processed > 0, "至少应有一张真实照片可用于阶段 3 取证");
}
