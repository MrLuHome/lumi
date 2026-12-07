//! 阶段 D（P1）验收：瘦身（body reshape）的衣服 / 背景 / 头发保护。
//!
//! 本测试在**真实预览素材**（`tests/fixtures/v2_preview/*.jpg`，1600px，见阶段 A
//! 的素材说明）上量化保护效果，口径与阶段 D 报告一致：
//!
//! 1. 衣服 / 背景 / 头发区域：保护后的位移场平均位移 `< 0.3px`，且梯度（边缘）变化量
//!    接近零（不产生新的衣服纹理扭曲、背景直线弯曲、鬼影）；
//! 2. 可动区（身体皮肤 + others）在「保护后仍有可测位移」的样本上：最大位移 `> 1px`，
//!    证明保护不是把瘦身整个关掉；
//! 3. 端到端 `body::apply_body` 自动解析路径：保护生效（notes 不含「保护未启用」），
//!    衣服 / 背景像素**逐像素不变**（16bit 全等），且无折叠（folded_cells == 0）；
//! 4. 输出 `docs/assets/v2_phase_d/` 下的可视化 PNG（原图 | 保护权重图 | 位移场热力图）
//!    与 `metrics.csv`，供报告引用。
//!
//! 运行（单线程，避免 16GB 机器内存峰值）：
//!
//! ```text
//! cargo test --test v2_phase_d_body_protection -- --nocapture --test-threads=1
//! ```
//!
//! **素材限制（必须与报告一致）**：这批素材是同一次夜景 cosplay 拍摄（人脸占画面
//! 3–8%），没有多人合照与人工标注；阶段 A 的解析 ROI 只有人脸 bbox×1.5（约整图
//! 1–3% 面积），因此本测试只能量化 ROI 内的保护效果。ROI 外没有任何人像语义，
//! 只能依赖人物轮廓门控（见报告「素材与架构限制」）。

use std::path::{Path, PathBuf};
use std::time::Instant;

use image::{Rgba, RgbaImage};

use lumi_retouch_lib::ai::model::MODEL_FILE;
use lumi_retouch_lib::ai::FaceEngine;
use lumi_retouch_lib::ai_engine::body::constraints::FaceGuard;
use lumi_retouch_lib::ai_engine::body::deformation::build_field_with_protection;
use lumi_retouch_lib::ai_engine::body::landmarks::{analyze, BodyMetrics};
use lumi_retouch_lib::ai_engine::body::mesh::{warp_image, GridField};
use lumi_retouch_lib::ai_engine::body::protection::BodyProtection;
use lumi_retouch_lib::ai_engine::body::{apply_body, SubjectMasks};
use lumi_retouch_lib::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use lumi_retouch_lib::ai_engine::perception::{self, Parsing};
use lumi_retouch_lib::image_engine::buffer::{fit_within, to_rgba8, Image16};
use lumi_retouch_lib::image_engine::cancel::CancelToken;
use lumi_retouch_lib::image_engine::decoder;
use lumi_retouch_lib::image_engine::params::{BodyAdjust, BodyAnchor, BodyAnchorPart, BodyShape};

/// 位移 / 伪影阈值（任务书口径）。
const PROTECTED_MEAN_MAX_PX: f32 = 0.3;
const PROTECTED_MAX_MAX_PX: f32 = 0.5;
const ARTIFACT_MAX_REL_GRAD: f32 = 0.002;
const MOVABLE_MIN_MAX_PX: f32 = 1.0;
/// 可动区样本门槛：可动像素占比至少 2%，且锚点离锁定区至少 `保护窗口半径 + 2px`
/// （保护窗口 = 1.6 个网格单元，1600px 素材上约 11px；40MP 上约 39px）。
const MEASURABLE_MOVABLE_RATIO: f32 = 0.02;
/// 至少要有这么多张「可测」样本，结论才算有统计意义。
const MIN_MEASURABLE_SAMPLES: usize = 5;

/// 可视化样本：覆盖「收进半身 + 衣服占比高 + 背景占比高 + 侧脸」四种画面。
const VIS_SAMPLES: [&str; 4] = [
    "01-acne_DSCF0030.jpg",
    "04-skin-tone_DSCF0029.jpg",
    "02-rough-tone_DSCF0054.jpg",
    "06-side-face_DSCF0052.jpg",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn preview_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v2_preview")
}

fn out_dir() -> PathBuf {
    let dir = repo_root().join("docs/assets/v2_phase_d");
    std::fs::create_dir_all(&dir).expect("创建 docs/assets/v2_phase_d");
    dir
}

fn yunet_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet")
        .join(MODEL_FILE)
}

fn previews() -> Vec<PathBuf> {
    let dir = preview_dir();
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("读取预览素材目录失败 {}: {error}", dir.display()))
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("jpg"))
                .unwrap_or(false)
        })
        .collect();
    paths.sort();
    // 调试/单样本复现用：LUMI_PHASE_D_ONLY=DSCF0049 只跑匹配的文件（默认全量）。
    if let Ok(filter) = std::env::var("LUMI_PHASE_D_ONLY") {
        if !filter.trim().is_empty() {
            paths.retain(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().contains(filter.trim()))
                    .unwrap_or(false)
            });
        }
    }
    assert!(!paths.is_empty(), "预览素材目录为空：{}", dir.display());
    paths
}

