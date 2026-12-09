//! AI 美肤操作集合。每个操作都要求皮肤蒙版或关键点几何，
//! 没有检测结果时不执行任何“全图美化”。

pub mod adaptive;
pub mod analyze;
pub mod bilateral_grid;
pub mod blemish;
pub mod blemish_onnx;
pub mod eyes;
pub mod filter;
pub mod frequency;
pub mod fusion;
pub mod heal;
pub mod lab;
pub mod lip_exclusion;
pub mod neutral_gray;
pub mod quality;
pub mod quality_gate;
pub mod relight;
pub mod report;
pub mod skin_engine;
pub mod skin_onnx;
pub mod smoothing;
pub mod teeth;
pub mod texture_protect;
pub mod tone;

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::retouch::blemish::BlemishReport;
use crate::ai_engine::retouch::neutral_gray::NeutralGrayReport;
use crate::ai_engine::retouch::teeth::TeethReport;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::error::AppResult;
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::{BeautyParams, RepairPoint};

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceRetouchReport {
    pub face_id: u32,
    pub skin_pixels: usize,
    pub blemish_detected: usize,
    pub blemish_repaired: usize,
    pub blemish_skipped: Option<String>,
    /// S1：磨皮核心是否执行。
    pub skin_engine_ran: bool,
    /// 双边网格阶段是否真正进入（strength>0 且处理权重非空）。
    pub bilateral_grid_ran: bool,
    /// 融合写回的像素数（0 = 没有任何像素被修改）。
    pub fused_pixels: u64,
    /// 处理权重在 ROI 上的均值（0..1）；≈0 说明蒙版/保护把处理压没了。
    pub process_coverage: f32,
    /// 皮肤像素 / 蒙版 ROI 面积（0..1）；偏低说明侧脸或遮挡严重。
    pub skin_coverage: f32,
    /// 低覆盖降级后的强度比例（1.0 = 未降级）。
    pub coverage_scale: f32,
    /// 皮肤区高频纹理保留率（quality.skin.texture_keep_ratio）。
    pub skin_keep_ratio: f32,
    /// 皮肤区平均 |ΔRGB|（quality.skin.mean_abs_delta，0..1）。
    pub skin_mean_delta: f32,
    pub over_smooth_risk: f32,
    pub protected_leak: f32,
    /// 阶段 3：过度平滑检测触发的局部纹理恢复像素数（0 = 未触发降级）。
    pub texture_recovered: usize,
    /// 阶段 3：局部纹理恢复量均值（0..0.5）。
    pub mean_recovery: f32,
    /// 阶段 3：中性灰磨皮是否执行（低频明暗匀化）。
    pub neutral_gray_executed: bool,
    /// 阶段 3：中性灰磨皮处理像素数。
    pub neutral_gray_pixels: usize,
    /// 阶段 3：是否可靠识别到牙齿。
    pub teeth_detected: bool,
    /// 阶段 3：被美白的牙齿像素数。
    pub teeth_pixels: usize,
    /// 阶段 3：牙齿未识别/未执行的原因。
    pub teeth_skipped: Option<String>,
    pub notes: Vec<String>,
    #[serde(default)]
    pub ai_reports: Vec<crate::ai_engine::execution::AiExecutionReport>,
}

/// 低覆盖降级阈值：皮肤像素 / 蒙版 ROI 面积低于此值时，按「侧脸/遮挡」保守处理。
pub const SKIN_COVERAGE_HEALTHY: f32 = 0.30;
/// 覆盖率接近 0 时的最低强度比例。
pub const SKIN_COVERAGE_MIN_SCALE: f32 = 0.55;

/// 覆盖率 → 强度比例：低于 [`SKIN_COVERAGE_HEALTHY`] 线性降级到
/// [`SKIN_COVERAGE_MIN_SCALE`]，健康覆盖率为 1.0（不降级）。
pub fn coverage_scale(coverage: f32) -> f32 {
    if !coverage.is_finite() {
        return SKIN_COVERAGE_MIN_SCALE;
    }
    if coverage >= SKIN_COVERAGE_HEALTHY {
        return 1.0;
    }
    let ratio = (coverage / SKIN_COVERAGE_HEALTHY).clamp(0.0, 1.0);
    (SKIN_COVERAGE_MIN_SCALE + (1.0 - SKIN_COVERAGE_MIN_SCALE) * ratio)
        .clamp(SKIN_COVERAGE_MIN_SCALE, 1.0)
}

