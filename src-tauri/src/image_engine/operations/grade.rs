use std::sync::Arc;

use crate::error::AppResult;
use crate::image_engine::buffer::{par_pixels_mut, Image16, CHANNEL_MAX};
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::{luma, smoothstep, CurveSetLuts, Lut3D};
use crate::image_engine::params::{EditParams, HslChannel, HslParams};

struct HslPlan {
    base_hue: f32,
    channel: HslChannel,
}

/// 单次遍历完成：白平衡 → 曝光 → 明暗色阶 → HSL → 饱和度 → 曲线 → LUT。
/// 预览与导出都走这一个函数，参数相同则像素结果完全一致。
pub struct GradePlan {
    params: EditParams,
    curves: CurveSetLuts,
    curves_neutral: bool,
    lut: Option<Arc<Lut3D>>,
    hsl: Vec<HslPlan>,
}

impl GradePlan {
    pub fn build(params: &EditParams) -> AppResult<Self> {
        let lut = match &params.lut {
            Some(settings) if settings.strength > 0.0 => {
                Some(Lut3D::load(std::path::Path::new(&settings.path))?)
            }
            _ => None,
        };
        let hsl = HslParams::CHANNELS
            .iter()
            .filter_map(|(name, base_hue)| {
                let channel = match *name {
                    "red" => params.hsl.red,
                    "orange" => params.hsl.orange,
                    "yellow" => params.hsl.yellow,
                    "green" => params.hsl.green,
                    "aqua" => params.hsl.aqua,
                    "blue" => params.hsl.blue,
                    "purple" => params.hsl.purple,
                    "magenta" => params.hsl.magenta,
                    _ => return None,
                };
                if channel.hue == 0.0 && channel.saturation == 0.0 && channel.luminance == 0.0 {
                    return None;
                }
                Some(HslPlan {
                    base_hue: *base_hue,
                    channel,
                })
            })
            .collect();

        Ok(Self {
            params: params.clone(),
            curves: CurveSetLuts::build(&params.curves),
            curves_neutral: params.curves.is_neutral(),
            lut,
            hsl,
        })
    }

    pub fn apply(&self, image: &mut Image16, cancel: &CancelToken) -> AppResult<()> {
        self.apply_with_gpu(image, None, cancel)
    }

    /// GPU 单次串联：调色（Grade）+ 细节/氛围（Clarity / Sharpness / Grain / Vignette）。
    /// 成功返回 `Ok(true)`；若需分块或回退 CPU 则返回 `Ok(false)`。
    #[allow(clippy::too_many_arguments)]
    pub fn try_apply_grade_and_detail_gpu(
        &self,
        image: &mut Image16,
        gpu: Option<&crate::gpu::ComputeEngine>,
        clarity_radius: u32,
        clarity_amount: f32,
        sharpness_amount: f32,
        grain_strength: f32,
        vignette_strength: f32,
        skin_protect: Option<&[f32]>,
    ) -> bool {
        let Some(engine) = gpu else {
            return false;
        };
        if !engine.status().enabled {
            return false;
        }
        let Ok(device) = engine.gpu() else {
            return false;
        };
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 {
            return true;
        }
        let data_bytes = (w as u64) * (h as u64) * 16;
        if data_bytes > device.capabilities().max_storage_buffer_binding_size {
            return false;
        }

        let mut f32_img = crate::gpu::RgbaF32Image::from_image16(image);
        let orig_alpha: Vec<u16> = image.pixels().map(|p| p.0[3]).collect();
        if let Some(protect) = skin_protect.filter(|m| m.len() == f32_img.data.len()) {
            for (px, &p) in f32_img.data.iter_mut().zip(protect.iter()) {
                px[3] = p.clamp(0.0, 1.0);
            }
        } else {
            for px in &mut f32_img.data {
                px[3] = 0.0;
            }
        }

        let grade_params = self.pack_gpu_params(w, h);
        let detail_params = [
            w as f32,
            h as f32,
            clarity_radius as f32,
            clarity_amount,
            sharpness_amount,
            grain_strength,
            vignette_strength,
        ];

        let Ok(out) = device.apply_grade_and_detail(&f32_img, &grade_params, &detail_params) else {
            return false;
        };
        let mut out16 = out.to_image16();
        for (px, a) in out16.pixels_mut().zip(orig_alpha.iter()) {
            px.0[3] = *a;
        }
        *image = out16;
        true
    }

