//! 天空处理（阶段 4）。
//!
//! 现状（诚实版）：仓库没有任何通过许可闸门的天空语义分割模型，`tract` 契约也只
//! 支持单输入 F32 NCHW 固定 shape。因此本模块**不冒充 AI 天空识别**：
//!
//! * 检测阶段使用「上方连通 + 低纹理 + 天空色倾向」的受限梯度候选，从顶边种子
//!   做 4 邻域生长，得到候选天空区域与逐列地平线；
//! * 报告里 `mode` 固定为 `gradient`，并附带 warnings 说明「颜色梯度辅助选区，
//!   非 AI 语义分割」；
//! * 合成阶段做边缘羽化 + 原图像素 sky-likeness 加权，减少树枝/头发/建筑轮廓的
//!   硬边与光晕；环境光协调只对非天空像素做低强度色调靠拢，并保护高光与肤色。
//!
//! 六种预设里五种为**程序化渐变天空**（非真实天空照片，UI 必须如实标注），
//! 第六种「自定义」读取用户本地图片（路径来自前端导入命令），缺失时回退并告警。

use std::sync::{Arc, OnceLock};

use serde::Serialize;

use crate::ai_engine::cache::SharedCache;
use crate::ai_engine::mask::MaskBuffer;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::{SkyParams, SkyPresetKind};

/// 一种天空预设的渐变色（顶部 / 地平线 / 地平线雾霭）。
#[derive(Debug, Clone, Copy)]
pub struct SkyColors {
    pub top: [f32; 3],
    pub horizon: [f32; 3],
    pub haze: [f32; 3],
}

impl SkyPresetKind {
    /// 程序化渐变预设的颜色表；Custom 由外部图片提供，这里返回中性占位。
    pub fn colors(self) -> SkyColors {
        match self {
            Self::Original => SkyColors {
                top: [0.34, 0.44, 0.62],
                horizon: [0.78, 0.82, 0.86],
                haze: [0.72, 0.78, 0.84],
            },
            Self::Sunset => SkyColors {
                top: [0.16, 0.20, 0.42],
                horizon: [0.96, 0.52, 0.26],
                haze: [0.98, 0.72, 0.44],
            },
            Self::Blue => SkyColors {
                top: [0.16, 0.38, 0.72],
                horizon: [0.62, 0.80, 0.94],
                haze: [0.82, 0.90, 0.97],
            },
            Self::Overcast => SkyColors {
                top: [0.68, 0.70, 0.73],
                horizon: [0.86, 0.87, 0.88],
                haze: [0.92, 0.92, 0.93],
            },
            Self::Golden => SkyColors {
                top: [0.34, 0.44, 0.62],
                horizon: [1.00, 0.76, 0.42],
                haze: [1.00, 0.88, 0.64],
            },
            Self::Night => SkyColors {
                top: [0.02, 0.03, 0.09],
                horizon: [0.10, 0.14, 0.28],
                haze: [0.18, 0.22, 0.36],
            },
            Self::Storm => SkyColors {
                top: [0.13, 0.15, 0.19],
                horizon: [0.34, 0.37, 0.40],
                haze: [0.44, 0.47, 0.50],
            },
            Self::Custom => SkyColors {
                top: [0.20, 0.30, 0.50],
                horizon: [0.70, 0.80, 0.90],
                haze: [0.85, 0.90, 0.95],
            },
        }
    }
}

/// 天空检测结果（gradient 候选）。
#[derive(Debug, Clone)]
pub struct SkyDetection {
    pub mask: MaskBuffer,
    /// 逐列地平线的中位数（图像 y 像素）。
    pub horizon_y: u32,
    /// 0..1：候选区域覆盖度打分，只用于展示，不代表 AI 置信度。
    pub confidence: f32,
    /// 是否使用了「强遮挡」辅助候选（颜色 + 边缘），不是 AI 语义分割。
    pub occluded: bool,
    pub notes: Vec<String>,
}

/// 天空选区可视化：整体压暗，天空候选区染成青色，地平线画成橙色边框线。
///
/// 供 UI「查看选区」使用——让用户先确认「颜色梯度辅助候选」到底选中了什么，
/// 而不是直接替换后才发现选错（这是非 AI 分割的诚实配套交互）。
pub fn visualization(image: &Image16, detection: &SkyDetection) -> Image16 {
    let (width, height) = image.dimensions();
    let mut output = Image16::new(width, height);
    let horizon = detection.horizon_y.min(height.saturating_sub(1)) as i64;
    for y in 0..height {
        for x in 0..width {
            let pixel = image.get_pixel(x, y).0;
            let alpha = detection.mask.alpha[y as usize * width as usize + x as usize];
            let dim = 0.45f32;
            let mut rgb = [
                pixel[0] as f32 / CHANNEL_MAX * dim,
                pixel[1] as f32 / CHANNEL_MAX * dim,
                pixel[2] as f32 / CHANNEL_MAX * dim,
            ];
            if alpha > 0.0 {
                let tint = [0.05f32, 0.72, 0.95];
                let weight = (alpha * 0.75).clamp(0.0, 1.0);
                for channel in 0..3 {
                    rgb[channel] = rgb[channel] * (1.0 - weight) + tint[channel] * weight;
                }
            }
            let near_horizon = (y as i64 - horizon).abs() <= 1;
            if near_horizon && alpha > 0.1 {
                rgb = [0.98, 0.55, 0.10];
            }
            output.put_pixel(
                x,
                y,
                image::Rgba([
                    (rgb[0].clamp(0.0, 1.0) * CHANNEL_MAX) as u16,
                    (rgb[1].clamp(0.0, 1.0) * CHANNEL_MAX) as u16,
                    (rgb[2].clamp(0.0, 1.0) * CHANNEL_MAX) as u16,
                    pixel[3],
                ]),
            );
        }
    }
    output
}

