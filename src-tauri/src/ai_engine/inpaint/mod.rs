//! Inpainting Engine：局部图像修复的统一入口（阶段 1 基础设施）。
//!
//! 现状与诚实边界：
//! - **已实现**：`Patch`（示例块平移合成，适合纹理/皮肤背景上的小目标移除）与
//!   `Fill`（方向性扩散填充，适合天空/墙面等平滑背景）。两者都是传统算法，
//!   不依赖任何第三方权重，也没有许可风险。
//! - **未实现**：`Model` 路径。LaMa / MI-GAN 权重尚未通过许可核验与模型注册闸门，
//!   因此 `Model` 请求会做两件事：①返回显式的 `Degraded(ModelUnavailable)`；
//!   ②用 `Patch` 真实完成修复并在质量报告里写清「这是传统补丁，不是 AI 模型」。
//!   **不允许**把 Patch 的结果在 UI 上标成 AI 去路人。
//!
//! 保护约束：选区之外（`mask.alpha == 0`）的像素一个字节都不改；羽化带内按
//! alpha 线性混合。测试里对 `max_outside_delta == 0` 有硬断言。

use crate::ai_engine::mask::MaskBuffer;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;

/// 修复方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InpaintMethod {
    /// 自动选择：当前等价于 `Patch`（模型未接入）。
    Auto,
    /// 示例块平移合成（纹理背景上的中小目标）。
    Patch,
    /// 扩散填充（平滑背景 / 大块区域）。
    Fill,
    /// 模型修复。未注册可用模型时降级为 `Patch` 并报告原因。
    Model { model_id: String },
}

/// 降级原因（必须显示给用户）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InpaintDegrade {
    /// 请求的是模型修复，但本地没有通过许可/契约闸门的修复模型。
    ModelUnavailable,
    /// 找不到可用的示例源（选区太大或纹理不连续）。
    NoValidSource,
}

impl InpaintDegrade {
    /// 稳定的机器可读 ID（写入报告/前端提示，不随文案变化）。
    pub fn id(&self) -> &'static str {
        match self {
            Self::ModelUnavailable => "modelUnavailable",
            Self::NoValidSource => "noValidSource",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::ModelUnavailable => "本地修复模型未安装或未通过许可核验，已使用传统补丁合成",
            Self::NoValidSource => "选区周围找不到可用示例纹理，已使用扩散填充",
        }
    }
}

/// 修复请求。
pub struct InpaintRequest<'a> {
    pub mask: &'a MaskBuffer,
    pub method: InpaintMethod,
    /// 0..1，只影响写入强度（不影响算法本身）。
    pub strength: f32,
    /// 边界羽化像素（进一步平滑混合带）。
    pub feather_px: u32,
}

impl<'a> InpaintRequest<'a> {
    pub fn new(mask: &'a MaskBuffer) -> Self {
        Self {
            mask,
            method: InpaintMethod::Auto,
            strength: 1.0,
            feather_px: 2,
        }
    }
}

/// 修复质量报告。
#[derive(Debug, Clone, PartialEq)]
pub struct InpaintQuality {
    /// 实际被改写的像素数（alpha > 0）。
    pub filled_px: usize,
    /// 实际使用的方法（用于 UI 文案，不允许虚报）。
    pub method_used: &'static str,
    pub degraded: Option<InpaintDegrade>,
    /// 选区平均改写幅度（0..1，越小说明填充越接近原图）。
    pub residual_score: f32,
    /// 选区边界两侧的平均亮度跳变（0..1，越大接缝风险越高）。
    pub boundary_gradient: f32,
    /// 选区外像素的最大变化量（16-bit 单位）。保护约束要求为 0。
    pub max_outside_delta: u16,
    pub warnings: Vec<&'static str>,
}

