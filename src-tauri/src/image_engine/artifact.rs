//! 统一伪影扫描：对比「输入图 → 输出图」，给出可复跑的结构指标。
//!
//! 任务书验收第 9 条要求「不出现明显接缝、色块、光晕和伪影」。这里不做主观判断，
//! 只量化三类最容易出现的结构性问题，并在超过阈值时写入用户可见警告：
//!
//! 1. **接缝 / 硬边**：输入本来平滑、输出突然出现强梯度的像素（`introduced_edge_pixels`）；
//!    其中「输入附近本来就有强边、只是被形变平移」的像素会被排除并记入
//!    `displaced_edge_pixels`（瘦脸/瘦身等几何操作不应被误报为拼贴接缝）；
//! 2. **块状伪影**：8px 网格边界梯度显著高于块内梯度（`blockiness_ratio`）；
//! 3. **过度抹平**：输入有纹理、输出纹理几乎消失的像素占比（`flattened_ratio`）。
//!
//! 口径说明（不冒充视觉质量）：
//! - 只统计「被修改过的像素」（任一通道差异超过阈值），未修改区不参与；
//! - 指标是结构代理，不能替代人眼判断，报告里必须同时给出「需人工放大检查」的提示；
//! - 阈值按 1600px 预览标定，跨分辨率只做趋势参考。

use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use serde::Serialize;

/// 像素被视为「被修改」的最小通道差（0..1）。
const CHANGED_CHANNEL_DIFF: f32 = 500.0 / 65535.0;
/// 输入梯度低于此值视为「本来平滑」。
const SMOOTH_BEFORE: f32 = 0.02;
/// 输出梯度高于此值视为「出现了强边」。
const EDGE_AFTER: f32 = 0.08;
/// 输入梯度高于此值视为「有纹理」。
const TEXTURED_BEFORE: f32 = 0.05;
/// 输出梯度低于此值视为「纹理被抹平」。
const FLAT_AFTER: f32 = 0.02;
/// 判定「已有强边被整体移动」的搜索半径（像素）：形变/位移会把输入里
/// 本来就存在的发丝、轮廓边缘平移几像素，这不该算成新接缝。
const DISPLACED_EDGE_RADIUS: usize = 6;

/// 结构性伪影扫描的规范分辨率基线：指标与阈值都按 1600px 长边标定。
pub const CANONICAL_EDGE: u32 = 1600;

/// 伪影扫描结果。`basis` 固定为 `structuralOnly`，明确这不是视觉质量结论。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactReport {
    /// 是否为结构代理指标（恒为 `structuralOnly`）。
    pub basis: String,
    /// 被修改的像素数量与占全图比例。
    pub changed_pixels: u64,
    pub changed_ratio: f32,
    /// 输入平滑、输出出现强梯度的像素（疑似接缝/硬边），以及其中最大新增梯度。
    pub introduced_edge_pixels: u64,
    pub max_introduced_gradient: f32,
    /// 输出强梯度附近本来就有强边的像素（形变平移已有边缘），不计入接缝。
    pub displaced_edge_pixels: u64,
    /// 8px 块边界与块内平均梯度之比；1.0 表示无块状差异。
    pub blockiness_ratio: f32,
    /// 输入有纹理、输出几乎变平的像素占「有纹理且被修改」的比例。
    pub flattened_ratio: f32,
    /// 结构化警告（超出阈值时给出，UI 直接展示）。
    pub warnings: Vec<String>,
    pub elapsed_ms: u128,
}

impl ArtifactReport {
    /// 是否没有任何结构化警告。
    pub fn is_clean(&self) -> bool {
        self.warnings.is_empty()
    }
}

