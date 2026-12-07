//! 人类解析（human parsing）：把 6 类语义真正用起来。
//!
//! ## 背景
//!
//! MediaPipe Selfie Multiclass 的语义是
//! `0 background / 1 hair / 2 body-skin / 3 face-skin / 4 clothes / 5 others`。
//! 但历史实现只取 `p(2)+p(3)` 当皮肤，其余四个通道算完就丢。
//! 于是「头发保护」「衣服保护」「背景分离」长期标注为「无已验证权重、不伪造」，
//! 而实际能力一直躺在同一个模型输出里。
//!
//! 本模块把这些通道恢复出来，作为头发/衣服/背景保护的**真实来源**。
//!
//! ## 诚实边界（必须保留）
//!
//! - 这是**人像级**语义分割，不是面部语义解析（Face Parsing）。
//! - 它分不出「眼睑 / 睫毛 / 眉毛 / 唇纹」，那需要 BiSeNet 类模型。
//! - 分辨率受模型输入限制（256×256），边缘精度有限，必须羽化后再用。
//! - 因此：`Parsing` 可以用于头发/衣服/背景**保护**与皮肤区域**收敛**，
//!   但不得用于声称「五官已语义分区」。

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::perception::mask::Mask;
use crate::ai_engine::skin_segmentation::onnx;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::Image16;

/// 一次人类解析的完整结果，所有 mask 共享同一 ROI 几何。
#[derive(Debug, Clone)]
pub struct Parsing {
    pub x0: i32,
    pub y0: i32,
    pub width: u32,
    pub height: u32,
    /// 脸部皮肤（类别 3）。
    pub face_skin: Mask,
    /// 身体皮肤（类别 2）。
    pub body_skin: Mask,
    /// 头发（类别 1）。
    pub hair: Mask,
    /// 衣服（类别 4）。
    pub clothes: Mask,
    /// 背景（类别 0）。
    pub background: Mask,
    /// 其他（类别 5，通常是配饰/残留）。
    pub others: Mask,
    /// 模型整体置信度：ROI 内皮肤概率均值（0..1）。
    pub confidence: f32,
}

impl Parsing {
    pub fn roi(&self) -> (i32, i32, u32, u32) {
        (self.x0, self.y0, self.width, self.height)
    }

    /// 皮肤置信度 = `p(face-skin) + p(body-skin)`。
    ///
    /// 注意是**求和不是取 max**：两类互斥且六类概率和为 1，求和才是「是皮肤的总概率」，
    /// 也与旧 `onnx::skin_alpha_from_probs` 完全一致（缓存改造必须保持数值等价）。
    pub fn skin(&self) -> Mask {
        let mut out = Mask::empty(self.x0, self.y0, self.width, self.height);
        for index in 0..out.alpha.len() {
            let face = self.face_skin.alpha.get(index).copied().unwrap_or(0.0);
            let body = self.body_skin.alpha.get(index).copied().unwrap_or(0.0);
            out.alpha[index] = (face + body).clamp(0.0, 1.0);
        }
        out
    }

    /// 「非皮肤」保护分：头发/衣服/背景占比越高，越应该保护（返回值 1=完全保护）。
    ///
    /// 这是给磨皮用的保护因子：磨皮只应作用在皮肤上，不该糊到头发、衣服和背景。
    pub fn non_skin_protection(&self) -> Mask {
        let mut out = Mask::empty(self.x0, self.y0, self.width, self.height);
        for index in 0..out.alpha.len() {
            let non_skin =
                (self.hair.alpha[index] + self.clothes.alpha[index] + self.background.alpha[index])
                    .clamp(0.0, 1.0);
            out.alpha[index] = (1.0 - non_skin).clamp(0.0, 1.0);
        }
        out
    }

    /// 各类在 ROI 内的占比，用于审计与质量判断。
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
}

/// 各类覆盖率（0..1，相对 ROI）。
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageReport {
    pub face_skin: f32,
    pub body_skin: f32,
    pub hair: f32,
    pub clothes: f32,
    pub background: f32,
    pub others: f32,
    pub confidence: f32,
}

