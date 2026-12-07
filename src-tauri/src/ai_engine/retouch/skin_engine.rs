//! SkinRetouchEngine：S1 磨皮核心编排。
//!
//! 输入原图 + 蒙版 + 参数 → 输出精修图 + 过程蒙版 + 质量报告。
//! 内部：双边网格（多尺度）→ 频率分离低频均匀 → 纹理保护融合。
//! 瑕疵修复 / 肤色均匀仍走独立模块（blemish / tone），由 `apply_face_retouch` 调用。

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::retouch::adaptive;
use crate::ai_engine::retouch::bilateral_grid::{bilateral_grid_smooth, params_from_strength};
use crate::ai_engine::retouch::frequency::FrequencySplit;
use crate::ai_engine::retouch::fusion::{self, FusionRequest};
use crate::ai_engine::retouch::quality::{self, QualityReport};
use crate::ai_engine::retouch::quality_gate;
use crate::ai_engine::retouch::texture_protect;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::AppResult;
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::BeautyParams;

/// 引擎内部各阶段耗时（毫秒，仅诊断；不参与渲染决策）。
#[derive(Debug, Clone, Default)]
pub struct SkinStageMs {
    pub extract: u128,
    pub texture_protect: u128,
    pub split: u128,
    pub grid: u128,
    pub adaptive: u128,
    pub recovery: u128,
    pub quality: u128,
    pub fuse: u128,
    pub total: u128,
}

/// S1 引擎输出。
pub struct SkinRetouchOutput {
    /// 最终处理蒙版（skin × protect，与 ROI 同尺寸）。
    pub process_mask: Vec<f32>,
    pub quality: QualityReport,
    /// 中间：频率分解（验收用；可为空表示未跑）。
    pub frequency: Option<FrequencySplit>,
    pub fused_pixels: u64,
    pub seam_risk: bool,
    /// 双边网格阶段是否真正进入（strength>0 且处理权重非空）。
    pub grid_ran: bool,
    /// 阶段 3：过度平滑检测触发的局部纹理恢复像素数（0 = 未触发降级）。
    pub texture_recovered: usize,
    /// 阶段 3：恢复量均值（0..0.5）。
    pub mean_recovery: f32,
    /// 各阶段耗时（诊断用）。
    pub stage_ms: SkinStageMs,
}

