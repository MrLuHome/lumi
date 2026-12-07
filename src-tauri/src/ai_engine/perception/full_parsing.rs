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

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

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

/// 整图解析缓存预算（字节）。
///
/// 一张 1024² 解析结果的六张 f32 蒙版约 24 MB，默认预算可缓存约 4 张图。
/// 缓存键是缩放后图像的内容指纹（尺寸 + 跨步采样像素），不依赖路径，
/// 「同一路径换了图」也不会命中旧结果。
pub const FULL_PARSE_CACHE_BUDGET_BYTES: usize = 96 * 1024 * 1024;

/// 缓存键：缩放图像的内容指纹。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FullParseKey(pub u64);

/// 由缩放后的图像计算内容指纹（尺寸 + 每约 1/64 长边取样的 RGB）。
pub fn full_parse_key(scaled: &Image16) -> FullParseKey {
    let (width, height) = scaled.dimensions();
    let step = (width.max(height) as usize / 64).max(1);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mix = |hash: &mut u64, value: u8| {
        *hash ^= value as u64;
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for byte in width
        .to_le_bytes()
        .iter()
        .chain(height.to_le_bytes().iter())
    {
        mix(&mut hash, *byte);
    }
    let raw = scaled.as_raw();
    let mut y = 0usize;
    while y < height as usize {
        let mut x = 0usize;
        while x < width as usize {
            let index = (y * width as usize + x) * 4;
            for channel in 0..3 {
                mix(&mut hash, raw[index + channel] as u8);
                mix(&mut hash, (raw[index + channel] >> 8) as u8);
            }
            x += step;
        }
        y += step;
    }
    FullParseKey(hash)
}

/// 进程级整图解析 LRU 缓存（命中时跳过 ONNX 推理）。
struct FullParseCache {
    entries: VecDeque<(FullParseKey, Arc<FullParsing>, usize)>,
    bytes: usize,
    budget: usize,
    hits: u64,
    misses: u64,
}

impl FullParseCache {
    fn new(budget: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            budget,
            hits: 0,
            misses: 0,
        }
    }

    fn get(&mut self, key: FullParseKey) -> Option<Arc<FullParsing>> {
        let position = self.entries.iter().position(|entry| entry.0 == key)?;
        let entry = self.entries.remove(position)?;
        let value = entry.1.clone();
        self.entries.push_back(entry);
        self.hits += 1;
        Some(value)
    }

    fn put(&mut self, key: FullParseKey, value: Arc<FullParsing>, bytes: usize) {
        if bytes > self.budget / 2 {
            return; // 单条过大不缓存，避免挤掉其它条目
        }
        while self.bytes + bytes > self.budget {
            let Some((_, _, size)) = self.entries.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(size);
        }
        self.bytes += bytes;
        self.entries.push_back((key, value, bytes));
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

fn cache() -> &'static Mutex<FullParseCache> {
    static CACHE: OnceLock<Mutex<FullParseCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FullParseCache::new(FULL_PARSE_CACHE_BUDGET_BYTES)))
}

/// 清空整图解析缓存（测试用；生产环境不需要）。
pub fn clear_full_parse_cache() {
    if let Ok(mut guard) = cache().lock() {
        guard.clear();
    }
}

/// 缓存统计：(命中, 未命中)。
pub fn full_parse_cache_stats() -> (u64, u64) {
    cache()
        .lock()
        .map(|guard| (guard.hits, guard.misses))
        .unwrap_or((0, 0))
}

/// 粗略估算一次解析结果的字节数（六张 f32 蒙版）。
fn full_parsing_bytes(parsing: &FullParsing) -> usize {
    parsing.width as usize * parsing.height as usize * 6 * std::mem::size_of::<f32>()
}

/// 对整张图像做六类人像解析（带内容指纹缓存）。
///
/// 与 [`parse_full_image`] 结果完全一致，但同一张图在同一进程内只推理一次；
/// 一键精修会「分析阶段解析一次、渲染阶段再解析一次」，缓存后第二次直接命中。
pub fn parse_full_image_cached(image: &Image16) -> AppResult<Arc<FullParsing>> {
    if image.width() == 0 || image.height() == 0 {
        return Err(AppError::InvalidInput("空图像无法做整图解析".into()));
    }
    let prepared = buffer::fit_within(image, FULL_PARSE_MAX_EDGE);
    let key = full_parse_key(&prepared);
    if let Ok(mut guard) = cache().lock() {
        if let Some(hit) = guard.get(key) {
            return Ok(hit);
        }
        guard.misses += 1;
    }
    let parsing = Arc::new(parse_full_image(image)?);
    let bytes = full_parsing_bytes(&parsing);
    if let Ok(mut guard) = cache().lock() {
        guard.put(key, parsing.clone(), bytes);
    }
    Ok(parsing)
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
    let buffer: image::ImageBuffer<image::Luma<u16>, Vec<u16>> = image::ImageBuffer::from_raw(
        mask.width.max(1),
        mask.height.max(1),
        mask.alpha
            .iter()
            .map(|value| (value.clamp(0.0, 1.0) * 65535.0).round() as u16)
            .collect(),
    )
    .unwrap_or_else(|| image::ImageBuffer::new(width.max(1), height.max(1)));
    let resized =
        image::imageops::resize(&buffer, width.max(1), height.max(1), FilterType::Triangle);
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
    fn content_fingerprint_tracks_pixels_and_size() {
        let mut image = Image16::new(64, 48);
        for y in 0..48u32 {
            for x in 0..64u32 {
                let value = ((x * 3 + y * 5) % 200) as u16 * 300;
                image.put_pixel(x, y, image::Rgba([value, value, value, u16::MAX]));
            }
        }
        let first = full_parse_key(&image);
        assert_eq!(first, full_parse_key(&image), "同一张图指纹必须相同");

        let mut changed = image.clone();
        changed.put_pixel(10, 10, image::Rgba([1000, 1000, 1000, u16::MAX]));
        assert_ne!(first, full_parse_key(&changed), "像素变化必须改变指纹");

        let mut large = Image16::new(256, 192);
        for y in 0..192u32 {
            for x in 0..256u32 {
                let value = ((x * 7 + y * 11) % 300) as u16 * 200;
                large.put_pixel(x, y, image::Rgba([value, value, value, u16::MAX]));
            }
        }
        let bigger = buffer::fit_within(&large, 128);
        assert_ne!(
            first,
            full_parse_key(&bigger),
            "尺寸不同（缩放后）不能共用缓存"
        );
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
        assert!(parsing
            .background
            .alpha
            .iter()
            .all(|value| (0.0..=1.0).contains(value)));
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
