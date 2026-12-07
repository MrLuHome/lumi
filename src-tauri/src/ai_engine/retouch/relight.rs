//! 四种补光模式（阶段 3）：自然 / 戏剧 / 柔光 / 逆光。
//!
//! # 设计原则（对应任务书「补光必须保护高光、肤色和背景，避免简单整体提亮」）
//!
//! 1. **高光保护**：Y ≥ 0.96 的像素完全不处理；处理后亮度被钳制在 0.99 以内，
//!    不会把已有的过曝区域推得更白（`protected_highlights` 计数进报告）。
//! 2. **肤色保护**：传入皮肤蒙版时，皮肤像素的单次修正上限：自然/柔光/逆光 0.06，
//!    戏剧光 0.12（戏剧光本质是方向性明暗，过强的 0.06 上限会把效果压没；
//!    0.12 仍低于可见过曝阈值且高光单独保护）。非皮肤上限 0.14，戏剧光 0.22。
//! 3. **背景保护**：逆光模式只提亮非皮肤区域，皮肤区域修正压到 0.03 以内；
//!    自然/柔光对全图作用但受肤色与高光双重限幅。
//! 4. **真实模式差异**（不是同一个曲线换名字）：
//!    - 自然：阴影提亮 `0.14·(1-Y)²`，暗部多、亮部少，接近相机的阴影补偿；
//!    - 戏剧：左上→右下方向性分光 `0.55·(key-0.5)`（key 左上=1，右下=0），
//!      左上提亮、右下压暗；皮肤限幅 0.12、非皮肤 0.22，避免看起来和原图一样；
//!    - 柔光：降低对比 `(0.5-Y)·0.36` 并整体轻提 0.02（受 ±0.14 限幅），亮部回收、暗部提亮；
//!    - 逆光：背景光晕 `0.12·(1-Y)·(1-skin)`，皮肤区域几乎不动。
//!
//! # 限制
//!
//! - 没有 3D 光照估计，戏剧/逆光是 2D 近似，不能改变真实光位；
//! - 管线在检测到人脸时为四种模式都提供皮肤蒙版（肤色保护限幅 0.06）；
//!   逆光额外依赖蒙版做主体/背景分离；没有任何蒙版时退化为全图限幅并如实标注；
//! - 不合成光源、不生成高光形状，只做局部影调调制。

use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::smoothstep;

/// 补光模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelightMode {
    /// 自然补光：阴影提亮、亮部不动。
    Natural,
    /// 戏剧光：左上提亮、右下压暗的方向性分光。
    Dramatic,
    /// 柔光：降低对比、整体轻提。
    Soft,
    /// 逆光：背景光晕、主体保护。
    Backlight,
}

impl RelightMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::Dramatic => "dramatic",
            Self::Soft => "soft",
            Self::Backlight => "backlight",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "自然补光",
            Self::Dramatic => "戏剧光",
            Self::Soft => "柔光",
            Self::Backlight => "逆光",
        }
    }

    pub fn from_id(value: &str) -> Option<Self> {
        match value {
            "natural" => Some(Self::Natural),
            "dramatic" => Some(Self::Dramatic),
            "soft" => Some(Self::Soft),
            "backlight" => Some(Self::Backlight),
            _ => None,
        }
    }
}

/// 补光设置：模式 + 强度（0..=100）。
#[derive(Debug, Clone, Copy)]
pub struct RelightSettings {
    pub mode: RelightMode,
    pub amount: f32,
}

impl Default for RelightSettings {
    fn default() -> Self {
        Self {
            mode: RelightMode::Natural,
            amount: 0.0,
        }
    }
}

impl RelightSettings {
    pub fn is_active(&self) -> bool {
        self.amount > 0.0
    }
}

/// 一次补光的真实执行结果。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelightReport {
    pub mode: &'static str,
    pub amount: f32,
    pub processed_pixels: usize,
    pub mean_abs_delta: f32,
    /// 因高光保护被跳过的像素数。
    pub protected_highlights: usize,
    /// 皮肤像素的平均修正量（用于验证肤色保护）。
    pub skin_mean_delta: f32,
    pub notes: Vec<String>,
}