/// 天空替换的真实报告（进 PipelineReport）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyReport {
    pub applied: bool,
    /// 固定为 "gradient"（颜色梯度辅助），不冒充 AI。
    pub mode: &'static str,
    pub provider: Option<&'static str>,
    pub preset: &'static str,
    pub sky_pixels: usize,
    pub horizon_y: u32,
    pub edge_feather_px: u32,
    /// 边缘风险 0..1：半透明过渡像素落在深色结构（树枝/发丝/建筑边缘）上的比例。
    /// 数值越高越可能出现浅色光晕，报告里据此提示人工放大检查。
    #[serde(default)]
    pub edge_risk: f32,
    pub harmonized: bool,
    pub custom_image_used: bool,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

impl SkyReport {
    pub fn disabled() -> Self {
        Self {
            applied: false,
            mode: "gradient",
            provider: None,
            preset: "original",
            sky_pixels: 0,
            horizon_y: 0,
            edge_feather_px: 0,
            edge_risk: 0.0,
            harmonized: false,
            custom_image_used: false,
            warnings: Vec::new(),
            notes: vec!["未启用天空替换".into()],
        }
    }
}

fn luma(rgb: [f32; 3]) -> f32 {
    0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < f32::EPSILON {
        return if x < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn rgb_at(image: &Image16, x: u32, y: u32) -> [f32; 3] {
    let p = image.get_pixel(x, y).0;
    [
        p[0] as f32 / CHANNEL_MAX,
        p[1] as f32 / CHANNEL_MAX,
        p[2] as f32 / CHANNEL_MAX,
    ]
}

/// 受限天空候选：顶边种子 + 低纹理 + 天空色倾向 4 邻域生长。
///
/// 明确不是语义分割：相邻的浅色墙/雪地可能被纳入，报告会给出 warning；
/// 建筑物/树木遮挡形成的洞会保留在蒙版外。
pub fn detect_sky(image: &Image16, cancel: &CancelToken) -> AppResult<SkyDetection> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err(AppError::InvalidInput("图像为空".into()));
    }
    let w = width as usize;
    let h = height as usize;

    let mut luma_plane = vec![0f32; w * h];
    for y in 0..h {
        cancel.check()?;
        for x in 0..w {
            luma_plane[y * w + x] = luma(rgb_at(image, x as u32, y as u32));
        }
    }
    let mut low = vec![0f32; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(2);
        let y1 = (y + 2).min(h - 1);
        for x in 0..w {
            let x0 = x.saturating_sub(2);
            let x1 = (x + 2).min(w - 1);
            let mut sum = 0f32;
            let mut n = 0f32;
            for yy in y0..=y1 {
                for xx in x0..=x1 {
                    sum += luma_plane[yy * w + xx];
                    n += 1.0;
                }
            }
            low[y * w + x] = sum / n;
        }
    }

    let mut candidate = vec![false; w * h];
    for y in 0..h {
        cancel.check()?;
        let y_norm = y as f32 / height as f32;
        let upper = 1.0 - smoothstep(0.30, 0.72, y_norm);
        for x in 0..w {
            let rgb = rgb_at(image, x as u32, y as u32);
            let y_luma = luma(rgb);
            let texture = (luma_plane[y * w + x] - low[y * w + x]).abs();
            let smooth = 1.0 - smoothstep(0.010, 0.045, texture);
            let blue_sky = ((rgb[2] - rgb[0]) * 3.0).clamp(0.0, 1.0);
            let bright_sky = smoothstep(0.30, 0.72, y_luma);
            let low_sat_sky = {
                let max = rgb[0].max(rgb[1]).max(rgb[2]);
                let min = rgb[0].min(rgb[1]).min(rgb[2]);
                let sat = if max > 1e-4 { (max - min) / max } else { 0.0 };
                1.0 - smoothstep(0.12, 0.40, sat)
            };
            let color_sky = blue_sky.max(bright_sky * low_sat_sky);
            let skyness = smooth * upper * (0.35 + 0.65 * color_sky);
            candidate[y * w + x] = skyness > 0.42;
        }
    }

    let mut visited = vec![false; w * h];
    let mut best: Vec<usize> = Vec::new();
    let mut queue: Vec<usize> = Vec::new();
    for x in 0..w {
        let idx = x;
        if candidate[idx] && !visited[idx] {
            visited[idx] = true;
            queue.push(idx);
            let mut region = Vec::new();
            let mut head = 0usize;
            while head < queue.len() {
                let cur = queue[head];
                head += 1;
                region.push(cur);
                let cx = cur % w;
                let cy = cur / w;
                if cx > 0 && candidate[cur - 1] && !visited[cur - 1] {
                    visited[cur - 1] = true;
                    queue.push(cur - 1);
                }
                if cx + 1 < w && candidate[cur + 1] && !visited[cur + 1] {
                    visited[cur + 1] = true;
                    queue.push(cur + 1);
                }
                if cy > 0 && candidate[cur - w] && !visited[cur - w] {
                    visited[cur - w] = true;
                    queue.push(cur - w);
                }
                if cy + 1 < h && candidate[cur + w] && !visited[cur + w] {
                    visited[cur + w] = true;
                    queue.push(cur + w);
                }
            }
            queue.clear();
            if region.len() > best.len() {
                best = region;
            }
        }
    }

    let mut notes = Vec::new();
    let mut confidence = 0.0f32;
    let mut mask = MaskBuffer::new(0, 0, width, height);
    let mut horizon_y = 0u32;
    let mut occluded = false;
    let primary_coverage = best.len() as f32 / (w * h) as f32;

    // 强遮挡兜底：顶边种子连通域检测不到成片天空时（例如仰拍树冠、电线/建筑切碎天空），
    // 退到「颜色 + 边缘」辅助候选，而不是直接放弃。仍是启发式，报告会明确标注。
    if primary_coverage < 0.001 {
        if let Some((fallback_mask, pixels)) =
            detect_sky_occluded(image, &luma_plane, &low, width, height, cancel)?
        {
            mask = fallback_mask;
            occluded = true;
            horizon_y = horizon_of(&mask, width, height);
            let coverage = pixels as f32 / (w * h) as f32;
            confidence = ((coverage / 0.35).clamp(0.0, 1.0) * 0.6).min(0.6);
            notes.push("主检测未找到连续天空（强遮挡场景）：改用颜色+边缘辅助候选，不是 AI 语义分割；细枝/电线可能被替换，请人工检查".into());
            notes.push(format!(
                "遮挡天空辅助候选 {} 像素（占画面 {:.1}%），地平线估计 y={}",
                pixels,
                coverage * 100.0,
                horizon_y
            ));
            if coverage > 0.75 {
                notes.push("注意：辅助候选占比过高（可能包含浅色墙面/雾），请人工检查".into());
            }
            return Ok(SkyDetection {
                mask,
                horizon_y,
                confidence,
                occluded,
                notes,
            });
        }
    }

    if best.is_empty() {
        notes.push("注意：未检测到天空候选区域（不是 AI 分割，仅为颜色梯度辅助）".into());
    } else {
        for &idx in &best {
            mask.set_local((idx % w) as u32, (idx / w) as u32, 1.0);
        }
        horizon_y = horizon_of(&mask, width, height);
        confidence = (primary_coverage / 0.35).clamp(0.0, 1.0);
        notes.push(format!(
            "天空候选 {} 像素（占画面 {:.1}%），逐列地平线中位数 y={}（颜色梯度辅助，非 AI 语义分割）",
            best.len(),
            primary_coverage * 100.0,
            horizon_y
        ));
        if primary_coverage < 0.05 {
            notes.push("注意：天空区域很小，替换效果可能不明显".into());
        }
        if primary_coverage > 0.75 {
            notes.push(
                "注意：天空候选占比过高（可能把浅色墙面/雪地/雾纳入了候选），请人工检查".into(),
            );
        }
    }

    Ok(SkyDetection {
        mask,
        horizon_y,
        confidence,
        occluded,
        notes,
    })
}

