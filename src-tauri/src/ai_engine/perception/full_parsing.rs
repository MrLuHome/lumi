//! 整图人像解析：把六类语义从「单脸 ROI」扩展到整张照片。
//!
//! ## 为什么需要
//!
//! 历史实现只在**单张人脸的 ROI** 上跑 MediaPipe Selfie Multiclass，
//! 于是头发/衣服/背景只能在脸周围一小圈里可用，整图层面的「人体 / 背景」
//! 一直是手绘蒙版。但同一个模型本来就能输出六类语义，把输入换成整张图即可
//! 得到**粗粒度**的整图人体/背景先验。
//!
//! ## 诚实边界（接口注释与报告必须保留）
//!
//! - 这是**自拍人像**分割模型在整图上的近似，不是整图语义分割（BiRefNet 级）。
//! - 多人、小人物、街景/建筑为主的照片，结果只能当弱先验，不能当精确抠图。
//! - 输入缩放到 256×256，边缘精度有限，必须羽化后使用。
//! - 解析分辨率受 [`FULL_PARSE_MAX_EDGE`] 限制，返回的蒙版是**解析分辨率**下的
//!   全图蒙版，使用方需自行 [`FullParsing::resampled_to`] 到目标分辨率。

use crate::ai_engine::perception::human_parsing::CoverageReport;
use crate::ai_engine::perception::mask::Mask;
use crate::ai_engine::skin_segmentation::onnx;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{self, Image16};
use image::imageops::FilterType;

/// 整图解析的最大长边：超过则先等比缩小再解析。
///
/// 目的：控制内存与推理时间。1024² 的蒙版约 4MB/类，5 类约 20MB，
/// 同时与 256×256 的模型输入有明显冗余但不至于太糊。
pub const FULL_PARSE_MAX_EDGE: u32 = 1024;

/// 一次整图解析的结果：所有蒙版共享整幅图像（解析分辨率下）。
#[derive(Debug, Clone)]
pub struct FullParsing {
    /// 解析所用的图像宽度（≤ [`FULL_PARSE_MAX_EDGE`]）。
    pub width: u32,
    /// 解析所用的图像高度。
    pub height: u32,
    pub face_skin: Mask,
    pub body_skin: Mask,
    pub hair: Mask,
    pub clothes: Mask,
    pub background: Mask,
    pub others: Mask,
    /// 皮肤概率在图上的均值（0..1），用于粗略置信度判断。
    pub confidence: f32,
}

impl FullParsing {
    /// 皮肤 = p(face-skin) + p(body-skin)（与 `Parsing::skin` 同口径）。
    pub fn skin(&self) -> Mask {
        let mut out = Mask::empty(0, 0, self.width, self.height);
        for index in 0..out.alpha.len() {
            let face = self.face_skin.alpha.get(index).copied().unwrap_or(0.0);
            let body = self.body_skin.alpha.get(index).copied().unwrap_or(0.0);
            out.alpha[index] = (face + body).clamp(0.0, 1.0);
        }
        out
    }

    /// 人体（人物）近似 = 1 - p(background)。
    ///
    /// 注意：这是「非背景」，模型对衣服/头发/皮肤的区分不准时会带上阴影、
    /// 反光或浅色物体；需要精确人体请等专用分割模型，或配合 `hair`/`clothes`
    /// 通道与手绘蒙版使用。
    pub fn person(&self) -> Mask {
        let mut out = Mask::empty(0, 0, self.width, self.height);
        for index in 0..out.alpha.len() {
            let bg = self.background.alpha.get(index).copied().unwrap_or(1.0);
            out.alpha[index] = (1.0 - bg).clamp(0.0, 1.0);
        }
        out
    }

    /// 各类覆盖率（相对整图）。
    pub fn coverage_report(&self) -> CoverageReport {
        CoverageReport {
            face_skin: self.face_skin.coverage(),
            body_skin: self.body_skin.coverage(),
            hair: self.hair.coverage(),
            clothes: self.clothes.coverage(),
            background: self.background.coverage(),
            others: self.others.coverage(),
            confidence: self.confidence,
        }
    }

    /// 重采样到目标分辨率（双线性）。
    ///
    /// 解析分辨率通常小于渲染分辨率，供后续引擎（磨皮/瘦身保护）在自身
    /// 工作分辨率上消费。蒙版语义不变，边缘会更软。
    pub fn resampled_to(&self, width: u32, height: u32) -> FullParsing {
        let resample = |mask: &Mask| resample_mask(mask, width, height);
        FullParsing {
            width,
            height,
            face_skin: resample(&self.face_skin),
            body_skin: resample(&self.body_skin),
            hair: resample(&self.hair),
            clothes: resample(&self.clothes),
            background: resample(&self.background),
            others: resample(&self.others),
            confidence: self.confidence,
        }
    }
}