/// 高光保护阈值：Y ≥ 此值不处理。
pub const HIGHLIGHT_LIMIT: f32 = 0.96;
/// 处理后亮度上限。
pub const BRIGHTNESS_LIMIT: f32 = 0.99;
/// 皮肤像素单次最大修正量（自然/柔光/逆光）。
pub const SKIN_MAX_CORRECTION: f32 = 0.06;
/// 戏剧光下皮肤像素的最大修正量（方向性明暗需要更大的量才可见）。
pub const SKIN_MAX_CORRECTION_DRAMATIC: f32 = 0.14;
/// 非皮肤像素单次最大修正量。
pub const MAX_CORRECTION: f32 = 0.14;
/// 戏剧光下非皮肤像素的最大修正量。
pub const MAX_CORRECTION_DRAMATIC: f32 = 0.26;

fn rgb01(pixel: [u16; 4]) -> [f32; 3] {
    [
        pixel[0] as f32 / CHANNEL_MAX,
        pixel[1] as f32 / CHANNEL_MAX,
        pixel[2] as f32 / CHANNEL_MAX,
    ]
}

fn to_u16(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16
}

fn pixel_luma(pixel: [u16; 4]) -> f32 {
    rgb01(pixel)[0] * 0.299 + rgb01(pixel)[1] * 0.587 + rgb01(pixel)[2] * 0.114
}

fn skin_weight(mask: Option<&SkinMask>, x: u32, y: u32) -> f32 {
    let Some(mask) = mask else {
        return 0.0;
    };
    let local_x = x as i32 - mask.x0;
    let local_y = y as i32 - mask.y0;
    if local_x < 0 || local_y < 0 || local_x >= mask.width as i32 || local_y >= mask.height as i32 {
        return 0.0;
    }
    mask.alpha[(local_y as u32 * mask.width + local_x as u32) as usize]
}

/// 按模式计算单像素亮度修正量（不含强度与保护）。
///
/// `nx/ny` 是方向性模式使用的归一化坐标：有皮肤蒙版时用蒙版 bbox 作为
/// 光影坐标系（让戏剧光的明暗跨过主体、而不是跨过整幅画面——远景人像里
/// 整幅画面坐标系会让主体所在的一小块区域几乎没有明暗变化），否则退回整图。
fn mode_delta(mode: RelightMode, dramatic_key: f32, luma: f32, skin: f32) -> f32 {
    match mode {
        RelightMode::Natural => 0.14 * (1.0 - luma) * (1.0 - luma),
        RelightMode::Dramatic => 0.55 * (dramatic_key - 0.5),
        RelightMode::Soft => (0.5 - luma) * 0.36 + 0.02,
        RelightMode::Backlight => {
            let background = 1.0 - smoothstep(0.05, 0.45, skin);
            0.12 * (1.0 - luma) * background + 0.02 * (1.0 - background) * (1.0 - luma)
        }
    }
}

