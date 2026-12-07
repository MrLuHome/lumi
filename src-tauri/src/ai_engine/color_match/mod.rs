//! 阶段 5：AI 追色 2.0——LAB 色彩统计匹配 + 光影迁移。
//!
//! 实现方式（确定性算法，不依赖云端或未经许可的模型）：
//! 1. 在参考图与当前图上采样，统计 CIE-Lab 三通道的均值/标准差；
//! 2. 把当前图的 Lab 分布向参考图对齐 `dest = (src - μs) / σs * σr + μr`；
//! 3. 亮度迁移强度由 `light_transfer` 控制，色度由 `strength` 控制；
//! 4. **保护**：高光（亮部）自动降权，肤色区域额外降权——避免整图 LAB 均值匹配
//!    导致的肤色偏色与高光溢出；a/b 与 L 位移都有硬限幅。
//!
//! 这是「色彩统计匹配」，不是生成式 AI；报告里明确写出采样点与保护像素数。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::ai_engine::cache::SharedCache;
use crate::ai_engine::mask::MaskBuffer;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::decoder;

/// 追色参数（前后端共用，前端序列化为 camelCase）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ColorMatchParams {
    pub enabled: bool,
    /// 参考图本地路径（由 `import_color_reference` 命令写入应用数据目录）。
    pub reference_path: Option<String>,
    /// 色彩匹配强度 0..100。
    pub strength: f32,
    /// 光影迁移强度 0..100。
    pub light_transfer: f32,
    pub protect_skin: bool,
    pub protect_highlights: bool,
}

impl Default for ColorMatchParams {
    fn default() -> Self {
        Self {
            enabled: false,
            reference_path: None,
            strength: 60.0,
            light_transfer: 50.0,
            protect_skin: true,
            protect_highlights: true,
        }
    }
}

impl ColorMatchParams {
    pub fn is_active(&self) -> bool {
        self.enabled
            && self.strength > 0.0
            && self
                .reference_path
                .as_deref()
                .map(|path| !path.trim().is_empty())
                .unwrap_or(false)
    }
}

/// 追色执行报告。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorMatchReport {
    pub applied: bool,
    pub strength: f32,
    pub light_transfer: f32,
    pub sampled_pixels: u64,
    pub applied_pixels: u64,
    pub source_mean_lab: [f32; 3],
    pub reference_mean_lab: [f32; 3],
    pub protected_skin_pixels: u64,
    pub protected_highlight_pixels: u64,
    pub clamped_pixels: u64,
    pub elapsed_ms: u64,
    pub notes: Vec<String>,
}

fn rgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_rgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn cbrt(value: f32) -> f32 {
    if value >= 0.0 {
        value.powf(1.0 / 3.0)
    } else {
        -((-value).powf(1.0 / 3.0))
    }
}

fn f_lab(t: f32) -> f32 {
    const EPSILON: f32 = 216.0 / 24389.0;
    const KAPPA: f32 = 24389.0 / 27.0;
    if t > EPSILON {
        cbrt(t)
    } else {
        (KAPPA * t + 16.0) / 116.0
    }
}

fn f_lab_inv(t: f32) -> f32 {
    const EPSILON: f32 = 216.0 / 24389.0;
    const KAPPA: f32 = 24389.0 / 27.0;
    let t3 = t * t * t;
    if t3 > EPSILON {
        t3
    } else {
        (116.0 * t - 16.0) / KAPPA
    }
}

/// sRGB(0..1) → CIE-Lab（L 0..1，a/b 约 ±0.5）。
fn rgb_to_lab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let lr = rgb_to_linear(r);
    let lg = rgb_to_linear(g);
    let lb = rgb_to_linear(b);
    let x = 0.412_456_4 * lr + 0.357_576_1 * lg + 0.180_437_5 * lb;
    let y = 0.212_672_9 * lr + 0.715_152_2 * lg + 0.072_175_0 * lb;
    let z = 0.019_333_9 * lr + 0.119_192_0 * lg + 0.950_304_1 * lb;
    let fx = f_lab(x / 0.950_47);
    let fy = f_lab(y);
    let fz = f_lab(z / 1.088_83);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)].map(|value| value / 100.0)
}