/// 管线内统一扫掠口径：长边 >= [`CANONICAL_EDGE`] 时先缩放到 1600px 再扫，
/// 与导出扫描、全质量预览使用同一分辨率基线；长边小于基线（例如 1200px
/// 交互预览）仍计算指标，但**不产生用户可见警告**——阈值按 1600px 标定，
/// 低分辨率下会误报，把接缝提示交给后续全质量渲染。
pub fn scan_for_pipeline(
    before: &Image16,
    after: &Image16,
    cancel: &CancelToken,
) -> AppResult<ArtifactReport> {
    scan_for_pipeline_with_displacement(before, after, 0, cancel)
}

/// 同 [`scan_for_pipeline`]，但声明几何位移上限（像素，按原图口径）。
///
/// 管线在瘦脸/瘦身后用报告里的最大位移比换算后传入，避免把轮廓平移误报成接缝。
pub fn scan_for_pipeline_with_displacement(
    before: &Image16,
    after: &Image16,
    displacement_px: u32,
    cancel: &CancelToken,
) -> AppResult<ArtifactReport> {
    let long_edge = before.width().max(before.height());
    if long_edge >= CANONICAL_EDGE {
        return scan_scaled_with_displacement(
            before,
            after,
            CANONICAL_EDGE,
            displacement_px,
            cancel,
        );
    }
    let mut report = scan_with_displacement(before, after, displacement_px, cancel)?;
    report.basis = format!("structuralOnly@{long_edge}");
    report.warnings.clear();
    Ok(report)
}

/// 在「预览等效分辨率」上扫描大图（导出路径用）。
///
/// 与 [`scan`] 的区别：长边超过 `max_edge` 时先把两张图等比缩到 `max_edge`
/// 再扫描，让导出的伪影口径与预览一致（阈值是按 1600px 标定的），同时避免
/// 40MP 导出为了扫描再付出一次全图遍历。`basis` 会带上 `@max_edge` 后缀，
/// 明确这是「缩放后扫描」，不是原尺寸结论。
pub fn scan_scaled(
    before: &Image16,
    after: &Image16,
    max_edge: u32,
    cancel: &CancelToken,
) -> AppResult<ArtifactReport> {
    scan_scaled_with_displacement(before, after, max_edge, 0, cancel)
}

/// 同 [`scan_scaled`]，但声明几何位移上限（像素，按原图口径）。
///
/// 缩放扫描时按缩放比同步缩小位移提示，保证 40MP 导出与 1600px 预览口径一致。
pub fn scan_scaled_with_displacement(
    before: &Image16,
    after: &Image16,
    max_edge: u32,
    displacement_px: u32,
    cancel: &CancelToken,
) -> AppResult<ArtifactReport> {
    if before.dimensions() != after.dimensions() {
        return Err(AppError::InvalidInput(
            "伪影扫描要求输入与输出尺寸一致".into(),
        ));
    }
    let (width, height) = before.dimensions();
    let longest = width.max(height);
    if max_edge == 0 || longest <= max_edge {
        return scan_with_displacement(before, after, displacement_px, cancel);
    }
    let scale = max_edge as f32 / longest as f32;
    let target_w = ((width as f32 * scale).round() as u32).max(1);
    let target_h = ((height as f32 * scale).round() as u32).max(1);
    let before_small = crate::image_engine::buffer::resize(before, target_w, target_h);
    let after_small = crate::image_engine::buffer::resize(after, target_w, target_h);
    let scaled_hint = ((displacement_px as f32) * scale).round() as u32;
    let mut report = scan_with_displacement(&before_small, &after_small, scaled_hint, cancel)?;
    report.basis = format!("structuralOnly@{max_edge}");
    Ok(report)
}

/// 扫描一次「输入 → 输出」的结构性伪影。
///
/// 两张图必须尺寸一致；没有像素被修改时返回全零指标（不需要警告）。
pub fn scan(before: &Image16, after: &Image16, cancel: &CancelToken) -> AppResult<ArtifactReport> {
    scan_with_displacement(before, after, 0, cancel)
}

