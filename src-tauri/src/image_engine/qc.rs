//! 阶段 E · 统一质量报告（QC）结构。
//!
//! 目标：把整条渲染管线里**已经算出来**的结构指标（纹理保留率、像素变化量、
//! 处理覆盖率……）汇总成一份稳定、带口径标注的结构，供 UI、诊断日志与回归测试
//! 消费，避免各调用方各自拼装、各自解释这些数字。
//!
//! # 口径约定（本模块最重要的一节）
//!
//! - **结构指标**（`QcMetricClass::Structural`）：由像素/蒙版直接计算，可复现，
//!   回答"改了多少"。例如 `skin_keep_ratio` 是皮肤区高频能量 after/before。
//! - **视觉质量代理指标**（`QcMetricClass::VisualProxy`）：结构量 + 经验阈值，
//!   只能作风险提示，**不是视觉质量结论**。`over_smooth_risk` 属于这一类，且当前
//!   标定不可靠（阶段 0 审计中在 18 次真实/合成渲染中恒为 0），本模块只原样透传。
//! - 视觉质量（"看起来是否自然/是否好看"）没有人工主观评分数据，本阶段**无法**
//!   可靠定义。因此 `visual_quality_available` 恒为 `false`，`known_limits` 中
//!   明确写出"已知局限：非视觉质量"。
//!
//! 本模块**不做任何新的像素计算、不引入新模型、不定义新的质量分数**：所有数值
//! 都来自 `ai_engine::retouch` 的 `FaceRetouchReport`（美肤阶段现有输出），
//! 这里只负责聚合与口径标注。过度磨皮风险指标的重建归阶段 B（见
//! `docs/AI_ENGINE_V2_PHASE_E_REPORT.md`）。

use serde::Serialize;

use crate::ai_engine::retouch::FaceRetouchReport;

/// 指标口径：结构指标 / 视觉质量代理指标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QcMetricClass {
    /// 结构指标：像素/掩码直接计算，可复现，描述"改了什么"。
    Structural,
    /// 视觉质量代理指标：结构量 + 经验阈值，只作风险提示，不是视觉质量结论。
    VisualProxy,
}

impl Default for QcMetricClass {
    fn default() -> Self {
        Self::Structural
    }
}

/// 整份质量报告的依据（口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QcBasis {
    /// 只报告结构指标与代理指标，不产出视觉质量结论。
    StructuralOnly,
}

impl Default for QcBasis {
    fn default() -> Self {
        Self::StructuralOnly
    }
}

/// 单个指标的口径说明（稳定 catalog，供报告/前端/测试引用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QcMetricInfo {
    /// 与 `FaceQc`/`QcSummary` 字段对应的稳定键名。
    pub key: &'static str,
    pub class: QcMetricClass,
    /// 单位/量纲（`0..1`、`px`、`无量纲`……）。
    pub unit: &'static str,
    /// 一句话口径说明。
    pub description: &'static str,
}

/// 单张人脸的结构/代理指标：从 `FaceRetouchReport` 原样透传，不做二次计算。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FaceQc {
    pub face_id: u32,
    /// 皮肤蒙版有效像素数。
    pub skin_pixels: usize,
    /// 磨皮实际融合写回的像素数（0 = 没有像素被修改）。
    pub fused_pixels: u64,
    /// 处理权重在 ROI 上的均值（0..1）。
    pub process_coverage: f32,
    /// 皮肤区高频纹理保留率 after/before（无量纲，1 = 纹理完全保留）。
    pub skin_keep_ratio: f32,
    /// 皮肤区平均 |ΔRGB|（0..1）。
    pub skin_mean_delta: f32,
    /// retouch 现有实现给出的过度磨皮风险（0..1）。当前标定不可靠，见 `known_limits`。
    pub over_smooth_risk: f32,
    /// 保护区域（五官等）变化泄漏（0..1，应接近 0）。
    pub protected_leak: f32,
    /// retouch 产生的诊断备注（原样保留）。
    pub notes: Vec<String>,
}