fn load_preview(path: &Path) -> Image16 {
    let decoded = decoder::decode(path)
        .unwrap_or_else(|error| panic!("解码 {} 失败：{error}", path.display()));
    // 素材本身就是 1600px 预览；再 fit 一次与 commands/render.rs 的预览路径保持一致。
    fit_within(&decoded.image, 1600)
}

fn detect_first(image: &Image16) -> Option<FaceFrame> {
    let preview = fit_within(image, 1800);
    let result = FaceEngine::default()
        .detect(
            &yunet_path(),
            &preview,
            image.width(),
            image.height(),
            &mut |_, _| {},
        )
        .ok()?;
    result
        .faces
        .into_iter()
        .next()
        .map(|detected| FaceFrame::from_detected(&detected, image.width(), image.height()))
}

/// 人物轮廓 Alpha = 1 - 背景概率。只在解析 ROI 内有值，ROI 外为 0。
///
/// 生产环境里这份 Alpha 来自手绘 / AI 人物蒙版；这里用同一份解析结果的背景概率
/// 反推，保证「保护蒙版」和「被变形的蒙版」来自同一坐标系，避免统计口径错位。
fn silhouette(parsing: &Parsing, image: &Image16) -> Vec<f32> {
    let width = image.width();
    let height = image.height();
    let mut alpha = vec![0.0f32; (width * height) as usize];
    for local_y in 0..parsing.height {
        for local_x in 0..parsing.width {
            let gx = parsing.x0 + local_x as i32;
            let gy = parsing.y0 + local_y as i32;
            if gx < 0 || gy < 0 || gx >= width as i32 || gy >= height as i32 {
                continue;
            }
            let background = parsing.background.at_local(local_x, local_y);
            alpha[gy as usize * width as usize + gx as usize] = (1.0 - background).clamp(0.0, 1.0);
        }
    }
    alpha
}

#[derive(Debug, Clone, Copy, Default)]
struct DispStats {
    count: usize,
    mean: f32,
    max: f32,
    p95: f32,
}

fn disp_stats(
    field: &GridField,
    predicate: &dyn Fn(u32, u32) -> bool,
    width: u32,
    height: u32,
) -> DispStats {
    let mut values = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if !predicate(x, y) {
                continue;
            }
            let (dx, dy) = field.displacement_at(x as f32 + 0.5, y as f32 + 0.5);
            values.push((dx * dx + dy * dy).sqrt());
        }
    }
    if values.is_empty() {
        return DispStats::default();
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p95_index = ((values.len() as f32 * 0.95) as usize).min(values.len() - 1);
    DispStats {
        count: values.len(),
        mean: values.iter().sum::<f32>() / values.len() as f32,
        max: values[values.len() - 1],
        p95: values[p95_index],
    }
}

fn luma(image: &Image16, x: u32, y: u32) -> f32 {
    let pixel = image.get_pixel(x, y).0;
    (0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32) / 65535.0
}

fn gradient(image: &Image16, x: u32, y: u32) -> f32 {
    let width = image.width();
    let height = image.height();
    let x0 = x.saturating_sub(1);
    let x1 = (x + 1).min(width - 1);
    let y0 = y.saturating_sub(1);
    let y1 = (y + 1).min(height - 1);
    let gx = (luma(image, x1, y) - luma(image, x0, y)).abs();
    let gy = (luma(image, x, y1) - luma(image, x, y0)).abs();
    (gx * gx + gy * gy).sqrt()
}

/// 区域内的结构伪影度量：梯度绝对变化均值、相对变化（Σ|Δgrad| / Σgrad）、
/// 以及「梯度变化超过 1/255 的像素占比」。相对变化越小 = 结构越稳。
fn gradient_change(
    before: &Image16,
    after: &Image16,
    predicate: &dyn Fn(u32, u32) -> bool,
) -> (f32, f32, f32) {
    let mut sum_delta = 0.0f64;
    let mut sum_before = 0.0f64;
    let mut count = 0usize;
    let mut changed = 0usize;
    for y in 1..before.height().saturating_sub(1) {
        for x in 1..before.width().saturating_sub(1) {
            if !predicate(x, y) {
                continue;
            }
            let g0 = gradient(before, x, y);
            let g1 = gradient(after, x, y);
            let delta = (g1 - g0).abs();
            sum_delta += delta as f64;
            sum_before += g0 as f64;
            if delta > 1.0 / 255.0 {
                changed += 1;
            }
            count += 1;
        }
    }
    if count == 0 || sum_before <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    (
        (sum_delta / count as f64) as f32,
        (sum_delta / sum_before) as f32,
        changed as f32 / count as f32,
    )
}

fn max_channel_diff_in(
    before: &Image16,
    after: &Image16,
    predicate: &dyn Fn(u32, u32) -> bool,
) -> u16 {
    let mut max_diff = 0u16;
    for y in 0..before.height() {
        for x in 0..before.width() {
            if !predicate(x, y) {
                continue;
            }
            let a = before.get_pixel(x, y).0;
            let b = after.get_pixel(x, y).0;
            for channel in 0..4 {
                max_diff = max_diff.max(a[channel].abs_diff(b[channel]));
            }
        }
    }
    max_diff
}

