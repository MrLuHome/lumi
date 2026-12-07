//! 美肤质量控制指标的统一定义（阶段 B 重建）。
//!
//! # 为什么重建 `over_smooth_risk`
//!
//! 旧实现写在 `quality.rs::QualityReport::summarize`（阶段 B 改动前位于
//! quality.rs:82-94）：`texture_keep_ratio < 0.25 → 1.0`、`< 0.45 → 0.5`、
//! 其余 `0.0`。但 SkinRetouchEngine 的内部 keep（软 alpha 加权、ROI 内梯度能量比、
//! 处理前 vs 处理后的基础皮肤）实测区间是：
//!
//! - 阶段 0 旧参数（只磨皮 72/55/28，1600px 预览）：0.57–0.60；
//! - 本次重建后（只磨皮 72/55/28）：0.70–0.71；
//!
//! 也就是**永远 ≥ 0.45**，`else` 分支恒定命中，18 次真实/合成渲染全部得到 0.000
//! （阶段 0 审计）。阈值本身没有梯度、也没有覆盖真实渲染区间，所以是「假指标」。
//!
//! # 新定义：结构代理，不是视觉质量
//!
//! ```text
//! keep_blend = 0.75 · texture_keep_ratio + 0.25 · texture_keep_ratio2
//! risk       = clamp((0.86 - keep_blend) / (0.86 - 0.42), 0, 1)
//! ```
//!
//! - `texture_keep_ratio`：尺度 1 的皮肤高频保留率；
//! - `texture_keep_ratio2`：同一算子在 2× 盒式降采样后的保留率（多尺度，抑制
//!   皮肤毛孔/噪点这类单像素噪声对指标的抖动）；
//! - `keep_blend ≥ 0.86` → 0（纹理基本保留）；`≤ 0.42` → 1（纹理被抹平）。
//!
//! 标定依据（1600px 预览、真实素材，可重跑）：
//!
//! | 输入 | keep_blend（约） | risk |
//! |---|---|---|
//! | 未处理原图 | 1.00 | 0.00 |
//! | 磨皮强度 20（仅磨皮） | 0.87 | 0.00 |
//! | 磨皮强度 72（仅磨皮） | 0.75 | 0.25 |
//! | 磨皮强度 100（仅磨皮） | 0.73 | 0.29 |
//! | 合成 8px 盒式模糊（=纹理被抹平） | 0.41 | 1.00 |
//!
//! **这是一个“纹理损失”结构指标，不是视觉质量结论。** 目前没有人工主观评分数据，
//! 无法证明 keep 比例与人眼“塑料感/磨皮过度”的映射关系；它只能对“纹理被结构性
//! 抹除”这一失败模式做风险提示，不能替代主观画质评估，也不得用于对外宣传画质等级。
//! 详见 docs/AI_ENGINE_V2_PHASE_B_SKIN_QC.md。
//!
//! 因子权重 `0.75/0.25` 与阈值 `0.86/0.42` 都是可标定常数：后续阶段 E 若引入人工
//! 评分或新的感知指标，应以本模块的 `over_smooth_risk` 为唯一入口替换，而不是在
//! 调用方另写阈值。

use crate::ai_engine::retouch::quality::RegionQuality;

/// 判定“纹理基本保留、无风险”的 blended keep 下限。
pub const OVER_SMOOTH_KEEP_HEALTHY: f32 = 0.86;
/// 判定“纹理被结构性抹平”的 blended keep 上限。
pub const OVER_SMOOTH_KEEP_RISKY: f32 = 0.42;
/// 尺度 1 在 blended keep 中的权重（尺度 2 为 1 - 本值）。
pub const OVER_SMOOTH_SCALE1_WEIGHT: f32 = 0.75;

/// 该指标是否为视觉质量结论。**恒为 false**：它是结构代理。
///
/// 调用方（前端/QC 汇总）必须按“风险提示”展示，不得当作画质评分。
pub const OVER_SMOOTH_IS_VISUAL_QUALITY: bool = false;