impl FaceQc {
    fn from_report(report: &FaceRetouchReport) -> Self {
        Self {
            face_id: report.face_id,
            skin_pixels: report.skin_pixels,
            fused_pixels: report.fused_pixels,
            process_coverage: report.process_coverage,
            skin_keep_ratio: report.skin_keep_ratio,
            skin_mean_delta: report.skin_mean_delta,
            over_smooth_risk: report.over_smooth_risk,
            protected_leak: report.protected_leak,
            notes: report.notes.clone(),
        }
    }
}

/// 整帧聚合：只做加权平均 / 极值 / 求和，不引入新模型或新阈值。
///
/// 均值按 `skin_pixels` 加权（皮肤像素多的人脸权重更大）；`skin_pixels == 0`
/// 的人脸不参与均值计算，避免用"没有皮肤像素"的脸把整体均值拉偏。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QcSummary {
    /// 本帧参与统计的人脸数。
    pub faces: usize,
    /// 参与统计的皮肤像素总数。
    pub skin_pixels: usize,
    /// 磨皮实际融合写回的像素总数。
    pub fused_pixels: u64,
    /// 按皮肤像素加权的平均纹理保留率。
    pub mean_skin_keep_ratio: f32,
    /// 各脸纹理保留率的最小值（只看有皮肤像素的脸；无有效脸时为 0）。
    pub min_skin_keep_ratio: f32,
    /// 按皮肤像素加权的平均 |ΔRGB|。
    pub mean_skin_mean_delta: f32,
    /// 各脸代理风险的最大值（原样透传，不可靠，见 `known_limits`）。
    pub max_over_smooth_risk: f32,
    /// 各脸保护泄漏的最大值。
    pub max_protected_leak: f32,
    /// 按皮肤像素加权的平均处理覆盖率。
    pub mean_process_coverage: f32,
}

/// 统一质量报告。`PipelineReport::qc` 携带它。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QcReport {
    /// 报告口径：当前只可能是结构指标口径。
    pub basis: QcBasis,
    /// 视觉质量是否可用：当前恒为 `false`（无人工评分标定）。
    pub visual_quality_available: bool,
    /// 每张脸的结构/代理指标（原样透传）。
    pub faces: Vec<FaceQc>,
    /// 整帧聚合。
    pub summary: QcSummary,
    /// 指标口径表：哪些是结构指标、哪些只是视觉质量代理指标。
    pub metrics: Vec<QcMetricInfo>,
    /// 已知局限（含"非视觉质量"声明）。
    pub known_limits: Vec<String>,
}

impl QcReport {
    /// 从美肤阶段的人脸报告组装统一质量报告。
    ///
    /// 传入空切片时也会返回一份带 `known_limits` 的空报告：调用方应显示
    /// "未评估"，而不是伪造一个分数。
    pub fn assemble(faces: &[FaceRetouchReport]) -> Self {
        let face_qc: Vec<FaceQc> = faces.iter().map(FaceQc::from_report).collect();

        let mut summary = QcSummary {
            faces: face_qc.len(),
            ..QcSummary::default()
        };
        let mut weight_total = 0.0f32;
        let mut keep_sum = 0.0f32;
        let mut delta_sum = 0.0f32;
        let mut coverage_sum = 0.0f32;
        let mut min_keep: Option<f32> = None;
        for face in &face_qc {
            summary.skin_pixels = summary.skin_pixels.saturating_add(face.skin_pixels);
            summary.fused_pixels = summary.fused_pixels.saturating_add(face.fused_pixels);
            summary.max_over_smooth_risk = summary
                .max_over_smooth_risk
                .max(finite(face.over_smooth_risk));
            summary.max_protected_leak =
                summary.max_protected_leak.max(finite(face.protected_leak));
            if face.skin_pixels == 0 {
                continue;
            }
            let weight = face.skin_pixels as f32;
            weight_total += weight;
            keep_sum += finite(face.skin_keep_ratio) * weight;
            delta_sum += finite(face.skin_mean_delta) * weight;
            coverage_sum += finite(face.process_coverage) * weight;
            let keep = finite(face.skin_keep_ratio);
            min_keep = Some(min_keep.map_or(keep, |current| current.min(keep)));
        }
        if weight_total > 0.0 {
            summary.mean_skin_keep_ratio = keep_sum / weight_total;
            summary.mean_skin_mean_delta = delta_sum / weight_total;
            summary.mean_process_coverage = coverage_sum / weight_total;
        }
        summary.min_skin_keep_ratio = min_keep.unwrap_or(0.0);

        Self {
            basis: QcBasis::StructuralOnly,
            visual_quality_available: false,
            faces: face_qc,
            summary,
            metrics: metric_catalog(),
            known_limits: known_limitations()
                .iter()
                .map(|line| line.to_string())
                .collect(),
        }
    }

