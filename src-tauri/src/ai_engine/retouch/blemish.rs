//! 智能祛痘祛斑。
//!
//! 策略：
//! - 只在皮肤蒙版内检测；
//! - 用「大尺度低通基底」的亮度残差找候选（基底尺度 > 痘印半径，避免基底被痘印自身污染）；
//! - 面积/长宽比/对比度三重约束，过暗的大块（痣）排除；
//! - 修复用皮肤加权的大尺度 RGB 基底做颜色填充，本体全强度、外侧 2px 羽化；
//! - 单 pass 修复量上限为皮肤面积的 1/12，高纹理图上宁可少修也不抹平。

use std::collections::VecDeque;

use crate::ai_engine::retouch::filter::{box_mean, luma};
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::RepairPoint;

#[derive(Debug, Default, Clone)]
pub struct BlemishReport {
    pub detected: usize,
    pub repaired: usize,
    pub skipped_reason: Option<String>,
    pub ai_report: Option<crate::ai_engine::execution::AiExecutionReport>,
}

struct Component {
    pixels: Vec<u32>,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    mean_residual: f32,
}

/// 检测环节的分步统计。
///
/// 存在的理由：阶段 0 实测「祛痘只修 26-30 像素」，但 `BlemishReport` 只暴露
/// detected/repaired 两个数，无法判断数量损失发生在「候选 → 连通域 → 面积/长宽比/对比度
/// → max_components 截断 → amount 比例」的哪一环。没有这组计数就只能靠猜。
#[derive(Debug, Default, Clone)]
pub struct DetectStats {
    /// 蒙版内 alpha > 0.3 的像素数（< 200 直接跳过整个 pass）。
    pub skin_pixels: usize,
    /// 阈值逐级抬高的实际步数（1..=4）。
    pub threshold_steps: u8,
    /// 最终生效的阈值倍率。
    pub threshold_multiplier: f32,
    /// 满足亮度残差条件的候选像素数。
    pub candidate_pixels: usize,
    /// 候选占比（相对 skin_pixels）。
    pub candidate_ratio: f32,
    /// 检测基底半径（像素）。
    pub base_radius: u32,
    /// 皮肤残差的稳健噪声估计 σ（MAD × 1.4826）。
    pub noise_sigma: f32,
    /// 通过全部约束的组件包围盒（ROI 坐标：x0,y0,x1,y1），仅用于验收诊断。
    pub component_boxes: Vec<(i32, i32, i32, i32)>,
    /// 实际被修复的组件包围盒（ROI 坐标），仅用于验收诊断。
    pub repaired_boxes: Vec<(i32, i32, i32, i32)>,
    /// 连通域总数。
    pub raw_components: usize,
    /// 因 area < 4 丢弃。
    pub dropped_too_small: usize,
    /// 因 area > max_area 丢弃。
    pub dropped_too_large: usize,
    /// 因长宽比 > 3.2 丢弃。
    pub dropped_shape: usize,
    /// 因平均残差不够深（< -0.72*threshold）丢弃。
    pub dropped_contrast: usize,
    /// 通过全部形状/对比度约束的连通域数。
    pub passed_components: usize,
    /// 通过约束后的总像素数。
    pub passed_pixels: usize,
    /// 被 max_components 截断掉的数量。
    pub truncated: usize,
    /// 按 amount 比例实际取用的数量。
    pub selected: usize,
    /// 最终实际修复的像素数。
    pub repaired_pixels: usize,
}

