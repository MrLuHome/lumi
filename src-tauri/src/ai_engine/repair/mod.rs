//! AI 修复服务层（阶段 2）。
//!
//! 去路人 / 祛纹身 / 去胡渣 / 消除穿帮 四项功能共用同一套「选区 → 修复」流程：
//! 前端画笔产生归一化笔触（`MaskStroke`/`RepairPoint`）→ 服务层光栅化成
//! `MaskBuffer` → Inpainting Engine 修复 → 返回真实质量报告。
//!
//! 自动检测（自动找到路人/纹身/胡渣/穿帮物体）需要对应的分割/检测模型，当前
//! 仓库没有通过许可与 tract 契约闸门的模型，因此能力表如实标注：
//! `autoDetect=false`，`manualSelection=true`，并说明自动能力缺失原因。
//! 不写「自动识别」的假 UI，也不把手工选区包装成 AI 检测。

use serde::{Deserialize, Serialize};

use crate::ai_engine::inpaint::{self, InpaintMethod, InpaintQuality, InpaintRequest};
use crate::ai_engine::mask::MaskBuffer;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::{
    MaskPoint, MaskStroke, RepairFeatureKind, RepairLayer, RepairMethodKind, RepairPoint,
};

/// 四项修复功能。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RepairFeature {
    Passerby,
    Tattoo,
    Beard,
    Object,
}

impl RepairFeature {
    pub fn id(&self) -> &'static str {
        match self {
            Self::Passerby => "passerby",
            Self::Tattoo => "tattoo",
            Self::Beard => "beard",
            Self::Object => "object",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Passerby => "去路人",
            Self::Tattoo => "祛纹身",
            Self::Beard => "去胡渣",
            Self::Object => "消除穿帮",
        }
    }

    pub fn auto_detect_requires(&self) -> &'static str {
        match self {
            Self::Passerby => "通用物体/人物分割模型",
            Self::Tattoo => "皮肤区域 + 纹身语义分割模型",
            Self::Beard => "面部胡渣语义分割模型",
            Self::Object => "通用物体分割模型",
        }
    }
}

/// 单个功能的真实能力声明。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairFeatureCapability {
    pub feature: RepairFeature,
    pub label: &'static str,
    /// 自动检测是否可用（当前一律 false，且不伪造）。
    pub auto_detect: bool,
    /// 手动选区 + 修复是否可用。
    pub manual_selection: bool,
    /// 修复方法（真实实现的）。
    pub methods: Vec<&'static str>,
    /// 自动检测不可用时的原因。
    pub auto_reason: Option<&'static str>,
    /// 修复方法的能力说明，例如扩散填充只适合小面积。
    pub notes: Vec<&'static str>,
}

/// 四项修复功能的完整能力表。
pub fn capabilities() -> Vec<RepairFeatureCapability> {
    [
        RepairFeature::Passerby,
        RepairFeature::Tattoo,
        RepairFeature::Beard,
        RepairFeature::Object,
    ]
    .into_iter()
    .map(|feature| RepairFeatureCapability {
        feature,
        label: feature.label(),
        auto_detect: false,
        manual_selection: true,
        methods: vec!["patch", "fill"],
        auto_reason: Some(match feature {
            RepairFeature::Passerby => "尚无通过许可闸门的通用物体/人物分割模型，自动框选不可用",
            RepairFeature::Tattoo => "尚无纹身语义分割模型，自动识别不可用",
            RepairFeature::Beard => "尚无胡渣语义分割模型，自动识别不可用",
            RepairFeature::Object => "尚无通用物体分割模型，自动识别不可用",
        }),
        notes: vec![
            "补丁合成适合有重复纹理的区域（地面/墙面/天空）",
            "扩散填充适合小面积平滑区域，大面积会偏糊",
            "AI 模型修复未接入前不显示「AI」标识",
        ],
    })
    .collect()
}