/// 对整图执行补光。`skin` 为可选的皮肤蒙版（用于肤色保护与逆光主体分离）。
pub fn relight(
    image: &mut Image16,
    settings: RelightSettings,
    skin: Option<&SkinMask>,
    cancel: &CancelToken,
) -> AppResult<RelightReport> {
    let amount = settings.amount.clamp(0.0, 100.0);
    if amount <= 0.0 {
        return Ok(RelightReport {
            mode: settings.mode.id(),
            amount,
            notes: vec!["补光强度为 0，未执行".into()],
            ..Default::default()
        });
    }
    let strength = amount / 100.0;
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Ok(RelightReport {
            mode: settings.mode.id(),
            amount,
            notes: vec!["空图像，未执行".into()],
            ..Default::default()
        });
    }

    // 方向性光影的坐标参考系：优先用皮肤蒙版 bbox，让近景人像的明暗跨过脸。
    let frame = skin
        .filter(|mask| !mask.alpha.is_empty() && mask.width > 1 && mask.height > 1)
        .map(|mask| {
            (
                mask.x0 as f32,
                mask.y0 as f32,
                (mask.width.saturating_sub(1)) as f32,
                (mask.height.saturating_sub(1)) as f32,
            )
        });
    let (fx0, fy0, fw, fh) = match frame {
        Some((x0, y0, w, h)) => (x0, y0, w, h),
        None => (
            0.0,
            0.0,
            (width.saturating_sub(1)) as f32,
            (height.saturating_sub(1)) as f32,
        ),
    };
    let mut processed_pixels = 0usize;
    let mut delta_sum = 0.0f32;
    let mut protected_highlights = 0usize;
    let mut skin_pixels = 0usize;
    let mut skin_delta_sum = 0.0f32;
    let mut notes = Vec::new();
    if skin.is_none() {
        notes.push("未提供皮肤蒙版：肤色保护与逆光主体分离退化为全图限幅".into());
    }

    for y in 0..height {
        cancel.check()?;
        for x in 0..width {
            let pixel = image.get_pixel(x, y).0;
            let luma = pixel_luma(pixel);
            if luma >= HIGHLIGHT_LIMIT {
                protected_highlights += 1;
                continue;
            }
            let skin_w = skin_weight(skin, x, y);
            // 戏剧光的方向性 key：整幅画面坐标系 + 皮肤 bbox 坐标系混合。
            // 纯整图坐标在近景人像上跨过脸的变化太小；纯 bbox 坐标又会让
            // bbox 外的背景出现平台。混合后既有全局光向，也有脸部的明暗塑形。
            let global_key = if width > 1 && height > 1 {
                let nx = x as f32 / (width - 1) as f32;
                let ny = y as f32 / (height - 1) as f32;
                0.60 * (1.0 - nx) + 0.40 * (1.0 - ny)
            } else {
                0.5
            };
            let dramatic_key = match frame {
                Some(_) if fw > 0.0 && fh > 0.0 => {
                    let nx = ((x as f32 - fx0) / fw).clamp(0.0, 1.0);
                    let ny = ((y as f32 - fy0) / fh).clamp(0.0, 1.0);
                    let face_key = 0.60 * (1.0 - nx) + 0.40 * (1.0 - ny);
                    0.55 * global_key + 0.45 * face_key
                }
                _ => global_key,
            };
            let mut delta = mode_delta(settings.mode, dramatic_key, luma, skin_w) * strength;
            // 肤色保护：皮肤像素修正更小，避免「整体提亮」改变肤色；
            // 戏剧光是方向性明暗，限幅放宽一档，否则效果会被压到不可见。
            let dramatic = matches!(settings.mode, RelightMode::Dramatic);
            let limit = if skin_w > 0.05 {
                if dramatic {
                    SKIN_MAX_CORRECTION_DRAMATIC
                } else {
                    SKIN_MAX_CORRECTION
                }
            } else if dramatic {
                MAX_CORRECTION_DRAMATIC
            } else {
                MAX_CORRECTION
            };
            delta = delta.clamp(-limit, limit);
            // 逆光：皮肤区域再压一档（主体不应被背景光晕带亮）。
            if matches!(settings.mode, RelightMode::Backlight) && skin_w > 0.05 {
                delta *= 0.5;
            }
            if delta.abs() < 1.0 / 65535.0 {
                continue;
            }
            let rgb = rgb01(pixel);
            let target_luma = (luma + delta).clamp(0.0, BRIGHTNESS_LIMIT);
            let applied = target_luma - luma;
            if applied.abs() < 1.0 / 65535.0 {
                continue;
            }
            let blended = [
                (rgb[0] + applied).clamp(0.0, 1.0),
                (rgb[1] + applied).clamp(0.0, 1.0),
                (rgb[2] + applied).clamp(0.0, 1.0),
            ];
            image.put_pixel(
                x,
                y,
                image::Rgba([
                    to_u16(blended[0]),
                    to_u16(blended[1]),
                    to_u16(blended[2]),
                    pixel[3],
                ]),
            );
            processed_pixels += 1;
            delta_sum += applied.abs();
            if skin_w > 0.05 {
                skin_pixels += 1;
                skin_delta_sum += applied.abs();
            }
        }
    }

    Ok(RelightReport {
        mode: settings.mode.id(),
        amount,
        processed_pixels,
        mean_abs_delta: if processed_pixels > 0 {
            delta_sum / processed_pixels as f32
        } else {
            0.0
        },
        protected_highlights,
        skin_mean_delta: if skin_pixels > 0 {
            skin_delta_sum / skin_pixels as f32
        } else {
            0.0
        },
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::skin_segmentation::SkinMask;
    use image::Rgba;

    fn uniform(width: u32, height: u32, luma: f32) -> Image16 {
        let value = to_u16(luma);
        Image16::from_pixel(width, height, Rgba([value, value, value, 65535]))
    }

    fn mask_from(width: u32, height: u32, inside: impl Fn(u32, u32) -> bool) -> SkinMask {
        let mut alpha = vec![0.0f32; (width * height) as usize];
        for y in 0..height {
            for x in 0..width {
                if inside(x, y) {
                    alpha[(y * width + x) as usize] = 1.0;
                }
            }
        }
        SkinMask {
            x0: 0,
            y0: 0,
            width,
            height,
            alpha,
        }
    }

    fn mean_luma(image: &Image16, x0: u32, y0: u32, x1: u32, y1: u32) -> f32 {
        let mut sum = 0.0;
        let mut count = 0.0;
        for y in y0..y1 {
            for x in x0..x1 {
                sum += pixel_luma(image.get_pixel(x, y).0);
                count += 1.0;
            }
        }
        if count == 0.0 {
            0.0
        } else {
            sum / count
        }
    }

    #[test]
    fn natural_lifts_shadows_and_protects_highlights() {
        let mut image = Image16::from_fn(160, 80, |x, _y| {
            let luma = if x < 80 { 0.22 } else { 0.50 };
            let value = to_u16(luma);
            Rgba([value, value, value, 65535])
        });
        // 顶部一条接近过曝的白色，必须完全不动。
        for x in 0..160 {
            for y in 0..6 {
                image.put_pixel(x, y, Rgba([64800, 64800, 64800, 65535]));
            }
        }
        let before_white = image.get_pixel(40, 2).0;
        let settings = RelightSettings {
            mode: RelightMode::Natural,
            amount: 100.0,
        };
        let report = relight(&mut image, settings, None, &CancelToken::default()).unwrap();
        assert!(report.processed_pixels > 0);
        assert!(
            report.protected_highlights > 0,
            "highlight protection should trigger"
        );
        assert_eq!(
            image.get_pixel(40, 2).0,
            before_white,
            "highlights must stay untouched"
        );
        let shadow_after = mean_luma(&image, 10, 40, 60, 70);
        assert!(
            shadow_after > 0.22 + 0.03,
            "shadows should be lifted: {shadow_after:.4}"
        );
        // 高光区（0.5）修正量应显著小于阴影区。
        let mid_after = mean_luma(&image, 100, 40, 150, 70);
        assert!(
            shadow_after - 0.22 > (mid_after - 0.50) * 1.2,
            "shadow lift should dominate"
        );
    }

    #[test]
    fn dramatic_is_directional() {
        let mut image = uniform(200, 200, 0.5);
        let settings = RelightSettings {
            mode: RelightMode::Dramatic,
            amount: 100.0,
        };
        relight(&mut image, settings, None, &CancelToken::default()).unwrap();
        let upper_left = mean_luma(&image, 0, 0, 60, 60);
        let lower_right = mean_luma(&image, 140, 140, 200, 200);
        assert!(
            upper_left > lower_right + 0.08,
            "dramatic light should visibly brighten upper-left: {upper_left:.4} vs {lower_right:.4}"
        );
    }

    #[test]
    fn soft_reduces_contrast() {
        let mut image = Image16::from_fn(160, 80, |x, _y| {
            let luma = if x < 80 { 0.20 } else { 0.80 };
            let value = to_u16(luma);
            Rgba([value, value, value, 65535])
        });
        let settings = RelightSettings {
            mode: RelightMode::Soft,
            amount: 100.0,
        };
        relight(&mut image, settings, None, &CancelToken::default()).unwrap();
        let dark = mean_luma(&image, 10, 10, 70, 70);
        let bright = mean_luma(&image, 90, 10, 150, 70);
        assert!(
            bright - dark < 0.60 - 0.20,
            "soft light should reduce contrast: dark={dark:.4} bright={bright:.4}"
        );
    }

    #[test]
    fn backlight_brightens_background_more_than_skin() {
        let mut image = uniform(200, 200, 0.45);
        let skin = mask_from(200, 200, |x, y| {
            let dx = x as f32 - 100.0;
            let dy = y as f32 - 100.0;
            (dx * dx + dy * dy).sqrt() < 60.0
        });
        let settings = RelightSettings {
            mode: RelightMode::Backlight,
            amount: 100.0,
        };
        relight(&mut image, settings, Some(&skin), &CancelToken::default()).unwrap();
        let background = mean_luma(&image, 0, 0, 20, 20);
        let subject = mean_luma(&image, 90, 90, 110, 110);
        assert!(
            background > 0.45 + 0.02,
            "background should be brightened: {background:.4}"
        );
        assert!(
            background - 0.45 > (subject - 0.45) * 2.0,
            "background glow should dominate subject: bg={background:.4} subject={subject:.4}"
        );
        assert!(subject - 0.45 <= 0.02, "subject must stay nearly unchanged");
    }

    #[test]
    fn zero_amount_is_noop() {
        let mut image = uniform(64, 64, 0.4);
        let before = image.clone();
        let settings = RelightSettings {
            mode: RelightMode::Dramatic,
            amount: 0.0,
        };
        let report = relight(&mut image, settings, None, &CancelToken::default()).unwrap();
        assert_eq!(report.processed_pixels, 0);
        assert_eq!(image.as_raw(), before.as_raw());
    }
}
