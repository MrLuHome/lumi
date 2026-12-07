//! 阶段 5：智能调色建议。
//!
//! 不是「AI 模型」，而是**基于直方图与色彩统计的确定性分析**：给出曝光、对比、
//! 高光/阴影、白/黑场、色温/色调、自然饱和度等建议值。前端把它填进统一
//! `EditParams`，仍由同一条渲染管线执行，用户可以继续手动微调或撤销。
//!
//! 原则：只给建议、不偷偷修改；每条建议都带人话原因；统计采样有上限，避免
//! 大图卡顿。

use serde::Serialize;

use crate::image_engine::buffer::Image16;

/// 建议的调色参数（字段与 `EditParams` 同名，前端可直接合并）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorSuggestion {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub vibrance: f32,
    pub saturation: f32,
    pub temperature: f32,
    pub tint: f32,
    /// 逐条人话原因，UI 直接展示。
    pub notes: Vec<String>,
    pub analyzed_pixels: u64,
}

fn clamp(value: f32, lo: f32, hi: f32) -> f32 {
    value.max(lo).min(hi)
}

fn luma_u16(pixel: &image::Rgba<u16>) -> f32 {
    let r = pixel[0] as f32 / 65535.0;
    let g = pixel[1] as f32 / 65535.0;
    let b = pixel[2] as f32 / 65535.0;
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn percentile(sorted: &[f32], fraction: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f32 * fraction.clamp(0.0, 1.0)).round() as usize;
    sorted[index.min(sorted.len() - 1)]
}