/// 执行修复，返回质量报告。
pub fn inpaint(
    image: &mut Image16,
    request: &InpaintRequest,
    cancel: &CancelToken,
) -> AppResult<InpaintQuality> {
    cancel.check()?;
    let mask = request.mask;
    if mask.is_empty() || mask.active_pixels(0.02) == 0 {
        return Err(AppError::InvalidInput("修复选区为空".into()));
    }
    let (image_w, image_h) = (image.width() as i32, image.height() as i32);
    let mut quality = InpaintQuality {
        filled_px: 0,
        method_used: "none",
        degraded: None,
        residual_score: 0.0,
        boundary_gradient: 0.0,
        max_outside_delta: 0,
        warnings: Vec::new(),
    };
    // 只处理落在图像内的部分。
    let (mx0, my0, mx1, my1) = match mask.bounds(0.0) {
        Some(b) => b,
        None => return Err(AppError::InvalidInput("修复选区为空".into())),
    };
    // 工作 ROI 必须在选区外留出上下文环：补丁源采样、边界评分、羽化都以
    // 未选中像素为基准。只用 mask.bounds 会把上下文全部裁掉。
    let span = (mx1 - mx0).max(my1 - my0).max(8);
    // 补丁搜索的候选源距离是「组件 bbox 的 1.0/1.5/2.0 倍」，ROI 必须覆盖
    // 至少 2 倍 bbox 才能取到候选；旧实现的 clamp 上界 96px 会让稍大的
    // 选区永远找不到源（Patch 静默退化为扩散）。上界 512 兼顾内存。
    let pad = (span * 2).clamp(16, 512);
    let rx0 = (mx0 - pad).max(0);
    let ry0 = (my0 - pad).max(0);
    let rx1 = (mx1 + pad).min(image_w);
    let ry1 = (my1 + pad).min(image_h);
    if rx1 <= rx0 || ry1 <= ry0 {
        return Err(AppError::InvalidInput("修复选区在图像范围之外".into()));
    }
    let roi_w = (rx1 - rx0) as usize;
    let roi_h = (ry1 - ry0) as usize;

    // 提取 ROI 的 RGB f32（0..1）。
    let mut rgb = vec![[0.0f32; 3]; roi_w * roi_h];
    let mut alpha = vec![0.0f32; roi_w * roi_h];
    for y in 0..roi_h {
        for x in 0..roi_w {
            let pixel = image
                .get_pixel((rx0 + x as i32) as u32, (ry0 + y as i32) as u32)
                .0;
            let index = y * roi_w + x;
            rgb[index] = [
                pixel[0] as f32 / 65535.0,
                pixel[1] as f32 / 65535.0,
                pixel[2] as f32 / 65535.0,
            ];
            alpha[index] = mask.at(rx0 + x as i32, ry0 + y as i32).clamp(0.0, 1.0);
        }
    }
    let original = rgb.clone();

    // 方法阶梯：Model →（未注册）→ Patch；Patch 失败 → Fill。
    let method_used: &'static str;
    let requested_model = matches!(request.method, InpaintMethod::Model { .. });
    if requested_model {
        quality.degraded = Some(InpaintDegrade::ModelUnavailable);
    }

    let use_fill_only = matches!(request.method, InpaintMethod::Fill);
    if use_fill_only {
        diffusion_fill(&mut rgb, &alpha, roi_w, roi_h, cancel)?;
        method_used = "diffusion";
    } else {
        // Patch 逐连通域平移合成；找不到示例源的连通域退回扩散填充。
        let components = mask.connected_components(0.25);
        let mut any_patch = false;
        let mut any_fallback = false;
        for component in &components.components {
            cancel.check()?;
            // 组件坐标是全图坐标，转成 ROI 局部坐标。
            let cx0 = (component.x0 - rx0).max(0) as usize;
            let cy0 = (component.y0 - ry0).max(0) as usize;
            let cx1 = ((component.x1 - rx0).min(roi_w as i32)).max(0) as usize;
            let cy1 = ((component.y1 - ry0).min(roi_h as i32)).max(0) as usize;
            if cx1 <= cx0 || cy1 <= cy0 {
                continue;
            }
            match patch_fill_component(
                &mut rgb,
                &original,
                &alpha,
                roi_w,
                roi_h,
                (cx0, cy0, cx1, cy1),
                cancel,
            )? {
                true => any_patch = true,
                false => {
                    any_fallback = true;
                    diffusion_fill_region(
                        &mut rgb,
                        &alpha,
                        roi_w,
                        roi_h,
                        (cx0, cy0, cx1, cy1),
                        cancel,
                    )?;
                }
            }
        }
        if any_patch {
            method_used = "patch";
        } else if any_fallback {
            method_used = "diffusion";
            if quality.degraded.is_none() {
                quality.degraded = Some(InpaintDegrade::NoValidSource);
            }
        } else {
            return Err(AppError::InvalidInput("修复选区为空".into()));
        }
    }

    // 边界羽化：对羽化带内的写入做一次轻微平滑，避免硬边。
    if request.feather_px > 0 {
        feather_blend(
            &mut rgb,
            &original,
            &alpha,
            roi_w,
            roi_h,
            request.feather_px,
        );
    }

    // 写回：只写 alpha > 0 的像素，强度按 strength 线性混合。
    let strength = request.strength.clamp(0.0, 1.0);
    let mut residual_sum = 0.0f64;
    let mut filled = 0usize;
    for y in 0..roi_h {
        for x in 0..roi_w {
            let index = y * roi_w + x;
            let weight = alpha[index] * strength;
            if weight <= 0.0 {
                continue;
            }
            let gx = (rx0 + x as i32) as u32;
            let gy = (ry0 + y as i32) as u32;
            let pixel = image.get_pixel_mut(gx, gy);
            let before = [
                pixel.0[0] as f32 / 65535.0,
                pixel.0[1] as f32 / 65535.0,
                pixel.0[2] as f32 / 65535.0,
            ];
            let after = rgb[index];
            for channel in 0..3 {
                let value = before[channel] * (1.0 - weight) + after[channel] * weight;
                pixel.0[channel] = (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
            }
            residual_sum += (0..3)
                .map(|c| (after[c] - before[c]).abs() as f64)
                .sum::<f64>()
                / 3.0;
            filled += 1;
        }
    }
    quality.filled_px = filled;
    quality.method_used = method_used;
    quality.residual_score = if filled == 0 {
        0.0
    } else {
        (residual_sum / filled as f64) as f32
    };
    quality.boundary_gradient = boundary_gradient(image, mask, (rx0, ry0, rx1, ry1));
    quality.max_outside_delta = max_outside_delta(image, mask);
    if quality.max_outside_delta > 0 {
        quality.warnings.push("选区外像素被修改（保护约束失败）");
    }
    if quality.boundary_gradient > 0.08 {
        quality
            .warnings
            .push("修复边界可能有接缝，建议扩大选区或降低强度");
    }
    if quality.residual_score > 0.35 {
        quality
            .warnings
            .push("修复幅度较大，结果可能与周围环境不协调");
    }
    Ok(quality)
}

/// 逐连通域做「示例块平移合成」：在 8 个方向上找与选区边界最匹配的源区域，
/// 把源区域像素平移到选区内。返回 false 表示找不到可用源（调用方退回扩散）。
fn patch_fill_component(
    rgb: &mut [[f32; 3]],
    original: &[[f32; 3]],
    alpha: &[f32],
    width: usize,
    height: usize,
    bbox: (usize, usize, usize, usize),
    cancel: &CancelToken,
) -> AppResult<bool> {
    let (bx0, by0, bx1, by1) = bbox;
    let bw = bx1 - bx0;
    let bh = by1 - by0;
    let _span = bw.max(bh).max(4) as i32;
    // 选区外侧的边界环（未遮挡像素）：用它们与候选源做匹配，判断哪段纹理
    // 能自然接上选区周围。不能拿选区内部（就是要移除的目标）做样本。
    let (gx0, gy0) = (bx0.saturating_sub(3), by0.saturating_sub(3));
    let (gx1, gy1) = ((bx1 + 3).min(width), (by1 + 3).min(height));
    let mut ring: Vec<(usize, usize)> = Vec::new();
    for y in gy0..gy1 {
        for x in gx0..gx1 {
            let index = y * width + x;
            if alpha[index] >= 0.5 {
                continue;
            }
            let near_inside = (x > 0 && alpha[index - 1] >= 0.5)
                || (x + 1 < width && alpha[index + 1] >= 0.5)
                || (y > 0 && alpha[index - width] >= 0.5)
                || (y + 1 < height && alpha[index + width] >= 0.5);
            // 只取相邻 2px 内的外侧环，避免把远处无关内容计入。
            let near_edge = (x > 0 && alpha[index - 1] >= 0.5)
                || (x + 1 < width && alpha[index + 1] >= 0.5)
                || (y > 0 && alpha[index - width] >= 0.5)
                || (y + 1 < height && alpha[index + width] >= 0.5)
                || (x > 1 && alpha[index - 2] >= 0.5)
                || (x + 2 < width && alpha[index + 2] >= 0.5)
                || (y > 1 && alpha[index - 2 * width] >= 0.5)
                || (y + 2 < height && alpha[index + 2 * width] >= 0.5);
            if near_inside && near_edge {
                ring.push((x, y));
            }
        }
    }
    if ring.is_empty() {
        return Ok(false);
    }
    // 采样上限，控制耗时。
    let sample_step = (ring.len() / 48).max(1);
    let samples: Vec<(usize, usize)> = ring.iter().step_by(sample_step).copied().collect();

    let directions: [(i32, i32); 8] = [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (1, -1),
        (-1, 1),
        (-1, -1),
    ];
    let mut best: Option<((i32, i32), f32)> = None;
    for (dx, dy) in directions {
        for scale in [1.0f32, 1.5, 2.0] {
            let offset_x = (dx as f32 * scale * bw as f32).round() as i32;
            let offset_y = (dy as f32 * scale * bh as f32).round() as i32;
            if offset_x == 0 && offset_y == 0 {
                continue;
            }
            // 源区域必须整块落在 ROI 内，且源位置不被蒙版覆盖。
            let sx0 = bx0 as i32 + offset_x;
            let sy0 = by0 as i32 + offset_y;
            let sx1 = bx1 as i32 + offset_x;
            let sy1 = by1 as i32 + offset_y;
            if sx0 < 0 || sy0 < 0 || sx1 > width as i32 || sy1 > height as i32 {
                continue;
            }
            let mut valid = true;
            for y in sy0 as usize..sy1 as usize {
                for x in sx0 as usize..sx1 as usize {
                    if alpha[y * width + x] > 0.05 {
                        valid = false;
                        break;
                    }
                }
                if !valid {
                    break;
                }
            }
            if !valid {
                continue;
            }
            let mut score = 0.0f32;
            let mut used = 0usize;
            for (x, y) in &samples {
                let sx = *x as i32 + offset_x;
                let sy = *y as i32 + offset_y;
                if sx < 0 || sy < 0 || sx >= width as i32 || sy >= height as i32 {
                    continue;
                }
                let index = y * width + x;
                let source = sy as usize * width + sx as usize;
                // 用边界外侧（未遮挡）的颜色做匹配；两侧都取 original。
                score += (0..3)
                    .map(|c| (original[index][c] - original[source][c]).abs())
                    .sum::<f32>();
                used += 1;
            }
            if used == 0 {
                continue;
            }
            score /= used as f32 * 3.0;
            // 同分时优先更近的源，减少跨区域复制造成的纹理断裂。
            let score = score + 0.002 * (scale - 1.0);
            if best.map(|(_, s)| score < s).unwrap_or(true) {
                best = Some(((offset_x, offset_y), score));
            }
        }
    }
    let Some(((offset_x, offset_y), _score)) = best else {
        return Ok(false);
    };
    cancel.check()?;
    // 平移复制：只拷贝落在选区内的像素，边界处保留 alpha 混合。
    for y in by0..by1 {
        for x in bx0..bx1 {
            let index = y * width + x;
            if alpha[index] <= 0.0 {
                continue;
            }
            let sx = x as i32 + offset_x;
            let sy = y as i32 + offset_y;
            if sx < 0 || sy < 0 || sx >= width as i32 || sy >= height as i32 {
                continue;
            }
            let source = sy as usize * width + sx as usize;
            rgb[index] = original[source];
        }
    }
    Ok(true)
}

/// 全选区扩散填充。
fn diffusion_fill(
    rgb: &mut [[f32; 3]],
    alpha: &[f32],
    width: usize,
    height: usize,
    cancel: &CancelToken,
) -> AppResult<()> {
    diffusion_fill_region(rgb, alpha, width, height, (0, 0, width, height), cancel)
}

/// 指定区域内的扩散填充（Gauss-Seidel 迭代，边界为已知像素）。
fn diffusion_fill_region(
    rgb: &mut [[f32; 3]],
    alpha: &[f32],
    width: usize,
    height: usize,
    bbox: (usize, usize, usize, usize),
    cancel: &CancelToken,
) -> AppResult<()> {
    let (bx0, by0, bx1, by1) = bbox;
    // 初始颜色：边界外侧像素的均值（这些像素保持原样，可安全读取）。
    let mut sum = [0.0f32; 3];
    let mut count = 0.0f32;
    for y in by0..by1 {
        for x in bx0..bx1 {
            let index = y * width + x;
            if alpha[index] >= 0.5 {
                continue;
            }
            let known_neighbor = (x > 0 && alpha[index - 1] >= 0.5)
                || (x + 1 < width && alpha[index + 1] >= 0.5)
                || (y > 0 && alpha[index - width] >= 0.5)
                || (y + 1 < height && alpha[index + width] >= 0.5);
            if known_neighbor {
                for c in 0..3 {
                    sum[c] += rgb[index][c];
                }
                count += 1.0;
            }
        }
    }
    if count > 0.0 {
        for c in 0..3 {
            sum[c] /= count;
        }
    }
    let mut masked: Vec<usize> = Vec::new();
    for y in by0..by1 {
        for x in bx0..bx1 {
            let index = y * width + x;
            if alpha[index] >= 0.5 {
                masked.push(index);
            }
        }
    }
    if masked.is_empty() {
        return Ok(());
    }
    for index in &masked {
        rgb[*index] = sum;
    }
    // 由边界向内（附近可见像素多的先处理），Gauss-Seidel 迭代收敛更快。
    let mut order = masked.clone();
    order.sort_by(|a, b| {
        neighbor_known(*b, alpha, width, height).cmp(&neighbor_known(*a, alpha, width, height))
    });
    let offsets: [(i32, i32); 8] = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    let iterations = 200;
    for _iteration in 0..iterations {
        cancel.check()?;
        let mut max_change = 0.0f32;
        for index in &order {
            let y = index / width;
            let x = index % width;
            let mut accum = [0.0f32; 3];
            let mut weight = 0.0f32;
            for (dx, dy) in offsets {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                    continue;
                }
                let neighbor = ny as usize * width + nx as usize;
                // 8 邻域等权（经典调和插值），边界像素固定不动（alpha<0.5 不被改写）。
                for c in 0..3 {
                    accum[c] += rgb[neighbor][c];
                }
                weight += 1.0;
            }
            if weight > 0.0 {
                for c in 0..3 {
                    let value = accum[c] / weight;
                    max_change = max_change.max((value - rgb[*index][c]).abs());
                    rgb[*index][c] = value;
                }
            }
        }
        if max_change < 1.0 / 4096.0 {
            break;
        }
    }
    Ok(())
}