fn lab_to_rgb(lab: [f32; 3]) -> [f32; 3] {
    let l = lab[0] * 100.0;
    let a = lab[1] * 100.0;
    let b = lab[2] * 100.0;
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let x = 0.950_47 * f_lab_inv(fx);
    let y = f_lab_inv(fy);
    let z = 1.088_83 * f_lab_inv(fz);
    let lr = 3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z;
    let lg = -0.969_266_0 * x + 1.876_010_8 * y + 0.041_556_0 * z;
    let lb = 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z;
    [
        linear_to_rgb(lr).clamp(0.0, 1.0),
        linear_to_rgb(lg).clamp(0.0, 1.0),
        linear_to_rgb(lb).clamp(0.0, 1.0),
    ]
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    if edge1 <= edge0 {
        return if value < edge0 { 0.0 } else { 1.0 };
    }
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Default, Clone, Copy)]
struct Stats {
    mean: [f32; 3],
    std: [f32; 3],
    count: u64,
}

fn measure(image: &Image16) -> Stats {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Stats::default();
    }
    let total = width as u64 * height as u64;
    let stride = (total / 100_000).max(1) as u32;
    let mut sum = [0.0f64; 3];
    let mut sum_sq = [0.0f64; 3];
    let mut count = 0u64;
    let mut y = 0u32;
    while y < height {
        let mut x = 0u32;
        while x < width {
            let pixel = image.get_pixel(x, y);
            let lab = rgb_to_lab(
                pixel[0] as f32 / CHANNEL_MAX,
                pixel[1] as f32 / CHANNEL_MAX,
                pixel[2] as f32 / CHANNEL_MAX,
            );
            for index in 0..3 {
                sum[index] += lab[index] as f64;
                sum_sq[index] += (lab[index] * lab[index]) as f64;
            }
            count += 1;
            x = x.saturating_add(stride);
        }
        y = y.saturating_add(stride);
    }
    let mut stats = Stats {
        count,
        ..Default::default()
    };
    for index in 0..3 {
        let mean = sum[index] / count as f64;
        let variance = (sum_sq[index] / count as f64 - mean * mean).max(0.0);
        stats.mean[index] = mean as f32;
        stats.std[index] = variance.sqrt() as f32;
    }
    stats
}