pub fn repair_blemishes(
    image: &mut Image16,
    mask: &SkinMask,
    blemish: f32,
    spots: f32,
    blackheads: f32,
    repair_points: &[RepairPoint],
    cancel: &CancelToken,
) -> AppResult<BlemishReport> {
    let mut report = BlemishReport::default();
    let targets = repair_targets(image, repair_points);
    let amount = blemish.max(spots).clamp(0.0, 100.0);
    // 优先走专用 AI 皮肤修复 ONNX 管线（local_detection + local_inpainting）；
    // 若用户指定了手动修复点或模型缺失，则回退到传统算法路径。
    let mut fallback_reason: Option<String> = None;
    if amount > 0.0 && targets.is_empty() {
        let (onnx_opt, exec) =
            crate::ai_engine::retouch::blemish_onnx::execute_blemishes_onnx(
                image, mask, amount, cancel,
            )?;
        if let Some(onnx_report) = onnx_opt {
            return Ok(onnx_report);
        }
        fallback_reason = exec.error_message.or(exec.fallback_reason);
    }
    if amount > 0.0 {
        let mut stats = DetectStats::default();
        let result = repair_pass(
            image,
            mask,
            amount,
            0.018 + 0.018 * (1.0 - amount / 100.0),
            0.0200,
            3,
            -0.36,
            96,
            &targets,
            cancel,
            &mut stats,
        )?;
        report.detected += result.detected;
        report.repaired += result.repaired;
        report.ai_report = Some(crate::ai_engine::execution::AiExecutionReport::fallback(
            "blemishRepair",
            Some("blemish-local-detection"),
            fallback_reason.unwrap_or_else(|| {
                if targets.is_empty() {
                    "AI 祛痘模型不可用，已回退传统算法".into()
                } else {
                    "存在手动修复点，使用传统局部修复".into()
                }
            }),
            mask.width,
            mask.height,
            stats.repaired_pixels as u64,
        ));
        if result.skipped_reason.is_some() {
            report.skipped_reason = result.skipped_reason;
        }
    }
    if blackheads > 0.0 {
        let result = repair_pass(
            image,
            mask,
            blackheads.clamp(0.0, 100.0),
            0.045 + 0.020 * (1.0 - blackheads / 100.0),
            0.0012,
            2,
            -0.30,
            120,
            &targets,
            cancel,
            &mut DetectStats::default(),
        )?;
        report.detected += result.detected;
        report.repaired += result.repaired;
        if report.skipped_reason.is_none() && result.skipped_reason.is_some() {
            report.skipped_reason = result.skipped_reason;
        }
    }
    Ok(report)
}

/// 诊断入口：完整跑一遍检测（修复作用于图像副本），返回分步统计。
///
/// 仅用于验收与质量门诊断，不进入生产渲染路径。
pub fn diagnose_blemishes(
    image: &Image16,
    mask: &SkinMask,
    blemish: f32,
    spots: f32,
    blackheads: f32,
    repair_points: &[RepairPoint],
) -> AppResult<(BlemishReport, DetectStats)> {
    let mut scratch = image.clone();
    let targets = repair_targets(&scratch, repair_points);
    let cancel = CancelToken::default();
    let mut stats = DetectStats::default();
    let mut report = BlemishReport::default();
    let amount = blemish.max(spots).clamp(0.0, 100.0);
    if amount > 0.0 {
        let result = repair_pass(
            &mut scratch,
            mask,
            amount,
            0.018 + 0.018 * (1.0 - amount / 100.0),
            0.0200,
            3,
            -0.36,
            96,
            &targets,
            &cancel,
            &mut stats,
        )?;
        report.detected += result.detected;
        report.repaired += result.repaired;
        if result.skipped_reason.is_some() {
            report.skipped_reason = result.skipped_reason;
        }
    }
    if blackheads > 0.0 {
        // 黑头是独立的第二遍检测，统计单独收集后再合并——否则它会把第一遍（痘印）
        // 的 candidate_pixels / threshold 等字段整体覆盖掉，诊断数据失去意义。
        let mut head_stats = DetectStats::default();
        let result = repair_pass(
            &mut scratch,
            mask,
            blackheads.clamp(0.0, 100.0),
            0.045 + 0.020 * (1.0 - blackheads / 100.0),
            0.0012,
            2,
            -0.30,
            120,
            &targets,
            &cancel,
            &mut head_stats,
        )?;
        report.detected += result.detected;
        report.repaired += result.repaired;
        if report.skipped_reason.is_none() {
            report.skipped_reason = result.skipped_reason;
        }
        stats.selected += head_stats.selected;
        stats.repaired_pixels += head_stats.repaired_pixels;
        stats.passed_components += head_stats.passed_components;
        stats.passed_pixels += head_stats.passed_pixels;
        stats.component_boxes.extend(head_stats.component_boxes);
        stats.repaired_boxes.extend(head_stats.repaired_boxes);
    }
    Ok((report, stats))
}