/// 在「可动皮肤」里找离锁定区最远的点，用于放一个测试锚点，保证可动区确实有变形。
///
/// 返回全图坐标与该点的「到最近锁定像素」距离（px）。用两趟 chamfer 距离变换，
/// 但 8 邻域权重都取 1（即 Chebyshev 距离）——它和保护蒙版的方形膨胀窗口同一种
/// 度量，能保证「间距 > 窗口半径」的顶点一定不会被膨胀锁定。
fn movable_anchor(parsing: &Parsing, min_clearance: f32) -> Option<(u32, u32, f32)> {
    let width = parsing.width as usize;
    let height = parsing.height as usize;
    if width < 8 || height < 8 {
        return None;
    }
    let mut clear = vec![false; width * height];
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            let body = parsing.body_skin.alpha[index];
            let others = parsing.others.alpha[index];
            let clothes = parsing.clothes.alpha[index];
            let background = parsing.background.alpha[index];
            let hair = parsing.hair.alpha[index];
            let face = parsing.face_skin.alpha[index];
            clear[index] = body.max(others) > 0.6
                && clothes < 0.15
                && background < 0.15
                && hair < 0.15
                && face < 0.15;
        }
    }
    let mut distance = vec![f32::INFINITY; width * height];
    for index in 0..width * height {
        if !clear[index] {
            distance[index] = 0.0;
        }
    }
    let relax = |distance: &mut Vec<f32>, xs: Vec<usize>, ys: Vec<usize>| {
        for y in ys {
            for &x in &xs {
                let index = y * width + x;
                if distance[index] == 0.0 {
                    continue;
                }
                let mut best = distance[index];
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                            continue;
                        }
                        // 8 邻域权重都取 1 = Chebyshev 距离（与方形膨胀窗口同度量）。
                        best = best.min(distance[ny as usize * width + nx as usize] + 1.0);
                    }
                }
                distance[index] = best;
            }
        }
    };
    relax(&mut distance, (0..width).collect(), (0..height).collect());
    relax(
        &mut distance,
        (0..width).rev().collect(),
        (0..height).rev().collect(),
    );

    let mut best_index = usize::MAX;
    let mut best_distance = 0.0f32;
    for (index, &dist_val) in distance.iter().enumerate().take(width * height) {
        if dist_val.is_finite() && dist_val > best_distance {
            best_index = index;
            best_distance = dist_val;
        }
    }
    if best_index == usize::MAX || best_distance < min_clearance {
        return None;
    }
    let local_x = (best_index % width) as u32;
    let local_y = (best_index / width) as u32;
    Some((
        (parsing.x0 as f32 + local_x as f32).max(0.0) as u32,
        (parsing.y0 as f32 + local_y as f32).max(0.0) as u32,
        best_distance,
    ))
}

fn test_adjust(anchor: Option<(u32, u32)>, image: &Image16) -> BodyAdjust {
    let mut adjust = BodyAdjust {
        subject_id: "subject-1".into(),
        enabled: true,
        // 极限强度：-80 腰部已超过 UI 上限附近，用来逼出最坏的位移场。
        shape: BodyShape {
            waist: -80.0,
            hips: -60.0,
            arms: -70.0,
            shoulders: -40.0,
            thighs: -40.0,
            calves: -30.0,
            legs: -20.0,
        },
        anchors: Vec::new(),
        strokes: Vec::new(),
        mask_strokes: Vec::new(),
    };
    if let Some((x, y)) = anchor {
        adjust.anchors.push(BodyAnchor {
            part: BodyAnchorPart::Custom,
            x: x as f32 / image.width() as f32,
            y: y as f32 / image.height() as f32,
            dx: 0.012,
            dy: 0.0,
            radius: 0.03,
            locked: false,
        });
    }
    adjust
}

// ---------- 可视化 ----------

fn save_png(image: &RgbaImage, path: &Path) {
    image
        .save(path)
        .unwrap_or_else(|error| panic!("保存 {} 失败：{error}", path.display()));
}

/// 位移大小 → 热力色（蓝→青→绿→黄→红）。
fn heat_color(value: f32) -> Rgba<u8> {
    let stops: [(f32, [u8; 3]); 5] = [
        (0.0, [16, 24, 96]),
        (0.25, [0, 170, 255]),
        (0.5, [40, 210, 90]),
        (0.75, [255, 210, 40]),
        (1.0, [235, 40, 30]),
    ];
    let t = value.clamp(0.0, 1.0);
    let mut lower = stops[0];
    let mut upper = stops[stops.len() - 1];
    for window in stops.windows(2) {
        if t >= window[0].0 && t <= window[1].0 {
            lower = window[0];
            upper = window[1];
            break;
        }
    }
    let span = (upper.0 - lower.0).max(1e-6);
    let k = (t - lower.0) / span;
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k).round() as u8;
    Rgba([
        mix(lower.1[0], upper.1[0]),
        mix(lower.1[1], upper.1[1]),
        mix(lower.1[2], upper.1[2]),
        255,
    ])
}