/// 逐列「最下方蒙版像素」的中位数，作为地平线估计。
fn horizon_of(mask: &MaskBuffer, width: u32, height: u32) -> u32 {
    let mut per_col: Vec<u32> = Vec::with_capacity(width as usize);
    for x in 0..width as i32 {
        let mut bottom = None;
        for y in 0..height as i32 {
            if mask.at(x, y) > 0.5 {
                bottom = Some(y as u32);
            }
        }
        if let Some(value) = bottom {
            per_col.push(value);
        }
    }
    per_col.sort_unstable();
    per_col.get(per_col.len() / 2).copied().unwrap_or(0)
}

/// 强遮挡天空辅助候选：上半幅内「浅色、低饱和、偏冷/中性、非局部高反差」的像素。
///
/// 专门处理仰拍树冠这类「天空被枝条切碎、顶边没有连续候选」的照片。它不判断
/// 语义，也不是 matting：枝条本身被判成非天空而保留，天空只替换浅色区域；
/// 枝条边缘会被 1px 膨胀吞掉以减少替换残影，仍可能在细枝处留下轻微痕迹，
/// 调用方必须在 UI/报告里标注「非 AI、需人工检查」。
fn detect_sky_occluded(
    image: &Image16,
    luma_plane: &[f32],
    low: &[f32],
    width: u32,
    height: u32,
    cancel: &CancelToken,
) -> AppResult<Option<(MaskBuffer, usize)>> {
    let w = width as usize;
    let h = height as usize;
    let mut candidate = vec![false; w * h];
    for y in 0..h {
        cancel.check()?;
        for x in 0..w {
            let idx = y * w + x;
            let rgb = rgb_at(image, x as u32, y as u32);
            let value = luma_plane[idx];
            let max = rgb[0].max(rgb[1]).max(rgb[2]);
            let min = rgb[0].min(rgb[1]).min(rgb[2]);
            let saturation = if max > 1e-4 { (max - min) / max } else { 0.0 };
            let texture = (value - low[idx]).abs();
            let pale = value > 0.42 && saturation < 0.30;
            let cool = rgb[2] + 0.02 >= rgb[0];
            let not_leaf = texture < 0.10;
            candidate[idx] = pale && cool && not_leaf;
        }
    }

    // 逐行覆盖率（5 行滑动窗）：从顶边往下延伸，直到覆盖率明显下降为止。
    // 仰拍树冠这类场景覆盖率一直很高，会把整幅天空都算进来；有地平线的场景会在
    // 地面/建筑处快速下降，从而自然止住。
    let mut row_coverage = vec![0f32; h];
    for y in 0..h {
        let mut hit = 0usize;
        for x in 0..w {
            if candidate[y * w + x] {
                hit += 1;
            }
        }
        row_coverage[y] = hit as f32 / w as f32;
    }
    // 允许枝条密集的「低覆盖带」穿过：取最后一个「窗口覆盖率 ≥ 0.15」的位置作为天空下边界。
    // 仰拍树冠时覆盖带可能被粗枝打断，但不能因此停在半途（那会留下横向接缝）。
    let window = 5usize;
    let mut end_row = 0usize;
    let mut y = 0usize;
    while y + window <= h {
        let mut sum = 0f32;
        for row in y..y + window {
            sum += row_coverage[row];
        }
        if sum / (window as f32) >= 0.15 {
            end_row = y + window;
        }
        y += 1;
    }
    if (end_row as f32) < h as f32 * 0.35 {
        return Ok(None);
    }
    // 遮挡证据门控：只有在候选带中确实存在「大量非候选结构」时才启用遮挡兜底。
    // 否则典型的失败场景是「浅色墙面/雾/白墙室内」——整幅几乎都是候选，硬用这个
    // 兜底会把建筑一起替换掉（此前真实照片里出现过白色楼体被天空色覆盖）。
    if !occlusion_evidence(&row_coverage, end_row) {
        return Ok(None);
    }

    let mut mask = MaskBuffer::new(0, 0, width, height);
    let mut count = 0usize;
    for y in 0..end_row {
        for x in 0..w {
            if candidate[y * w + x] {
                mask.set_local(x as u32, y as u32, 1.0);
                count += 1;
            }
        }
    }
    let coverage = count as f32 / (w * h) as f32;
    if coverage < 0.03 {
        return Ok(None);
    }
    // 枝条边缘往往亮度介于天空与枝条之间，膨胀 1px 让它们也进入替换范围，减少「亮边」。
    Ok(Some((mask.dilate(1), count)))
}