/// 手动修复点转换到图像像素坐标；为空表示全自动模式。
fn repair_targets(image: &Image16, points: &[RepairPoint]) -> Vec<(f32, f32, f32)> {
    let width = image.width().max(1) as f32;
    let height = image.height().max(1) as f32;
    points
        .iter()
        .map(|point| {
            (
                point.x * width,
                point.y * height,
                (point.radius * width).max(2.0),
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn repair_pass(
    image: &mut Image16,
    mask: &SkinMask,
    amount: f32,
    threshold: f32,
    max_area_frac: f32,
    min_area: usize,
    dark_cut: f32,
    max_components: usize,
    targets: &[(f32, f32, f32)],
    cancel: &CancelToken,
    stats: &mut DetectStats,
) -> AppResult<BlemishReport> {
    let width = mask.width;
    let height = mask.height;
    // 全 ROI 真实亮度与红度（R - 0.5*(G+B)），兼顾暗斑与红肿痘印。
    let mut luma_plane = vec![0f32; (width * height) as usize];
    let mut redness_plane = vec![0f32; (width * height) as usize];
    let mut roi_rgb = vec![[0f32; 3]; (width * height) as usize];
    let mut skin_pixels = 0usize;
    for y in 0..height {
        for x in 0..width {
            let index = (y * width + x) as usize;
            let image_x = mask.x0 + x as i32;
            let image_y = mask.y0 + y as i32;
            if image_x < 0
                || image_y < 0
                || image_x as u32 >= image.width()
                || image_y as u32 >= image.height()
            {
                continue;
            }
            let px = image.get_pixel(image_x as u32, image_y as u32).0;
            let r = px[0] as f32 / CHANNEL_MAX;
            let g = px[1] as f32 / CHANNEL_MAX;
            let b = px[2] as f32 / CHANNEL_MAX;
            roi_rgb[index] = [r, g, b];
            luma_plane[index] = luma(px);
            redness_plane[index] = r - 0.5 * (g + b);
            if mask.alpha[index] > 0.3 {
                skin_pixels += 1;
            }
        }
    }
    stats.skin_pixels = stats.skin_pixels.max(skin_pixels);
    if skin_pixels < 200 {
        return Ok(BlemishReport::default());
    }

    // ---------- 检测基底：大尺度低通 ----------
    // 旧实现把小尺度盒均值（ROI 宽 ×1.6%，7~9px 窗）直接当基底：痘印半径一旦接近
    // 窗口尺寸，窗口里几乎全是痘印，基底跟着变暗、残差消失，只剩痘印边缘是候选，
    // 一颗痘印被拆成环形碎片，再被 area<3 与羽化混合比先后吃掉。
    // 实测（src-tauri/tests/v2_phase_b_blemish_synthetic.rs）：注入 556 像素的痘印
    // 只修了 32 像素，相对无瑕疵原图的亮度距离仅改善 1.8% —— 与真实素材上
    // 「祛痘几乎无效」的观感完全一致。
    //
    // 现在换用 r_large = ROI 宽度 7.5%（10~48px）作为基底尺度：半径 ≤ r_large/2 的
    // 痘印在基底里不会被自身吃掉，残差覆盖整个痘印，得到的是实心连通域而不是环。
    let r_large = ((width as f32 * 0.075).round() as u32).clamp(10, 48);
    stats.base_radius = r_large;
    let base_large = box_mean(&luma_plane, width, height, r_large);
    let base_redness = box_mean(&redness_plane, width, height, r_large);

    // Phase B：提取 4px 半径高频毛孔纹理层，用于修复时从健康邻域移植真实肤质
    let hf_layer = extract_high_frequency_layer(&roi_rgb, width, height, 4);

    // 修复填充色用「皮肤加权的大尺度 RGB 基底」。
    // 旧实现采样连通域外一圈皮肤像素求均值：痘印成片时环里本身就含邻近痘印的暗色，
    // 填充色偏暗，修完还是一块浅暗斑。大尺度基底取的是这一片皮肤的自然明暗与色调。
    let base_rgb = skin_weighted_rgb_base(image, mask, r_large);

    // 蒙版腐蚀（「皮肤置信图」）：box_mean(alpha, 3) > 0.85 的区域才算可安全修复的皮肤。
    //
    // 为什么必须有这一步：大尺度基底会把发际线、眉毛、眼睛、唇线的暗色平均进来，
    // 于是紧贴这些边界的皮肤像素残差天然为负 —— 它们会被当成痘印反复「修复」，
    // 结果是把眼线/唇缘/发际线糊开，而真正的痘印一个没修。
    // 实测（docs/assets/v2_phase_b/roi_candidates.png）：未腐蚀时 133×231 的 ROI 内
    // 有 2137 个候选像素，几乎全部落在五官与头发边界上。
    let mut alpha_plane = vec![0f32; luma_plane.len()];
    for (index, value) in alpha_plane.iter_mut().enumerate() {
        *value = mask.alpha[index].clamp(0.0, 1.0);
    }
    let skin_confidence = box_mean(&alpha_plane, width, height, 3);

    // 自适应门限：用**高频残差**（luma - 2px 盒均值）的 MAD 估计传感器噪声。
    //
    // 早先版本直接拿「luma - 大尺度基底」的 MAD 当噪声：这个量里含脸部的真实
    // 明暗结构（鼻影、颧骨高光），在 133px 的人脸上 σ 被抬到 0.043，于是
    // active_threshold = 2.2σ = 0.094 —— 只有最黑的闭口才会被当成痘印，
    // 弱一点的痘印一个都修不掉（实测合成痘印平均改善 -4%）。
    // 高频残差只反映噪点与微纹理，σ 落在 0.003~0.010，阈值由固定基准主导。
    let high_pass = box_mean(&luma_plane, width, height, 2);
    let mut abs_residual: Vec<f32> = Vec::new();
    for index in 0..luma_plane.len() {
        if skin_confidence[index] > 0.85 {
            abs_residual.push((luma_plane[index] - high_pass[index]).abs());
        }
    }
    let noise_sigma = median_in_place(&mut abs_residual) * 1.4826;
    stats.noise_sigma = noise_sigma;
    // 噪声抬阈上限只有基准的 1.6 倍：再高就会「越脏越不修」。
    let active_threshold = threshold.max((noise_sigma * 3.0).min(threshold * 1.6));
    stats.threshold_steps = 1;
    stats.threshold_multiplier = if threshold > 0.0 {
        active_threshold / threshold
    } else {
        1.0
    };

    // 局部亮度自适应：暗部皮肤同样的相对对比度，绝对残差更小，
    // 按局部基底亮度温和缩放，正常光（base ≈ 0.55）保持基准灵敏度。
    let mut candidate = vec![false; luma_plane.len()];
    let mut candidate_count = 0usize;
    let high_conf_pixels = skin_confidence.iter().filter(|&&c| c > 0.85).count();
    let conf_floor = if !targets.is_empty() {
        0.25
    } else if high_conf_pixels >= 200 {
        0.85
    } else {
        0.42
    };
    for index in 0..luma_plane.len() {
        if skin_confidence[index] <= conf_floor {
            continue;
        }
        let local_base = base_large[index];
        let luma_scale = (0.45 + 0.55 * (local_base / 0.55).clamp(0.40, 1.30)).clamp(0.60, 1.25);
        let local_thresh = active_threshold * luma_scale;
        let local_dark_cut = dark_cut * (local_base / 0.55).clamp(0.45, 1.25);
        let residual = luma_plane[index] - local_base;
        let red_excess = redness_plane[index] - base_redness[index];
        let pass_dark_cut = !targets.is_empty() || residual > local_dark_cut;
        // 亮度暗斑 OR 明显泛红痘印（且不过暗，保留黑痣）
        let is_dark_blemish = residual < -local_thresh && pass_dark_cut;
        let is_red_blemish =
            red_excess > (local_thresh * 0.90).max(0.018) && residual < 0.025 && pass_dark_cut;
        if (is_dark_blemish || is_red_blemish) && luma_plane[index] > 0.04 {
            candidate[index] = true;
            candidate_count += 1;
        }
    }
    stats.candidate_pixels = candidate_count;
    if skin_pixels > 0 {
        stats.candidate_ratio = candidate_count as f32 / skin_pixels as f32;
    }

    let w = width as i32;
    let h = height as i32;
    let len = luma_plane.len();

    // 1 像素膨胀后的「痘印可能占据的区域」：候选像素本身 + 其 8 邻域。
    let mut region = vec![false; len];
    for index in 0..len {
        if !candidate[index] {
            continue;
        }
        let x = (index as i32) % w;
        let y = (index as i32) / w;
        for dy in -1..=1i32 {
            for dx in -1..=1i32 {
                let nx = x + dx;
                let ny = y + dy;
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                region[(ny * w + nx) as usize] = true;
            }
        }
    }

    // 面积上限以皮肤像素占比表达，随分辨率自然缩放。
    // 旧实现用 (ROI 宽度 × 0.045)^2，同一个斑在 1600px 预览被判「过大」、
    // 在 3200px 又被接受，预览与出图结果不一致。
    let max_area = ((skin_pixels as f32) * max_area_frac).max(48.0) as usize;

    let mut visited = vec![false; len];
    let mut components: Vec<Component> = Vec::new();
    for start in 0..len {
        if !candidate[start] || visited[start] {
            continue;
        }
        let mut queue = VecDeque::new();
        queue.push_back(start);
        visited[start] = true;
        let mut pixels: Vec<u32> = Vec::new();
        let mut contrast_sum = 0f32;
        let mut x0 = i32::MAX;
        let mut y0 = i32::MAX;
        let mut x1 = i32::MIN;
        let mut y1 = i32::MIN;
        while let Some(index) = queue.pop_front() {
            let x = (index as i32) % w;
            let y = (index as i32) / w;
            if candidate[index] {
                pixels.push(index as u32);
                let dark_drop = base_large[index] - luma_plane[index];
                let red_drop = (redness_plane[index] - base_redness[index]) * 1.1;
                contrast_sum += dark_drop.max(red_drop);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let neighbor = (ny * w + nx) as usize;
                    if region[neighbor] && !visited[neighbor] {
                        visited[neighbor] = true;
                        queue.push_back(neighbor);
                    }
                }
            }
        }

        stats.raw_components += 1;
        let area = pixels.len();
        if pixels.is_empty() {
            continue;
        }
        if area < min_area {
            stats.dropped_too_small += 1;
            continue;
        }
        if area > max_area {
            stats.dropped_too_large += 1;
            continue;
        }
        let box_width = (x1 - x0 + 1).max(1);
        let box_height = (y1 - y0 + 1).max(1);
        let aspect = box_width.max(box_height) as f32 / box_width.min(box_height).max(1) as f32;
        if aspect > 3.6 {
            stats.dropped_shape += 1;
            continue;
        }
        // 填充率：候选像素 / 包围盒面积。真实的痘印是实心团块（≥0.4）；
        // 眼线、睫毛、眉毛、鼻孔这类「稀疏的高反差细结构」填充率只有 0.02~0.15。
        // 蒙版腐蚀挡不住它们 —— 6 类语义分割在 133px 的人脸上会把眼/唇判成皮肤，
        // 实测（debug_blot_repair）有 33×46 的稀疏组件被当成痘印整块填平，
        // 干净图误伤 0.0066（相当于把眼线糊掉）。
        let fill_ratio = area as f32 / (box_width * box_height) as f32;
        if fill_ratio < 0.30 {
            stats.dropped_shape += 1;
            continue;
        }
        // 尺寸上限：单颗痘印/黑头不可能超过人脸的 1/5 宽。合并成片的团块宁可漏修，
        // 也不能把五官结构当痘印整块抹掉。
        let max_span_w = ((width as f32 * 0.22).round() as i32).clamp(10, 72);
        let max_span_h = ((height as f32 * 0.10).round() as i32).clamp(10, 72);
        if box_width > max_span_w || box_height > max_span_h {
            stats.dropped_too_large += 1;
            continue;
        }
        let mean_contrast = contrast_sum / area as f32;
        if mean_contrast < active_threshold * 0.65 {
            stats.dropped_contrast += 1;
            continue;
        }
        let mean_residual = -mean_contrast;
        if !targets.is_empty() {
            let center_x = mask.x0 as f32 + (x0 + x1) as f32 * 0.5;
            let center_y = mask.y0 as f32 + (y0 + y1) as f32 * 0.5;
            let hit = targets.iter().any(|(target_x, target_y, hit_radius)| {
                let dx = center_x - target_x;
                let dy = center_y - target_y;
                dx * dx + dy * dy <= hit_radius * hit_radius
            });
            if !hit {
                continue;
            }
        }
        stats.passed_components += 1;
        stats.passed_pixels += area;
        stats.component_boxes.push((x0, y0, x1, y1));
        components.push(Component {
            pixels,
            x0,
            y0,
            x1,
            y1,
            mean_residual,
        });
    }

    components.sort_by(|a, b| {
        a.mean_residual
            .partial_cmp(&b.mean_residual)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let capped_len = if targets.is_empty() {
        components.len().min(max_components)
    } else {
        components.len()
    };
    stats.truncated = components.len().saturating_sub(capped_len);
    if capped_len == 0 {
        return Ok(BlemishReport::default());
    }
    stats.selected = capped_len;

    // 填充强度只由 amount 轻微调制：自然档也必须把痘印真正盖住，
    // 否则用户看到的就是「自然档没反应、强档才动」。
    let strength = (0.80 + 0.15 * (amount / 100.0)).clamp(0.80, 0.95);
    // 接缝羽化半径：本体全强度填充，外侧逐像素递减，避免硬边色块。
    let feather = 2i32;
    // 单次 pass 的修复预算：不超过皮肤面积的 1/12。
    // 高纹理/雀斑图上宁可少修，也不能把整片皮肤抹平。
    let repair_budget = (skin_pixels / 12).max(64);

    let mut member = vec![false; len];
    let mut repaired = 0usize;
    for component in components.iter().take(capped_len) {
        cancel.check()?;
        if stats.repaired_pixels >= repair_budget {
            break;
        }
        for pixel in component.pixels.iter() {
            member[*pixel as usize] = true;
        }

        let bx0 = (component.x0 - feather).max(0);
        let by0 = (component.y0 - feather).max(0);
        let bx1 = (component.x1 + feather).min(w - 1);
        let by1 = (component.y1 + feather).min(h - 1);
        let bw = (bx1 - bx0 + 1) as usize;
        let bh = (by1 - by0 + 1) as usize;

        // 到组件本体的距离：0 = 本体像素，1..=feather = 外圈接缝像素。
        // 旧实现用「到外缘的深度」当混合比，1~2 像素宽的小组件深度恒为 1~2，
        // 混合比被压到 8%~25%，等于把痘印轻轻擦了一下、几乎没改 —— 这是
        // 「修了但看不出效果」的第二个原因。现在本体一律全强度，只在外面羽化。
        let mut dist = vec![i32::MAX; bw * bh];
        let mut queue: VecDeque<(i32, i32)> = VecDeque::new();
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let local = ((y - by0) as usize) * bw + (x - bx0) as usize;
                if member[(y * w + x) as usize] {
                    dist[local] = 0;
                    continue;
                }
                let touches = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)]
                    .iter()
                    .any(|(dx, dy)| {
                        let nx = x + dx;
                        let ny = y + dy;
                        nx >= 0 && ny >= 0 && nx < w && ny < h && member[(ny * w + nx) as usize]
                    });
                if touches {
                    dist[local] = 1;
                    queue.push_back((x, y));
                }
            }
        }
        while let Some((x, y)) = queue.pop_front() {
            let d = dist[((y - by0) as usize) * bw + (x - bx0) as usize];
            if d >= feather {
                continue;
            }
            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                let nx = x + dx;
                let ny = y + dy;
                if nx < bx0 || ny < by0 || nx > bx1 || ny > by1 {
                    continue;
                }
                let local = ((ny - by0) as usize) * bw + (nx - bx0) as usize;
                if dist[local] == i32::MAX {
                    dist[local] = d + 1;
                    queue.push_back((nx, ny));
                }
            }
        }

        let comp_w = (component.x1 - component.x0 + 1).max(1);
        let comp_h = (component.y1 - component.y0 + 1).max(1);
        let donor_offset = pick_donor_offset(
            &component.pixels,
            w,
            h,
            comp_w,
            comp_h,
            &member,
            &skin_confidence,
        );

        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let index = (y * w + x) as usize;
                if mask.alpha[index] <= 0.35 {
                    continue;
                }
                let d = dist[((y - by0) as usize) * bw + (x - bx0) as usize];
                if d == i32::MAX || d > feather {
                    continue;
                }
                let mix = if d == 0 {
                    strength
                } else {
                    let t = 1.0 - d as f32 / (feather + 1) as f32;
                    strength * t * t
                };
                let image_x = mask.x0 + x;
                let image_y = mask.y0 + y;
                if image_x < 0
                    || image_y < 0
                    || image_x as u32 >= image.width()
                    || image_y as u32 >= image.height()
                {
                    continue;
                }
                let base = base_rgb[index];
                let tex = if let Some((ox, oy)) = donor_offset {
                    let sx = (x + ox).clamp(0, w - 1) as usize;
                    let sy = (y + oy).clamp(0, h - 1) as usize;
                    let si = sy * w as usize + sx;
                    if !member[si] && skin_confidence[si] > 0.55 {
                        hf_layer[si]
                    } else {
                        [0.0; 3]
                    }
                } else {
                    [0.0; 3]
                };
                let target = [
                    (base[0] + tex[0] * 0.90).clamp(0.0, 1.0),
                    (base[1] + tex[1] * 0.90).clamp(0.0, 1.0),
                    (base[2] + tex[2] * 0.90).clamp(0.0, 1.0),
                ];
                let pixel = image.get_pixel_mut(image_x as u32, image_y as u32);
                for channel in 0..3 {
                    let source = pixel.0[channel] as f32 / CHANNEL_MAX;
                    let value = (source + (target[channel] - source) * mix).clamp(0.0, 1.0);
                    pixel.0[channel] = (value * CHANNEL_MAX).round() as u16;
                }
                stats.repaired_pixels += 1;
            }
        }
        repaired += 1;
        stats
            .repaired_boxes
            .push((component.x0, component.y0, component.x1, component.y1));
        for pixel in component.pixels.iter() {
            member[*pixel as usize] = false;
        }
    }

    Ok(BlemishReport {
        detected: components.len(),
        repaired,
        skipped_reason: None,
        ai_report: None,
    })
}

