//! 区域 / 纹理自适应磨皮强度（V3 阶段 2）。
//!
//! 目标：磨皮量随「局部肤质 + 面部区域」变化，而不是全脸同一强度。
//!
//! 设计要点：
//! - **局部粗糙度**：ROI 亮度高频能量（`|luma - 3×3 均值|` 再做 6×6 均值）。
//!   用**绝对阈值**（归一化亮度 0..1 上的高频幅度）而不是「相对人脸中位数」：
//!   相对中位数无法区分「整张脸都粗糙」与「整张脸都干净」（两者比值都≈1），
//!   而磨皮必须对前者用力、对后者收手。阈值取 `texture_low`（已足够光滑）与
//!   `texture_high`（需要全量）之间做 smoothstep。
//!   已知局限：绝对阈值依赖分辨率/锐化程度（40MP 的毛孔能量高于 1600 预览），
//!   阶段 5 会做分辨率一致性验证并在必要时按 ROI 尺寸归一化。
//! - **区域权重**：颈部/下颌线降权（这些区域被磨平最容易「假」），
//!   颧骨/额头/鼻梁/下巴保持 1.0；其余区域靠蒙版羽化自然收敛。
//! - **输出语义**：0..1 的**衰减因子**。调用方把「处理后 − 原始」的差分乘上它
//!   （线性混合回原图），因此因子=0 表示该像素完全保留原图，=1 表示完全采纳处理结果。
//!
//! 该模块只产生权重、不改变任何滤波核，因此不引入新的伪影源，可独立单测。
//!
//! 为什么不用「局部对比度」当参考：真实磨皮要处理的是**毛孔/细纹**（1–3px 尺度），
//! 而不是大结构（眼线、血管、痘印）。高频能量正好对应该尺度；低频结构由蒙版与
//! 五官保护负责，不进入本模块。

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::retouch::filter::box_mean;
use crate::error::AppResult;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::color::smoothstep;

/// 自适应衰减参数（全部有物理意义，便于测试与文档化）。
#[derive(Debug, Clone, Copy)]
pub struct AdaptiveOptions {
    /// 粗糙度参考窗口半径（像素）：皮肤高频能量的局部平均尺度。
    pub rough_radius: u32,
    /// 高频细节提取半径（`|luma - box(luma, r)|`）。
    pub detail_radius: u32,
    /// 粗糙度（归一化亮度高频幅度）低于该值视为「已足够光滑」→ 只给 floor。
    pub texture_low: f32,
    /// 粗糙度高于该值视为「需要全量磨皮」→ 给 1.0。
    /// 经验标定：真实照片 1600px 上，干净皮肤 rough≈0.012–0.022，
    /// 明显毛孔/细纹 rough≈0.030–0.050。
    pub texture_high: f32,
    /// 完全光滑皮肤仍采纳的最小比例（0 = 完全不动，1 = 按全量）。
    /// 太大会把干净皮肤磨平；太小会让「一键磨皮」在好皮肤上毫无观感。
    pub floor: f32,
    /// 颈部/下颌线降权比例（0..1）。
    pub neck_reduction: f32,
}

impl Default for AdaptiveOptions {
    fn default() -> Self {
        Self {
            rough_radius: 6,
            detail_radius: 3,
            texture_low: 0.008,
            texture_high: 0.045,
            floor: 0.12,
            neck_reduction: 0.35,
        }
    }
}

impl AdaptiveOptions {
    /// 由强度推导：强度越高，整脸可采纳的基线越高（高档覆盖更广、更强）。
    ///
    /// 标定依据（1600px 真实照片 + `one_click_regression` 默认档回归）：核心磨皮
    /// 在 factor=1 时的纹理降幅约自然档 29%、精修 34%、高级 42%。基线 floor 若过低，
    /// 自适应会把「全脸都算光滑」的素材（本项目素材即是）衰减到几乎不可见——
    /// 端到端回归实测默认档 meanΔ 只有 0.0095（阈值 0.010）。因此把基线抬到
    /// 净肤仍保留可测但不明显变化的水平：自然 0.71 / 精修 0.77 / 高级 0.83。
    /// 干净皮肤仍受 high_keep 回注与质量门（局部恢复）保护，不会出现塑料感。
    pub fn from_strength(strength: f32) -> Self {
        let s = strength.clamp(0.0, 1.0);
        let mut o = Self::default();
        o.floor = (0.63 + 0.27 * s).clamp(0.63, 0.90);
        o
    }
}