/// 与 [`scan`] 相同，但允许调用方声明「这是几何形变造成的位移上限」。
///
/// `displacement_px` 是本次渲染中瘦脸/瘦身等几何阶段可能产生的最大像素位移：
/// 这些形状变化会把已有边缘整体平移，输出上的「新硬边」在原图里只能在对侧
/// `displacement_px` 范围内找到来源。把搜索半径从默认 6px 扩到该值，可以避免
/// 把位移当成拼接接缝；真正的拼接（周围原本均匀、附近没有既有强边）仍会被
/// 检出。传 0 即退化为 [`scan`]。
pub fn scan_with_displacement(
    before: &Image16,
    after: &Image16,
    displacement_px: u32,
    cancel: &CancelToken,
) -> AppResult<ArtifactReport> {
    if before.dimensions() != after.dimensions() {
        return Err(AppError::InvalidInput(
            "伪影扫描要求输入与输出尺寸一致".into(),
        ));
    }
    let (width, height) = before.dimensions();
    let mut report = ArtifactReport {
        basis: "structuralOnly".into(),
        ..ArtifactReport::default()
    };
    if width < 3 || height < 3 {
        return Ok(report);
    }
    let started = std::time::Instant::now();
    let w = width as usize;
    let h = height as usize;
    let before_raw = before.as_raw();
    let after_raw = after.as_raw();

    let luma_of = |raw: &[u16], index: usize| -> f32 {
        let r = raw[index * 4] as f32;
        let g = raw[index * 4 + 1] as f32;
        let b = raw[index * 4 + 2] as f32;
        (r * 0.299 + g * 0.587 + b * 0.114) / 65535.0
    };

    let mut luma_before = vec![0f32; w * h];
    let mut luma_after = vec![0f32; w * h];
    for y in 0..h {
        cancel.check()?;
        for x in 0..w {
            let index = y * w + x;
            luma_before[index] = luma_of(before_raw, index);
            luma_after[index] = luma_of(after_raw, index);
        }
    }

    // 梯度取四邻域单侧差分的最大值：硬边在边界像素上等于真实跳变幅度，
    // 不会被中心差分除以 2 稀释。
    let grad = |plane: &[f32], x: usize, y: usize| -> f32 {
        let index = y * w + x;
        let mut g = 0f32;
        if x > 0 {
            g = g.max((plane[index] - plane[index - 1]).abs());
        }
        if x + 1 < w {
            g = g.max((plane[index + 1] - plane[index]).abs());
        }
        if y > 0 {
            g = g.max((plane[index] - plane[index - w]).abs());
        }
        if y + 1 < h {
            g = g.max((plane[index + w] - plane[index]).abs());
        }
        g
    };

    // 预先计算输入梯度平面，供「已有边缘被平移」的邻域搜索使用。
    let mut grad_before = vec![0f32; w * h];
    for y in 0..h {
        cancel.check()?;
        for x in 0..w {
            grad_before[y * w + x] = grad(&luma_before, x, y);
        }
    }
    // 位移提示上限 32px：再大的形变已经会被质量门拦截，没必要无限放大搜索范围
    // （半径越大，真实接缝越容易被「附近本来就有边」解释掉）。
    let displaced_radius = DISPLACED_EDGE_RADIUS.max((displacement_px as usize).min(32));
    let max_gradient_near = |x: usize, y: usize| -> f32 {
        let mut peak = 0f32;
        let y0 = y.saturating_sub(displaced_radius);
        let y1 = (y + displaced_radius).min(h - 1);
        let x0 = x.saturating_sub(displaced_radius);
        let x1 = (x + displaced_radius).min(w - 1);
        for ny in y0..=y1 {
            for nx in x0..=x1 {
                peak = peak.max(grad_before[ny * w + nx]);
            }
        }
        peak
    };

    let mut total_changed = 0u64;
    let mut introduced = 0u64;
    let mut displaced = 0u64;
    let mut max_introduced = 0f32;
    let mut textured_changed = 0u64;
    let mut flattened = 0u64;
    let mut block_sum = 0f64;
    let mut block_count = 0u64;
    let mut inner_sum = 0f64;
    let mut inner_count = 0u64;

    for y in 0..h {
        cancel.check()?;
        for x in 0..w {
            let index = y * w + x;
            let mut changed = false;
            for channel in 0..3 {
                let delta = (after_raw[index * 4 + channel] as f32
                    - before_raw[index * 4 + channel] as f32)
                    .abs()
                    / 65535.0;
                if delta > CHANGED_CHANNEL_DIFF {
                    changed = true;
                    break;
                }
            }
            if !changed {
                continue;
            }
            total_changed += 1;
            let g_before = grad_before[index];
            let g_after = grad(&luma_after, x, y);
            if g_before < SMOOTH_BEFORE && g_after > EDGE_AFTER {
                // 输入附近本来就有强边 → 是形变/位移把已有边缘平移过来，
                // 不是新拼接的接缝（拼贴区域的周围是均匀的，找不到既有强边）。
                if max_gradient_near(x, y) >= EDGE_AFTER {
                    displaced += 1;
                } else {
                    introduced += 1;
                    max_introduced = max_introduced.max(g_after - g_before);
                }
            }
            if g_before > TEXTURED_BEFORE {
                textured_changed += 1;
                if g_after < FLAT_AFTER && g_after < g_before * 0.35 {
                    flattened += 1;
                }
            }
            // 块状伪影：只看水平相邻像素的亮度差，按 8px 网格分「边界 / 块内」。
            if x > 0 {
                let previous = luma_after[index - 1];
                let current = luma_after[index];
                let diff = (current - previous).abs() as f64;
                if x % 8 == 0 {
                    block_sum += diff;
                    block_count += 1;
                } else {
                    inner_sum += diff;
                    inner_count += 1;
                }
            }
        }
    }

    let total_pixels = (w * h) as u64;
    report.changed_pixels = total_changed;
    report.changed_ratio = total_changed as f32 / total_pixels as f32;
    report.introduced_edge_pixels = introduced;
    report.max_introduced_gradient = max_introduced;
    report.displaced_edge_pixels = displaced;
    let block_mean = if block_count > 0 {
        block_sum / block_count as f64
    } else {
        0.0
    };
    let inner_mean = if inner_count > 0 {
        inner_sum / inner_count as f64
    } else {
        0.0
    };
    report.blockiness_ratio = if inner_mean > 1e-6 {
        (block_mean / inner_mean) as f32
    } else {
        1.0
    };
    report.flattened_ratio = if textured_changed > 0 {
        flattened as f32 / textured_changed as f32
    } else {
        0.0
    };

    // 阈值刻意保守：只提示「值得人工放大检查」的情况，不把正常平滑当缺陷。
    if report.introduced_edge_pixels >= 64 && report.max_introduced_gradient >= 0.15 {
        report.warnings.push(format!(
            "检测到 {} 个疑似接缝/硬边像素（最大新增梯度 {:.2}），请放大检查边缘",
            report.introduced_edge_pixels, report.max_introduced_gradient
        ));
    }
    if report.blockiness_ratio >= 1.35 && report.changed_pixels >= 4096 {
        report.warnings.push(format!(
            "检测到 8px 块状伪影倾向（块边界/块内梯度比 {:.2}），请放大检查平滑区域",
            report.blockiness_ratio
        ));
    }
    if report.flattened_ratio >= 0.55 && textured_changed >= 2000 {
        report.warnings.push(format!(
            "变更区纹理被明显抹平（{:.0}% 的纹理像素几乎丢失），请确认是否符合预期",
            report.flattened_ratio * 100.0
        ));
    }
    report.elapsed_ms = started.elapsed().as_millis();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn solid(width: u32, height: u32, value: [u16; 3]) -> Image16 {
        let mut image = Image16::new(width, height);
        for pixel in image.pixels_mut() {
            *pixel = Rgba([value[0], value[1], value[2], u16::MAX]);
        }
        image
    }

    fn blur3(a: &Image16) -> Image16 {
        let (w, h) = a.dimensions();
        let mut out = a.clone();
        for y in 0..h {
            for x in 0..w {
                let mut sums = [0f32; 3];
                let mut n = 0f32;
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let p = a.get_pixel(xx, yy).0;
                        for c in 0..3 {
                            sums[c] += p[c] as f32;
                        }
                        n += 1.0;
                    }
                }
                out.put_pixel(
                    x,
                    y,
                    Rgba([
                        (sums[0] / n) as u16,
                        (sums[1] / n) as u16,
                        (sums[2] / n) as u16,
                        u16::MAX,
                    ]),
                );
            }
        }
        out
    }

    #[test]
    fn clean_blur_has_no_seam_or_blocking_warnings() {
        // 低幅噪声 → 3×3 模糊：属于正常平滑，不应报接缝/块状伪影/过度抹平。
        let mut before = Image16::new(64, 64);
        for y in 0..64u32 {
            for x in 0..64u32 {
                let value = if (x * 7 + y * 13) % 5 == 0 {
                    40800u16
                } else {
                    39200u16
                };
                before.put_pixel(x, y, Rgba([value, value, value, u16::MAX]));
            }
        }
        let after = blur3(&before);
        let report = scan(&before, &after, &CancelToken::default()).expect("scan");
        assert!(report.changed_pixels > 0, "噪声被平滑应算作修改");
        assert_eq!(report.introduced_edge_pixels, 0, "正常平滑不应引入硬边");
        assert!(report.blockiness_ratio < 1.35);
        assert!(report.is_clean(), "警告：{:?}", report.warnings);
    }

    #[test]
    fn hard_pasted_edge_is_flagged_as_seam() {
        let before = solid(96, 96, [30000, 30000, 30000]);
        let mut after = before.clone();
        for y in 0..96u32 {
            for x in 48..96u32 {
                after.put_pixel(x, y, Rgba([60000, 60000, 60000, u16::MAX]));
            }
        }
        let report = scan(&before, &after, &CancelToken::default()).expect("scan");
        assert!(report.introduced_edge_pixels >= 64, "应检出硬边像素");
        assert!(report.max_introduced_gradient > 0.2);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("接缝")));
    }

    #[test]
    fn displaced_existing_edge_is_explained_by_hint_but_fresh_paste_is_not() {
        // 原图在 x=100 有一条强边；形变把这条边平移到了 x=112。
        let mut before = solid(160, 64, [26000, 26000, 26000]);
        for y in 0..64u32 {
            for x in 100..160u32 {
                before.put_pixel(x, y, Rgba([54000, 54000, 54000, u16::MAX]));
            }
        }
        let mut moved = before.clone();
        for y in 0..64u32 {
            for x in 112..160u32 {
                moved.put_pixel(x, y, Rgba([54000, 54000, 54000, u16::MAX]));
            }
            for x in 100..112u32 {
                moved.put_pixel(x, y, Rgba([26000, 26000, 26000, u16::MAX]));
            }
        }
        let strict = scan(&before, &moved, &CancelToken::default()).expect("scan");
        assert!(
            strict.introduced_edge_pixels >= 40,
            "严格扫描应把位移边当成新硬边，实际 {}",
            strict.introduced_edge_pixels
        );
        let hinted =
            scan_with_displacement(&before, &moved, 16, &CancelToken::default()).expect("scan");
        assert_eq!(
            hinted.introduced_edge_pixels, 0,
            "16px 位移提示内应判为已有边缘被平移"
        );
        assert!(hinted.displaced_edge_pixels >= 40, "应记为位移边缘");
        assert!(hinted.is_clean(), "警告：{:?}", hinted.warnings);

        // 同一张图上「凭空拼进来」的硬块（离已有边缘 > 16px）仍必须被检出。
        let mut pasted = before.clone();
        for y in 8..24u32 {
            for x in 144..152u32 {
                pasted.put_pixel(x, y, Rgba([60000, 60000, 60000, u16::MAX]));
            }
        }
        let hinted_paste =
            scan_with_displacement(&before, &pasted, 16, &CancelToken::default()).expect("scan");
        assert!(
            hinted_paste.introduced_edge_pixels >= 16,
            "远离已有边缘的拼贴仍应检出，实际 {}",
            hinted_paste.introduced_edge_pixels
        );
    }

    #[test]
    fn over_flattened_texture_is_flagged() {
        let mut before = Image16::new(128, 96);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for y in 0..96u32 {
            for x in 0..128u32 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let v = (30000 + (seed % 18000) as u16).clamp(24000, 52000);
                before.put_pixel(x, y, Rgba([v, v, v, u16::MAX]));
            }
        }
        let after = solid(128, 96, [39000, 39000, 39000]);
        let report = scan(&before, &after, &CancelToken::default()).expect("scan");
        assert!(
            report.flattened_ratio > 0.9,
            "全部纹理被抹平，flattened_ratio={}",
            report.flattened_ratio
        );
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("抹平")));
    }

    #[test]
    fn identical_images_report_nothing() {
        let image = solid(32, 32, [40000, 41000, 42000]);
        let report = scan(&image, &image, &CancelToken::default()).expect("scan");
        assert_eq!(report.changed_pixels, 0);
        assert!(report.is_clean());
        assert_eq!(report.basis, "structuralOnly");
    }
    #[test]
    fn pipeline_scan_uses_canonical_edge_and_reports_basis() {
        // 3200px 大图：管线内扫描应缩放到 1600px 基线，与导出口径一致。
        let before = solid(3200, 2400, [30000, 30000, 30000]);
        let mut after = before.clone();
        for y in 0..2400u32 {
            for x in 1600..3200u32 {
                after.put_pixel(x, y, Rgba([60000, 60000, 60000, u16::MAX]));
            }
        }
        let report = scan_for_pipeline(&before, &after, &CancelToken::default()).expect("scan");
        assert_eq!(report.basis, "structuralOnly@1600");
        assert!(report.introduced_edge_pixels >= 64);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("接缝")));

        // 导出口径（scan_scaled 到默认 1800 之上的 1600）应与管线扫描一致。
        let exported = scan_scaled(&before, &after, CANONICAL_EDGE, &CancelToken::default())
            .expect("scan_scaled");
        assert_eq!(report.changed_pixels, exported.changed_pixels);
        assert_eq!(
            report.introduced_edge_pixels,
            exported.introduced_edge_pixels
        );
    }

    #[test]
    fn low_resolution_pipeline_scan_suppresses_warnings() {
        // 1200px 交互预览：阈值按 1600 标定，低分辨率下不向用户抛接缝警告，
        // 但指标仍计算，留给全质量渲染给出结论。
        let before = solid(640, 480, [30000, 30000, 30000]);
        let mut after = before.clone();
        for y in 0..480u32 {
            for x in 320..640u32 {
                after.put_pixel(x, y, Rgba([60000, 60000, 60000, u16::MAX]));
            }
        }
        let report = scan_for_pipeline(&before, &after, &CancelToken::default()).expect("scan");
        assert_eq!(report.basis, "structuralOnly@640");
        assert!(report.introduced_edge_pixels > 0, "指标仍应计算");
        assert!(report.warnings.is_empty(), "低分辨率下不应出现用户可见警告");
    }

    #[test]
    fn low_resolution_clean_preview_has_no_warnings() {
        let mut before = Image16::new(640, 480);
        for y in 0..480u32 {
            for x in 0..640u32 {
                let value = if (x * 7 + y * 13) % 5 == 0 {
                    40800u16
                } else {
                    39200u16
                };
                before.put_pixel(x, y, Rgba([value, value, value, u16::MAX]));
            }
        }
        let after = blur3(&before);
        let report = scan_for_pipeline(&before, &after, &CancelToken::default()).expect("scan");
        assert!(report.is_clean(), "警告：{:?}", report.warnings);
        assert_eq!(report.basis, "structuralOnly@640");
    }
}