/// 执行皮肤精修（不含 blemish/tone/eyes——由上层串联）。
///
/// 原地修改 `image` 中 mask ROI。
pub fn run_skin_retouch(
    image: &mut Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
    legacy_strength: f32,
    cancel: &CancelToken,
) -> AppResult<SkinRetouchOutput> {
    let strength = beauty.skin_smooth.max(legacy_strength).clamp(0.0, 100.0) / 100.0;
    if strength <= 0.0001 || mask.alpha.is_empty() {
        return Ok(SkinRetouchOutput {
            process_mask: mask.alpha.clone(),
            quality: QualityReport::default(),
            frequency: None,
            fused_pixels: 0,
            seam_risk: false,
            grid_ran: false,
            texture_recovered: 0,
            mean_recovery: 0.0,
            stage_ms: SkinStageMs::default(),
        });
    }

    let (mw, mh) = (mask.width, mask.height);
    let n = (mw * mh) as usize;
    cancel.check()?;
    let fn_started = std::time::Instant::now();
    let mut stage_ms = SkinStageMs::default();

    // 1) 提取 ROI 到 0..1 RGB；保留原始副本（自适应衰减 / 质量评估都以它为基准）
    let t = std::time::Instant::now();
    let mut rgb = fusion::extract_roi(image, (mask.x0, mask.y0), mw, mh);
    let orig_rgb = rgb.clone();
    stage_ms.extract = t.elapsed().as_millis();

    // 2) 纹理保护 + 处理权重
    let t = std::time::Instant::now();
    let protect = texture_protect::build_texture_protection(image, mask, geometry, cancel)?;
    let process_w = texture_protect::combine_with_skin(&mask.alpha, &protect);
    stage_ms.texture_protect = t.elapsed().as_millis();

    // 3) 频率分离（对当前 ROI）：从原图扩展真实像素 Halo 做引导滤波，
    //    低频均匀（even_low）也在 padded 低频上执行（真实 Halo，S1.2.2 §4.1），
    //    最后裁回 ROI。禁止对裁剪 ROI 直接滤波产生矩形接缝。
    // 半径上限必须随分辨率放宽：原 clamp(3,20) 使 ROI 宽 >1000px 后半径饱和，
    // 40MP 导出时相对强度只有 1600px 预览的 56%–64%（预览「刚好」、导出偏锐）。
    let radius = ((mw as f32 * 0.02).round() as u32).clamp(3, 96);
    let eps = 0.004 + 0.02 * (1.0 - beauty.texture.clamp(0.0, 100.0) / 100.0);
    let tone_even = (beauty.tone_even.clamp(0.0, 100.0) / 100.0) * 0.7;
    let t = std::time::Instant::now();
    let (low, high) = split_planes(
        image, mask, &rgb, radius, eps, tone_even, &process_w, cancel,
    )?;
    stage_ms.split = t.elapsed().as_millis();
    // 高频回注比例：按「目标纹理保留率」直接标定，而不是随手常数。
    // 目标（lap 能量口径，1600px 预览实测）：自然档 ≈0.70、精修 ≈0.62、
    // 高级 ≈0.55、阶段0 只磨皮 72 强度 ≈0.58，全部落在 0.55–0.75 目标区间；
    // 强度越高回注越少（保区分度），texture/detail 越高回注越多（护毛孔）。
    let texture01 = beauty.texture.clamp(0.0, 100.0) / 100.0;
    let detail01 = beauty.detail.clamp(0.0, 100.0) / 100.0;
    // 强度斜率 -0.42：让自然/精修/高级三档的外部高频保留拉开到 ≈0.70/0.65/0.62，
    // 同时保留 72 强度的阶段 0 场景仍在 0.63–0.65，整体落在 0.55–0.75 目标区间。
    let high_keep = (0.815 + 0.20 * (texture01 - 0.50) + 0.10 * (detail01 - 0.30)
        - 0.42 * (strength - 0.50))
        .clamp(0.10, 0.95);
    // 重组：以平滑低频 + 受控高频为“基础皮肤”
    for i in 0..n {
        for c in 0..3 {
            rgb[i * 3 + c] = (low[c][i] + high[c][i] * high_keep).clamp(0.0, 1.0);
        }
    }

    // 4) 多尺度双边网格（在基础皮肤上继续平滑，带 process mask）
    // 空间尺度按人脸 ROI 宽度等比缩放，保证 1800px 预览 / 3200px 1:1 / 全尺寸导出观感一致。
    let mut grid_params = params_from_strength(strength * 100.0, beauty.texture, beauty.detail);
    // 上界同样随分辨率放宽（原 4.0 在 ROI>1040px 后饱和，导致大图磨皮不足）。
    grid_params.sigma_s *= (mw as f32 / 260.0).clamp(0.75, 9.0);
    grid_params.strength = strength;
    // 网格只有在处理权重非空时才会真正平滑（全 0 蒙版会在内部提前返回）。
    let grid_ran = process_w.iter().any(|value| *value > 1e-4);
    let t = std::time::Instant::now();
    if grid_ran {
        bilateral_grid_smooth(&mut rgb, mw, mh, Some(&process_w), &grid_params, cancel)?;
    }
    stage_ms.grid = t.elapsed().as_millis();

    // 4.5) 阶段 2：区域/纹理自适应衰减。
    //      全脸同一强度会把干净皮肤也磨平。这里按「局部粗糙度相对中位数」+「区域」
    //      计算每像素因子，把处理差分线性混合回原图：
    //      out = orig + (processed - orig) * factor。
    //      粗糙皮肤 factor→1（全量磨皮），已光滑皮肤 factor→floor（基本不动），
    //      颈部/下颌线再降权；不改变滤波核，因此不引入新的伪影源。
    let luma_plane: Vec<f32> = (0..n)
        .map(|i| {
            0.299 * orig_rgb[i * 3] + 0.587 * orig_rgb[i * 3 + 1] + 0.114 * orig_rgb[i * 3 + 2]
        })
        .collect();
    let t = std::time::Instant::now();
    let adapt = adaptive::build_adaptive_attenuation(
        &luma_plane,
        &mask.alpha,
        mw,
        mh,
        geometry,
        mask.x0,
        mask.y0,
        strength,
        cancel,
    )?;
    for i in 0..n {
        let a = adapt[i];
        if a >= 0.999 {
            continue;
        }
        for c in 0..3 {
            let idx = i * 3 + c;
            let base = orig_rgb[idx];
            rgb[idx] = (base + (rgb[idx] - base) * a).clamp(0.0, 1.0);
        }
    }
    stage_ms.adaptive = t.elapsed().as_millis();

    // 4.6) 阶段 3：过度平滑检测 + 局部纹理恢复（局部降级）。
    //      自适应衰减解决「该不该磨」，这里兜底「磨过头了」：把被抹平（局部高频
    //      保留 <55%）且有纹理的像素，按连续恢复图还原一部分差分回原图。
    let t = std::time::Instant::now();
    let (recovery, recovery_stats) =
        quality_gate::build_texture_recovery(&orig_rgb, &rgb, &mask.alpha, mw, mh, cancel)?;
    if recovery_stats.recovered_pixels > 0 {
        quality_gate::apply_texture_recovery(&orig_rgb, &mut rgb, &recovery);
    }
    stage_ms.recovery = t.elapsed().as_millis();

    // 5) 质量：before = 原 ROI，after = 处理后 rgb；
    //    skin_w 传原始皮肤蒙版（非 process_w），否则 protect=0 的五官区
    //    会因 process_w=0 被排除在保护区之外，保护泄漏永远测不到。
    let before = &orig_rgb;
    let split_stub = FrequencySplit {
        low,
        high,
        width: mw,
        height: mh,
    };
    let t = std::time::Instant::now();
    let q = quality::evaluate_canonical(before, &rgb, &mask.alpha, &protect, mw, mh);
    stage_ms.quality = t.elapsed().as_millis();

    // 6) 融合回全图
    let t = std::time::Instant::now();
    let report = fusion::fuse(
        FusionRequest {
            image,
            origin: (mask.x0, mask.y0),
            processed_rgb: &rgb,
            weight: &process_w,
            roi_w: mw,
            roi_h: mh,
            strength: 1.0,
        },
        cancel,
    )?;

    stage_ms.fuse = t.elapsed().as_millis();
    stage_ms.total = fn_started.elapsed().as_millis();

    Ok(SkinRetouchOutput {
        process_mask: process_w,
        stage_ms,
        quality: q,
        frequency: Some(split_stub),
        fused_pixels: report.fused_pixels,
        seam_risk: report.seam_risk,
        grid_ran,
        texture_recovered: recovery_stats.recovered_pixels,
        mean_recovery: recovery_stats.mean_recovery,
    })
}