/// 分析图像并给出调色建议。
pub fn suggest(image: &Image16) -> ColorSuggestion {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return ColorSuggestion {
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            temperature: 0.0,
            tint: 0.0,
            notes: vec!["图像为空，未给出建议".into()],
            analyzed_pixels: 0,
        };
    }
    // 采样上限 ~20 万像素（均匀步进），保证 40MP 也能快速分析。
    let total = width as u64 * height as u64;
    let step = (total / 200_000).max(1) as u32;
    let mut lumas: Vec<f32> = Vec::new();
    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sum_sat = 0.0f64;
    let mut count = 0u64;
    let stride = step.max(1);
    let mut y = 0u32;
    while y < height {
        let mut x = 0u32;
        while x < width {
            let pixel = image.get_pixel(x, y);
            let luma = luma_u16(pixel);
            lumas.push(luma);
            let r = pixel[0] as f64 / 65535.0;
            let g = pixel[1] as f64 / 65535.0;
            let b = pixel[2] as f64 / 65535.0;
            sum_r += r;
            sum_g += g;
            sum_b += b;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            sum_sat += if max > 1e-6 { (max - min) / max } else { 0.0 };
            count += 1;
            x = x.saturating_add(stride);
        }
        y = y.saturating_add(stride);
    }
    let pixels = count.max(1) as f64;
    let mean_r = sum_r / pixels;
    let mean_g = sum_g / pixels;
    let mean_b = sum_b / pixels;
    let mean_sat = (sum_sat / pixels) as f32;
    lumas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p01 = percentile(&lumas, 0.01);
    let p50 = percentile(&lumas, 0.50);
    let p99 = percentile(&lumas, 0.99);

    let mut notes = Vec::new();
    let exposure = clamp((0.46 - p50) * 160.0, -55.0, 55.0);
    if exposure.abs() > 3.0 {
        notes.push(format!(
            "中间调亮度 {:.2}，建议曝光 {:+.0}{}",
            p50,
            exposure,
            if exposure > 0.0 {
                "（整体偏暗）"
            } else {
                "（整体偏亮）"
            }
        ));
    }
    let spread = p99 - p01;
    let contrast = clamp((0.82 - spread) * 120.0, -40.0, 40.0);
    if contrast.abs() > 3.0 {
        notes.push(format!(
            "动态范围 {:.2}，建议对比度 {:+.0}",
            spread, contrast
        ));
    }
    let highlights = clamp(-(p99 - 0.96).max(0.0) * 500.0, -45.0, 0.0);
    if highlights < -2.0 {
        notes.push(format!(
            "高光已到 {:.2}，建议压低高光 {:+.0}",
            p99, highlights
        ));
    }
    let shadows = clamp((0.03 - p01).max(0.0) * 800.0, 0.0, 45.0);
    if shadows > 2.0 {
        notes.push(format!("暗部到 {:.2}，建议提亮阴影 {:+.0}", p01, shadows));
    }
    let whites = clamp((0.94 - p99) * 250.0, -35.0, 35.0);
    let blacks = clamp((0.06 - p01) * 250.0, -35.0, 35.0);
    if whites.abs() > 3.0 || blacks.abs() > 3.0 {
        notes.push(format!("白场 {:+.0}、黑场 {:+.0}", whites, blacks));
    }
    let cast_rb = ((mean_r - mean_b) * 65535.0) as f32;
    let temperature = clamp(-cast_rb / 65535.0 * 240.0, -45.0, 45.0);
    if temperature.abs() > 3.0 {
        notes.push(format!(
            "红蓝均值差 {:.2}，建议色温 {:+.0}{}",
            cast_rb / 65535.0,
            temperature,
            if temperature > 0.0 {
                "（偏冷，加暖）"
            } else {
                "（偏暖，加冷）"
            }
        ));
    }
    let green_shift = ((mean_g - (mean_r + mean_b) * 0.5) * 65535.0) as f32;
    let tint = clamp(green_shift / 65535.0 * 240.0, -40.0, 40.0);
    if tint.abs() > 3.0 {
        notes.push(format!(
            "绿色偏移 {:.2}，建议色调 {:+.0}{}",
            green_shift / 65535.0,
            tint,
            if tint > 0.0 {
                "（偏绿，加品红）"
            } else {
                "（偏品红，加绿）"
            }
        ));
    }
    let vibrance = if mean_sat < 0.12 {
        clamp((0.12 - mean_sat) * 220.0, 0.0, 30.0)
    } else if mean_sat > 0.40 {
        clamp(-(mean_sat - 0.40) * 120.0, -25.0, 0.0)
    } else {
        0.0
    };
    if vibrance.abs() > 2.0 {
        notes.push(format!(
            "平均饱和度 {:.2}，建议自然饱和度 {:+.0}",
            mean_sat, vibrance
        ));
    }
    if notes.is_empty() {
        notes.push("统计上已经比较均衡，没有明显需要修正的项".into());
    }
    ColorSuggestion {
        exposure: exposure.round(),
        contrast: contrast.round(),
        highlights: highlights.round(),
        shadows: shadows.round(),
        whites: whites.round(),
        blacks: blacks.round(),
        vibrance: vibrance.round(),
        saturation: 0.0,
        temperature: temperature.round(),
        tint: tint.round(),
        notes,
        analyzed_pixels: count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    fn solid(value: u16) -> Image16 {
        ImageBuffer::from_fn(64, 64, |_, _| Rgba([value, value, value, 65535]))
    }

    #[test]
    fn dark_image_gets_positive_exposure() {
        let suggestion = suggest(&solid(8000));
        assert!(suggestion.exposure > 20.0, "{suggestion:?}");
        assert!(suggestion.analyzed_pixels > 0);
    }

    #[test]
    fn bright_image_gets_negative_exposure() {
        let suggestion = suggest(&solid(64000));
        assert!(suggestion.exposure < -10.0, "{suggestion:?}");
        assert!(suggestion.highlights < 0.0);
    }

    #[test]
    fn warm_cast_suggests_negative_temperature() {
        let image: Image16 =
            ImageBuffer::from_fn(64, 64, |_, _| Rgba([50000, 40000, 30000, 65535]));
        let suggestion = suggest(&image);
        assert!(suggestion.temperature < -5.0, "{suggestion:?}");
    }

    #[test]
    fn empty_image_is_handled() {
        let image: Image16 = ImageBuffer::new(0, 0);
        let suggestion = suggest(&image);
        assert_eq!(suggestion.analyzed_pixels, 0);
    }
}