    /// 是否报告了任何结构指标（没有人脸或美肤未执行时为 `false`）。
    pub fn is_measured(&self) -> bool {
        !self.faces.is_empty()
    }
}

/// 指标口径表：阶段 E 统一约定，字段名与 `FaceQc` 一致。
pub fn metric_catalog() -> Vec<QcMetricInfo> {
    vec![
        QcMetricInfo {
            key: "skinPixels",
            class: QcMetricClass::Structural,
            unit: "px",
            description: "皮肤蒙版有效像素数；只说明处理范围，不说明处理效果。",
        },
        QcMetricInfo {
            key: "fusedPixels",
            class: QcMetricClass::Structural,
            unit: "px",
            description: "磨皮实际融合写回的像素数；0 表示参数未落到像素。",
        },
        QcMetricInfo {
            key: "processCoverage",
            class: QcMetricClass::Structural,
            unit: "0..1",
            description: "处理权重在 ROI 上的均值；接近 0 说明蒙版/纹理保护把处理压没了。",
        },
        QcMetricInfo {
            key: "skinKeepRatio",
            class: QcMetricClass::Structural,
            unit: "无量纲",
            description: "皮肤区高频能量 after/before；1 = 纹理完全保留，越小纹理掉得越多。",
        },
        QcMetricInfo {
            key: "skinMeanDelta",
            class: QcMetricClass::Structural,
            unit: "0..1",
            description: "皮肤区平均 |ΔRGB|；只量化“改了多少像素”，不是质量好坏的评分。",
        },
        QcMetricInfo {
            key: "overSmoothRisk",
            class: QcMetricClass::VisualProxy,
            unit: "0..1",
            description:
                "retouch 上报的过度磨皮风险（结构量 + 经验阈值）。当前实现标定不可靠，仅透传。",
        },
        QcMetricInfo {
            key: "protectedLeak",
            class: QcMetricClass::VisualProxy,
            unit: "0..1",
            description: "五官等保护区域的变化泄漏（结构量 + 经验阈值）；应接近 0。",
        },
    ]
}

/// 已知局限：任何消费 `QcReport` 的一方都必须能看到这些限制。
///
/// 第一条固定包含"非视觉质量"字样，避免把结构指标误当成视觉质量结论。
pub fn known_limitations() -> Vec<&'static str> {
    vec![
        "已知局限：非视觉质量——本报告只含由像素/蒙版直接计算的结构指标与经验阈值代理指标，不能回答“看起来是否自然/是否好看”。",
        "没有人工主观评分数据，本阶段无法定义并验证视觉质量分数；如需视觉质量结论，必须引入标注集与人工回归。",
        "over_smooth_risk 来自 ai_engine::retouch::report 的透传值（阶段 B 已重建为连续结构代理：blended 纹理保留 0.86→风险 0、0.42→风险 1），tenant 与视觉质量无关；阶段 0 审计时旧实现 18 次实测恒为 0，现已能在真实三档（0.14~0.43）与合成过度磨皮（0.91~1.00）之间区分。但它只回答“皮肤高频纹理是否被结构性抹除”，不回答“看起来是否自然”，且没有人工主观评分佐证——消费方不得把该字段当作画质评分或对外宣传依据。protected_leak 仍是透传经验值（真实渲染恒 0.5，待后续标定）。",
        "结构指标与分辨率、压缩、噪点相关，跨图像不可直接比较；只能在同图像的不同处理版本之间比较。",
        "本报告只覆盖美肤阶段的人脸指标；塑形/身材/背景/蒙版阶段的质量信息仍由 PipelineReport 对应字段单独承载，尚未统一进来。",
    ]
}