/// 中位数（会重排输入切片）。
fn median_in_place(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mid = values.len() / 2;
    let (_, median, _) = values.select_nth_unstable_by(mid, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    *median
}

fn extract_high_frequency_layer(
    roi_rgb: &[[f32; 3]],
    width: u32,
    height: u32,
    radius: u32,
) -> Vec<[f32; 3]> {
    let r_ch: Vec<f32> = roi_rgb.iter().map(|c| c[0]).collect();
    let g_ch: Vec<f32> = roi_rgb.iter().map(|c| c[1]).collect();
    let b_ch: Vec<f32> = roi_rgb.iter().map(|c| c[2]).collect();
    let lr = box_mean(&r_ch, width, height, radius);
    let lg = box_mean(&g_ch, width, height, radius);
    let lb = box_mean(&b_ch, width, height, radius);
    roi_rgb
        .iter()
        .enumerate()
        .map(|(i, c)| [c[0] - lr[i], c[1] - lg[i], c[2] - lb[i]])
        .collect()
}

fn pick_donor_offset(
    pixels: &[u32],
    w: i32,
    h: i32,
    comp_w: i32,
    comp_h: i32,
    member: &[bool],
    skin_confidence: &[f32],
) -> Option<(i32, i32)> {
    let cands = [
        (comp_w + 3, 0),
        (-(comp_w + 3), 0),
        (0, comp_h + 3),
        (0, -(comp_h + 3)),
    ];
    let mut best: Option<((i32, i32), usize)> = None;
    for &(ox, oy) in &cands {
        let mut valid = 0usize;
        for &p in pixels {
            let x = (p as i32) % w + ox;
            let y = (p as i32) / w + oy;
            if x >= 0 && y >= 0 && x < w && y < h {
                let idx = (y * w + x) as usize;
                if !member[idx] && skin_confidence[idx] > 0.55 {
                    valid += 1;
                }
            }
        }
        if valid > 0 && best.map(|(_, b)| valid > b).unwrap_or(true) {
            best = Some(((ox, oy), valid));
        }
    }
    best.map(|(off, _)| off)
}

/// 皮肤加权的大尺度 RGB 基底（ROI 尺寸，归一化 0..1）。
///
/// 权重取皮肤蒙版 alpha：发际线、嘴唇、眼睛、背景不参与颜色估计，
/// 于是痘印位置上的「干净皮肤色」不会被五官的暗色拉偏。
fn skin_weighted_rgb_base(image: &Image16, mask: &SkinMask, radius: u32) -> Vec<[f32; 3]> {
    let w = mask.width as usize;
    let h = mask.height as usize;
    let len = w * h;
    let mut weights = vec![0f32; len];
    let mut planes = [vec![0f32; len], vec![0f32; len], vec![0f32; len]];
    for y in 0..h {
        for x in 0..w {
            let index = y * w + x;
            let image_x = mask.x0 + x as i32;
            let image_y = mask.y0 + y as i32;
            if image_x < 0 || image_y < 0 {
                continue;
            }
            if image_x as u32 >= image.width() || image_y as u32 >= image.height() {
                continue;
            }
            let alpha = mask.alpha[index].clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            weights[index] = alpha;
            let pixel = image.get_pixel(image_x as u32, image_y as u32).0;
            for channel in 0..3 {
                planes[channel][index] = pixel[channel] as f32 / CHANNEL_MAX;
            }
        }
    }
    let weight_mean = box_mean(&weights, mask.width, mask.height, radius);
    let mut out = vec![[0f32; 3]; len];
    for channel in 0..3 {
        let product: Vec<f32> = planes[channel]
            .iter()
            .zip(weights.iter())
            .map(|(color, weight)| color * weight)
            .collect();
        let product_mean = box_mean(&product, mask.width, mask.height, radius);
        for index in 0..len {
            let denom = weight_mean[index];
            out[index][channel] = if denom > 1e-4 {
                (product_mean[index] / denom).clamp(0.0, 1.5)
            } else {
                planes[channel][index]
            };
        }
    }
    out
}