/// 遮挡兜底「是否值得信」的证据检查：顶部仍有天空 + 中间带存在明显非候选结构。
///
/// 仰拍树冠/电线/建筑切碎天空时，候选带里会夹着大量枝干像素（中间带覆盖明显低于 1）；
/// 而「浅色墙面/雾/室内白墙」几乎整幅都是候选（中间带覆盖率接近 1），应放弃而不是整幅替换。
fn occlusion_evidence(row_coverage: &[f32], end_row: usize) -> bool {
    let top_rows = row_coverage.len().min(2);
    if top_rows == 0 {
        return false;
    }
    let top_mean = row_coverage[..top_rows].iter().sum::<f32>() / top_rows as f32;
    if top_mean < 0.02 {
        return false;
    }
    let start = end_row * 3 / 10;
    let stop = (end_row * 8 / 10).max(start + 1);
    if stop <= start {
        return false;
    }
    let mut sum = 0.0f32;
    for row in &row_coverage[start..stop.min(row_coverage.len())] {
        sum += *row;
    }
    let count = stop.min(row_coverage.len()) - start;
    if count == 0 {
        return false;
    }
    let mid_coverage = sum / count as f32;
    let obstruction = 1.0 - mid_coverage;
    obstruction >= 0.02
}

/// 生成/渲染新天空：预设渐变或自定义图片（cover 缩放）。
fn render_sky(image: &Image16, params: &SkyParams, custom: Option<&Image16>) -> Vec<[f32; 3]> {
    let (width, height) = image.dimensions();
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![[0f32; 3]; w * h];
    if let Some(custom) = custom {
        let cw = custom.width() as f32;
        let ch = custom.height() as f32;
        let scale = (w as f32 / cw).max(h as f32 / ch);
        let sw = (cw * scale).round().max(1.0) as u32;
        let sh = (ch * scale).round().max(1.0) as u32;
        let resized = image::imageops::resize(
            &image::DynamicImage::ImageRgba16(custom.clone()).to_rgba8(),
            sw,
            sh,
            image::imageops::FilterType::CatmullRom,
        );
        let ox = ((sw as i32 - width as i32) / 2).max(0) as u32;
        let oy = ((sh as i32 - height as i32) / 2).max(0) as u32;
        for y in 0..h {
            for x in 0..w {
                let sx = (x as u32 + ox).min(sw - 1);
                let sy = (y as u32 + oy).min(sh - 1);
                let p = resized.get_pixel(sx, sy).0;
                out[y * w + x] = [
                    p[0] as f32 / 255.0,
                    p[1] as f32 / 255.0,
                    p[2] as f32 / 255.0,
                ];
            }
        }
        return out;
    }
    let colors = params.preset.colors();
    for y in 0..h {
        let t = y as f32 / (h.max(2) - 1) as f32;
        let blend = t.powf(0.85);
        let mut rgb = [
            colors.top[0] + (colors.horizon[0] - colors.top[0]) * blend,
            colors.top[1] + (colors.horizon[1] - colors.top[1]) * blend,
            colors.top[2] + (colors.horizon[2] - colors.top[2]) * blend,
        ];
        let haze = smoothstep(0.78, 1.0, t);
        for c in 0..3 {
            rgb[c] += (colors.haze[c] - rgb[c]) * haze * 0.55;
        }
        for x in 0..w {
            out[y * w + x] = rgb;
        }
    }
    out
}

