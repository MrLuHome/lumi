//! 阶段 1 · 整图人像解析的真实照片验收。
//!
//! 验证「同一份随包人像解析模型跑整图输入」得到的六类语义是否可信：
//! - 概率归一、结果确定；
//! - 真实人像上人体/背景/头发/皮肤覆盖合理，脸中心皮肤概率高于背景；
//! - 输出可视化取证图，供人工目检。
//!
//! 素材缺失时自动跳过（`test-assets/` 不进版本库）。

use std::path::{Path, PathBuf};

use image::ImageBuffer;
use lumi_retouch_lib::ai::face::FaceDetectionResult;
use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::perception::{
    parse_full_image, FullParsing, Mask, FULL_PARSE_MAX_EDGE,
};
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::decoder;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn asset(relative: &str) -> PathBuf {
    repo_root().join("test-assets").join(relative)
}

fn model_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn output_dir() -> PathBuf {
    repo_root().join("docs/assets/ai_engine/stage1")
}

fn load_preview(relative: &str, max_edge: u32) -> Option<(PathBuf, Image16)> {
    let path = asset(relative);
    if !path.exists() {
        eprintln!("[stage1] 跳过缺失素材：{}", path.display());
        return None;
    }
    let decoded = decoder::decode(&path).ok()?;
    Some((path, fit_within(&decoded.image, max_edge)))
}

fn alpha_in_rect(mask: &Mask, image_w: u32, image_h: u32, rect: [f32; 4]) -> f32 {
    let scale_x = mask.width as f32 / image_w.max(1) as f32;
    let scale_y = mask.height as f32 / image_h.max(1) as f32;
    let x0 = (rect[0] * scale_x).floor().max(0.0) as u32;
    let y0 = (rect[1] * scale_y).floor().max(0.0) as u32;
    let x1 = ((rect[2] * scale_x).ceil() as u32).min(mask.width.max(1));
    let y1 = ((rect[3] * scale_y).ceil() as u32).min(mask.height.max(1));
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let mut sum = 0f64;
    let mut count = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += mask.at_local(x, y) as f64;
            count += 1;
        }
    }
    (sum / count.max(1) as f64) as f32
}

fn tinted(source: &Image16, mask: &Mask, tint: [u16; 3], strength: f32) -> Image16 {
    let mut out = source.clone();
    let scale_x = source.width() as f32 / mask.width.max(1) as f32;
    let scale_y = source.height() as f32 / mask.height.max(1) as f32;
    for y in 0..source.height() {
        for x in 0..source.width() {
            let mx = (x as f32 / scale_x) as u32;
            let my = (y as f32 / scale_y) as u32;
            let alpha = mask.at_local(mx, my) * strength;
            if alpha <= 0.001 {
                continue;
            }
            let pixel = out.get_pixel_mut(x, y);
            for (channel, &tint_val) in tint.iter().enumerate() {
                let base = pixel.0[channel] as f32;
                let target = tint_val as f32;
                pixel.0[channel] = (base * (1.0 - alpha) + target * alpha).round() as u16;
            }
        }
    }
    out
}

fn save_four_panel(original: &Image16, parsing: &FullParsing, relative: &str) {
    let dir = output_dir();
    std::fs::create_dir_all(&dir).expect("create output dir");
    let person = tinted(original, &parsing.person(), [80, 235, 120], 0.5);
    let hair = tinted(original, &parsing.hair, [255, 80, 220], 0.6);
    let skin = tinted(original, &parsing.skin(), [90, 170, 255], 0.6);
    let panels = [original.clone(), person, hair, skin];
    let width = original.width();
    let height = original.height();
    let mut strip: ImageBuffer<image::Rgba<u16>, Vec<u16>> = ImageBuffer::new(width * 4, height);
    for (index, panel) in panels.iter().enumerate() {
        for y in 0..height {
            for x in 0..width {
                strip.put_pixel(x + index as u32 * width, y, *panel.get_pixel(x, y));
            }
        }
    }
    let path = dir.join(format!("{}.png", relative.replace(['/', '.'], "_")));
    strip.save(&path).expect("save preview");
    eprintln!("[stage1] 取证图：{}", path.display());
}