/// 在图上画一条 1px 边框（用于标出解析 ROI 的范围）。
fn draw_rect(image: &mut RgbaImage, x0: i32, y0: i32, width: u32, height: u32, color: Rgba<u8>) {
    let (image_width, image_height) = image.dimensions();
    let mut point = |x: i32, y: i32| {
        if x >= 0 && y >= 0 && (x as u32) < image_width && (y as u32) < image_height {
            image.put_pixel(x as u32, y as u32, color);
        }
    };
    for x in x0..x0 + width as i32 {
        point(x, y0);
        point(x, y0 + height as i32 - 1);
    }
    for y in y0..y0 + height as i32 {
        point(x0, y);
        point(x0 + width as i32 - 1, y);
    }
}

/// 保护蒙版可视化：红 = 完全保护（衣服 / 背景 / 头发），绿 = 可动（躯干四肢皮肤），
/// 灰 = 解析 ROI 外（没有语义数据，回退到人物轮廓门控），黄框 = 解析 ROI 边界。
fn protection_panel(protection: &BodyProtection, width: u32, height: u32) -> RgbaImage {
    let (x0, y0, roi_w, roi_h) = protection.roi();
    let mut image = RgbaImage::from_fn(width, height, |x, y| {
        let inside = (x as i32) >= x0
            && (y as i32) >= y0
            && (x as i32) < x0 + roi_w as i32
            && (y as i32) < y0 + roi_h as i32;
        if !inside {
            return Rgba([72, 72, 72, 255]);
        }
        // lock=1 保护（红），lock=0 可动（绿），中间按权重线性混合。
        let lock = (1.0 - protection.weight_at(x, y)).clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * lock).round() as u8;
        Rgba([mix(40, 220), mix(190, 60), mix(110, 60), 255])
    });
    draw_rect(&mut image, x0, y0, roi_w, roi_h, Rgba([255, 214, 0, 255]));
    image
}

/// 位移场热力图：深色底图 + ROI 内按位移大小着色（归一化到本图最大位移）。
fn displacement_panel(
    field: &GridField,
    protection: &BodyProtection,
    width: u32,
    height: u32,
) -> RgbaImage {
    let (x0, y0, roi_w, roi_h) = protection.roi();
    let mut max_magnitude = 0.0f32;
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = field.displacement_at(x as f32 + 0.5, y as f32 + 0.5);
            max_magnitude = max_magnitude.max((dx * dx + dy * dy).sqrt());
        }
    }
    let scale = max_magnitude.max(1.0);
    let mut image = RgbaImage::from_fn(width, height, |x, y| {
        let inside = (x as i32) >= x0
            && (y as i32) >= y0
            && (x as i32) < x0 + roi_w as i32
            && (y as i32) < y0 + roi_h as i32;
        if !inside {
            return Rgba([40, 40, 40, 255]);
        }
        let (dx, dy) = field.displacement_at(x as f32 + 0.5, y as f32 + 0.5);
        // 开方压缩动态范围：0.5px 的小位移也能看见，不针刺眼。
        heat_color(((dx * dx + dy * dy).sqrt() / scale).sqrt())
    });
    draw_rect(&mut image, x0, y0, roi_w, roi_h, Rgba([255, 214, 0, 255]));
    image
}

/// ROI 放大图：把 ROI 裁出来按 3 倍最近邻放大，三栏（原图 / 保护 / 位移），
/// 全图缩略图上 ROI 只有 1–3% 面积，放大后才看得清保护边界。
fn roi_zoom_panel(
    original: &RgbaImage,
    protection: &RgbaImage,
    displacement: &RgbaImage,
    roi: (i32, i32, u32, u32),
) -> RgbaImage {
    let (x0, y0, roi_w, roi_h) = roi;
    let crop = |image: &RgbaImage| {
        let x = x0.max(0) as u32;
        let y = y0.max(0) as u32;
        let width = roi_w.min(image.width().saturating_sub(x)).max(1);
        let height = roi_h.min(image.height().saturating_sub(y)).max(1);
        let sub = image::imageops::crop_imm(image, x, y, width, height).to_image();
        image::imageops::resize(
            &sub,
            width * 3,
            height * 3,
            image::imageops::FilterType::Nearest,
        )
    };
    let panels = [crop(original), crop(protection), crop(displacement)];
    let gap = 8u32;
    let width = panels.iter().map(|panel| panel.width()).sum::<u32>() + gap * 2;
    let height = panels.iter().map(|panel| panel.height()).max().unwrap_or(0);
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba([24, 24, 24, 255]));
    let mut offset = 0u32;
    for panel in &panels {
        image::imageops::overlay(&mut canvas, panel, offset as i64, 0);
        offset += panel.width() + gap;
    }
    canvas
}

/// 三栏拼接：原图 | 保护权重图 | 位移场热力图。
fn side_by_side(panels: [&RgbaImage; 3], gap: u32) -> RgbaImage {
    let width = panels.iter().map(|image| image.width()).sum::<u32>() + gap * 2;
    let height = panels.iter().map(|image| image.height()).max().unwrap_or(0);
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba([24, 24, 24, 255]));
    let mut offset = 0u32;
    for panel in panels {
        image::imageops::overlay(&mut canvas, panel, offset as i64, 0);
        offset += panel.width() + gap;
    }
    canvas
}

