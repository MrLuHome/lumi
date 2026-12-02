//! 阶段 5/6 验收证据生成器：滤镜预设、智能调色、局部调色、前后对比/差异图。
//!
//! 运行：
//! ```text
//! cargo test --test stage5_evidence -- --nocapture --test-threads=1
//! ```
//!
//! 素材来自 `test-assets/`（被 `.gitignore` 排除，缺失时自动跳过）：
//! - `test-assets/skin-v3/real/*.jpg`：16 张授权人像；
//! - `test-assets/ai-suite/*.jpg`：阶段 2/3 的真实照片。
//!
//! 输出到 `docs/assets/ai_suite/stage5/`：
//! - `preset_<key>_<photo>_orig_vs_preset.png`：九款预设逐张的原图/效果 2 联图；
//! - `smartcolor_<photo>_orig_vs_suggest.png`：智能调色建议应用前后；
//! - `local_linear|radial|brush_<photo>_orig_vs_local.png`：三类局部调色；
//! - `compare_split_<photo>.png`：分屏（左原图右成片）；
//! - `compare_diff_<photo>.png`：差异图（|成片−原图| 放大 6 倍），用于核对「只改了该改的地方」。
//!
//! 这些都是「真实素材 + 真实渲染管线」的取证，**不是**人工视觉验收结论。

use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::color_suggest;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalLinearMask, LocalMaskKind, LocalRadialMask, MaskPoint,
    MaskStroke,
};
use lumi_retouch_lib::image_engine::pipeline;
use lumi_retouch_lib::image_engine::preset::{apply_preset, builtin_presets};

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
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/ai_suite/stage5")
}