struct Measurement {
    image_w: u32,
    image_h: u32,
    parse_w: u32,
    parse_h: u32,
    face_skin_in_face: f32,
    background_in_face: f32,
    elapsed_ms: u128,
}

fn measure(
    parsing: &FullParsing,
    preview: &Image16,
    face_rect: Option<[f32; 4]>,
    elapsed_ms: u128,
) -> Measurement {
    let (face_skin_in_face, background_in_face) = match face_rect {
        Some(rect) => (
            alpha_in_rect(&parsing.face_skin, preview.width(), preview.height(), rect)
                + alpha_in_rect(&parsing.body_skin, preview.width(), preview.height(), rect),
            alpha_in_rect(&parsing.background, preview.width(), preview.height(), rect),
        ),
        None => (0.0, 0.0),
    };
    Measurement {
        image_w: preview.width(),
        image_h: preview.height(),
        parse_w: parsing.width,
        parse_h: parsing.height,
        face_skin_in_face,
        background_in_face,
        elapsed_ms,
    }
}

fn detect_face_rect(preview: &Image16) -> Option<[f32; 4]> {
    let engine = FaceEngine::default();
    let result: FaceDetectionResult = engine
        .detect(
            &model_path(),
            preview,
            preview.width(),
            preview.height(),
            &mut |_, _| {},
        )
        .ok()?;
    let face = result.faces.iter().max_by(|a, b| {
        (a.width * a.height)
            .partial_cmp(&(b.width * b.height))
            .unwrap_or(std::cmp::Ordering::Equal)
    })?;
    // 稍微向内收，避免把脸框边缘的背景算进来。
    let inset_x = face.width * 0.18;
    let inset_y = face.height * 0.18;
    Some([
        face.x + inset_x,
        face.y + inset_y,
        face.x + face.width - inset_x,
        face.y + face.height - inset_y,
    ])
}

fn assert_normalized(parsing: &FullParsing) {
    let sample = |mask: &Mask, index: usize| mask.alpha.get(index).copied().unwrap_or(0.0);
    let mut checked = 0usize;
    for index in (0..parsing.background.alpha.len()).step_by(97) {
        let sum = sample(&parsing.face_skin, index)
            + sample(&parsing.body_skin, index)
            + sample(&parsing.hair, index)
            + sample(&parsing.clothes, index)
            + sample(&parsing.background, index)
            + sample(&parsing.others, index);
        assert!(
            (sum - 1.0).abs() < 0.02,
            "六类概率之和应归一，index={index} 实际 {sum}"
        );
        checked += 1;
    }
    assert!(checked > 100, "采样点太少：{checked}");
}