/// 选区输入：全部坐标按图像宽/高归一化（0..1），任意分辨率可重建。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct RepairSelection {
    /// 画笔笔触（erase=true 为橡皮擦）。
    pub strokes: Vec<MaskStroke>,
    /// 点选式选点（与祛痘的点选同一语义：中心 + 归一化半径）。
    pub points: Vec<RepairPoint>,
    /// 反选。
    pub invert: bool,
}

impl RepairSelection {
    pub fn is_empty(&self) -> bool {
        self.strokes
            .iter()
            .all(|stroke| stroke.points.is_empty())
            && self.points.is_empty()
    }
}

/// 修复请求。
#[derive(Debug, Clone)]
pub struct RepairRequest<'a> {
    pub feature: RepairFeature,
    pub selection: &'a RepairSelection,
    pub method: InpaintMethod,
    /// 修复强度 0..1（线性混合回原图）。
    pub strength: f32,
    /// 羽化半径（像素，作用在工作分辨率上）。
    pub feather_px: u32,
}

/// 修复结果。
#[derive(Debug, Clone)]
pub struct RepairOutcome {
    pub feature: RepairFeature,
    pub quality: InpaintQuality,
    /// 选区覆盖率（0..1）。
    pub coverage: f32,
    /// 选区像素数。
    pub region_pixels: u64,
}

/// 把归一化选区光栅化成蒙版。
pub fn build_region_mask(
    width: u32,
    height: u32,
    selection: &RepairSelection,
) -> MaskBuffer {
    let mut mask = MaskBuffer::new(0, 0, width, height);
    for stroke in &selection.strokes {
        let radius = (stroke.radius.clamp(0.001, 0.5) * width as f32).max(1.0);
        let points: Vec<(f32, f32)> = stroke
            .points
            .iter()
            .map(|point| (point.x * width as f32, point.y * height as f32))
            .collect();
        if stroke.erase {
            let mut erase = MaskBuffer::new(0, 0, width, height);
            paint_polyline(&mut erase, &points, radius);
            mask = mask.subtract(&erase);
        } else {
            paint_polyline(&mut mask, &points, radius);
        }
    }
    for point in &selection.points {
        let radius = (point.radius.clamp(0.002, 0.25) * width as f32).max(1.0);
        mask.paint_circle(
            (point.x * width as f32).round() as i32,
            (point.y * height as f32).round() as i32,
            radius,
            0.85,
            1.0,
        );
    }
    if selection.invert {
        mask = mask.invert();
    }
    mask
}

/// 把一串绝对坐标点连成笔触（相邻点之间插值成线段）。
fn paint_polyline(mask: &mut MaskBuffer, points: &[(f32, f32)], radius: f32) {
    match points {
        [] => {}
        [single] => {
            mask.paint_circle(
                single.0.round() as i32,
                single.1.round() as i32,
                radius,
                0.85,
                1.0,
            );
        }
        _ => {
            for pair in points.windows(2) {
                mask.paint_stroke(pair[0], pair[1], radius, 0.85, 1.0);
            }
        }
    }
}

/// 执行一次修复。
pub fn repair(
    image: &mut Image16,
    request: &RepairRequest,
    cancel: &CancelToken,
) -> AppResult<RepairOutcome> {
    if request.selection.is_empty() {
        return Err(AppError::InvalidInput(
            "修复选区为空：请先用画笔涂抹或点选要修复的区域".into(),
        ));
    }
    let (width, height) = image.dimensions();
    let mut mask = build_region_mask(width, height, request.selection);
    if request.feather_px > 0 {
        mask = mask.feather(request.feather_px.max(1));
    }
    let region_pixels = mask.active_pixels(0.05) as u64;
    if region_pixels == 0 {
        return Err(AppError::InvalidInput(
            "修复选区为空：画笔没有覆盖任何像素".into(),
        ));
    }
    let coverage = mask.coverage();
    let request_inpaint = InpaintRequest {
        mask: &mask,
        method: request.method.clone(),
        strength: request.strength.clamp(0.0, 1.0),
        feather_px: request.feather_px.min(32),
    };
    let quality = inpaint::inpaint(image, &request_inpaint, cancel)?;
    Ok(RepairOutcome {
        feature: request.feature,
        quality,
        coverage,
        region_pixels,
    })
}