/// 低覆盖时按比例降低各类美肤强度。
///
/// 只降「处理量」，不动 `texture`/`detail` 两个保护参数——它们越大代表越保守，
/// 在置信度低时降低它们反而会磨得更狠，属于方向错误。
pub fn degraded_beauty(beauty: &BeautyParams, scale: f32) -> BeautyParams {
    let mut out = beauty.clone();
    if scale >= 0.999 {
        return out;
    }
    out.skin_smooth *= scale;
    out.blemish *= scale;
    out.spots *= scale;
    out.blackheads *= scale;
    out.tone_even *= scale;
    out.whitening *= scale;
    out.redness *= scale;
    out.dullness *= scale;
    out.dark_circles *= scale;
    out.eye_lines *= scale;
    out.forehead_lines *= scale;
    out.nasolabial *= scale;
    out
}

/// 对单张人脸执行完整美肤链：瑕疵 → **SkinRetouchEngine** → 肤色 → 眼周。
///
/// S1：平滑阶段由 `skin_engine::run_skin_retouch`（双边网格+频率分离+纹理保护）替代
/// 旧的单纯 guided 平滑；blemish / tone / eyes 仍为独立模块。
pub fn apply_face_retouch(
    image: &mut Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
    legacy_strength: f32,
    repair_points: &[RepairPoint],
    neutral_gray_amount: f32,
    teeth_whiten_amount: f32,
    cancel: &CancelToken,
) -> AppResult<FaceRetouchReport> {
    apply_face_retouch_with_options(
        image,
        mask,
        geometry,
        beauty,
        legacy_strength,
        repair_points,
        neutral_gray_amount,
        teeth_whiten_amount,
        false,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn apply_face_retouch_with_options(
    image: &mut Image16,
    mask: &SkinMask,
    geometry: &FaceGeometry,
    beauty: &BeautyParams,
    legacy_strength: f32,
    repair_points: &[RepairPoint],
    neutral_gray_amount: f32,
    teeth_whiten_amount: f32,
    dense_lip_excluded: bool,
    cancel: &CancelToken,
) -> AppResult<FaceRetouchReport> {
    let mut report = FaceRetouchReport {
        face_id: geometry.id,
        skin_pixels: mask.active_pixels(),
        ..Default::default()
    };
    if beauty.is_neutral()
        && legacy_strength <= 0.0
        && neutral_gray_amount <= 0.0
        && teeth_whiten_amount <= 0.0
    {
        return Ok(report);
    }

    // 置信度降级：蒙版覆盖率偏低 = 侧脸 / 大面积遮挡，继续按全强度处理容易把
    // 脸颊外区域（头发、背景）一起磨掉。这里按覆盖率线性降低处理量，并在报告里
    // 如实记录，避免「参数拉满但效果异常」的静默失败。
    let roi_pixels = (mask.width as usize * mask.height as usize).max(1);
    let coverage = (report.skin_pixels as f32 / roi_pixels as f32).clamp(0.0, 1.0);
    let scale = coverage_scale(coverage);
    report.skin_coverage = coverage;
    report.coverage_scale = scale;
    let degraded = degraded_beauty(beauty, scale);
    let beauty = &degraded;
    let neutral_gray_amount = if scale < 0.999 {
        neutral_gray_amount * scale
    } else {
        neutral_gray_amount
    };

    let blemish: BlemishReport = blemish::repair_blemishes(
        image,
        mask,
        beauty.blemish,
        beauty.spots,
        beauty.blackheads,
        repair_points,
        cancel,
    )?;
    report.blemish_detected = blemish.detected;
    report.blemish_repaired = blemish.repaired;
    report.blemish_skipped = blemish.skipped_reason;
    if let Some(rep) = blemish.ai_report {
        report.ai_reports.push(rep);
    }

    // 阶段 B：唇部（嘴/唇带）不属于皮肤，必须在磨皮之前从蒙版剔除。
    // A3：当 SkinMask 已由 478 点 OuterLips 多边形精确排除嘴唇时，不再叠加 5 点粗矩形 LipBand；
    // 没有 478 点稠密数据时，保留旧 5 点 LipBand 作为兼容回退。
    let lip_filtered = if dense_lip_excluded {
        None
    } else {
        lip_exclusion::exclude_lips_from_mask(mask, geometry)
    };
    let mask = lip_filtered.as_ref().unwrap_or(mask);

    // LUMI 2.0：优先运行 AI 皮肤精修生成模型（中性灰/光影匀化，保留 100% 毛孔），
    // 再以适度高频保护平滑收敛残余粗糙感，避免双核过度磨皮。
    let effective_smooth = beauty.skin_smooth.max(legacy_strength).clamp(0.0, 100.0);
    let ai_ran = if effective_smooth > 0.0 {
        let (fused_opt, skin_exec) =
            crate::ai_engine::retouch::skin_onnx::execute_ai_skin_retouch(
                image,
                mask,
                effective_smooth,
                cancel,
            )?;
        report.ai_reports.push(skin_exec);
        fused_opt.unwrap_or(0) > 0
    } else {
        false
    };
    let mut adjusted_beauty = beauty.clone();
    let adjusted_legacy = if ai_ran {
        adjusted_beauty.skin_smooth = (beauty.skin_smooth * 0.45).clamp(0.0, 100.0);
        (legacy_strength * 0.45).clamp(0.0, 100.0)
    } else {
        legacy_strength
    };

    // S1 核心：双边网格 + 频率分离 + 纹理保护 + 融合
    let out = skin_engine::run_skin_retouch(
        image,
        mask,
        geometry,
        &adjusted_beauty,
        adjusted_legacy,
        cancel,
    )?;
    report.skin_engine_ran = true;
    report.bilateral_grid_ran = out.grid_ran;
    report.fused_pixels = out.fused_pixels;
    report.process_coverage = if out.process_mask.is_empty() {
        0.0
    } else {
        out.process_mask.iter().sum::<f32>() / out.process_mask.len() as f32
    };
    report.skin_keep_ratio = out.quality.skin.texture_keep_ratio;
    report.skin_mean_delta = out.quality.skin.mean_abs_delta;
    report.over_smooth_risk = out.quality.over_smooth_risk;
    report.protected_leak = out.quality.protected_leak;
    report.texture_recovered = out.texture_recovered;
    report.mean_recovery = out.mean_recovery;
    if skin_engine::quality_blocks(&out.quality) {
        report.notes.push(format!(
            "磨皮质量门触发：over_smooth_risk={:.2} protected_leak={:.2}（已做局部纹理恢复 {} px）",
            report.over_smooth_risk, report.protected_leak, report.texture_recovered
        ));
    }
    report.notes = out.quality.notes.clone();
    if scale < 0.999 {
        report.notes.push(format!(
            "皮肤区域占比较低（{}%，可能侧脸或遮挡）：美肤强度已自动降为 {}%",
            (coverage * 100.0).round() as u32,
            (scale * 100.0).round() as u32
        ));
    }
    if out.seam_risk {
        report.notes.push("蒙版边缘权重偏高，请检查过渡".into());
    }

    tone::even_skin_tone(image, mask, beauty, cancel)?;
    eyes::treat_eye_area(image, mask, geometry, beauty, cancel)?;

    // 阶段 3：中性灰磨皮（低频明暗匀化，纹理保留；与 V3 纹理平滑分工不同）。
    if neutral_gray_amount > 0.0 {
        let neutral: NeutralGrayReport =
            neutral_gray::neutral_gray_retouch(image, mask, neutral_gray_amount, cancel)?;
        report.neutral_gray_executed = neutral.executed;
        report.neutral_gray_pixels = neutral.processed_pixels;
        if !neutral.executed {
            if let Some(reason) = neutral.skipped_reason {
                report.notes.push(format!("中性灰磨皮：{reason}"));
            }
        }
    }

    // 阶段 3：牙齿美白（仅在可靠识别到牙齿时执行，未识别写原因，不整嘴美白）。
    if teeth_whiten_amount > 0.0 {
        let teeth_report: TeethReport =
            teeth::whiten_teeth(image, geometry, teeth_whiten_amount, cancel)?;
        report.teeth_detected = teeth_report.detected;
        report.teeth_pixels = teeth_report.whitened_pixels;
        report.teeth_skipped = teeth_report.skipped_reason.clone();
        if let Some(reason) = teeth_report.skipped_reason {
            report.notes.push(format!("牙齿美白：{reason}"));
        }
    }
    Ok(report)
}