#[test]
fn portrait_full_parsing_is_normalized_deterministic_and_separates_person_from_background() {
    let candidates = [
        "ai-suite/bearded_man_01.jpg",
        "ai-suite/passerby_street_01.jpg",
        "skin-v3/real/normal-frontal-01-rainer.jpg",
    ];
    let mut ran = 0usize;
    for relative in candidates {
        let Some((_, preview)) = load_preview(relative, 1600) else {
            continue;
        };
        let started = std::time::Instant::now();
        let parsing = parse_full_image(&preview).expect("整图解析应成功（模型随包）");
        let elapsed = started.elapsed().as_millis();

        // 解析分辨率不超过上限，且蒙版覆盖整幅解析图。
        let longest = preview.width().max(preview.height());
        let expected_edge = longest.min(FULL_PARSE_MAX_EDGE);
        assert_eq!(parsing.width.max(parsing.height), expected_edge);
        assert!(parsing.width >= 16 && parsing.height >= 16);

        assert_normalized(&parsing);
        // 结果确定：同图两次解析必须逐值一致。
        let again = parse_full_image(&preview).expect("第二次解析");
        assert_eq!(parsing.background.alpha, again.background.alpha);
        assert_eq!(parsing.person().alpha, again.person().alpha);

        let coverage = parsing.coverage_report();
        // 不是全背景、也不是全前景的空壳结果。
        assert!(
            coverage.background > 0.02 && coverage.background < 0.999,
            "{relative} 背景覆盖异常：{coverage:?}"
        );
        assert!(
            parsing.person().coverage() > 0.02,
            "{relative} 人体（非背景）覆盖异常：{coverage:?}"
        );

        let face_rect = detect_face_rect(&preview);
        let measurement = measure(&parsing, &preview, face_rect, elapsed);
        eprintln!(
            "[stage1] {relative}: {}x{} → 解析 {}x{}，耗时 {}ms；覆盖 face_skin={:.3} body_skin={:.3} hair={:.3} clothes={:.3} background={:.3} others={:.3}；脸框内皮肤={:.3} 背景={:.3}",
            measurement.image_w,
            measurement.image_h,
            measurement.parse_w,
            measurement.parse_h,
            measurement.elapsed_ms,
            coverage.face_skin,
            coverage.body_skin,
            coverage.hair,
            coverage.clothes,
            coverage.background,
            coverage.others,
            measurement.face_skin_in_face,
            measurement.background_in_face,
        );
        if let Some(_rect) = face_rect {
            assert!(
                measurement.face_skin_in_face > measurement.background_in_face,
                "{relative} 脸框内皮肤({}) 应高于背景({})",
                measurement.face_skin_in_face,
                measurement.background_in_face
            );
            assert!(
                measurement.face_skin_in_face > 0.20,
                "{relative} 脸框内皮肤概率过低：{}",
                measurement.face_skin_in_face
            );
        }
        save_four_panel(&preview, &parsing, relative);
        ran += 1;
    }
    if ran == 0 {
        eprintln!("[stage1] 未找到真实素材，跳过（需要 test-assets/）");
    }
}

#[test]
fn small_image_is_parsed_at_native_resolution() {
    let Some((_, preview)) = load_preview("ai-suite/bearded_man_01.jpg", 1600) else {
        return;
    };
    // 裁一小块，验证不会强行放大到 1024。
    let small = image::imageops::crop_imm(&preview, 0, 0, 320, 240).to_image();
    let parsing = parse_full_image(&small).expect("小图应可解析");
    assert_eq!((parsing.width, parsing.height), (320, 240));
    assert_normalized(&parsing);

    // 放大到目标分辨率后尺寸正确、值域合法。
    let resampled = parsing.resampled_to(800, 600);
    assert_eq!((resampled.width, resampled.height), (800, 600));
    assert_eq!(resampled.background.alpha.len(), 800 * 600);
    assert!(resampled
        .background
        .alpha
        .iter()
        .all(|value| (0.0..=1.0).contains(value)));
}

// ---------------------------------------------------------------------------
// 阶段 1 验收：真实素材上的「人脸 / 五官位置 / 皮肤 / 头发 / 衣服 / 背景 / 人体」覆盖汇总
// ---------------------------------------------------------------------------

/// 用几何约束检查 5 点关键点是否合理（这是当前唯一的五官位置来源，不是稠密关键点）：
/// 眼睛在脸框上半部、鼻尖竖直位于眼与嘴之间、嘴角在脸框内、双眼距离与脸宽成比例。
fn landmarks_are_sane(face: &lumi_retouch_lib::ai::face::DetectedFace) -> bool {
    if face.landmarks.len() < 5 || face.width < 8.0 || face.height < 8.0 {
        return false;
    }
    let right_eye = &face.landmarks[0];
    let left_eye = &face.landmarks[1];
    let nose = &face.landmarks[2];
    let right_mouth = &face.landmarks[3];
    let left_mouth = &face.landmarks[4];
    let eye_distance =
        ((left_eye.x - right_eye.x).powi(2) + (left_eye.y - right_eye.y).powi(2)).sqrt();
    let eye_y = (right_eye.y + left_eye.y) * 0.5;
    let mouth_y = (right_mouth.y + left_mouth.y) * 0.5;
    eye_distance > face.width * 0.20
        && eye_distance < face.width * 0.85
        && eye_y > face.y
        && eye_y < face.y + face.height * 0.65
        && nose.y > eye_y - face.height * 0.1
        && nose.y < mouth_y + face.height * 0.1
        && mouth_y > face.y + face.height * 0.45
        && mouth_y < face.y + face.height
        && right_mouth.x >= face.x - face.width * 0.05
        && left_mouth.x <= face.x + face.width * 1.05
}