/// 只解析类别概率，不施加任何五官保护/手绘/羽化。
///
/// 需要「原始语义」的调用方（保护蒙版、审计、Phase D 衣服保护）用它；
/// 需要「可直接磨皮的皮肤蒙版」的调用方继续走 `build_skin_mask`。
pub fn parse(image: &Image16, geometry: &FaceGeometry) -> AppResult<Parsing> {
    let plan = onnx::load().ok_or_else(|| {
        AppError::Unsupported(
            onnx::last_failure().unwrap_or_else(|| "皮肤解析模型不可用".to_string()),
        )
    })?;
    let raw = onnx::infer_raw(&plan, image, geometry)?;
    let (x0, y0, width, height) =
        super::super::skin_segmentation::face_bbox(geometry, image.width(), image.height());

    let alpha_of = |class: usize| {
        Mask::from_alpha(
            x0,
            y0,
            width,
            height,
            onnx::class_alpha_roi(&raw, class, x0, y0, width, height),
        )
    };

    let face_skin = alpha_of(onnx::CLASS_FACE_SKIN);
    let body_skin = alpha_of(onnx::CLASS_BODY_SKIN);
    let hair = alpha_of(onnx::CLASS_HAIR);
    let clothes = alpha_of(onnx::CLASS_CLOTHES);
    let background = alpha_of(onnx::CLASS_BACKGROUND);
    let others = alpha_of(onnx::CLASS_OTHERS);

    // 置信度：皮肤两类的 ROI 均值（与旧逻辑同口径，便于横向对比）。
    let mut skin_sum = 0f32;
    for index in 0..face_skin.alpha.len() {
        skin_sum += (face_skin.alpha[index] + body_skin.alpha[index]).clamp(0.0, 1.0);
    }
    let confidence = if face_skin.alpha.is_empty() {
        0.0
    } else {
        skin_sum / face_skin.alpha.len() as f32
    };

    Ok(Parsing {
        x0,
        y0,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic() -> Parsing {
        let (x0, y0, w, h) = (0, 0, 4, 1);
        let alpha = |v: [f32; 4]| Mask::from_alpha(x0, y0, w, h, v.to_vec());
        Parsing {
            x0,
            y0,
            width: w,
            height: h,
            face_skin: alpha([0.9, 0.0, 0.0, 0.0]),
            body_skin: alpha([0.0, 0.8, 0.0, 0.0]),
            hair: alpha([0.0, 0.1, 1.0, 0.0]),
            clothes: alpha([0.0, 0.0, 0.0, 0.9]),
            background: alpha([0.0, 0.0, 0.0, 0.1]),
            others: alpha([0.0, 0.0, 0.0, 0.0]),
            confidence: 0.4,
        }
    }

    #[test]
    fn skin_sums_face_and_body_probabilities() {
        let skin = synthetic().skin();
        assert!((skin.alpha[0] - 0.9).abs() < 1e-6);
        assert!((skin.alpha[1] - 0.8).abs() < 1e-6);
        // 两类同时有概率时必须相加并 clamp（用同尺寸蒙版，避免越界）
        let mut parsing = synthetic();
        parsing.face_skin.alpha[0] = 0.7;
        parsing.body_skin.alpha[0] = 0.6;
        assert!((parsing.skin().alpha[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn non_skin_protection_is_low_where_hair_or_clothes() {
        let p = synthetic();
        let protect = p.non_skin_protection();
        // 头发像素：保护应接近 0
        assert!(
            protect.alpha[2] <= 0.01,
            "头发区必须被保护：{}",
            protect.alpha[2]
        );
        // 衣服像素：保护也应接近 0
        assert!(
            protect.alpha[3] <= 0.1,
            "衣服区必须被保护：{}",
            protect.alpha[3]
        );
        // 纯皮肤像素：保护应接近 1
        assert!(
            protect.alpha[0] >= 0.99,
            "皮肤区不应被保护：{}",
            protect.alpha[0]
        );
    }

    #[test]
    fn coverage_report_matches_masks() {
        let report = synthetic().coverage_report();
        // 4 像素里各有 1 个 >0.5 → 0.25
        assert!((report.face_skin - 0.25).abs() < 1e-6);
        assert!((report.hair - 0.25).abs() < 1e-6);
        assert!((report.clothes - 0.25).abs() < 1e-6);
    }
}