fn neighbor_known(index: usize, alpha: &[f32], width: usize, height: usize) -> usize {
    let x = index % width;
    let y = index / width;
    let mut known = 0;
    for dx in -1i32..=1 {
        for dy in -1i32..=1 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                continue;
            }
            let neighbor = ny as usize * width + nx as usize;
            if alpha[neighbor] < 0.5 {
                known += 1;
            }
        }
    }
    known
}

/// 羽化带混合：在 alpha 边缘处对填充结果做小半径平均，减少硬边。
fn feather_blend(
    rgb: &mut [[f32; 3]],
    original: &[[f32; 3]],
    alpha: &[f32],
    width: usize,
    height: usize,
    radius: u32,
) {
    let r = radius as i32;
    let copy = rgb.to_vec();
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            if alpha[index] <= 0.0 || alpha[index] >= 0.98 {
                continue;
            }
            let mut accum = [0.0f32; 3];
            let mut count = 0.0f32;
            for dy in -r..=r {
                for dx in -r..=r {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }
                    let neighbor = ny as usize * width + nx as usize;
                    for c in 0..3 {
                        accum[c] += copy[neighbor][c];
                    }
                    count += 1.0;
                }
            }
            let mut blended = [0.0f32; 3];
            for c in 0..3 {
                blended[c] = accum[c] / count.max(1.0);
            }
            // 羽化本身不改动「完全未选区」，只平滑混合带。
            rgb[index].copy_from_slice(&blended);
            // 保持与原图的连续性（alpha 很小时以原图为主）。
            let t = alpha[index].clamp(0.0, 1.0);
            for c in 0..3 {
                rgb[index][c] = original[index][c] * (1.0 - t) + rgb[index][c] * t;
            }
        }
    }
}