/// 计算每像素衰减因子（长度 = width*height，值域 0..1）。
///
/// `luma` 为 ROI 亮度 0..1，`skin_w` 为皮肤蒙版 alpha（同尺寸）。
pub fn build_adaptive_attenuation(
    luma: &[f32],
    skin_w: &[f32],
    width: u32,
    height: u32,
    geometry: &FaceGeometry,
    x0: i32,
    y0: i32,
    strength: f32,
    cancel: &CancelToken,
) -> AppResult<Vec<f32>> {
    let opts = AdaptiveOptions::from_strength(strength);
    let n = (width * height) as usize;
    if luma.len() != n || skin_w.len() != n || n == 0 {
        return Err(crate::error::AppError::Unsupported(
            "自适应衰减输入尺寸不一致".into(),
        ));
    }

    // 1) 高频细节能量：|luma - 3×3 均值|
    let fine = box_mean(luma, width, height, opts.detail_radius);
    let mut hp = vec![0f32; n];
    for i in 0..n {
        hp[i] = (luma[i] - fine[i]).abs();
    }
    // 2) 局部粗糙度：6×6 均值（皮肤上毛孔/细纹的平均强度）
    let rough = box_mean(&hp, width, height, opts.rough_radius);

    // 3) 没有任何可评估皮肤时不做衰减（处理差分保持原样，由蒙版控制覆盖面）。
    //    返回全 1 而不是全 0，避免「采样失败 = 静默关闭磨皮」。
    //    阈值不能取太高：低置信蒙版（合成图/小图/模型回退）alpha 可能只有 0.3–0.5。
    if !(0..n).step_by(4).any(|i| skin_w[i] > 0.35) {
        return Ok(vec![1f32; n]);
    }

    // 4) 纹理因子 + 区域权重
    let mut out = vec![1f32; n];
    for y in 0..height {
        if y % 32 == 0 {
            cancel.check()?;
        }
        for x in 0..width {
            let i = (y * width + x) as usize;
            let texture = smoothstep(opts.texture_low, opts.texture_high, rough[i]);
            let mut factor = opts.floor + (1.0 - opts.floor) * texture;

            // 区域权重：颈部/下颌线降权（磨平下颌线最容易显假）。
            // v 轴单位为眼距（见 FaceGeometry::to_local），v≈1.55 以下巴，>2 进颈部。
            let (gx, gy) = (x0 + x as i32, y0 + y as i32);
            let (_, v) = geometry.to_local(gx as f32, gy as f32);
            let neck = smoothstep(1.45, 2.05, v);
            factor *= 1.0 - opts.neck_reduction * neck;

            out[i] = factor.clamp(0.0, 1.0);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::face_frame::{FaceFrame, NormPoint};

    fn face() -> FaceFrame {
        FaceFrame {
            id: 0,
            uuid: "t".into(),
            score: 0.9,
            x: 0.2,
            y: 0.2,
            width: 0.6,
            height: 0.6,
            landmarks: vec![
                NormPoint { x: 0.33, y: 0.35 },
                NormPoint { x: 0.67, y: 0.35 },
                NormPoint { x: 0.5, y: 0.5 },
                NormPoint { x: 0.42, y: 0.65 },
                NormPoint { x: 0.58, y: 0.65 },
            ],
            dense: None,
            level3: None,
        }
    }

    fn geometry(w: u32, h: u32, face: &FaceFrame) -> FaceGeometry {
        FaceGeometry::from_face(face, w, h).unwrap()
    }

    /// 左半光滑、右半细颗粒 → 右半自适应因子应显著更高。
    #[test]
    fn textured_side_gets_more_processing() {
        let (w, h) = (120u32, 120u32);
        let mut luma = vec![0.5f32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                if x >= w / 2 {
                    // 2px 周期的细纹理
                    let checker = ((x / 2 + y / 2) % 2) as f32;
                    luma[(y * w + x) as usize] = 0.5 + (checker - 0.5) * 0.10;
                }
            }
        }
        let skin = vec![1f32; (w * h) as usize];
        let geo = geometry(w, h, &face());
        let adapt = build_adaptive_attenuation(
            &luma,
            &skin,
            w,
            h,
            &geo,
            0,
            0,
            0.5,
            &CancelToken::default(),
        )
        .unwrap();
        let mean = |range: std::ops::Range<u32>, row: u32| -> f32 {
            let mut s = 0.0;
            let mut c = 0.0;
            for x in range {
                s += adapt[(row * w + x) as usize];
                c += 1.0;
            }
            s / c
        };
        let smooth = mean(10..40, 60);
        let textured = mean(80..110, 60);
        let opts = AdaptiveOptions::from_strength(0.5);
        assert!(
            textured > smooth + 0.20,
            "粗糙区因子应显著更高 smooth={smooth} textured={textured}"
        );
        assert!(
            (smooth - opts.floor).abs() < 0.06,
            "干净皮肤应≈floor smooth={smooth} floor={}",
            opts.floor
        );
        assert!(textured > 0.9, "粗糙皮肤应接近全量 textured={textured}");
    }

    /// 全平坦皮肤 → 因子等于 floor（强度相关），且不为 0/1 极端。
    #[test]
    fn flat_skin_uses_floor_only() {
        let (w, h) = (80u32, 80u32);
        let luma = vec![0.42f32; (w * h) as usize];
        let skin = vec![1f32; (w * h) as usize];
        let geo = geometry(w, h, &face());
        for &s in &[0.3f32, 0.7f32] {
            let adapt = build_adaptive_attenuation(
                &luma,
                &skin,
                w,
                h,
                &geo,
                0,
                0,
                s,
                &CancelToken::default(),
            )
            .unwrap();
            let opts = AdaptiveOptions::from_strength(s);
            // 避开颈部降权与边界：取中上部一行
            let row = (h / 2) as usize;
            let v = adapt[row * w as usize + (w / 2) as usize];
            assert!(
                (v - opts.floor).abs() < 0.06,
                "平坦皮肤应≈floor s={s} v={v} floor={}",
                opts.floor
            );
        }
    }

    /// 无皮肤蒙版 → 返回全 1（不衰减；实际是否落图由蒙版控制，不能静默关掉磨皮）。
    #[test]
    fn empty_mask_returns_no_attenuation() {
        let (w, h) = (40u32, 40u32);
        let luma = vec![0.5f32; (w * h) as usize];
        let skin = vec![0f32; (w * h) as usize];
        let geo = geometry(w, h, &face());
        let adapt = build_adaptive_attenuation(
            &luma,
            &skin,
            w,
            h,
            &geo,
            0,
            0,
            0.5,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(adapt.iter().all(|v| *v == 1.0));
    }
}