#[test]
fn stage1_perception_coverage_summary_on_real_photo_set() {
    // 混合三类素材：人像特写 / 生活场景 / 多人街景，覆盖不同难度。
    let images = [
        "ai-suite/bearded_man_01.jpg",
        "ai-suite/passerby_street_01.jpg",
        "ai-suite/teeth_smile_01.jpg",
        "ai-suite/clutter_object_01.jpg",
        "skin-v3/real/normal-frontal-01-rainer.jpg",
        "skin-v3/real/acne-side-02-sedef94.jpg",
        "skin-v3/real/glasses-frontal-11-bangladesh.jpg",
        "skin-v3/real/lowlight-profile-12-gnuckx.jpg",
    ];
    let mut total = 0usize;
    let mut parsed = 0usize;
    let mut has_face = 0usize;
    let mut faces_checked = 0usize;
    let mut faces_sane = 0usize;
    let mut face_skin_wins = 0usize;
    let mut face_skin_measured = 0usize;
    let mut lines: Vec<String> = Vec::new();

    for relative in images {
        let Some((_, preview)) = load_preview(relative, 1600) else {
            continue;
        };
        total += 1;
        let started = std::time::Instant::now();
        let Ok(parsing) = parse_full_image(&preview) else {
            lines.push(format!("{relative}: 解析失败"));
            continue;
        };
        parsed += 1;
        assert_normalized(&parsing);
        let coverage = parsing.coverage_report();

        let engine = FaceEngine::default();
        let detection = engine
            .detect(
                &model_path(),
                &preview,
                preview.width(),
                preview.height(),
                &mut |_, _| {},
            )
            .ok();
        let faces = detection
            .as_ref()
            .map(|result| result.faces.clone())
            .unwrap_or_default();
        if !faces.is_empty() {
            has_face += 1;
        }
        let mut sane = 0usize;
        for face in &faces {
            faces_checked += 1;
            if landmarks_are_sane(face) {
                faces_sane += 1;
                sane += 1;
            }
        }
        // 最大脸框内：皮肤概率应高于背景概率（五官区域留出内边距）。
        let mut face_skin = 0.0f32;
        let mut face_bg = 0.0f32;
        if let Some(face) = faces.iter().max_by(|a, b| {
            (a.width * a.height)
                .partial_cmp(&(b.width * b.height))
                .unwrap_or(std::cmp::Ordering::Equal)
        }) {
            let ix = face.width * 0.18;
            let iy = face.height * 0.18;
            let rect = [
                face.x + ix,
                face.y + iy,
                face.x + face.width - ix,
                face.y + face.height - iy,
            ];
            face_skin = alpha_in_rect(&parsing.face_skin, preview.width(), preview.height(), rect)
                + alpha_in_rect(&parsing.body_skin, preview.width(), preview.height(), rect);
            face_bg = alpha_in_rect(&parsing.background, preview.width(), preview.height(), rect);
            face_skin_measured += 1;
            if face_skin > face_bg * 2.0 {
                face_skin_wins += 1;
            }
        }

        lines.push(format!(
            "{relative}: {}x{} → {}x{} {}ms 人脸={} 关键点合理={}/{} 覆盖[皮肤={:.3} 头发={:.3} 衣服={:.3} 背景={:.3} 人体={:.3}] 脸框内皮肤={:.3} 背景={:.3}",
            preview.width(),
            preview.height(),
            parsing.width,
            parsing.height,
            started.elapsed().as_millis(),
            faces.len(),
            sane,
            faces.len(),
            coverage.face_skin + coverage.body_skin,
            coverage.hair,
            coverage.clothes,
            coverage.background,
            parsing.person().coverage(),
            face_skin,
            face_bg,
        ));
    }

    let dir = output_dir();
    std::fs::create_dir_all(&dir).ok();
    let summary_path = dir.join("perception_summary.txt");
    let mut summary = format!(
        "stage1 perception summary\n素材={total} 解析成功={parsed} 含人脸素材={has_face} 人脸总数={faces_checked} 关键点合理={faces_sane} 脸框内皮肤>背景={face_skin_wins}/{face_skin_measured}\n"
    );
    for line in &lines {
        summary.push_str(line);
        summary.push('\n');
    }
    std::fs::write(&summary_path, &summary).expect("写验收汇总");
    eprintln!("[stage1] 汇总：{}", summary_path.display());
    for line in &lines {
        eprintln!("[stage1] {line}");
    }

    if total == 0 {
        eprintln!("[stage1] 无真实素材，跳过（test-assets/ 不进版本库）");
        return;
    }
    // 解析必须对全部素材可用（模型随包，失败就是缺陷）。
    assert_eq!(parsed, total, "整图解析在真实素材上失败");
    assert!(
        has_face >= 3,
        "真实素材中检测到人脸的太少：{has_face}/{total}"
    );
    assert!(faces_checked >= 5, "人脸总数太少：{faces_checked}");
    assert!(
        faces_sane as f32 / faces_checked as f32 >= 0.9,
        "5 点关键点几何合理率过低：{faces_sane}/{faces_checked}"
    );
    assert!(
        face_skin_measured >= 3,
        "可度量脸框的素材太少：{face_skin_measured}"
    );
    assert!(
        face_skin_wins as f32 / face_skin_measured as f32 >= 0.8,
        "脸框内皮肤概率未明显高于背景：{face_skin_wins}/{face_skin_measured}"
    );
}