/// 便捷方法：按归一化点列表生成圆形选区（点选去路人/小物件常用）。
pub fn selection_from_points(points: &[(f32, f32, f32)]) -> RepairSelection {
    RepairSelection {
        points: points
            .iter()
            .map(|(x, y, radius)| RepairPoint {
                x: *x,
                y: *y,
                radius: *radius,
            })
            .collect(),
        ..RepairSelection::default()
    }
}

/// 单个修复图层的执行报告（进入 PipelineReport，供 UI 展示真实状态）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairLayerReport {
    pub layer_id: u64,
    pub feature: &'static str,
    pub method_used: Option<&'static str>,
    pub filled_px: usize,
    pub region_pixels: u64,
    pub coverage: f32,
    /// 降级原因（模型未接入 / 无可用示例纹理）。
    pub degraded: Option<&'static str>,
    /// 友好说明，例如降级信息或失败原因。
    pub note: Option<String>,
}

/// 把 EditParams 中的修复图层逐个执行。返回每个图层的真实执行报告。
///
/// 空选区图层会被跳过（`clamped()` 已剔除）；执行失败的图层不中断整张图，
/// 而是写入报告供 UI 提示（不让一次点选失败毁掉整张渲染）。
pub fn apply_repair_layers(
    image: &mut Image16,
    layers: &[RepairLayer],
    cancel: &CancelToken,
) -> AppResult<Vec<RepairLayerReport>> {
    let mut reports = Vec::new();
    let width = image.width().max(1) as f32;
    for layer in layers.iter().filter(|layer| layer.is_active()) {
        cancel.check()?;
        let selection = RepairSelection {
            strokes: layer.strokes.clone(),
            points: layer.points.clone(),
            invert: layer.invert,
        };
        let feature = match layer.feature {
            RepairFeatureKind::Passerby => RepairFeature::Passerby,
            RepairFeatureKind::Tattoo => RepairFeature::Tattoo,
            RepairFeatureKind::Beard => RepairFeature::Beard,
            RepairFeatureKind::Object => RepairFeature::Object,
        };
        let method = match layer.method {
            RepairMethodKind::Auto => InpaintMethod::Auto,
            RepairMethodKind::Patch => InpaintMethod::Patch,
            RepairMethodKind::Fill => InpaintMethod::Fill,
        };
        // 羽化半径跟随分辨率缩放（图层参数按 1600px 预览口径保存）。
        let feather_px = if layer.feather_px == 0 {
            0
        } else {
            ((layer.feather_px as f32 * width / 1600.0).round() as u32).max(1)
        };
        let request = RepairRequest {
            feature,
            selection: &selection,
            method,
            strength: layer.strength,
            feather_px,
        };
        match repair(image, &request, cancel) {
            Ok(outcome) => {
                let image_pixels = (image.width() as u64) * (image.height() as u64);
                let large_region = outcome.region_pixels as f32 > image_pixels as f32 * 0.006;
                let note = if large_region
                    && matches!(feature, RepairFeature::Tattoo | RepairFeature::Beard)
                {
                    Some(
                        "选区较大：当前没有纹理修复模型，大面积祛纹身/去胡渣只能用近似填充（可能发糊、不自然），建议缩小选区或等待模型接入"
                            .to_string(),
                    )
                } else if large_region && matches!(feature, RepairFeature::Passerby | RepairFeature::Object)
                    && outcome.quality.degraded.is_some()
                {
                    Some(
                        "选区较大且没有找到可用的相似纹理来源，已退化为扩散填充；建议缩小选区或换用手动涂抹更贴合的区域"
                            .to_string(),
                    )
                } else {
                    None
                };
                reports.push(RepairLayerReport {
                    layer_id: layer.id,
                    feature: feature.id(),
                    method_used: Some(outcome.quality.method_used),
                    filled_px: outcome.quality.filled_px,
                    region_pixels: outcome.region_pixels,
                    coverage: outcome.coverage,
                    degraded: outcome.quality.degraded.map(|degrade| degrade.id()),
                    note,
                });
            }
            Err(AppError::InvalidInput(message)) => reports.push(RepairLayerReport {
                layer_id: layer.id,
                feature: feature.id(),
                method_used: None,
                filled_px: 0,
                region_pixels: 0,
                coverage: 0.0,
                degraded: None,
                note: Some(message),
            }),
            Err(error) => return Err(error),
        }
    }
    Ok(reports)
}