/// 多尺度纹理保留率的加权值（0..2，正常渲染约 0.4–1.0）。
pub fn blended_texture_keep(skin: &RegionQuality) -> f32 {
    let keep1 = skin.texture_keep_ratio;
    let keep2 = skin.texture_keep_ratio2;
    if !keep1.is_finite() || !keep2.is_finite() {
        return 1.0;
    }
    OVER_SMOOTH_SCALE1_WEIGHT * keep1 + (1.0 - OVER_SMOOTH_SCALE1_WEIGHT) * keep2
}

/// 过度磨皮风险 0..1（结构代理，非视觉质量）。
///
/// - 无有效皮肤像素 → 0（未评估，由 `summarize` 单独写 note）；
/// - `blended keep ≥ 0.86` → 0；`≤ 0.42` → 1；中间线性。
///
/// 该值随磨皮强度单调不降（引擎内部 keep 随强度单调下降），但不代表观感好坏：
/// 它只回答“皮肤高频纹理是否被结构性抹除”，不回答“看起来是否自然”。
pub fn over_smooth_risk(skin: &RegionQuality) -> f32 {
    if skin.pixels == 0 {
        return 0.0;
    }
    let keep = blended_texture_keep(skin);
    if !keep.is_finite() {
        return 0.0;
    }
    ((OVER_SMOOTH_KEEP_HEALTHY - keep) / (OVER_SMOOTH_KEEP_HEALTHY - OVER_SMOOTH_KEEP_RISKY))
        .clamp(0.0, 1.0)
}

/// 把风险值翻译成报告 note（用于 `QualityReport::notes`）。
pub fn over_smooth_risk_note(risk: f32) -> Option<&'static str> {
    if !risk.is_finite() {
        return None;
    }
    if risk >= 0.75 {
        Some("皮肤纹理保留率过低（结构代理指标，非视觉质量）：疑似过度磨皮")
    } else if risk >= 0.40 {
        Some("皮肤纹理保留率偏低（结构代理指标，非视觉质量）")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(keep1: f32, keep2: f32) -> RegionQuality {
        RegionQuality {
            pixels: 100,
            texture_keep_ratio: keep1,
            texture_keep_ratio2: keep2,
            ..Default::default()
        }
    }

    #[test]
    fn identity_is_zero_risk() {
        let q = region(1.0, 1.0);
        assert_eq!(over_smooth_risk(&q), 0.0);
        assert!((blended_texture_keep(&q) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn flattened_texture_is_full_risk() {
        // 合成过度磨皮：两尺度都接近 0。
        let q = region(0.05, 0.10);
        assert!(
            (over_smooth_risk(&q) - 1.0).abs() < 1e-6,
            "risk={}",
            over_smooth_risk(&q)
        );
        assert!(over_smooth_risk_note(over_smooth_risk(&q)).is_some());
    }

    #[test]
    fn risk_is_monotone_in_keep() {
        // keep 越小（磨得越狠）风险必须越大。
        let keeps = [0.95f32, 0.86, 0.75, 0.60, 0.50, 0.42, 0.30];
        let mut last = -1.0f32;
        for keep in keeps {
            let risk = over_smooth_risk(&region(keep, keep));
            assert!(risk >= last, "keep={keep} risk={risk} 应单调不降");
            last = risk;
        }
        // 端点与边界：阈值处取 0 与 1。
        assert_eq!(over_smooth_risk(&region(0.86, 0.86)), 0.0);
        assert_eq!(over_smooth_risk(&region(0.42, 0.42)), 1.0);
    }

    #[test]
    fn multi_scale_blend_is_weighted() {
        let q = region(0.60, 0.40);
        let expect = 0.75 * 0.60 + 0.25 * 0.40;
        assert!((blended_texture_keep(&q) - expect).abs() < 1e-6);
    }

    #[test]
    fn empty_or_non_finite_stays_finite() {
        let empty = region(0.1, 0.1);
        let mut empty = empty;
        empty.pixels = 0;
        assert_eq!(over_smooth_risk(&empty), 0.0);

        let mut nan = region(f32::NAN, 1.0);
        nan.pixels = 10;
        assert!(over_smooth_risk(&nan).is_finite());
        assert!(over_smooth_risk(&nan) == 0.0);
    }

    #[test]
    fn proxy_flag_is_honest() {
        // 防止未来有人把结构指标当视觉质量：本常量必须保持 false。
        const { assert!(!OVER_SMOOTH_IS_VISUAL_QUALITY) };
    }
}