fn write_assets_readme() {
    let path = out_dir().join("README.md");
    let text = "# 阶段 D 保护蒙版可视化\n\n\
        由 `cargo test --test v2_phase_d_body_protection -- --nocapture --test-threads=1` 生成。\n\
        每张图三栏（左→右）：\n\n\
        1. `*_original.png`：1600px 真实预览素材原图；\n\
        2. `*_protection.png`：保护权重图 —— 红=完全保护（衣服/背景/头发），绿=可动（躯干四肢皮肤），\
        灰=阶段 A 解析 ROI 之外（没有人像语义，回退到人物轮廓门控），黄框=解析 ROI 边界；\n\
        3. `*_displacement.png`：瘦身位移场热力图（蓝→红 = 位移从小到大，按本图最大位移归一化并做 sqrt 压缩，\
        ROI 外为深灰）。\n\n\
        `*_compare.png` 是三栏拼接；`*_roi_zoom.png` 是 ROI 裁剪后 3 倍最近邻放大的三栏\n\
        （全图上解析 ROI 只占 1%–3%，必须放大才能看清保护边界）。\n\
        `metrics.csv` 是逐样本量化数据（衣服/背景/头发/可动区位移、梯度相对变化、端到端结果）。\n\n\
        **注意**：保护只在人脸 bbox×1.5 的解析 ROI 内逐像素生效；ROI 外只能依赖人物轮廓门控。\
        素材同一次夜景拍摄、无多人合照与人工标注，详见 `docs/AI_ENGINE_V2_PHASE_D_REPORT.md`。\n";
    std::fs::write(path, text).expect("写 assets README");
}

struct Row {
    name: String,
    detected: bool,
    roi: String,
    coverage: f32,
    stats: String,
    clearance: String,
    old_clothes: DispStats,
    new_clothes: DispStats,
    old_bg: DispStats,
    new_bg: DispStats,
    old_hair: DispStats,
    new_hair: DispStats,
    old_movable: DispStats,
    new_movable: DispStats,
    rel_clothes_old: f32,
    rel_clothes_new: f32,
    rel_bg_old: f32,
    rel_bg_new: f32,
    changed_clothes_new: f32,
    changed_bg_new: f32,
    end_to_end: String,
    parse_ms: u128,
    cache_hit_ms: u128,
}