/// 执行一次追色；`skin` 只在 `protect_skin` 时使用。
pub fn match_colors(
    image: &mut Image16,
    reference: &Image16,
    settings: &ColorMatchParams,
    skin: Option<&MaskBuffer>,
    cancel: &CancelToken,
) -> AppResult<ColorMatchReport> {
    let started = std::time::Instant::now();
    if !settings.is_active() {
        return Ok(ColorMatchReport {
            applied: false,
            strength: settings.strength,
            light_transfer: settings.light_transfer,
            sampled_pixels: 0,
            applied_pixels: 0,
            source_mean_lab: [0.0; 3],
            reference_mean_lab: [0.0; 3],
            protected_skin_pixels: 0,
            protected_highlight_pixels: 0,
            clamped_pixels: 0,
            elapsed_ms: started.elapsed().as_millis() as u64,
            notes: vec!["追色未启用或未选择参考图".into()],
        });
    }
    let source = measure(image);
    let target = measure(reference);
    if source.count == 0 || target.count == 0 {
        return Err(AppError::InvalidInput("追色失败：源图或参考图为空".into()));
    }
    let strength = (settings.strength / 100.0).clamp(0.0, 1.0);
    let light_weight = strength * (settings.light_transfer / 100.0).clamp(0.0, 1.0);
    let (width, _height) = image.dimensions();
    let row_len = width as usize * 4;
    let applied_pixels = AtomicU64::new(0);
    let protected_skin_pixels = AtomicU64::new(0);
    let protected_highlight_pixels = AtomicU64::new(0);
    let clamped_pixels = AtomicU64::new(0);
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let mean = source.mean;
    let std_dev = source.std;
    let target_mean = target.mean;
    let target_std = target.std;
    image
        .as_mut()
        .par_chunks_mut(row_len)
        .enumerate()
        .for_each(|(y, row)| {
            if y % 32 == 0 && cancel.is_cancelled() {
                cancelled.store(true, Ordering::Relaxed);
                return;
            }
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            for x in 0..width as usize {
                let offset = x * 4;
                let rgb = [
                    row[offset] as f32 / CHANNEL_MAX,
                    row[offset + 1] as f32 / CHANNEL_MAX,
                    row[offset + 2] as f32 / CHANNEL_MAX,
                ];
                let source_lab = rgb_to_lab(rgb[0], rgb[1], rgb[2]);
                let mut delta = [0.0f32; 3];
                for index in 0..3 {
                    let denom = std_dev[index].max(0.004);
                    let normalized = (source_lab[index] - mean[index]) / denom;
                    let target_value = target_mean[index] + normalized * target_std[index];
                    delta[index] = target_value - source_lab[index];
                }
                // 限幅：L ±0.16，a/b ±0.14（防止极端参考图把整张图拉爆）。
                let clamp_l = delta[0].clamp(-0.16, 0.16);
                let clamp_a = delta[1].clamp(-0.14, 0.14);
                let clamp_b = delta[2].clamp(-0.14, 0.14);
                if clamp_l != delta[0] || clamp_a != delta[1] || clamp_b != delta[2] {
                    clamped_pixels.fetch_add(1, Ordering::Relaxed);
                }
                let mut weight_l = light_weight;
                let mut weight_chroma = strength;
                let pixel_luma =
                    (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]).clamp(0.0, 1.0);
                if settings.protect_highlights {
                    let protection = smoothstep(0.90, 0.995, pixel_luma);
                    if protection > 0.0 {
                        protected_highlight_pixels.fetch_add(1, Ordering::Relaxed);
                        weight_l *= 1.0 - 0.92 * protection;
                        weight_chroma *= 1.0 - 0.85 * protection;
                    }
                }
                if settings.protect_skin {
                    if let Some(mask) = skin {
                        let alpha = mask.at(x as i32, y as i32);
                        if alpha > 0.25 {
                            protected_skin_pixels.fetch_add(1, Ordering::Relaxed);
                            weight_chroma *= 1.0 - 0.55 * alpha;
                            weight_l *= 1.0 - 0.25 * alpha;
                        }
                    }
                }
                let next_lab = [
                    (source_lab[0] + clamp_l * weight_l).clamp(0.0, 1.0),
                    (source_lab[1] + clamp_a * weight_chroma).clamp(-0.6, 0.6),
                    (source_lab[2] + clamp_b * weight_chroma).clamp(-0.6, 0.6),
                ];
                let next_rgb = lab_to_rgb(next_lab);
                let changed = (next_rgb[0] - rgb[0]).abs() > 1.0 / CHANNEL_MAX
                    || (next_rgb[1] - rgb[1]).abs() > 1.0 / CHANNEL_MAX
                    || (next_rgb[2] - rgb[2]).abs() > 1.0 / CHANNEL_MAX;
                if changed {
                    applied_pixels.fetch_add(1, Ordering::Relaxed);
                }
                row[offset] = (next_rgb[0] * CHANNEL_MAX).round().clamp(0.0, CHANNEL_MAX) as u16;
                row[offset + 1] =
                    (next_rgb[1] * CHANNEL_MAX).round().clamp(0.0, CHANNEL_MAX) as u16;
                row[offset + 2] =
                    (next_rgb[2] * CHANNEL_MAX).round().clamp(0.0, CHANNEL_MAX) as u16;
            }
        });
    if cancelled.load(Ordering::Relaxed) {
        return Err(AppError::Cancelled);
    }
    let applied_pixels = applied_pixels.load(Ordering::Relaxed);
    let protected_skin_pixels = protected_skin_pixels.load(Ordering::Relaxed);
    let protected_highlight_pixels = protected_highlight_pixels.load(Ordering::Relaxed);
    let clamped_pixels = clamped_pixels.load(Ordering::Relaxed);
    let mut notes = Vec::new();
    notes.push(format!(
        "LAB 统计匹配：采样 {} 点，色彩强度 {:.0}%，光影迁移 {:.0}%",
        source.count, settings.strength, settings.light_transfer
    ));
    if settings.protect_highlights && protected_highlight_pixels > 0 {
        notes.push(format!("高光保护：{} 像素降权", protected_highlight_pixels));
    }
    if settings.protect_skin && protected_skin_pixels > 0 {
        notes.push(format!("肤色保护：{} 像素降权", protected_skin_pixels));
    }
    Ok(ColorMatchReport {
        applied: true,
        strength: settings.strength,
        light_transfer: settings.light_transfer,
        sampled_pixels: source.count,
        applied_pixels,
        source_mean_lab: source.mean,
        reference_mean_lab: target.mean,
        protected_skin_pixels,
        protected_highlight_pixels,
        clamped_pixels,
        elapsed_ms: started.elapsed().as_millis() as u64,
        notes,
    })
}