/// 估算原图像素「像天空」的程度（用于边缘软混合，减少树枝/头发硬边）。
fn original_sky_likeness(rgb: [f32; 3]) -> f32 {
    let y = luma(rgb);
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    let min = rgb[0].min(rgb[1]).min(rgb[2]);
    let sat = if max > 1e-4 { (max - min) / max } else { 0.0 };
    let blue = ((rgb[2] - rgb[0]) * 3.0).clamp(0.0, 1.0);
    (blue.max(1.0 - smoothstep(0.10, 0.45, sat)) * smoothstep(0.20, 0.65, y)).clamp(0.0, 1.0)
}

/// 自定义天空素材缓存（路径 + 大小 + mtime 作为键，64MB 预算）。
static CUSTOM_SKY_CACHE: OnceLock<SharedCache<String, Arc<Image16>>> = OnceLock::new();

fn custom_sky_cache() -> &'static SharedCache<String, Arc<Image16>> {
    CUSTOM_SKY_CACHE.get_or_init(|| SharedCache::new(64 * 1024 * 1024))
}

/// 读取本地自定义天空素材（PNG/JPEG 等），解码为 16 位图像并按文件信息缓存。
///
/// 这是阶段 4 唯一会接触用户文件的入口；路径来自前端 `import_sky_image` 命令的
/// 返回值。解码失败一律返回显式错误，上层会回退到预设渐变并在报告里写原因。
pub fn load_custom_sky(path: &str) -> AppResult<Arc<Image16>> {
    let meta = std::fs::metadata(path)
        .map_err(|error| AppError::InvalidInput(format!("自定义天空素材不可读：{error}")))?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let key = format!("{path}|{}|{modified}", meta.len());
    if let Some(cached) = custom_sky_cache().get(&key) {
        return Ok(cached);
    }
    let decoded = image::open(path)
        .map_err(|error| AppError::InvalidInput(format!("自定义天空素材解码失败：{error}")))?;
    let rgba = decoded.to_rgba16();
    let size = rgba.as_raw().len() * std::mem::size_of::<u16>();
    let image = Arc::new(rgba);
    let _ = custom_sky_cache().insert(key, image.clone(), size);
    Ok(image)
}