#[test]
fn v2_phase_d_body_protection_on_real_preview() {
    let started_all = Instant::now();
    let assets = out_dir();
    let mut rows: Vec<Row> = Vec::new();
    let mut measurable = 0usize;
    let mut end_to_end_checked = 0usize;

    for path in previews() {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let image = load_preview(&path);
        let Some(face) = detect_first(&image) else {
            eprintln!("[阶段 D] {name}：未检测到人脸，跳过（素材限制，见报告）");
            rows.push(Row {
                name,
                detected: false,
                ..empty_row()
            });
            continue;
        };
        let geometry = FaceGeometry::from_face(&face, image.width(), image.height())
            .expect("人脸几何构建失败");
        let parse_started = Instant::now();
        let parsing = perception::parse_cached(&image, &geometry).expect("人像语义解析失败");
        let parse_ms = parse_started.elapsed().as_millis();
        let cache_started = Instant::now();
        let _ = perception::parse_cached(&image, &geometry).expect("解析缓存命中失败");
        let cache_hit_ms = cache_started.elapsed().as_millis();
        let coverage = parsing.coverage_report();
        let (x0, y0, roi_w, roi_h) = (parsing.x0, parsing.y0, parsing.width, parsing.height);
        let alpha = silhouette(&parsing, &image);
        let metrics: Option<BodyMetrics> = analyze(&alpha, image.width(), image.height());
        let protection = BodyProtection::from_parsing(&parsing, image.width(), image.height());
        // 锚点必须离锁定区比保护膨胀窗口更远，否则锚点自身会被锁定。
        let min_clearance = protection.reach() as f32 + 2.0;
        let anchor = movable_anchor(&parsing, min_clearance);
        let clearance = anchor.map(|(_, _, clearance)| clearance);

        let anchor_pos = anchor.map(|(x, y, _)| (x, y));
        let adjust = test_adjust(anchor_pos, &image);
        let (field_old, _) =
            build_field_with_protection(image.width(), image.height(), &alpha, &adjust, None);
        let (field_new, _) = build_field_with_protection(
            image.width(),
            image.height(),
            &alpha,
            &adjust,
            Some(&protection),
        );
        let anchor_debug = anchor_pos
            .map(|(ax, ay)| {
                let (odx, ody) = field_old.displacement_at(ax as f32 + 0.5, ay as f32 + 0.5);
                let (ndx, ndy) = field_new.displacement_at(ax as f32 + 0.5, ay as f32 + 0.5);
                format!(
                    "锚点({ax},{ay}) locked={} weight={:.2} reach={} oldDisp=({odx:.1},{ody:.1}) newDisp=({ndx:.1},{ndy:.1})",
                    protection.locked_at(ax, ay),
                    protection.weight_at(ax, ay),
                    protection.reach(),
                )
            })
            .unwrap_or_else(|| "无锚点".into());

        // 区域判定全部走「全图坐标 + Parsing::at」，避免 ROI 偏置。
        let in_clothes = |x: u32, y: u32| parsing.clothes.at(x, y) > 0.5;
        let in_background = |x: u32, y: u32| parsing.background.at(x, y) > 0.5;
        let in_hair = |x: u32, y: u32| parsing.hair.at(x, y) > 0.5;
        let in_movable =
            |x: u32, y: u32| parsing.body_skin.at(x, y) > 0.5 || parsing.others.at(x, y) > 0.5;

        let old_clothes = disp_stats(&field_old, &in_clothes, image.width(), image.height());
        let new_clothes = disp_stats(&field_new, &in_clothes, image.width(), image.height());
        let old_bg = disp_stats(&field_old, &in_background, image.width(), image.height());
        let new_bg = disp_stats(&field_new, &in_background, image.width(), image.height());
        let old_hair = disp_stats(&field_old, &in_hair, image.width(), image.height());
        let new_hair = disp_stats(&field_new, &in_hair, image.width(), image.height());
        let old_movable = disp_stats(&field_old, &in_movable, image.width(), image.height());
        let new_movable = disp_stats(&field_new, &in_movable, image.width(), image.height());

        let guard = FaceGuard::from_faces(std::slice::from_ref(&face));
        let warped_old = warp_image(&image, &field_old, &guard);
        let warped_new = warp_image(&image, &field_new, &guard);
        let (_, rel_clothes_old, _) = gradient_change(&image, &warped_old, &in_clothes);
        let (_, rel_clothes_new, changed_clothes_new) =
            gradient_change(&image, &warped_new, &in_clothes);
        let (_, rel_bg_old, _) = gradient_change(&image, &warped_old, &in_background);
        let (_, rel_bg_new, changed_bg_new) = gradient_change(&image, &warped_new, &in_background);

        // ---- 断言 1：保护区域内位移必须趋近于零 ----
        if new_clothes.count > 0 {
            assert!(
                new_clothes.mean < PROTECTED_MEAN_MAX_PX,
                "{name}：衣服区域平均位移 {:.3}px 超过阈值 {PROTECTED_MEAN_MAX_PX}px",
                new_clothes.mean
            );
            assert!(
                new_clothes.max < PROTECTED_MAX_MAX_PX,
                "{name}：衣服区域最大位移 {:.3}px 超过阈值",
                new_clothes.max
            );
        }
        if new_bg.count > 0 {
            assert!(
                new_bg.mean < PROTECTED_MEAN_MAX_PX,
                "{name}：背景区域平均位移 {:.3}px 超过阈值",
                new_bg.mean
            );
            assert!(
                new_bg.max < PROTECTED_MAX_MAX_PX,
                "{name}：背景区域最大位移超阈值"
            );
        }
        if new_hair.count > 0 {
            assert!(
                new_hair.mean < PROTECTED_MEAN_MAX_PX,
                "{name}：头发区域平均位移 {:.3}px 超过阈值",
                new_hair.mean
            );
        }

        // ---- 断言 2：衣服 / 背景不产生新的结构伪影 ----
        if new_clothes.count > 0 {
            assert!(
                rel_clothes_new <= ARTIFACT_MAX_REL_GRAD,
                "{name}：衣服区域梯度相对变化 {rel_clothes_new:.5} 超阈值"
            );
            assert!(
                changed_clothes_new <= ARTIFACT_MAX_REL_GRAD,
                "{name}：衣服区域 {} 的像素梯度明显变化",
                changed_clothes_new
            );
        }
        if new_bg.count > 0 {
            assert!(
                rel_bg_new <= ARTIFACT_MAX_REL_GRAD,
                "{name}：背景区域梯度相对变化 {rel_bg_new:.5} 超阈值"
            );
            assert!(
                changed_bg_new <= ARTIFACT_MAX_REL_GRAD,
                "{name}：背景区域 {} 的像素梯度明显变化",
                changed_bg_new
            );
        }

        // ---- 断言 3：无保护时必须确实产生过这些位移（证明测的是真实风险，不是空场） ----
        if old_clothes.count > 200 && old_clothes.mean > 0.1 {
            assert!(
                old_clothes.mean > new_clothes.mean * 5.0,
                "{name}：衣服保护未把平均位移压到 1/5 以下（旧 {:.2}px / 新 {:.3}px）",
                old_clothes.mean,
                new_clothes.mean
            );
        }

        // ---- 断言 4：可动区仍有可测位移（保护没有把瘦身关掉） ----
        let sample_measurable = anchor.is_some()
            && protection.stats.movable_ratio >= MEASURABLE_MOVABLE_RATIO
            && metrics.is_some();
        if sample_measurable {
            eprintln!(
                "[阶段 D-锚点] {name} {anchor_debug} movable old(max={:.2},mean={:.2},p95={:.2}) new(max={:.2},mean={:.2},p95={:.2})",
                old_movable.max, old_movable.mean, old_movable.p95,
                new_movable.max, new_movable.mean, new_movable.p95,
            );
            measurable += 1;
            assert!(
                new_movable.max >= MOVABLE_MIN_MAX_PX,
                "{name}：可动区最大位移 {:.3}px 不足 {MOVABLE_MIN_MAX_PX}px，保护把瘦身整体关掉了",
                new_movable.max
            );
            assert!(
                new_movable.mean > 0.05,
                "{name}：可动区平均位移 {:.3}px 过小",
                new_movable.mean
            );
            assert!(
                old_movable.max >= new_movable.max - 1e-3,
                "{name}：保护后可动区最大位移反而增大"
            );
        }

        // ---- 端到端：apply_body 自动解析路径 + 像素级不变量 ----
        let mut end_to_end = String::from("skipped");
        if metrics.is_some() && anchor.is_some() {
            let mut masks = SubjectMasks::new(image.width(), image.height());
            masks.global = alpha.clone();
            let mut rendered = image.clone();
            let reports = apply_body(
                &mut rendered,
                &mut masks,
                std::slice::from_ref(&adjust),
                std::slice::from_ref(&face),
                &CancelToken::default(),
            )
            .expect("apply_body 执行失败");
            assert_eq!(reports.len(), 1);
            let report = &reports[0];
            assert!(
                !report.notes.iter().any(|note| note.contains("保护未启用")),
                "{name}：端到端路径没有启用保护：{:?}",
                report.notes
            );
            assert_eq!(report.folded_cells, 0, "{name}：保护后仍出现位移折叠");
            assert!(
                report.affected_pixels > 0,
                "{name}：端到端瘦身未改变任何像素"
            );
            let clothes_diff = max_channel_diff_in(&image, &rendered, &in_clothes);
            let bg_diff = max_channel_diff_in(&image, &rendered, &in_background);
            assert_eq!(
                clothes_diff, 0,
                "{name}：端到端输出衣服像素被改动（最大通道差 {clothes_diff}/65535）"
            );
            assert_eq!(
                bg_diff, 0,
                "{name}：端到端输出背景像素被改动（最大通道差 {bg_diff}/65535）"
            );
            end_to_end = format!(
                "affected={} folded={} clothesDiff={} bgDiff={}",
                report.affected_pixels, report.folded_cells, clothes_diff, bg_diff
            );
            end_to_end_checked += 1;
        }

        // ---- 可视化 ----
        if VIS_SAMPLES.contains(&name.as_str()) {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| "preview".into());
            let mut original = to_rgba8(&image);
            let (rx, ry, rw, rh) = protection.roi();
            draw_rect(&mut original, rx, ry, rw, rh, Rgba([255, 214, 0, 255]));
            let mut protection_image = protection_panel(&protection, image.width(), image.height());
            let displacement =
                displacement_panel(&field_new, &protection, image.width(), image.height());
            save_png(&original, &assets.join(format!("{stem}_original.png")));
            save_png(
                &protection_image,
                &assets.join(format!("{stem}_protection.png")),
            );
            save_png(
                &displacement,
                &assets.join(format!("{stem}_displacement.png")),
            );
            let compare = side_by_side([&original, &protection_image, &displacement], 8);
            save_png(&compare, &assets.join(format!("{stem}_compare.png")));
            let zoom = roi_zoom_panel(
                &original,
                &protection_image,
                &displacement,
                protection.roi(),
            );
            save_png(&zoom, &assets.join(format!("{stem}_roi_zoom.png")));
            protection_image = RgbaImage::new(1, 1);
        }

        let stats_line = format!(
            "mov={:.3} clothes={:.3} bg={:.3} hair={:.3} roi={:.2}%",
            protection.stats.movable_ratio,
            protection.stats.clothes_ratio,
            protection.stats.background_ratio,
            protection.stats.hair_ratio,
            protection.stats.roi_coverage * 100.0
        );
        println!(
            "[阶段 D] {name} detected=yes roi=({x0},{y0},{roi_w}x{roi_h}) parse={parse_ms}ms cache={cache_hit_ms}ms conf={:.2} bodyRows={} {stats_line} anchor={}",
            coverage.confidence,
            metrics.as_ref().map(|m| (m.bottom - m.top).max(0.0) as u32).unwrap_or(0),
            clearance
                .map(|value| format!("{value:.1}px"))
                .unwrap_or_else(|| "none".into()),
        );
        println!(
            "    衣服: old n={} mean={:.2} max={:.2} | new n={} mean={:.3} max={:.3} | 背景: old n={} mean={:.2} max={:.2} | new n={} mean={:.3} max={:.3}",
            old_clothes.count,
            old_clothes.mean,
            old_clothes.max,
            new_clothes.count,
            new_clothes.mean,
            new_clothes.max,
            old_bg.count,
            old_bg.mean,
            old_bg.max,
            new_bg.count,
            new_bg.mean,
            new_bg.max,
        );
        println!(
            "    头发: old mean={:.2} max={:.2} | new mean={:.3} max={:.3} | 可动区: old mean={:.2} max={:.2} p95={:.2} | new mean={:.2} max={:.2} p95={:.2}",
            old_hair.mean,
            old_hair.max,
            new_hair.mean,
            new_hair.max,
            old_movable.mean,
            old_movable.max,
            old_movable.p95,
            new_movable.mean,
            new_movable.max,
            new_movable.p95,
        );
        println!(
            "    伪影(梯度相对变化): 衣服 old={rel_clothes_old:.5} new={rel_clothes_new:.5} | 背景 old={rel_bg_old:.5} new={rel_bg_new:.5} | 端到端 {end_to_end}"
        );

        rows.push(Row {
            name,
            detected: true,
            roi: format!("{x0},{y0},{roi_w},{roi_h}"),
            coverage: coverage.confidence,
            stats: stats_line,
            clearance: clearance
                .map(|value| format!("{value:.1}"))
                .unwrap_or_else(|| "none".into()),
            old_clothes,
            new_clothes,
            old_bg,
            new_bg,
            old_hair,
            new_hair,
            old_movable,
            new_movable,
            rel_clothes_old,
            rel_clothes_new,
            rel_bg_old,
            rel_bg_new,
            changed_clothes_new,
            changed_bg_new,
            end_to_end,
            parse_ms,
            cache_hit_ms,
        });
    }

    // ---- 全局断言（单样本调试模式下不检查样本数量）----
    let filtered = std::env::var("LUMI_PHASE_D_ONLY")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if !filtered {
        assert!(
            measurable >= MIN_MEASURABLE_SAMPLES,
            "可测样本只有 {measurable} 张（要求 >= {MIN_MEASURABLE_SAMPLES}）：素材或解析 ROI 不足，结论不可用"
        );
    }
    assert!(
        end_to_end_checked >= 1,
        "没有任何样本跑通端到端 apply_body 保护路径"
    );
    write_assets_readme();
    write_metrics_csv(&rows);
    println!(
        "[阶段 D] 完成：{} 张素材，可测样本 {} 张，端到端 {} 张，总耗时 {} ms",
        rows.len(),
        measurable,
        end_to_end_checked,
        started_all.elapsed().as_millis()
    );
}