    /// 优先通过 wgpu GPU Compute Shader 执行调色（自动按显存绑定上限分块），不可用或失败时回退 CPU。
    pub fn apply_with_gpu(
        &self,
        image: &mut Image16,
        gpu: Option<&crate::gpu::ComputeEngine>,
        cancel: &CancelToken,
    ) -> AppResult<()> {
        if let Some(engine) = gpu {
            if engine.status().enabled {
                if let Ok(device) = engine.gpu() {
                    let (w, h) = image.dimensions();
                    if w == 0 || h == 0 {
                        return Ok(());
                    }
                    // 每次 GPU 调度上限 64MB（或设备绑定上限的 80%），防止 40MP~100MP 大图爆显存
                    let max_bytes = device
                        .capabilities()
                        .max_storage_buffer_binding_size
                        .saturating_mul(4)
                        / 5;
                    let budget_bytes = max_bytes.min(64 * 1024 * 1024);
                    let row_bytes = (w as u64) * 16;
                    let tile_rows = (budget_bytes / row_bytes.max(1)).clamp(1, h as u64) as u32;

                    if tile_rows >= h {
                        let f32_img = crate::gpu::RgbaF32Image::from_image16(image);
                        let packed = self.pack_gpu_params(w, h);
                        if let Ok(out) = device.apply_grade(&f32_img, &packed) {
                            *image = out.to_image16();
                            return Ok(());
                        }
                    } else {
                        let mut packed = self.pack_gpu_params(w, tile_rows);
                        let mut y0 = 0u32;
                        let raw = image.as_mut();
                        let stride = (w as usize) * 4;
                        let mut ok = true;
                        while y0 < h {
                            if cancel.is_cancelled() {
                                return Err(crate::error::AppError::Cancelled);
                            }
                            let rows = (h - y0).min(tile_rows);
                            packed[1] = rows as f32;
                            let start = y0 as usize * stride;
                            let end = start + rows as usize * stride;
                            let mut tile_data = Vec::with_capacity((w * rows) as usize);
                            for px in raw[start..end].chunks_exact(4) {
                                tile_data.push([
                                    px[0] as f32 / CHANNEL_MAX,
                                    px[1] as f32 / CHANNEL_MAX,
                                    px[2] as f32 / CHANNEL_MAX,
                                    px[3] as f32 / CHANNEL_MAX,
                                ]);
                            }
                            let tile_img = crate::gpu::RgbaF32Image {
                                width: w,
                                height: rows,
                                data: tile_data,
                            };
                            match device.apply_grade(&tile_img, &packed) {
                                Ok(out) => {
                                    for (dst, src) in
                                        raw[start..end].chunks_exact_mut(4).zip(out.data.iter())
                                    {
                                        dst[0] = (src[0].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
                                        dst[1] = (src[1].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
                                        dst[2] = (src[2].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
                                        dst[3] = (src[3].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
                                    }
                                }
                                Err(_) => {
                                    ok = false;
                                    break;
                                }
                            }
                            y0 += rows;
                        }
                        if ok {
                            return Ok(());
                        }
                    }
                }
            }
        }
        self.apply_cpu(image, cancel)
    }

    fn pack_gpu_params(&self, width: u32, height: u32) -> Vec<f32> {
        let params = &self.params;
        let exposure_gain = 2f32.powf(params.exposure / 100.0 * 2.0);
        let contrast_slope = 1.0 + params.contrast / 100.0 * 0.75;
        let shadow_shift = params.shadows / 100.0 * 0.34;
        let highlight_shift = params.highlights / 100.0 * 0.34;
        let white_shift = params.whites / 100.0 * 0.22;
        let black_shift = params.blacks / 100.0 * 0.22;
        let warm = params.temperature / 100.0 * 0.16;
        let tint = params.tint / 100.0 * 0.10;
        let saturation = params.saturation / 100.0;
        let vibrance = params.vibrance / 100.0;
        let lut_strength = self
            .lut
            .as_ref()
            .and_then(|_| params.lut.as_ref().map(|s| s.strength / 100.0))
            .unwrap_or(0.0);
        let lut_size = self.lut.as_ref().map(|l| l.size).unwrap_or(0);

        let mut out = vec![0.0f32; 1072 + lut_size * lut_size * lut_size * 3];
        out[0] = width as f32;
        out[1] = height as f32;
        out[2] = warm;
        out[3] = tint;
        out[4] = exposure_gain;
        out[5] = contrast_slope;
        out[6] = shadow_shift;
        out[7] = highlight_shift;
        out[8] = white_shift;
        out[9] = black_shift;
        out[10] = saturation;
        out[11] = vibrance;
        out[12] = if self.curves_neutral { 1.0 } else { 0.0 };
        out[13] = lut_size as f32;
        out[14] = lut_strength;
        out[15] = self.hsl.len().min(8) as f32;

        for (i, plan) in self.hsl.iter().take(8).enumerate() {
            let base = 16 + i * 4;
            out[base] = plan.base_hue;
            out[base + 1] = plan.channel.hue;
            out[base + 2] = plan.channel.saturation;
            out[base + 3] = plan.channel.luminance;
        }

        fn copy_curve_256(dst: &mut [f32], src: &[f32]) {
            let last = src.len().saturating_sub(1);
            for (i, slot) in dst.iter_mut().enumerate() {
                let idx = (i * last) / 255;
                *slot = src[idx];
            }
        }

        if !self.curves_neutral {
            copy_curve_256(&mut out[48..304], self.curves.master.values());
            copy_curve_256(&mut out[304..560], self.curves.red.values());
            copy_curve_256(&mut out[560..816], self.curves.green.values());
            copy_curve_256(&mut out[816..1072], self.curves.blue.values());
        }

        if let Some(lut) = &self.lut {
            for (idx, rgb) in lut.data.iter().enumerate() {
                let dst = 1072 + idx * 3;
                out[dst] = rgb[0];
                out[dst + 1] = rgb[1];
                out[dst + 2] = rgb[2];
            }
        }
        out
    }

    fn apply_cpu(&self, image: &mut Image16, cancel: &CancelToken) -> AppResult<()> {
        let params = &self.params;
        let exposure_gain = 2f32.powf(params.exposure / 100.0 * 2.0);
        let contrast_slope = 1.0 + params.contrast / 100.0 * 0.75;
        let shadow_shift = params.shadows / 100.0 * 0.34;
        let highlight_shift = params.highlights / 100.0 * 0.34;
        let white_shift = params.whites / 100.0 * 0.22;
        let black_shift = params.blacks / 100.0 * 0.22;
        let warm = params.temperature / 100.0 * 0.16;
        let tint = params.tint / 100.0 * 0.10;
        let saturation = params.saturation / 100.0;
        let vibrance = params.vibrance / 100.0;
        let lut_strength = self
            .lut
            .as_ref()
            .map(|_| {
                params
                    .lut
                    .as_ref()
                    .map(|s| s.strength / 100.0)
                    .unwrap_or(0.0)
            })
            .unwrap_or(0.0);

        par_pixels_mut(image, |_, _, pixel| {
            if cancel.is_cancelled() {
                return;
            }

            let mut rgb = [
                pixel[0] as f32 / CHANNEL_MAX,
                pixel[1] as f32 / CHANNEL_MAX,
                pixel[2] as f32 / CHANNEL_MAX,
            ];

            // 白平衡：色温推红/蓝，色调推品红/绿。
            if warm != 0.0 || tint != 0.0 {
                rgb[0] *= 1.0 + warm + tint * 0.35;
                rgb[1] *= 1.0 - tint;
                rgb[2] *= 1.0 - warm + tint * 0.35;
            }

            if exposure_gain != 1.0 {
                rgb[0] *= exposure_gain;
                rgb[1] *= exposure_gain;
                rgb[2] *= exposure_gain;
            }

            let light = luma(rgb[0], rgb[1], rgb[2]).clamp(0.0, 1.0);

            if shadow_shift != 0.0 {
                let mask = (1.0 - light).powi(2);
                for channel in rgb.iter_mut() {
                    *channel += shadow_shift * mask;
                }
            }
            if highlight_shift != 0.0 {
                let mask = light.powi(2);
                for channel in rgb.iter_mut() {
                    *channel += highlight_shift * mask;
                }
            }
            if white_shift != 0.0 {
                let mask = smoothstep(0.55, 1.0, light);
                for channel in rgb.iter_mut() {
                    *channel += white_shift * mask;
                }
            }
            if black_shift != 0.0 {
                let mask = 1.0 - smoothstep(0.0, 0.45, light);
                for channel in rgb.iter_mut() {
                    *channel += black_shift * mask;
                }
            }
            if contrast_slope != 1.0 {
                for channel in rgb.iter_mut() {
                    *channel = (*channel - 0.5) * contrast_slope + 0.5;
                }
            }

            if !self.hsl.is_empty() {
                rgb = apply_hsl(rgb, &self.hsl);
            }

            if saturation != 0.0 || vibrance != 0.0 {
                let current_light = luma(rgb[0], rgb[1], rgb[2]);
                let max_channel = rgb[0].max(rgb[1]).max(rgb[2]);
                let min_channel = rgb[0].min(rgb[1]).min(rgb[2]);
                let chroma = (max_channel - min_channel).clamp(0.0, 1.0);
                // 自然饱和度优先作用于低饱和区域，避免肤色被推成荧光色。
                let factor = (1.0 + saturation + vibrance * (1.0 - chroma)).max(0.0);
                for channel in rgb.iter_mut() {
                    *channel = current_light + (*channel - current_light) * factor;
                }
            }

            if !self.curves_neutral {
                rgb[0] = self.curves.red.apply(rgb[0].clamp(0.0, 1.0));
                rgb[1] = self.curves.green.apply(rgb[1].clamp(0.0, 1.0));
                rgb[2] = self.curves.blue.apply(rgb[2].clamp(0.0, 1.0));
                rgb[0] = self.curves.master.apply(rgb[0]);
                rgb[1] = self.curves.master.apply(rgb[1]);
                rgb[2] = self.curves.master.apply(rgb[2]);
            }

            if let Some(lut) = &self.lut {
                let graded = lut.sample(rgb[0], rgb[1], rgb[2]);
                for index in 0..3 {
                    rgb[index] = rgb[index] * (1.0 - lut_strength) + graded[index] * lut_strength;
                }
            }

            for index in 0..3 {
                pixel[index] = (rgb[index].clamp(0.0, 1.0) * CHANNEL_MAX).round() as u16;
            }
        });

        if cancel.is_cancelled() {
            return Err(crate::error::AppError::Cancelled);
        }
        Ok(())
    }
}

fn apply_hsl(rgb: [f32; 3], plans: &[HslPlan]) -> [f32; 3] {
    let (hue, saturation, lightness) =
        crate::image_engine::color::rgb_to_hsl(rgb[0], rgb[1], rgb[2]);
    if saturation < 0.005 {
        return rgb;
    }

    let mut total_weight = 0.0;
    let mut hue_shift = 0.0;
    let mut sat_shift = 0.0;
    let mut lum_shift = 0.0;
    for plan in plans {
        let distance = (hue - plan.base_hue).abs();
        let distance = distance.min(360.0 - distance);
        let weight = (1.0 - distance / 60.0).clamp(0.0, 1.0);
        if weight <= 0.0 {
            continue;
        }
        total_weight += weight;
        // -100..100 映射到 ±30°，避免单通道拖动产生断裂色带。
        hue_shift += weight * plan.channel.hue / 100.0 * 30.0;
        sat_shift += weight * plan.channel.saturation / 100.0;
        lum_shift += weight * plan.channel.luminance / 100.0;
    }
    if total_weight <= 0.0 {
        return rgb;
    }

    let normalized = total_weight.max(1.0);
    let new_hue = (hue + hue_shift / normalized).rem_euclid(360.0);
    let new_saturation = (saturation * (1.0 + sat_shift / normalized)).clamp(0.0, 1.0);
    let new_lightness = (lightness
        + lum_shift / normalized * 0.22 * (1.0 - (lightness - 0.5).abs()))
    .clamp(0.0, 1.0);
    let (r, g, b) = crate::image_engine::color::hsl_to_rgb(new_hue, new_saturation, new_lightness);
    [r, g, b]
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn flat(value: u16, size: u32) -> Image16 {
        Image16::from_pixel(size, size, Rgba([value, value, value, 65535]))
    }

    fn pixel(image: &Image16) -> [u16; 4] {
        image.get_pixel(image.width() / 2, image.height() / 2).0
    }

    #[test]
    fn neutral_params_are_pixel_identical() {
        let image = flat(30_000, 8);
        let plan = GradePlan::build(&EditParams::default()).unwrap();
        let mut output = image.clone();
        plan.apply(&mut output, &CancelToken::default()).unwrap();
        assert_eq!(output.into_raw(), image.into_raw());
    }

    #[test]
    fn gpu_grade_matches_cpu() {
        let engine = crate::gpu::ComputeEngine::new();
        engine.set_preference(crate::gpu::BackendPreference::Gpu);
        if !engine.status().enabled {
            return;
        }
        let mut cpu_img = Image16::new(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let r = ((x as f32 / 31.0) * 65535.0) as u16;
                let g = ((y as f32 / 31.0) * 65535.0) as u16;
                let b = (((x + y) as f32 / 62.0) * 65535.0) as u16;
                cpu_img.put_pixel(x, y, Rgba([r, g, b, 65535]));
            }
        }
        let mut gpu_img = cpu_img.clone();
        let mut params = EditParams {
            exposure: 25.0,
            contrast: 20.0,
            shadows: 15.0,
            highlights: -15.0,
            temperature: 12.0,
            saturation: 18.0,
            vibrance: 22.0,
            ..Default::default()
        };
        params.hsl.orange.saturation = 20.0;
        params.hsl.blue.luminance = -15.0;
        let plan = GradePlan::build(&params).unwrap();
        plan.apply_cpu(&mut cpu_img, &CancelToken::default()).unwrap();
        plan.apply_with_gpu(&mut gpu_img, Some(&engine), &CancelToken::default())
            .unwrap();

        let mut max_diff = 0i32;
        let mut worst = None;
        for y in 0..32 {
            for x in 0..32 {
                let a = cpu_img.get_pixel(x, y).0;
                let b = gpu_img.get_pixel(x, y).0;
                for c in 0..3 {
                    let d = (a[c] as i32 - b[c] as i32).abs();
                    if d > max_diff {
                        max_diff = d;
                        worst = Some((x, y, a, b));
                    }
                }
            }
        }
        assert!(
            max_diff <= 128,
            "GPU 与 CPU 调色最大差值过大: {max_diff} (16-bit), worst={worst:?}"
        );
    }

    #[test]
    fn exposure_and_whites_raise_tones() {
        let image = flat(25_000, 8);
        let params = EditParams {
            exposure: 40.0,
            whites: 60.0,
            ..Default::default()
        };
        let mut output = image.clone();
        GradePlan::build(&params)
            .unwrap()
            .apply(&mut output, &CancelToken::default())
            .unwrap();
        assert!(pixel(&output)[0] > 30_000);
    }

    #[test]
    fn blacks_lower_shadows() {
        let image = flat(20_000, 8);
        let params = EditParams {
            blacks: -70.0,
            ..Default::default()
        };
        let mut output = image.clone();
        GradePlan::build(&params)
            .unwrap()
            .apply(&mut output, &CancelToken::default())
            .unwrap();
        assert!(pixel(&output)[0] < 18_500);
    }

    #[test]
    fn hsl_red_channel_shifts_hue() {
        let image: Image16 = Image16::from_pixel(8, 8, Rgba([60_000, 8_000, 8_000, 65535]));
        let mut params = EditParams::default();
        params.hsl.red.hue = 100.0;
        let mut output = image.clone();
        GradePlan::build(&params)
            .unwrap()
            .apply(&mut output, &CancelToken::default())
            .unwrap();
        let result = pixel(&output);
        assert!(
            result[1] > 20_000,
            "正方向偏移应把红色推向橙/黄色（绿通道升高）"
        );
    }

    #[test]
    fn curve_brightens_midtones() {
        use crate::image_engine::params::CurvePoint;
        let image = flat(32_000, 8);
        let mut params = EditParams::default();
        params.curves.rgb = vec![
            CurvePoint::new(0.0, 0.0),
            CurvePoint::new(0.5, 0.75),
            CurvePoint::new(1.0, 1.0),
        ];
        let mut output = image.clone();
        GradePlan::build(&params)
            .unwrap()
            .apply(&mut output, &CancelToken::default())
            .unwrap();
        assert!(pixel(&output)[0] > 40_000);
    }

    #[test]
    fn cancellation_stops_the_pass() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        let image = flat(32_000, 256);
        let flag = Arc::new(AtomicBool::new(true));
        let mut output = image.clone();
        let result = GradePlan::build(&EditParams::default())
            .unwrap()
            .apply(&mut output, &CancelToken::new(flag));
        assert!(result.is_err());
    }
}