/// 把 NaN/Infinity 归一为 0，避免聚合结果被污染。
fn finite(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face_report(face_id: u32, keep: f32, risk: f32, skin_pixels: usize) -> FaceRetouchReport {
        FaceRetouchReport {
            face_id,
            skin_pixels,
            fused_pixels: skin_pixels as u64 / 2,
            process_coverage: 0.5,
            skin_keep_ratio: keep,
            skin_mean_delta: 0.02,
            over_smooth_risk: risk,
            protected_leak: 0.0,
            notes: vec!["test".into()],
            ..FaceRetouchReport::default()
        }
    }

    #[test]
    fn report_is_explicitly_not_visual_quality() {
        let report = QcReport::assemble(&[]);
        assert_eq!(report.basis, QcBasis::StructuralOnly);
        assert!(!report.visual_quality_available);
        assert!(!report.is_measured());
        assert!(report
            .known_limits
            .iter()
            .any(|line| line.contains("非视觉质量")));
    }

    #[test]
    fn catalog_marks_structural_and_proxy_metrics() {
        let catalog = metric_catalog();
        let class_of = |key: &str| {
            catalog
                .iter()
                .find(|info| info.key == key)
                .map(|info| info.class)
                .unwrap_or_else(|| panic!("catalog 缺少 {key}"))
        };
        assert_eq!(class_of("skinKeepRatio"), QcMetricClass::Structural);
        assert_eq!(class_of("skinMeanDelta"), QcMetricClass::Structural);
        assert_eq!(class_of("processCoverage"), QcMetricClass::Structural);
        assert_eq!(class_of("overSmoothRisk"), QcMetricClass::VisualProxy);
        assert!(catalog.iter().all(|info| !info.description.is_empty()));
    }

    #[test]
    fn summary_is_weighted_by_skin_pixels() {
        let report =
            QcReport::assemble(&[face_report(0, 1.0, 0.0, 300), face_report(1, 0.4, 0.0, 100)]);
        assert_eq!(report.summary.faces, 2);
        assert_eq!(report.summary.skin_pixels, 400);
        // (1.0*300 + 0.4*100) / 400 = 0.85
        assert!((report.summary.mean_skin_keep_ratio - 0.85).abs() < 1e-5);
        assert!((report.summary.min_skin_keep_ratio - 0.4).abs() < 1e-5);
    }

    #[test]
    fn faces_without_skin_pixels_do_not_poison_averages() {
        let report =
            QcReport::assemble(&[face_report(0, 0.9, 0.0, 200), face_report(1, 0.0, 0.0, 0)]);
        assert!((report.summary.mean_skin_keep_ratio - 0.9).abs() < 1e-5);
        assert!((report.summary.min_skin_keep_ratio - 0.9).abs() < 1e-5);
    }

    #[test]
    fn non_finite_values_are_sanitized_in_aggregates() {
        let report = QcReport::assemble(&[face_report(0, f32::NAN, f32::INFINITY, 100)]);
        assert_eq!(report.summary.mean_skin_keep_ratio, 0.0);
        assert_eq!(report.summary.max_over_smooth_risk, 0.0);
        assert_eq!(report.summary.max_protected_leak, 0.0);
    }
}