#[test]
fn full_parsing_result_is_cached_by_content() {
    use lumi_retouch_lib::ai_engine::perception::{
        clear_full_parse_cache, full_parse_cache_stats, parse_full_image_cached,
    };
    use lumi_retouch_lib::ai_engine::segmentation::build_auto_subject_mask;

    let Some((_, preview)) = load_preview("ai-suite/body_standing_01.jpg", 1280) else {
        eprintln!("素材缺失，跳过");
        return;
    };
    clear_full_parse_cache();
    let first = parse_full_image_cached(&preview).expect("首次解析");
    let misses = full_parse_cache_stats().1;
    let second = parse_full_image_cached(&preview).expect("第二次解析");
    let (hits, misses_after) = full_parse_cache_stats();
    assert_eq!(misses, 1, "首次应为未命中");
    assert_eq!(hits, 1, "同图第二次应命中缓存");
    assert_eq!(misses_after, 1, "命中不应增加未命中");
    assert_eq!(first.width, second.width, "缓存结果应与首次结果同尺寸");
    assert!(
        (first.confidence - second.confidence).abs() < 1e-6,
        "缓存结果应与首次结果一致"
    );

    // 自动人物蒙版走缓存：连续两次应只有 1 次推理。
    clear_full_parse_cache();
    let mask_a = build_auto_subject_mask(&preview);
    let mask_b = build_auto_subject_mask(&preview);
    let (hits, _) = full_parse_cache_stats();
    assert_eq!(mask_a.alpha, mask_b.alpha, "缓存前后蒙版必须一致");
    assert!(hits >= 1, "build_auto_subject_mask 第二次应命中缓存");

    // 不同图片不能命中同一缓存键。
    let Some((_, other)) = load_preview("skin-v3/real/acne-side-02-sedef94.jpg", 1280) else {
        eprintln!("第二素材缺失，跳过跨图检查");
        return;
    };
    let before_other = parse_full_image_cached(&other).expect("另一张图解析");
    assert_ne!(
        (first.width, first.confidence.to_bits()),
        (before_other.width, before_other.confidence.to_bits()),
        "不同图片不应共享解析结果"
    );
}