/// 应用天空替换。
pub fn apply_sky(
    image: &mut Image16,
    params: &SkyParams,
    custom: Option<&Image16>,
    cancel: &CancelToken,
) -> AppResult<SkyReport> {
    let (width, height) = image.dimensions();
    if !params.enabled {
        return Ok(SkyReport::disabled());
    }
    let strength = params.strength.clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0 {
        return Ok(SkyReport::disabled());
    }

    let mut detection = detect_sky(image, cancel)?;
    let mut warnings = Vec::new();
    if detection.occluded {
        warnings.push("强遮挡天空：使用颜色+边缘辅助候选（不是 AI 语义分割）；细枝/电线可能被替换，请人工检查".into());
    } else {
        warnings.push(
            "当前为颜色梯度辅助选区，不是 AI 语义分割；复杂边缘（树枝/发丝）可能不完美".into(),
        );
    }

    // 检测阶段的「注意：」项（候选占比过高 / 区域过小 / 未检测到）必须进入用户可见警告，
    // 否则「把浅色墙面当天空」这类风险只停留在内部 notes 里。
    for note in &detection.notes {
        if note.starts_with("注意：") {
            warnings.push(note.clone());
        }
    }

    let offset = (params.horizon_offset.clamp(-0.25, 0.25) * height as f32).round() as i32;
    if offset > 0 {
        detection.mask = detection.mask.dilate(offset as u32);
    } else if offset < 0 {
        detection.mask = detection.mask.erode((-offset) as u32);
    }
    // 羽化按分辨率缩放：用户参数以 1600px 预览为基准，导出更大图时同比例放大，
    // 否则同一套参数在 40MP 上只剩极细窄带，预览看着自然、导出却出现硬边。
    const FEATHER_BASELINE_EDGE: f32 = 1600.0;
    let requested_feather = params.feather_px.min(32);
    let feather_scale = ((width.max(height) as f32) / FEATHER_BASELINE_EDGE).clamp(0.5, 6.0);
    let feather = ((requested_feather as f32) * feather_scale).round() as u32;
    let feather = if requested_feather > 0 {
        feather.max(1).min(width.min(height) / 8)
    } else {
        0
    };
    if feather > 0 {
        detection.mask = detection.mask.feather(feather.max(1));
    }
    let sky_pixels = detection.mask.active_pixels(0.05);
    if sky_pixels == 0 {
        let mut report = SkyReport::disabled();
        report.provider = Some("gradient");
        report.preset = params.preset.id();
        report.warnings = warnings;
        report.notes = detection.notes;
        return Ok(report);
    }

    let mut custom_used = false;
    if params.preset == SkyPresetKind::Custom {
        if custom.is_none() {
            warnings.push("自定义天空素材缺失或无法解码，已回退到「日落」预设渐变".into());
        } else {
            custom_used = true;
        }
    }
    let render_params = if params.preset == SkyPresetKind::Custom && custom.is_none() {
        let mut fallback = params.clone();
        fallback.preset = SkyPresetKind::Sunset;
        fallback
    } else {
        params.clone()
    };
    let sky_plane = render_sky(
        image,
        &render_params,
        if custom_used { custom } else { None },
    );

    let harmonize = (params.light_harmonize.clamp(0.0, 100.0) / 100.0).max(0.0);
    let mut ambience = [0f32; 3];
    let mut ambience_n = 0f32;
    for y in 0..height as usize {
        for x in 0..width as usize {
            if detection.mask.at(x as i32, y as i32) > 0.5 {
                let c = sky_plane[y * width as usize + x];
                ambience[0] += c[0];
                ambience[1] += c[1];
                ambience[2] += c[2];
                ambience_n += 1.0;
            }
        }
    }
    if ambience_n > 0.0 {
        for c in ambience.iter_mut() {
            *c /= ambience_n;
        }
    }
    let ambience_luma = luma(ambience);
    let tint = [
        ambience[0] - ambience_luma,
        ambience[1] - ambience_luma,
        ambience[2] - ambience_luma,
    ];

    // 边缘局部检查：统计「半透明过渡像素落在深色结构上」的比例，作为光晕风险提示。
    let mut edge_band_pixels = 0u64;
    let mut edge_risky_pixels = 0u64;
    for y in 0..height {
        cancel.check()?;
        for x in 0..width {
            let alpha = detection.mask.at(x as i32, y as i32);
            if alpha <= 0.0 {
                continue;
            }
            let original = rgb_at(image, x, y);
            if alpha > 0.05 && alpha < 0.95 {
                edge_band_pixels += 1;
            }
            let sky = sky_plane[y as usize * width as usize + x as usize];
            let like = original_sky_likeness(original);
            let base_weight = alpha * strength * (0.55 + 0.45 * like);
            // 深色结构保护（树枝/发丝/建筑边缘）：羽化带里若原像素明显偏暗，
            // 说明它属于前景轮廓而不是天空，禁止被天空色提亮，避免浅色光晕。
            let original_luma = luma(original);
            let dark_protect = 1.0 - smoothstep(0.06, 0.28, original_luma);
            let weight = base_weight * (1.0 - dark_protect);
            if alpha > 0.05 && alpha < 0.95 && original_luma < 0.28 && base_weight > 0.05 {
                edge_risky_pixels += 1;
            }
            let pixel = image.get_pixel_mut(x, y);
            for c in 0..3 {
                let value = original[c] + (sky[c] - original[c]) * weight;
                pixel.0[c] = (value.clamp(0.0, 1.0) * 65535.0).round() as u16;
            }
        }
    }
    let edge_risk = if edge_band_pixels == 0 {
        0.0
    } else {
        (edge_risky_pixels as f32 / edge_band_pixels as f32).clamp(0.0, 1.0)
    };

    let mut harmonized = false;
    if harmonize > 0.0 && ambience_n > 0.0 {
        harmonized = true;
        for y in 0..height {
            cancel.check()?;
            for x in 0..width {
                if detection.mask.at(x as i32, y as i32) > 0.05 {
                    continue;
                }
                let original = rgb_at(image, x, y);
                let yl = luma(original);
                let highlight = smoothstep(0.88, 0.99, yl);
                let max = original[0].max(original[1]).max(original[2]);
                let min = original[0].min(original[1]).min(original[2]);
                let sat = if max > 1e-4 { (max - min) / max } else { 0.0 };
                let skin_like = smoothstep(0.06, 0.18, (original[0] - original[2]).max(0.0))
                    * (1.0 - smoothstep(0.35, 0.55, sat));
                let protection = (1.0 - 0.85 * highlight - 0.45 * skin_like).max(0.0);
                let amount = harmonize * 0.30 * protection;
                let pixel = image.get_pixel_mut(x, y);
                for c in 0..3 {
                    let value = (original[c] + tint[c] * amount * 2.2).clamp(0.0, 1.0);
                    pixel.0[c] = (value * 65535.0).round() as u16;
                }
            }
        }
    }

    let mut notes = detection.notes;
    if custom_used {
        notes.push("已使用自定义天空素材（本地图片，cover 缩放）".into());
    } else if params.preset == SkyPresetKind::Custom {
        notes.push("自定义素材不可用，回退到预设渐变".into());
    }
    notes.push("预设天空为程序化渐变（非真实天空照片），UI 需如实标注".into());
    if edge_risk > 0.20 {
        warnings.push(format!(
            "边缘风险：{:.0}% 的半透明过渡像素落在深色结构上（树枝/发丝/建筑边缘），可能出现浅色光晕，请放大检查",
            edge_risk * 100.0
        ));
    }

    Ok(SkyReport {
        applied: true,
        mode: if detection.occluded {
            "occluded"
        } else {
            "gradient"
        },
        provider: Some("gradient"),
        preset: render_params.preset.id(),
        sky_pixels,
        horizon_y: detection.horizon_y,
        edge_feather_px: feather,
        edge_risk,
        harmonized,
        custom_image_used: custom_used,
        warnings,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visualization_marks_sky_region_and_horizon() {
        let image = sky_ground_image(120, 80);
        let detection = detect_sky(&image, &CancelToken::default()).expect("detect_sky");
        assert!(detection.mask.active_pixels(0.2) > 0);
        let overlay = visualization(&image, &detection);
        assert_eq!(overlay.dimensions(), image.dimensions());
        // 天空区应明显偏青（绿蓝高、红低），地面区保持偏暗。
        let sky_pixel = overlay.get_pixel(60, 5).0;
        let ground_pixel = overlay.get_pixel(60, 75).0;
        assert!(
            sky_pixel[1] > sky_pixel[0] && sky_pixel[2] > sky_pixel[0],
            "天空候选区应染青，实际 {:?}",
            sky_pixel
        );
        assert!(
            ground_pixel[0] < 40000 && ground_pixel[1] < 40000,
            "地面区应被压暗，实际 {:?}",
            ground_pixel
        );
    }

    #[test]
    fn six_gradient_presets_are_distinct_and_roundtrip() {
        let presets = [
            SkyPresetKind::Sunset,
            SkyPresetKind::Blue,
            SkyPresetKind::Overcast,
            SkyPresetKind::Golden,
            SkyPresetKind::Night,
            SkyPresetKind::Storm,
        ];
        assert_eq!(presets.len(), 6, "任务书要求六种天空预设");
        let mut seen_top: Vec<[f32; 3]> = Vec::new();
        for preset in presets {
            assert_eq!(SkyPresetKind::from_id(preset.id()), Some(preset));
            assert!(!preset.label().is_empty());
            let colors = preset.colors();
            assert!(
                !seen_top.contains(&colors.top),
                "{:?} 的天空顶部颜色与其它预设重复",
                preset
            );
            seen_top.push(colors.top);
            // 每个预设的顶部必须比地平线更暗（自然天空的明暗关系）。
            let top_luma = colors.top.iter().sum::<f32>();
            let horizon_luma = colors.horizon.iter().sum::<f32>();
            assert!(
                top_luma < horizon_luma,
                "{:?} 的顶部不应比地平线更亮",
                preset
            );
        }
    }

    fn sky_ground_image(w: u32, h: u32) -> Image16 {
        let mut image = Image16::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let p = if y < h / 2 {
                    let t = y as f32 / (h / 2) as f32;
                    image::Rgba([
                        ((0.30 + 0.30 * t) * 65535.0) as u16,
                        ((0.50 + 0.20 * t) * 65535.0) as u16,
                        ((0.80 + 0.10 * t) * 65535.0) as u16,
                        65535,
                    ])
                } else {
                    image::Rgba([18000, 42000, 16000, 65535])
                };
                image.put_pixel(x, y, p);
            }
        }
        image
    }

    fn params(preset: SkyPresetKind) -> SkyParams {
        SkyParams {
            enabled: true,
            preset,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 2,
            light_harmonize: 0.0,
            strength: 100.0,
        }
    }

    #[test]
    fn detects_synthetic_sky_and_leaves_ground() {
        let image = sky_ground_image(64, 64);
        let detection = detect_sky(&image, &CancelToken::default()).unwrap();
        assert!(detection.mask.at(10, 5) > 0.5, "顶部应为天空");
        assert!(detection.mask.at(10, 60) < 0.2, "底部不应是天空");
        assert!(detection.horizon_y >= 26 && detection.horizon_y <= 38);
    }

    #[test]
    fn occlusion_evidence_rejects_uniform_pale_scene_and_accepts_broken_canopy() {
        // 整幅浅色无明显结构：中间带覆盖率≈1 → 不是遮挡天空，应拒绝兜底。
        let uniform = vec![1.0f32; 100];
        assert!(!occlusion_evidence(&uniform, 90));

        // 仰拍树冠：中间带覆盖率≈0.5（枝干占一半）→ 有遮挡结构，接受兜底。
        let mut canopy = vec![0.5f32; 100];
        canopy[0] = 0.2;
        canopy[1] = 0.2;
        assert!(occlusion_evidence(&canopy, 90));

        // 顶部没有天空（黑边/遮挡物）：拒绝。
        let mut no_top = vec![0.5f32; 100];
        no_top[0] = 0.0;
        no_top[1] = 0.0;
        assert!(!occlusion_evidence(&no_top, 90));
    }

    #[test]
    fn detect_sky_refuses_uniform_pale_interior_instead_of_replacing_walls() {
        // 深色顶边（天花板/遮挡）+ 整幅浅色墙面：主检测无天空，遮挡兜底若盲信
        // 浅色候选会把整面墙替换成天空；门控后应返回空蒙版并如实说明未检测到天空。
        let mut image = Image16::new(96, 96);
        for y in 0..96u32 {
            for x in 0..96u32 {
                let value = if y < 6 {
                    image::Rgba([6000, 6500, 7000, 65535])
                } else {
                    let shade = 0.92f32;
                    image::Rgba([
                        (shade * 65535.0) as u16,
                        (shade * 65535.0) as u16,
                        ((shade + 0.02) * 65535.0).min(65535.0) as u16,
                        65535,
                    ])
                };
                image.put_pixel(x, y, value);
            }
        }
        let detection = detect_sky(&image, &CancelToken::default()).unwrap();
        assert!(
            detection.mask.active_pixels(0.5) == 0,
            "浅色墙面不应被当成天空替换"
        );
        assert!(!detection.occluded);
    }

    #[test]
    fn caution_notes_are_surfaced_as_user_warnings() {
        // 只有顶部两行像天空、其余是深色纹理：候选区域过小，
        // 检测阶段会给「注意：天空区域很小」，apply_sky 必须把它提到 warnings。
        let mut image = Image16::new(160, 240);
        for y in 0..240u32 {
            for x in 0..160u32 {
                let pixel = if y < 10 {
                    image::Rgba([12000, 20000, 34000, 65535])
                } else {
                    let noise = ((x * 37 + y * 61) % 23) as u16 * 700 + 3000;
                    image::Rgba([noise, noise + 200, noise + 100, 65535])
                };
                image.put_pixel(x, y, pixel);
            }
        }
        let detection = detect_sky(&image, &CancelToken::default()).unwrap();
        assert!(
            detection
                .notes
                .iter()
                .any(|note| note.starts_with("注意：")),
            "候选区域过小必须给出注意项，实际={:?}",
            detection.notes
        );

        let params = SkyParams {
            enabled: true,
            preset: SkyPresetKind::Sunset,
            custom_image: None,
            horizon_offset: 0.0,
            feather_px: 1,
            light_harmonize: 0.0,
            strength: 100.0,
        };
        let report = apply_sky(&mut image, &params, None, &CancelToken::default()).unwrap();
        assert!(report.applied, "warnings={:?}", report.warnings);
        assert!(
            report.warnings.iter().any(|w| w.contains("天空区域很小")),
            "检测阶段的注意项必须进入用户可见警告，实际={:?}",
            report.warnings
        );
    }

    #[test]
    fn replaces_synthetic_sky_with_preset_and_protects_ground() {
        let mut image = sky_ground_image(64, 64);
        let before_ground = *image.get_pixel(32, 60);
        let report = apply_sky(
            &mut image,
            &params(SkyPresetKind::Sunset),
            None,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(report.applied);
        assert_eq!(report.mode, "gradient");
        assert_eq!(report.preset, "sunset");
        assert!(report.sky_pixels > 64 * 64 / 4);
        assert_eq!(before_ground, *image.get_pixel(32, 60), "地面不应被修改");
        let top = image.get_pixel(32, 2).0;
        assert!(top[0] < 30000, "顶部应被替换为渐变天空（非原图亮蓝）");
        let near_horizon = image.get_pixel(32, 28).0;
        assert!(
            near_horizon[0] > near_horizon[2],
            "日落预设近地平线应为暖色"
        );
    }

    #[test]
    fn custom_preset_without_image_falls_back_with_warning() {
        let mut image = sky_ground_image(64, 64);
        let report = apply_sky(
            &mut image,
            &params(SkyPresetKind::Custom),
            None,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(report.applied);
        assert!(!report.custom_image_used);
        assert!(report.warnings.iter().any(|w| w.contains("回退")));
        assert!(report.notes.iter().any(|n| n.contains("程序化渐变")));
    }

    #[test]
    fn dark_twig_edges_are_protected_and_risk_is_reported() {
        let mut image = Image16::new(96, 64);
        for y in 0..64u32 {
            for x in 0..96u32 {
                // 全天空 + 一根深色细枝（模拟树枝/电线轮廓）。
                let twig = (46..=49).contains(&x) && y < 52;
                let pixel = if twig {
                    image::Rgba([3000, 3000, 3200, 65535])
                } else {
                    image::Rgba([22000, 36000, 54000, 65535])
                };
                image.put_pixel(x, y, pixel);
            }
        }
        let before = image.clone();
        let report = apply_sky(
            &mut image,
            &SkyParams {
                enabled: true,
                preset: SkyPresetKind::Sunset,
                feather_px: 4,
                strength: 100.0,
                ..SkyParams::default()
            },
            None,
            &CancelToken::default(),
        )
        .expect("apply sky");
        assert!(report.applied);
        // 深色细枝必须基本保持原样（不允许被天空色提亮）。
        let twig_before = before.get_pixel(48, 10).0;
        let twig_after = image.get_pixel(48, 10).0;
        for c in 0..3 {
            let delta = (twig_after[c] as f32 - twig_before[c] as f32).abs() / 65535.0;
            assert!(delta < 0.06, "通道 {c} 细枝被提亮过多：{delta}");
        }
        // 风险指标必须落在 [0,1] 且在此类硬边缘场景下大于 0。
        assert!((0.0..=1.0).contains(&report.edge_risk));
        assert!(report.edge_risk > 0.0, "硬边缘场景应报告边缘风险");
    }

    #[test]
    fn zero_strength_is_identity() {
        let mut image = sky_ground_image(32, 32);
        let before = image.clone();
        let mut p = params(SkyPresetKind::Blue);
        p.strength = 0.0;
        let report = apply_sky(&mut image, &p, None, &CancelToken::default()).unwrap();
        assert!(!report.applied);
        assert_eq!(before, image);
    }
}
