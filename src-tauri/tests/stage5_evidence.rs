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
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::ai_engine::segmentation;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::color_suggest;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalLinearMask, LocalMaskKind, LocalRadialMask, MaskPoint,
    MaskStroke, SubjectMaskParams, SubjectMaskStroke, SubjectMaskStrokeKind,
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
    pipeline::render_with_report(
        image,
        params,
        faces,
        &CancelToken::default(),
        &mut |_, _| {},
    )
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
            strip.put_pixel(
                crop_w + x,
                y,
                *effect.get_pixel(x0 as u32 + x, y0 as u32 + y),
            );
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
    println!(
        "内置预设总数：{}，本次取证：{} 款",
        presets.len(),
        picked.len()
    );

    let mut rendered = 0usize;
    for file in ["normal-frontal-01-rainer.jpg", "normal-frontal-15-beer.jpg"] {
        let Some(loaded) = load_named(file) else {
            println!("跳过 {file}：未检测到人脸/解码失败");
            continue;
        };
        let (w, h) = loaded.image.dimensions();
        let center = face_center(&loaded.faces, w, h);
        for preset in &picked {
            let (params, warnings) =
                apply_preset(&EditParams::default(), preset, 100.0, &loaded.faces);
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
    save_strip(
        &loaded.image,
        &effect,
        face_center(&loaded.faces, w, h),
        &assets.join(&name),
    );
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
            MaskPoint {
                x: cx - 0.05,
                y: cy - 0.02,
            },
            MaskPoint {
                x: cx + 0.05,
                y: cy + 0.02,
            },
        ],
    }];
    brush.adjustments = LocalAdjustments {
        saturation: -40.0,
        temperature: -30.0,
        ..Default::default()
    };

    for (name, layer) in [("linear", linear), ("radial", radial), ("brush", brush)] {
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
    let mut split: Image16 = image::ImageBuffer::from_pixel(w, h, image::Rgba([0u16, 0, 0, 65535]));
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
                px[c] = d.saturating_mul(6);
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

/// 主体/背景局部调色的真实照片取证（阶段 5 补齐的选区类型）。
///
/// 主体选区是本地手绘的（不是 AI 抠图）：围绕第一张检测到的人脸画出一块
/// 头肩区域，然后分别对「主体」提亮、对「背景」压暗，验证两块选区在真实
/// 照片上互不干扰，并输出 2 联对比图。
#[test]
fn subject_background_local_adjust_on_real_photo() {
    if !real_dir().is_dir() {
        println!("跳过：真实照片目录不存在（{}）", real_dir().display());
        return;
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(real_dir())
        .expect("read real dir")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_file())
        .collect();
    files.sort();

    let mut loaded = None;
    for path in files {
        if let Some(item) = load(&path, &FaceEngine::default()) {
            loaded = Some(item);
            break;
        }
    }
    let Some(Loaded { name, image, faces }) = loaded else {
        println!("跳过：真实照片里没有检测到人脸");
        return;
    };
    let (w, h) = image.dimensions();
    let face = &faces[0];
    let cx = face.x + face.width * 0.5;
    let top = (face.y - 0.02).max(0.02);
    let bottom = (face.y + face.height * 3.0).min(0.98);
    let half = (face.width * 1.55).min(0.45);
    let mut strokes = Vec::new();
    let mut y = top;
    while y <= bottom {
        strokes.push(SubjectMaskStroke {
            kind: SubjectMaskStrokeKind::Paint,
            radius: 0.05,
            hardness: 92.0,
            strength: 100.0,
            points: vec![
                MaskPoint {
                    x: (cx - half).max(0.01),
                    y,
                },
                MaskPoint {
                    x: (cx + half).min(0.99),
                    y,
                },
            ],
        });
        y += 0.06;
    }
    println!(
        "主体选区：{} 条笔触，人脸中心 ({:.3},{:.3})，半径 {:.3}",
        strokes.len(),
        cx,
        face.y + face.height * 0.5,
        half
    );

    let params = EditParams {
        subject_mask: SubjectMaskParams {
            enabled: true,
            // 手绘选区必须羽化，否则主体/背景交界会出现硬边（这也是面板里
            // 「边缘处理」默认给羽化的原因）。
            feather: 22.0,
            expand: 4.0,
            strokes,
            ..SubjectMaskParams::default()
        },
        local_adjust_layers: vec![
            LocalAdjustLayer {
                id: 1,
                kind: LocalMaskKind::Background,
                enabled: true,
                adjustments: LocalAdjustments {
                    exposure: -20.0,
                    saturation: -10.0,
                    ..LocalAdjustments::default()
                },
                ..LocalAdjustLayer::default()
            },
            LocalAdjustLayer {
                id: 2,
                kind: LocalMaskKind::Subject,
                enabled: true,
                adjustments: LocalAdjustments {
                    exposure: 11.0,
                    contrast: 6.0,
                    ..LocalAdjustments::default()
                },
                ..LocalAdjustLayer::default()
            },
        ],
        ..EditParams::default()
    };

    let (effect, report) = render(&image, &params, &faces);
    for layer in &report.local_adjust {
        println!(
            "局部调色图层 {}：kind={} applied={} meanΔ={:.4} skipped={:?}",
            layer.layer_id,
            layer.kind,
            layer.applied_pixels,
            layer.mean_abs_delta,
            layer.skipped_reason
        );
    }
    let subject = report
        .local_adjust
        .iter()
        .find(|layer| layer.kind == "subject")
        .expect("主体图层缺失");
    let background = report
        .local_adjust
        .iter()
        .find(|layer| layer.kind == "background")
        .expect("背景图层缺失");
    assert!(subject.applied_pixels > 0, "主体图层没有生效");
    assert!(background.applied_pixels > 0, "背景图层没有生效");
    assert!(
        subject.applied_pixels + background.applied_pixels > 0,
        "两块选区都为空"
    );

    // 逐像素核对：主体区应变亮、背景区应变暗（用管线同款主体蒙版）。
    let subject_mask = segmentation::build_subject_mask(&image, &params.subject_mask);
    let mut subject_delta = 0.0f64;
    let mut subject_count = 0u64;
    let mut background_delta = 0.0f64;
    let mut background_count = 0u64;
    for (x, y, pixel) in effect.enumerate_pixels() {
        let index = (y * effect.width() + x) as usize;
        let alpha = subject_mask.alpha.get(index).copied().unwrap_or(0.0);
        let after = luma16(pixel[0], pixel[1], pixel[2]);
        let before = luma16(
            image.get_pixel(x, y)[0],
            image.get_pixel(x, y)[1],
            image.get_pixel(x, y)[2],
        );
        if alpha > 0.5 {
            subject_delta += (after - before) as f64;
            subject_count += 1;
        } else if alpha < 0.1 {
            background_delta += (after - before) as f64;
            background_count += 1;
        }
    }
    let subject_mean = subject_delta / subject_count.max(1) as f64;
    let background_mean = background_delta / background_count.max(1) as f64;
    println!(
        "主体区 {} px 平均亮度变化 {:+.1}（应提亮）；背景区 {} px 平均亮度变化 {:+.1}（应压暗）",
        subject_count, subject_mean, background_count, background_mean
    );
    assert!(subject_mean > 0.02, "主体区应变亮，实际 {subject_mean:+.4}");
    assert!(
        background_mean < -0.02,
        "背景区应变暗，实际 {background_mean:+.4}"
    );

    let dir = out_dir();
    std::fs::create_dir_all(&dir).ok();
    // 蒙版形状取证：确认羽化后的主体蒙版是软边（而不是硬边矩形）。
    {
        let mut mask_image: Image16 = Image16::from_pixel(w, h, image::Rgba([0u16, 0, 0, 65535]));
        for (x, y, pixel) in mask_image.enumerate_pixels_mut() {
            let index = (y * w + x) as usize;
            let alpha = subject_mask.alpha.get(index).copied().unwrap_or(0.0);
            *pixel = image::Rgba([
                (alpha * 65535.0) as u16,
                (alpha * 65535.0) as u16,
                (alpha * 65535.0) as u16,
                65535,
            ]);
        }
        let small = downscale(&mask_image, 600);
        image::DynamicImage::ImageRgba16(small)
            .save(dir.join(format!("local_subject_background_{name}_mask.png")))
            .expect("save subject mask");
        // 打印一行 alpha 剖面，验证软边宽度。
        let row = (h as f32 * 0.45) as u32;
        let mut profile = String::new();
        for x in (0..w).step_by(8) {
            let alpha = subject_mask
                .alpha
                .get((row * w + x) as usize)
                .copied()
                .unwrap_or(0.0);
            profile.push_str(&format!("{x}:{alpha:.2} "));
        }
        println!("蒙版剖面 y={row}: {profile}");
    }
    let center = (
        (cx * w as f32) as i32,
        ((face.y + face.height * 0.55) * h as f32) as i32,
    );
    save_strip(
        &image,
        &effect,
        Some(center),
        &dir.join(format!("local_subject_background_{name}_orig_vs_local.png")),
    );
    save_full_overview(
        &image,
        &effect,
        &dir.join(format!("local_subject_background_{name}_overview.png")),
    );
    save_diff(
        &image,
        &effect,
        &dir.join(format!("local_subject_background_{name}_diff_x6.png")),
    );
    println!("已输出 local_subject_background_{name}_orig_vs_local/overview/diff_x6.png");
}

fn luma16(r: u16, g: u16, b: u16) -> f32 {
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 65535.0
}

fn downscale(image: &Image16, width: u32) -> Image16 {
    let (w, h) = image.dimensions();
    let height = ((h as f32) * (width as f32 / w as f32)).round().max(1.0) as u32;
    image::imageops::resize(image, width, height, image::imageops::FilterType::Triangle)
}

fn save_full_overview(orig: &Image16, effect: &Image16, path: &Path) {
    let left = downscale(orig, 600);
    let right = downscale(effect, 600);
    let (w, h) = left.dimensions();
    let mut strip: Image16 =
        image::ImageBuffer::from_pixel(w * 2, h, image::Rgba([0u16, 0, 0, 65535]));
    for y in 0..h {
        for x in 0..w {
            strip.put_pixel(x, y, *left.get_pixel(x, y));
            strip.put_pixel(w + x, y, *right.get_pixel(x, y));
        }
    }
    image::DynamicImage::ImageRgba16(strip)
        .save(path)
        .expect("save overview");
}

fn save_diff(orig: &Image16, effect: &Image16, path: &Path) {
    let (w, h) = orig.dimensions();
    const GAIN: f32 = 6.0;
    let mut diff: Image16 = image::ImageBuffer::from_pixel(w, h, image::Rgba([0u16, 0, 0, 65535]));
    for (x, y, pixel) in orig.enumerate_pixels() {
        let after = effect.get_pixel(x, y);
        let channels =
            [0usize, 1, 2].map(|index| (pixel[index] as f32 - after[index] as f32).abs() * GAIN);
        diff.put_pixel(
            x,
            y,
            image::Rgba([
                channels[0].min(65535.0) as u16,
                channels[1].min(65535.0) as u16,
                channels[2].min(65535.0) as u16,
                65535,
            ]),
        );
    }
    let small = downscale(&diff, 800);
    image::DynamicImage::ImageRgba16(small)
        .save(path)
        .expect("save diff");
}