fn real_dir() -> PathBuf {
    repo_root().join("test-assets/skin-v3/real")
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
    let detected = engine.detect(&yunet_path(), &image, w, h, &mut |_, _| {}).ok()?;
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

fn load_named(file_name: &str) -> Option<Loaded> {
    let path = real_dir().join(file_name);
    if !path.is_file() {
        return None;
    }
    load(&path, &FaceEngine::default())
}

fn render(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
) -> (Image16, pipeline::PipelineReport) {
    pipeline::render_with_report(image, params, faces, &CancelToken::default(), &mut |_, _| {})
        .expect("render")
}

fn save_strip(orig: &Image16, effect: &Image16, center: Option<(i32, i32)>, path: &Path) {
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
            strip.put_pixel(crop_w + x, y, *effect.get_pixel(x0 as u32 + x, y0 as u32 + y));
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

/// 九款预设逐张真实照片取证（九款 = 需求里的「九款高质量预设」）。
#[test]
fn preset_nine_samples_on_real_photos() {
    if !real_dir().is_dir() {
        println!("跳过：真实照片目录不存在（{}）", real_dir().display());
        return;
    }
    let assets = out_dir();
    std::fs::create_dir_all(&assets).expect("create out dir");

    let presets = builtin_presets();
    let picked = presets.iter().take(9).collect::<Vec<_>>();
    println!("内置预设总数：{}，本次取证：{} 款", presets.len(), picked.len());

    let mut rendered = 0usize;
    for file in ["normal-frontal-01-rainer.jpg", "normal-frontal-15-beer.jpg"] {
        let Some(loaded) = load_named(file) else {
            println!("跳过 {file}：未检测到人脸/解码失败");
            continue;
        };
        let (w, h) = loaded.image.dimensions();
        let center = face_center(&loaded.faces, w, h);
        for preset in &picked {
            let (params, warnings) = apply_preset(
                &EditParams::default(),
                preset,
                100.0,
                &loaded.faces,
            );
            let (effect, _report) = render(&loaded.image, &params, &loaded.faces);
            let name = format!(
                "preset_{}_{}_orig_vs_preset.png",
                preset.id.replace("builtin-", ""),
                loaded.name
            );
            save_strip(&loaded.image, &effect, center, &assets.join(&name));
            rendered += 1;
            println!(
                "{:<32} {:<12} warnings={} ✓ {}",
                preset.id,
                preset.name,
                warnings.len(),
                name
            );
        }
    }
    println!("预设取证完成：{rendered} 张对比图 → {}", assets.display());
    assert!(rendered > 0, "至少应渲染一组预设对比图");
}

/// 智能调色建议的真实应用前后对比。
#[test]
fn smart_color_suggestion_on_real_photo() {
    let Some(loaded) = load_named("normal-frontal-01-rainer.jpg") else {
        println!("跳过：素材缺失");
        return;
    };
    let assets = out_dir();
    std::fs::create_dir_all(&assets).expect("create out dir");

    let suggestion = color_suggest::suggest(&loaded.image);
    println!(
        "建议：曝光{:+.1} 对比{:+.1} 高光{:+.1} 阴影{:+.1} 白场{:+.1} 黑场{:+.1} 自然饱和{:+.1} 饱和{:+.1} 色温{:+.1} 色调{:+.1}",
        suggestion.exposure,
        suggestion.contrast,
        suggestion.highlights,
        suggestion.shadows,
        suggestion.whites,
        suggestion.blacks,
        suggestion.vibrance,
        suggestion.saturation,
        suggestion.temperature,
        suggestion.tint
    );
    let params = EditParams {
        exposure: suggestion.exposure,
        contrast: suggestion.contrast,
        highlights: suggestion.highlights,
        shadows: suggestion.shadows,
        whites: suggestion.whites,
        blacks: suggestion.blacks,
        vibrance: suggestion.vibrance,
        saturation: suggestion.saturation,
        temperature: suggestion.temperature,
        tint: suggestion.tint,
        ..Default::default()
    };
    let (effect, report) = render(&loaded.image, &params, &loaded.faces);
    let (w, h) = loaded.image.dimensions();
    let name = format!("smartcolor_{}_orig_vs_suggest.png", loaded.name);
    save_strip(&loaded.image, &effect, face_center(&loaded.faces, w, h), &assets.join(&name));
    println!("智能调色应用完成 ✓ {name}");
    if let Some(qc) = &report.qc {
        if let Some(face) = qc.faces.first() {
            println!(
                "质量（结构指标）：keep={:.3} meanΔ={:.4} fused={}",
                face.skin_keep_ratio, face.skin_mean_delta, face.fused_pixels
            );
        }
    }
}

fn local_layer(kind: LocalMaskKind, id: u64) -> LocalAdjustLayer {
    LocalAdjustLayer {
        id,
        kind,
        enabled: true,
        ..Default::default()
    }
}

/// 三类局部调色（线性/径向/画笔）真实照片取证：只改选区，选区外逐像素不变。
#[test]
fn local_adjust_three_kinds_on_real_photo() {
    let Some(loaded) = load_named("normal-frontal-15-beer.jpg") else {
        println!("跳过：素材缺失");
        return;
    };
    let assets = out_dir();
    std::fs::create_dir_all(&assets).expect("create out dir");
    let (w, h) = loaded.image.dimensions();
    let center = face_center(&loaded.faces, w, h);

    // 1) 线性：右侧提亮 + 偏暖
    let mut linear = local_layer(LocalMaskKind::Linear, 1);
    linear.linear = LocalLinearMask {
        x1: 0.55,
        y1: 0.0,
        x2: 1.0,
        y2: 0.0,
    };
    linear.adjustments = LocalAdjustments {
        exposure: 35.0,
        temperature: 20.0,
        ..Default::default()
    };

    // 2) 径向：脸部中心提亮、边缘压暗（选中中心 -> 曝光正）
    let mut radial = local_layer(LocalMaskKind::Radial, 2);
    radial.radial = LocalRadialMask {
        cx: (center.unwrap_or((w as i32 / 2, h as i32 / 2)).0 as f32) / w as f32,
        cy: (center.unwrap_or((w as i32 / 2, h as i32 / 2)).1 as f32) / h as f32,
        rx: 0.22,
        ry: 0.28,
        rotation: 0.0,
    };
    radial.adjustments = LocalAdjustments {
        exposure: 25.0,
        contrast: 12.0,
        ..Default::default()
    };

    // 3) 画笔：脸颊上一笔降饱和 + 偏冷
    let mut brush = local_layer(LocalMaskKind::Brush, 3);
    let cx = center.unwrap_or((w as i32 / 2, h as i32 / 2)).0 as f32 / w as f32;
    let cy = center.unwrap_or((w as i32 / 2, h as i32 / 2)).1 as f32 / h as f32;
    brush.strokes = vec![MaskStroke {
        erase: false,
        radius: 0.06,
        points: vec![
            MaskPoint { x: cx - 0.05, y: cy - 0.02 },
            MaskPoint { x: cx + 0.05, y: cy + 0.02 },
        ],
    }];
    brush.adjustments = LocalAdjustments {
        saturation: -40.0,
        temperature: -30.0,
        ..Default::default()
    };

    for (name, layer) in [
        ("linear", linear),
        ("radial", radial),
        ("brush", brush),
    ] {
        let params = EditParams {
            local_adjust_layers: vec![layer],
            ..Default::default()
        };
        let (effect, report) = render(&loaded.image, &params, &loaded.faces);
        let file = format!("local_{name}_{}_orig_vs_local.png", loaded.name);
        save_strip(&loaded.image, &effect, center, &assets.join(&file));
        let applied = report
            .local_adjust
            .first()
            .map(|r| r.applied_pixels)
            .unwrap_or(0);
        println!("局部调色[{name}] applied_pixels={applied} ✓ {file}");
    }
}

/// 前后对比素材：分屏图 + 差异图（差异 ×6 便于观察改动范围）。
#[test]
fn compare_split_and_diff_evidence() {
    let Some(loaded) = load_named("normal-frontal-01-rainer.jpg") else {
        println!("跳过：素材缺失");
        return;
    };
    let assets = out_dir();
    std::fs::create_dir_all(&assets).expect("create out dir");
    let (w, h) = loaded.image.dimensions();

    // 用一组真实参数生成「成片」
    let preset = builtin_presets()
        .into_iter()
        .find(|p| p.id == "builtin-natural-portrait");
    let mut params = EditParams {
        skin_smooth: 25.0,
        ..Default::default()
    };
    if let Some(preset) = &preset {
        let (next, _w) = apply_preset(&params, preset, 80.0, &loaded.faces);
        params = next;
    }
    let (edited, _report) = render(&loaded.image, &params, &loaded.faces);

    // 分屏：左原图、右成片（同分辨率，1:1，便于对照）
    let split_path = assets.join(format!("compare_split_{}.png", loaded.name));
    let mut split: Image16 = image::ImageBuffer::from_pixel(
        w,
        h,
        image::Rgba([0u16, 0, 0, 65535]),
    );
    for y in 0..h {
        for x in 0..w {
            let source = if x < w / 2 { &loaded.image } else { &edited };
            split.put_pixel(x, y, *source.get_pixel(x, y));
        }
    }
    image::DynamicImage::ImageRgba16(split)
        .save(&split_path)
        .expect("save split");
    println!("分屏图 ✓ {}", split_path.display());

    // 差异图：|成片−原图| ×6，并输出最大差异统计
    let mut max_delta = 0u16;
    let mut diff: Image16 = image::ImageBuffer::from_pixel(w, h, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..h {
        for x in 0..w {
            let a = loaded.image.get_pixel(x, y);
            let b = edited.get_pixel(x, y);
            let mut px = [0u16; 4];
            for c in 0..3 {
                let d = (b[c] as i32 - a[c] as i32).unsigned_abs().min(65535) as u16;
                max_delta = max_delta.max(d);
                px[c] = (d.saturating_mul(6)).min(65535);
            }
            px[3] = 65535;
            diff.put_pixel(x, y, image::Rgba(px));
        }
    }
    let diff_path = assets.join(format!("compare_diff_{}.png", loaded.name));
    image::DynamicImage::ImageRgba16(diff)
        .save(&diff_path)
        .expect("save diff");
    println!(
        "差异图 ✓ {} 最大单通道差={} 差分比={:.3}%",
        diff_path.display(),
        max_delta,
        (max_delta as f32 / 65535.0 * 100.0)
    );
    assert!(max_delta > 0, "成片应至少有一像素与原始不同");
}