fn reference_cache() -> &'static SharedCache<String, Arc<Image16>> {
    static CACHE: OnceLock<SharedCache<String, Arc<Image16>>> = OnceLock::new();
    CACHE.get_or_init(|| SharedCache::new(64 * 1024 * 1024))
}

fn cache_key(path: &str) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let meta = std::fs::metadata(path).ok();
    if let Some(meta) = meta {
        meta.len().hash(&mut hasher);
        meta.modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis())
            .hash(&mut hasher);
    }
    format!("{path}|{}", hasher.finish())
}

/// 读取本地参考图（解码 + 缩到 1600px 用于统计），按文件信息缓存。
pub fn load_reference(path: &str) -> AppResult<Arc<Image16>> {
    let key = cache_key(path);
    if let Some(cached) = reference_cache().get(&key) {
        return Ok(cached);
    }
    let decoded = decoder::decode(std::path::Path::new(path))?;
    let preview = crate::image_engine::buffer::fit_within(&decoded.image, 1600);
    let size = preview.as_raw().len() * std::mem::size_of::<u16>();
    let image = Arc::new(preview);
    let _ = reference_cache().insert(key, image.clone(), size);
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    fn solid(width: u32, height: u32, rgb: [u16; 3]) -> Image16 {
        ImageBuffer::from_fn(width, height, |_, _| Rgba([rgb[0], rgb[1], rgb[2], 65535]))
    }

    #[test]
    fn warm_reference_pulls_neutral_source_warm() {
        let mut image = solid(32, 32, [40000, 40000, 40000]);
        let reference = solid(32, 32, [60000, 42000, 25000]);
        let settings = ColorMatchParams {
            enabled: true,
            reference_path: Some("/tmp/x".into()),
            strength: 100.0,
            light_transfer: 100.0,
            protect_skin: false,
            protect_highlights: false,
        };
        let report = match_colors(
            &mut image,
            &reference,
            &settings,
            None,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(report.applied);
        assert!(report.applied_pixels > 0);
        let pixel = image.get_pixel(16, 16);
        assert!(pixel[0] > pixel[2], "red should exceed blue: {pixel:?}");
    }

    #[test]
    fn zero_strength_is_identity() {
        let mut image = solid(16, 16, [30000, 35000, 40000]);
        let before = image.clone();
        let reference = solid(16, 16, [60000, 40000, 20000]);
        let settings = ColorMatchParams {
            enabled: true,
            reference_path: Some("/tmp/x".into()),
            strength: 0.0,
            ..Default::default()
        };
        let report = match_colors(
            &mut image,
            &reference,
            &settings,
            None,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(!report.applied);
        assert_eq!(image.as_raw(), before.as_raw());
    }

    #[test]
    fn highlight_protection_limits_bright_pixels() {
        let mut image = solid(16, 16, [64000, 64000, 64000]);
        let before = image.clone();
        let reference = solid(16, 16, [10000, 10000, 60000]);
        let settings = ColorMatchParams {
            enabled: true,
            reference_path: Some("/tmp/x".into()),
            strength: 100.0,
            light_transfer: 100.0,
            protect_skin: false,
            protect_highlights: true,
        };
        let report = match_colors(
            &mut image,
            &reference,
            &settings,
            None,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(report.protected_highlight_pixels > 0);
        let after = image.get_pixel(8, 8);
        let delta = (after[0] as i32 - before.get_pixel(8, 8)[0] as i32).abs();
        assert!(delta < 4000, "highlight delta too large: {delta}");
    }

    #[test]
    fn skin_protection_reduces_chroma_shift() {
        let mut image = solid(16, 16, [45000, 40000, 35000]);
        let reference = solid(16, 16, [20000, 30000, 60000]);
        let skin = MaskBuffer::filled(0, 0, 16, 16, 1.0);
        let settings = ColorMatchParams {
            enabled: true,
            reference_path: Some("/tmp/x".into()),
            strength: 100.0,
            light_transfer: 100.0,
            protect_skin: true,
            protect_highlights: false,
        };
        let report = match_colors(
            &mut image,
            &reference,
            &settings,
            Some(&skin),
            &CancelToken::default(),
        )
        .unwrap();
        assert!(report.protected_skin_pixels > 0);
        let pixel = image.get_pixel(8, 8);
        // 肤色保护后蓝通道不会完全贴到参考图的极端蓝。
        assert!(pixel[2] < 64000, "{pixel:?}");
    }
}