/// 对 0..1 RGB 平面做引导滤波频率分离（不依赖 Image16）。
///
/// **Halo 策略（S1.1 P1）**：不直接对裁剪 ROI 跑 `guided_filter`（ROI 边界窗口
/// 截断会在脸颊/额头/下巴边缘产生矩形接缝），而是：
/// 1. 从**原图**按 mask 包围盒外扩 `pad = min(2r+4, 40)` 像素读取真实像素
///    （图像四边界统一用边缘复制，禁止 0/黑色填充）；
/// 2. 在含 Halo 的平面上执行引导滤波；
/// 3. 裁回目标 ROI，`high = roi - low`。
///
/// `roi` 为与 mask ROI 同尺寸的当前像素（0..1 RGB，行优先）。
// 返回 (low, high) 各 3 通道平面；拆成别名收益不大，就地放行类型复杂度 lint。
#[allow(clippy::type_complexity)]
fn split_planes(
    image: &crate::image_engine::buffer::Image16,
    mask: &SkinMask,
    roi: &[f32],
    radius: u32,
    eps: f32,
    even_amount: f32,
    process_w: &[f32],
    cancel: &CancelToken,
) -> AppResult<([Vec<f32>; 3], [Vec<f32>; 3])> {
    use crate::ai_engine::retouch::filter::{guided_filter, RgbPlanes, MAX_HALO_PAD};
    use crate::ai_engine::retouch::frequency::even_low_frequency_padded;
    let (mw, mh) = (mask.width, mask.height);
    let n = (mw * mh) as usize;
    if mw < 2 || mh < 2 || roi.len() != n * 3 || process_w.len() != n {
        return Err(crate::error::AppError::Unsupported(
            "频率分离缓冲尺寸与 ROI 不一致".into(),
        ));
    }
    // 引导滤波嵌套两次盒滤，输出像素依赖半径 2r；若同时启用 even_low，其半径为
    // `(mw * 0.04).clamp(6, 160)`。按实际滤波支持范围取足量 Halo，并用 MAX_HALO_PAD 控制内存峰值。
    let even_radius = if even_amount > 0.0 {
        ((mw as f32 * 0.04).round() as u32).clamp(6, 160)
    } else {
        0
    };
    let pad = (radius * 2 + 4).max(even_radius).min(MAX_HALO_PAD);
    let padded = RgbPlanes::from_image_padded(image, mask, pad);
    let (fw, fh) = (padded.width, padded.height);
    let ox = (fw - mw) / 2;
    let oy = (fh - mh) / 2;

    // ① 在带真实像素 Halo 的平面上做引导滤波（保留 padded 低频）。
    //    三个通道互相独立 → 并行（每个 guided_filter 内部还有行级并行）。
    use rayon::prelude::*;
    cancel.check()?;
    let low_padded_vec: Vec<Vec<f32>> = (0..3)
        .into_par_iter()
        .map(|c| guided_filter(&padded.planes[c], fw, fh, radius, eps))
        .collect();
    let mut low_padded: [Vec<f32>; 3] = [
        low_padded_vec[0].clone(),
        low_padded_vec[1].clone(),
        low_padded_vec[2].clone(),
    ];

    // ② 低频均匀（even_low）同样在 padded 低频上执行：ROI 边缘窗口不截断。
    even_low_frequency_padded(
        &mut low_padded,
        fw,
        fh,
        ox,
        oy,
        mw,
        mh,
        process_w,
        even_amount,
        cancel,
    )?;

    // ③ 裁回 ROI，high = roi − low。
    let mut low: [Vec<f32>; 3] = [vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    let mut high: [Vec<f32>; 3] = [vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    for c in 0..3 {
        for y in 0..mh {
            for x in 0..mw {
                let l = low_padded[c][(y + oy) as usize * fw as usize + (x + ox) as usize];
                let i = (y * mw + x) as usize;
                low[c][i] = l;
                high[c][i] = roi[i * 3 + c] - l;
            }
        }
    }
    Ok((low, high))
}

/// 供验收导出中间结果：把 ROI 平面写成 Image16（灰度伪彩可选）。
pub fn planes_to_image(rgb: &[f32], width: u32, height: u32) -> Image16 {
    use image::Rgba;
    let mut img = Image16::new(width, height);
    let n = (width * height) as usize;
    for i in 0..n {
        let r = (rgb[i * 3].clamp(0.0, 1.0) * 65535.0).round() as u16;
        let g = (rgb[i * 3 + 1].clamp(0.0, 1.0) * 65535.0).round() as u16;
        let b = (rgb[i * 3 + 2].clamp(0.0, 1.0) * 65535.0).round() as u16;
        let x = i as u32 % width;
        let y = i as u32 / width;
        img.put_pixel(x, y, Rgba([r, g, b, 65535]));
    }
    img
}

/// 蒙版可视化（0..1 → 灰度）。
pub fn mask_to_image(alpha: &[f32], width: u32, height: u32) -> Image16 {
    use image::Rgba;
    let mut img = Image16::new(width, height);
    let n = (width * height) as usize;
    for i in 0..n.min(alpha.len()) {
        let v = (alpha[i].clamp(0.0, 1.0) * 65535.0).round() as u16;
        let x = i as u32 % width;
        let y = i as u32 / width;
        img.put_pixel(x, y, Rgba([v, v, v, 65535]));
    }
    img
}

/// 质量报告是否阻断（过度磨皮 / 保护泄漏严重）。
///
/// 阈值必须「可达」：此前 `>= 1.0` 只有 keep≤0.42 才触发；实测三档 keep 落在
/// 0.55–0.90、risk 最高 0.42–0.64，等于永不阻断。标定后取 0.75（对应 keep≈0.51）
/// 与 protected_leak 0.25，可把「真的磨平了」与「正常磨皮」区分开。
pub fn quality_blocks(report: &QualityReport) -> bool {
    report.over_smooth_risk >= 0.75 || report.protected_leak >= 0.25
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::face_frame::{FaceFrame, NormPoint};
    use crate::ai_engine::skin_segmentation::build_skin_mask;
    use crate::image_engine::params::ManualMask;
    use image::Rgba;

    fn face() -> FaceFrame {
        FaceFrame {
            id: 1,
            uuid: "s1".into(),
            score: 0.95,
            x: 0.25,
            y: 0.2,
            width: 0.5,
            height: 0.55,
            landmarks: vec![
                NormPoint { x: 0.35, y: 0.35 },
                NormPoint { x: 0.65, y: 0.35 },
                NormPoint { x: 0.5, y: 0.48 },
                NormPoint { x: 0.4, y: 0.62 },
                NormPoint { x: 0.6, y: 0.62 },
            ],
            dense: None,
            level3: None,
        }
    }

    fn synthetic() -> Image16 {
        let mut img: Image16 = Image16::from_pixel(96, 96, Rgba([42_000, 30_000, 26_000, 65535]));
        for y in 15..80 {
            for x in 15..80 {
                let noise = (((x * 13 + y * 7) % 11) as i32 - 5) * 1200;
                let p = img.get_pixel_mut(x, y);
                for c in 0..3 {
                    p.0[c] = ((p.0[c] as i32 + noise).clamp(0, 65535)) as u16;
                }
            }
        }
        // 高对比“睫毛”条
        for x in 30..66 {
            img.put_pixel(x, 32, Rgba([8000, 6000, 6000, 65535]));
        }
        img
    }

    #[test]
    fn engine_runs_and_reduces_noise_without_killing_structure() {
        let mut img = synthetic();
        let before = img.clone();
        let mask = build_skin_mask(&img, &face(), &ManualMask::default()).unwrap();
        let geometry = FaceGeometry::from_face(&face(), img.width(), img.height()).unwrap();
        let beauty = BeautyParams {
            skin_smooth: 55.0,
            texture: 45.0,
            detail: 40.0,
            tone_even: 20.0,
            ..BeautyParams::default()
        };
        let out = run_skin_retouch(
            &mut img,
            &mask,
            &geometry,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .expect("engine");
        assert!(out.fused_pixels > 50, "应融合到像素");
        assert!(out.frequency.is_some());
        // 皮肤区应有变化
        let mut changed = 0u32;
        for y in 25..70 {
            for x in 25..70 {
                if img.get_pixel(x, y) != before.get_pixel(x, y) {
                    changed += 1;
                }
            }
        }
        assert!(changed > 30, "皮肤区应变化 {changed}");
        // 睫毛高线条附近变化应受保护（保护权重）——至少不应整图抹掉
        let lash_before = before.get_pixel(40, 32);
        let lash_after = img.get_pixel(40, 32);
        let lash_delta = (lash_after.0[0] as i32 - lash_before.0[0] as i32).abs();
        assert!(lash_delta < 12_000, "强边缘不应被抹平 Δ={lash_delta}");
        // 纯噪声合成图在强度 55 下纹理保留率天然很低（它本来就是“噪声纹理”），
        // 质量门给出高 risk 是正确行为；这里只校验指标在有效域内。
        assert!((0.0..=1.0).contains(&out.quality.over_smooth_risk));
        assert!((0.0..=1.0).contains(&out.quality.protected_leak));
    }

    /// 质量门阈值必须「可达」：keep≈0.51（risk 0.75）应能报出阻断，
    /// 否则生产里永远不会触发（旧阈值 1.0 的问题）。
    #[test]
    fn quality_gate_threshold_is_reachable() {
        let mut q = QualityReport::default();
        q.over_smooth_risk = 0.30;
        assert!(!quality_blocks(&q), "正常磨皮不应阻断");
        q.over_smooth_risk = 0.76;
        assert!(quality_blocks(&q), "risk 0.76 应可阻断");
        let mut q = QualityReport::default();
        q.protected_leak = 0.30;
        assert!(quality_blocks(&q), "保护区泄漏 0.30 应可阻断");
    }

    #[test]
    fn zero_smooth_is_identity() {
        let mut img = synthetic();
        let before = img.clone();
        let mask = build_skin_mask(&img, &face(), &ManualMask::default()).unwrap();
        let geometry = FaceGeometry::from_face(&face(), img.width(), img.height()).unwrap();
        let beauty = BeautyParams::default();
        run_skin_retouch(
            &mut img,
            &mask,
            &geometry,
            &beauty,
            0.0,
            &CancelToken::default(),
        )
        .unwrap();
        assert_eq!(img.into_raw(), before.into_raw());
    }

    // —— S1.1 P1：频率分离真实 Halo ——

    fn ramp_image(w: u32, h: u32) -> Image16 {
        let mut img = Image16::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let r = (x as f32 / w as f32 * 60000.0) as u16;
                let g = (y as f32 / h as f32 * 50000.0) as u16;
                let b = 20_000u16;
                img.put_pixel(x, y, Rgba([r, g, b, 65535]));
            }
        }
        img
    }

    fn manual_mask(x0: i32, y0: i32, w: u32, h: u32) -> SkinMask {
        SkinMask {
            x0,
            y0,
            width: w,
            height: h,
            alpha: vec![1.0f32; (w * h) as usize],
        }
    }

    fn roi_of(img: &Image16, mask: &SkinMask) -> Vec<f32> {
        let mut out = vec![0f32; (mask.width * mask.height * 3) as usize];
        for y in 0..mask.height {
            for x in 0..mask.width {
                let gx = (mask.x0 + x as i32) as u32;
                let gy = (mask.y0 + y as i32) as u32;
                let p = img.get_pixel(gx, gy).0;
                let i = ((y * mask.width + x) as usize) * 3;
                out[i] = p[0] as f32 / 65535.0;
                out[i + 1] = p[1] as f32 / 65535.0;
                out[i + 2] = p[2] as f32 / 65535.0;
            }
        }
        out
    }

    #[test]
    fn split_planes_halo_matches_full_frame_guided_filter() {
        // 内部 ROI：带 Halo 的 split 应与「全图引导滤波后裁剪」一致（消除矩形接缝的定义）。
        use crate::ai_engine::retouch::filter::guided_filter;
        let img = ramp_image(100, 100);
        let mask = manual_mask(30, 30, 40, 40);
        let roi = roi_of(&img, &mask);
        let radius = 6u32;
        let eps = 0.004f32;
        let ones = vec![1.0f32; (mask.width * mask.height) as usize];
        let (low, high) = split_planes(
            &img,
            &mask,
            &roi,
            radius,
            eps,
            0.0,
            &ones,
            &CancelToken::default(),
        )
        .unwrap();

        // 参考：全图平面引导滤波 → 裁 ROI。
        for c in 0..3 {
            let mut plane = vec![0f32; 100 * 100];
            for y in 0..100u32 {
                for x in 0..100u32 {
                    plane[(y * 100 + x) as usize] = img.get_pixel(x, y).0[c] as f32 / 65535.0;
                }
            }
            let full_low = guided_filter(&plane, 100, 100, radius, eps);
            let mut max_err = 0.0f32;
            for y in 0..40u32 {
                for x in 0..40u32 {
                    let got = low[c][(y * 40 + x) as usize];
                    let want = full_low[((y + 30) * 100 + (x + 30)) as usize];
                    max_err = max_err.max((got - want).abs());
                }
            }
            assert!(
                max_err < 1e-4,
                "Halo split 应与全图引导滤波一致 c={c} max_err={max_err}"
            );
        }
        // high = roi - low 校验
        for i in 0..40 * 40 {
            for c in 0..3 {
                let expect = roi[i * 3 + c] - low[c][i];
                assert!((high[c][i] - expect).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn split_planes_no_rectangular_seam_on_ramp() {
        // 纯渐变图：ROI 内 low 应保持线性，边界列不得被拉平（矩形接缝）。
        let img = ramp_image(96, 96);
        let mask = manual_mask(24, 24, 48, 48);
        let roi = roi_of(&img, &mask);
        let ones = vec![1.0f32; (mask.width * mask.height) as usize];
        let (low, _high) = split_planes(
            &img,
            &mask,
            &roi,
            6,
            0.004,
            0.0,
            &ones,
            &CancelToken::default(),
        )
        .unwrap();
        // R 通道沿 x 线性：low 应贴合理想斜坡。
        let k = 60000.0f32 / 65535.0;
        let r0 = 24.0f32 / 96.0;
        let r1 = 71.0f32 / 96.0;
        for y in 0..48u32 {
            for x in 0..48u32 {
                let t = x as f32 / 47.0;
                let want = (r0 + (r1 - r0) * t) * k;
                let got = low[0][(y * 48 + x) as usize];
                assert!(
                    (got - want).abs() < 0.02,
                    "ROI 边界不得出现矩形接缝 ({x},{y}) got={got:.4} want={want:.4}"
                );
            }
        }
        // 列间梯度连续：首/末列跳变不得显著大于内部中位差。
        let col_mean =
            |x: usize| -> f32 { (0..48).map(|y| low[0][y * 48 + x]).sum::<f32>() / 48.0 };
        let mut jumps = Vec::new();
        for x in 1..48 {
            jumps.push((col_mean(x) - col_mean(x - 1)).abs());
        }
        let mut sorted = jumps.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = sorted[sorted.len() / 2];
        let limit = (median * 4.0).max(0.005);
        assert!(
            jumps[0] <= limit && jumps[jumps.len() - 1] <= limit,
            "列梯度在 ROI 边界不得突变 first={:?} last={:?} median={median} limit={limit}",
            jumps[0],
            jumps[jumps.len() - 1]
        );
    }

    #[test]
    fn split_planes_corner_roi_edge_policy_consistent() {
        // ROI 触及图像左上角：边缘复制策略，不得产生 NaN/黑洞，且保持渐变趋势。
        let img = ramp_image(64, 64);
        let mask = manual_mask(0, 0, 32, 32);
        let roi = roi_of(&img, &mask);
        let ones = vec![1.0f32; (mask.width * mask.height) as usize];
        let (low, high) = split_planes(
            &img,
            &mask,
            &roi,
            5,
            0.004,
            0.0,
            &ones,
            &CancelToken::default(),
        )
        .unwrap();
        for c in 0..3 {
            for v in low[c].iter().chain(high[c].iter()) {
                assert!(v.is_finite(), "角 ROI 输出必须有限");
            }
        }
        // R 沿 x 上升、G 沿 y 上升（斜坡不被拉平）
        let r_span = low[0][31] - low[0][0];
        let g_span = low[1][31 * 32] - low[1][0];
        assert!(r_span > 0.05, "R 斜坡应保留 span={r_span}");
        assert!(g_span > 0.05, "G 斜坡应保留 span={g_span}");
        // B 为常量：不得被填充为黑色
        let b_mean = low[2].iter().sum::<f32>() / low[2].len() as f32;
        let want_b = 20_000.0f32 / 65535.0;
        assert!(
            (b_mean - want_b).abs() < 0.02,
            "常量通道不得被黑填充 b_mean={b_mean} want={want_b}"
        );
    }

    #[test]
    fn split_planes_large_radius_halo_matches_full_frame() {
        // 回归 A1：当 radius=36（对应 ROI 宽 ~1800px）时，2r+4=76 > 旧上限 40/64，
        // 必须仍与全图引导滤波一致（不得因截断而出现矩形接缝）。
        use crate::ai_engine::retouch::filter::guided_filter;
        let img = ramp_image(240, 240);
        let mask = manual_mask(90, 90, 60, 60);
        let roi = roi_of(&img, &mask);
        let radius = 36u32;
        let eps = 0.004f32;
        let ones = vec![1.0f32; (mask.width * mask.height) as usize];
        let (low, _high) = split_planes(
            &img,
            &mask,
            &roi,
            radius,
            eps,
            0.0,
            &ones,
            &CancelToken::default(),
        )
        .unwrap();

        for c in 0..3 {
            let mut plane = vec![0f32; 240 * 240];
            for y in 0..240u32 {
                for x in 0..240u32 {
                    plane[(y * 240 + x) as usize] = img.get_pixel(x, y).0[c] as f32 / 65535.0;
                }
            }
            let full_low = guided_filter(&plane, 240, 240, radius, eps);
            let mut max_err = 0.0f32;
            for y in 0..60u32 {
                for x in 0..60u32 {
                    let got = low[c][(y * 60 + x) as usize];
                    let want = full_low[((y + 90) * 240 + (x + 90)) as usize];
                    max_err = max_err.max((got - want).abs());
                }
            }
            assert!(
                max_err < 1e-4,
                "大半径 radius={radius} 通道 {c} Halo 与全图不一致 max_err={max_err}"
            );
        }
    }
}