/// 便捷方法：单笔涂抹选区。
pub fn selection_from_stroke(points: &[(f32, f32)], radius: f32) -> RepairSelection {
    RepairSelection {
        strokes: vec![MaskStroke {
            erase: false,
            radius,
            points: points
                .iter()
                .map(|(x, y)| MaskPoint { x: *x, y: *y })
                .collect(),
        }],
        ..RepairSelection::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise_image(width: u32, height: u32) -> Image16 {
        let mut image = Image16::new(width, height);
        for y in 0..height {
            for x in 0..width {
                let seed = (x as u32).wrapping_mul(2654435761) ^ (y as u32).wrapping_mul(40503);
                let value = 40000 + (seed % 8000) as u16;
                image.put_pixel(x, y, image::Rgba([value, value, value, 65535]));
            }
        }
        image
    }

    #[test]
    fn large_tattoo_region_carries_honest_limitation_note() {
        let mut image = noise_image(800, 600);
        let layer = RepairLayer {
            id: 7,
            feature: RepairFeatureKind::Tattoo,
            method: RepairMethodKind::Auto,
            enabled: true,
            strokes: Vec::new(),
            points: vec![RepairPoint {
                x: 0.5,
                y: 0.5,
                radius: 0.15,
            }],
            invert: false,
            strength: 1.0,
            feather_px: 2,
        };
        let reports =
            apply_repair_layers(&mut image, &[layer], &CancelToken::default()).expect("repair");
        let report = &reports[0];
        assert!(report.filled_px > 0);
        let note = report.note.as_deref().unwrap_or_default();
        assert!(
            note.contains("纹理修复模型") && note.contains("建议缩小选区"),
            "大面积祛纹身必须如实提示限制，实际 note={note:?}"
        );
    }

    #[test]
    fn capability_table_is_honest_about_auto_detection() {
        let capabilities = capabilities();
        assert_eq!(capabilities.len(), 4);
        for capability in &capabilities {
            assert!(
                !capability.auto_detect,
                "{:?} 不应声称自动检测可用",
                capability.feature
            );
            assert!(capability.auto_reason.is_some());
            assert!(capability.manual_selection);
            assert!(capability.methods.contains(&"patch"));
            assert!(capability.methods.contains(&"fill"));
        }
    }

    #[test]
    fn empty_selection_is_rejected() {
        let selection = RepairSelection::default();
        assert!(selection.is_empty());
        let mut image = Image16::new(8, 8);
        image.pixels_mut().for_each(|pixel| *pixel = image::Rgba([0, 0, 0, u16::MAX]));
        let request = RepairRequest {
            feature: RepairFeature::Passerby,
            selection: &selection,
            method: InpaintMethod::Auto,
            strength: 1.0,
            feather_px: 0,
        };
        let error = repair(&mut image, &request, &CancelToken::default()).unwrap_err();
        assert!(error.to_string().contains("修复选区为空"));
    }
}