fn empty_row() -> Row {
    Row {
        name: String::new(),
        detected: false,
        roi: String::new(),
        coverage: 0.0,
        stats: String::new(),
        clearance: String::new(),
        old_clothes: DispStats::default(),
        new_clothes: DispStats::default(),
        old_bg: DispStats::default(),
        new_bg: DispStats::default(),
        old_hair: DispStats::default(),
        new_hair: DispStats::default(),
        old_movable: DispStats::default(),
        new_movable: DispStats::default(),
        rel_clothes_old: 0.0,
        rel_clothes_new: 0.0,
        rel_bg_old: 0.0,
        rel_bg_new: 0.0,
        changed_clothes_new: 0.0,
        changed_bg_new: 0.0,
        end_to_end: String::new(),
        parse_ms: 0,
        cache_hit_ms: 0,
    }
}

fn write_metrics_csv(rows: &[Row]) {
    let mut csv = String::from(
        "sample,detected,roi_xywh,confidence,stats,clearance_px,\
         old_clothes_count,old_clothes_mean_px,old_clothes_max_px,\
         new_clothes_count,new_clothes_mean_px,new_clothes_max_px,\
         old_background_count,old_background_mean_px,old_background_max_px,\
         new_background_count,new_background_mean_px,new_background_max_px,\
         old_hair_mean_px,new_hair_mean_px,\
         old_movable_mean_px,old_movable_max_px,new_movable_mean_px,new_movable_max_px,\
         clothes_rel_grad_old,clothes_rel_grad_new,background_rel_grad_old,background_rel_grad_new,\
         clothes_changed_ratio_new,background_changed_ratio_new,\
         end_to_end,parse_ms,cache_hit_ms,\n",
    );
    for row in rows {
        csv.push_str(&format!(
            "{},{},\"{}\",{:.3},{},{},{},{:.2},{:.2},{},{:.3},{:.3},{},{:.2},{:.2},{},{:.3},{:.3},{:.2},{:.3},{:.2},{:.2},{:.2},{:.2},{:.5},{:.5},{:.5},{:.5},{:.5},{:.5},{},{},{}\n",
            row.name,
            row.detected,
            row.roi,
            row.coverage,
            row.stats,
            row.clearance,
            row.old_clothes.count,
            row.old_clothes.mean,
            row.old_clothes.max,
            row.new_clothes.count,
            row.new_clothes.mean,
            row.new_clothes.max,
            row.old_bg.count,
            row.old_bg.mean,
            row.old_bg.max,
            row.new_bg.count,
            row.new_bg.mean,
            row.new_bg.max,
            row.old_hair.mean,
            row.new_hair.mean,
            row.old_movable.mean,
            row.old_movable.max,
            row.new_movable.mean,
            row.new_movable.max,
            row.rel_clothes_old,
            row.rel_clothes_new,
            row.rel_bg_old,
            row.rel_bg_new,
            row.changed_clothes_new,
            row.changed_bg_new,
            row.end_to_end,
            row.parse_ms,
            row.cache_hit_ms,
        ));
    }
    let path = out_dir().join("metrics.csv");
    std::fs::write(&path, csv)
        .unwrap_or_else(|error| panic!("写 {} 失败：{error}", path.display()));
}