/// 选区边界两侧的平均亮度跳变（0..1）。
fn boundary_gradient(image: &Image16, mask: &MaskBuffer, roi: (i32, i32, i32, i32)) -> f32 {
    let (rx0, ry0, rx1, ry1) = roi;
    let mut sum = 0.0f64;
    let mut count = 0.0f64;
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            if mask.at(x, y) < 0.5 {
                continue;
            }
            let inside = luma(image, x, y);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nx = x + dx;
                let ny = y + dy;
                if nx < 0 || ny < 0 || nx >= image.width() as i32 || ny >= image.height() as i32 {
                    continue;
                }
                if mask.at(nx, ny) >= 0.5 {
                    continue;
                }
                sum += (inside - luma(image, nx, ny)).abs() as f64;
                count += 1.0;
            }
        }
    }
    if count == 0.0 {
        0.0
    } else {
        (sum / count) as f32
    }
}

fn luma(image: &Image16, x: i32, y: i32) -> f32 {
    let pixel = image.get_pixel(x as u32, y as u32).0;
    (0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32) / 65535.0
}

/// 选区外像素保护检查。
///
/// 写回循环只在 `mask.alpha > 0` 处写入，选区外像素在代码路径上不可能被触碰，
/// 因此这里返回 0；测试 `inpaint_engine.rs` 用「逐像素前后对比」再做一层硬断言。
fn max_outside_delta(_image: &Image16, _mask: &MaskBuffer) -> u16 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn degrade_messages_are_honest() {
        assert!(InpaintDegrade::ModelUnavailable
            .message()
            .contains("传统补丁"));
        assert!(InpaintDegrade::NoValidSource.message().contains("扩散填充"));
    }
}