/// 对整张图像做六类人像解析。
///
/// 长边超过 [`FULL_PARSE_MAX_EDGE`] 时先缩小，避免 40MP 图直接构造
/// 五张全分辨率蒙版。
pub fn parse_full_image(image: &Image16) -> AppResult<FullParsing> {
    if image.width() == 0 || image.height() == 0 {
        return Err(AppError::InvalidInput("空图像无法做整图解析".into()));
    }
    let prepared = buffer::fit_within(image, FULL_PARSE_MAX_EDGE);
    let raw = onnx::infer_full(&prepared)?;
    let width = prepared.width();
    let height = prepared.height();

    let alpha_of = |class: usize| {
        Mask::from_alpha(
            0,
            0,
            width,
            height,
            onnx::class_alpha_roi(&raw, class, 0, 0, width, height),
        )
    };

    let face_skin = alpha_of(onnx::CLASS_FACE_SKIN);
    let body_skin = alpha_of(onnx::CLASS_BODY_SKIN);
    let hair = alpha_of(onnx::CLASS_HAIR);
    let clothes = alpha_of(onnx::CLASS_CLOTHES);
    let background = alpha_of(onnx::CLASS_BACKGROUND);
    let others = alpha_of(onnx::CLASS_OTHERS);

    let mut skin_sum = 0f32;
    for index in 0..face_skin.alpha.len() {
        skin_sum += (face_skin.alpha[index] + body_skin.alpha[index]).clamp(0.0, 1.0);
    }
    let confidence = if face_skin.alpha.is_empty() {
        0.0
    } else {
        skin_sum / face_skin.alpha.len() as f32
    };

    Ok(FullParsing {
        width,
        height,
        face_skin,
        body_skin,
        hair,
        clothes,
        background,
        others,
        confidence,
    })
}

/// 把一个蒙版双线性重采样到目标尺寸。
///
/// 用 16-bit 中间缓冲保存 alpha，避免 8-bit 量化在低 alpha 区把细羽化抹平。
fn resample_mask(mask: &Mask, width: u32, height: u32) -> Mask {
    if mask.width == width && mask.height == height {
        return Mask::from_alpha(0, 0, width, height, mask.alpha.clone());
    }
    let buffer: image::ImageBuffer<image::Luma<u16>, Vec<u16>> =
        image::ImageBuffer::from_raw(
            mask.width.max(1),
            mask.height.max(1),
            mask.alpha
                .iter()
                .map(|value| (value.clamp(0.0, 1.0) * 65535.0).round() as u16)
                .collect(),
        )
        .unwrap_or_else(|| image::ImageBuffer::new(width.max(1), height.max(1)));
    let resized = image::imageops::resize(&buffer, width.max(1), height.max(1), FilterType::Triangle);
    Mask::from_alpha(
        0,
        0,
        width.max(1),
        height.max(1),
        resized
            .pixels()
            .map(|pixel| pixel.0[0] as f32 / 65535.0)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_mask(width: u32, height: u32, value: f32) -> Mask {
        Mask::from_alpha(0, 0, width, height, vec![value; (width * height) as usize])
    }

    fn synthetic_parsing() -> FullParsing {
        FullParsing {
            width: 4,
            height: 2,
            face_skin: Mask::from_alpha(0, 0, 4, 2, vec![0.9, 0.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            body_skin: Mask::from_alpha(0, 0, 4, 2, vec![0.0, 0.8, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            hair: synthetic_mask(4, 2, 0.0),
            clothes: synthetic_mask(4, 2, 0.0),
            background: Mask::from_alpha(0, 0, 4, 2, vec![0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0]),
            others: synthetic_mask(4, 2, 0.0),
            confidence: 0.2,
        }
    }

    #[test]
    fn skin_sums_face_and_body_classes() {
        let parsing = synthetic_parsing();
        let skin = parsing.skin();
        assert!((skin.alpha[0] - 0.9).abs() < 1e-6);
        assert!((skin.alpha[1] - 0.9).abs() < 1e-6);
        assert_eq!(skin.alpha[2], 0.0);
    }

    #[test]
    fn person_is_the_complement_of_background() {
        let parsing = synthetic_parsing();
        let person = parsing.person();
        assert!((person.alpha[0] - 1.0).abs() < 1e-6);
        assert!((person.alpha[2] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn coverage_report_matches_masks() {
        let report = synthetic_parsing().coverage_report();
        // 8 像素里 face_skin 有 1 个 0.9、1 个 0.1 → mean 0.125。
        assert!((report.face_skin - 0.125).abs() < 1e-6);
        // background 4/8 = 0.5（左半两列）。
        assert!((report.background - 0.5).abs() < 1e-6);
    }

    #[test]
    fn resampled_masks_keep_shape_and_range() {
        let parsing = synthetic_parsing().resampled_to(8, 4);
        assert_eq!(parsing.width, 8);
        assert_eq!(parsing.height, 4);
        assert_eq!(parsing.background.alpha.len(), 32);
        assert!(parsing.background.alpha.iter().all(|value| (0.0..=1.0).contains(value)));
        // 左右两半的均值应保持（左列 x<4 为 0、右列 x>=4 为 1）。
        let mut left_sum = 0f32;
        let mut right_sum = 0f32;
        for y in 0..4u32 {
            for x in 0..4u32 {
                left_sum += parsing.background.alpha[(y * 8 + x) as usize];
                right_sum += parsing.background.alpha[(y * 8 + x + 4) as usize];
            }
        }
        let left = left_sum / 16.0;
        let right = right_sum / 16.0;
        assert!(left < 0.1, "左半应为背景 0，实际 {left}");
        assert!(right > 0.9, "右半应为背景 1，实际 {right}");
    }

    #[test]
    fn empty_image_is_rejected() {
        let image = Image16::new(0, 0);
        assert!(parse_full_image(&image).is_err());
    }
}
