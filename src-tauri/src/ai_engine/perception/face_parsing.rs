//! 人脸分区解析（BiSeNet / CelebAMask-HQ 19 类，ONNX / tract）。
//!
//! 这是**可选增强**：模型文件在 `resources/models/face_parser/faceparser.onnx`
//! （`scripts/download_optional_models.sh` 获取），缺失或推理失败时返回 `None`，
//! 调用方回退到既有的「整图 6 类 + 几何五官椭圆」蒙版，行为不变。
//!
//! 与 `skin_segmentation` 的区别：这里按**人脸裁剪**后再解析，分辨率更高
//! （512² 全部给一张脸），能区分头发/眉毛/眼睛/上下唇/嘴内/耳朵/脖子/衣服，
//! 用于磨皮蒙版与唇部排除比几何椭圆精确得多。
//!
//! 许可说明：模型来自社区 ONNX 导出（HuggingFace `bluefoxcreation/Face_parsing_onnx`），
//! 训练数据集为 CelebAMask-HQ（原许可限研究用途）。产品决定「本地可用优先」，
//! 该模型**不随版本库分发**、由用户脚本下载，文档中如实记录来源。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;

use crate::ai_engine::face_frame::FaceFrame;
use crate::ai_engine::inference::ort_backend::OrtBackend;
use crate::ai_engine::model_registry::locate;
use crate::image_engine::buffer::Image16;

use super::Mask;

/// 模型输入边长（与 ONNX 契约一致）。
pub const INPUT_SIDE: usize = 512;
/// CelebAMask-HQ 19 类。
pub const FACE_CLASSES: usize = 19;
pub const CLASS_BACKGROUND: usize = 0;
pub const CLASS_SKIN: usize = 1;
pub const CLASS_LEFT_BROW: usize = 2;
pub const CLASS_RIGHT_BROW: usize = 3;
pub const CLASS_LEFT_EYE: usize = 4;
pub const CLASS_RIGHT_EYE: usize = 5;
pub const CLASS_EYE_GLASSES: usize = 6;
pub const CLASS_LEFT_EAR: usize = 7;
pub const CLASS_RIGHT_EAR: usize = 8;
pub const CLASS_EAR_RING: usize = 9;
pub const CLASS_NOSE: usize = 10;
pub const CLASS_MOUTH_INNER: usize = 11;
pub const CLASS_UPPER_LIP: usize = 12;
pub const CLASS_LOWER_LIP: usize = 13;
pub const CLASS_NECK: usize = 14;
pub const CLASS_NECK_L: usize = 15;
pub const CLASS_CLOTH: usize = 16;
pub const CLASS_HAIR: usize = 17;
pub const CLASS_HAT: usize = 18;

/// 单张人脸的分区蒙版（坐标统一为**原图像素**，与 `Mask` 相同约定）。
#[derive(Debug, Clone)]
pub struct FaceParsing {
    pub face_id: u32,
    /// 6 类合并后的、可用于磨皮的皮肤区（skin + neck + 不含头发/五官）。
    pub skin: Mask,
    pub hair: Mask,
    /// 上下唇（不含嘴内）。
    pub lips: Mask,
    /// 嘴内（牙齿/口腔，用于牙齿美白定位）。
    pub mouth_inner: Mask,
    pub eyes: Mask,
    pub brows: Mask,
    pub head: Mask,
    /// 整张人脸解析的置信度（取 skin/head 的最大概率均值，0..1）。
    pub confidence: f32,
    pub elapsed_ms: u128,
}

/// 由 `commands` 层注入的资源根目录；测试里回退到 `locate::dev_base_dirs()`。
static BASE_DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
static PLAN: OnceLock<Result<Arc<Mutex<Session>>, String>> = OnceLock::new();

pub fn configure_base_dirs(dirs: Vec<PathBuf>) {
    let _ = BASE_DIRS.set(dirs);
}

fn base_dirs() -> Vec<PathBuf> {
    match BASE_DIRS.get() {
        Some(dirs) => dirs.clone(),
        None => locate::dev_base_dirs(),
    }
}

fn model_path() -> Option<PathBuf> {
    locate::locate(&base_dirs(), "models/face_parser", "faceparser.onnx")
}

/// 可选模型是否可用（只做文件存在性判断，不加载）。
pub fn available() -> bool {
    model_path().is_some()
}

fn load_plan() -> Result<Arc<Mutex<Session>>, String> {
    PLAN.get_or_init(load_plan_inner)
        .as_ref()
        .map(Arc::clone)
        .map_err(|error| error.clone())
}

fn load_plan_inner() -> Result<Arc<Mutex<Session>>, String> {
    let path = model_path().ok_or_else(|| "未找到人脸分区解析模型（可选）".to_string())?;
    let backend =
        OrtBackend::from_env().map_err(|error| format!("ONNX Runtime 初始化失败：{error}"))?;
    let session = backend
        .build_session(&path, "face-parser")
        .map_err(|error| format!("人脸分区模型加载失败：{error}"))?;
    Ok(Arc::new(Mutex::new(session)))
}

fn clamp_to_image(value: f32, limit: f32) -> u32 {
    value.round().clamp(0.0, limit).max(0.0) as u32
}

/// 人脸分区缓存：同一图像 + 同一张人脸只推理一次。
///
/// 分区是可选增强，单次推理在 debug 下要 6–8s；缓存键用「图像尺寸 + ROI 跨步采样
/// 指纹 + 量化后的人脸几何」，不依赖文件路径，因此重新解码同一张图也能命中。
pub const FACE_PARSE_CACHE_BUDGET_BYTES: usize = 96 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParseKey {
    image_w: u32,
    image_h: u32,
    face: [u32; 4],
    sample_hash: u64,
}

struct ParseEntry {
    key: ParseKey,
    parsing: Arc<FaceParsing>,
    bytes: usize,
    used: u64,
}

struct ParseCache {
    entries: VecDeque<ParseEntry>,
    bytes: usize,
    budget: usize,
    clock: u64,
    hits: u64,
    misses: u64,
}

impl ParseCache {
    fn new(budget: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            budget,
            clock: 0,
            hits: 0,
            misses: 0,
        }
    }

    fn get(&mut self, key: &ParseKey) -> Option<Arc<FaceParsing>> {
        self.clock += 1;
        let position = self.entries.iter().position(|entry| entry.key == *key)?;
        let mut entry = self.entries.remove(position)?;
        entry.used = self.clock;
        let parsing = entry.parsing.clone();
        self.entries.push_back(entry);
        self.hits += 1;
        Some(parsing)
    }

    fn put(&mut self, key: ParseKey, parsing: Arc<FaceParsing>, bytes: usize) {
        self.clock += 1;
        // 单条超过预算一半的解析不入缓存，避免把缓存挤空（40MP 近景脸可能很大）。
        if bytes > self.budget / 2 {
            return;
        }
        while self.bytes + bytes > self.budget {
            match self.entries.pop_front() {
                Some(entry) => self.bytes = self.bytes.saturating_sub(entry.bytes),
                None => break,
            }
        }
        self.bytes += bytes;
        self.entries.push_back(ParseEntry {
            key,
            parsing,
            bytes,
            used: self.clock,
        });
    }

    fn stats(&self) -> (u64, u64, usize, usize) {
        (self.hits, self.misses, self.bytes, self.entries.len())
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

static CACHE: OnceLock<Mutex<ParseCache>> = OnceLock::new();

fn cache() -> &'static Mutex<ParseCache> {
    CACHE.get_or_init(|| Mutex::new(ParseCache::new(FACE_PARSE_CACHE_BUDGET_BYTES)))
}

fn hash_samples(image: &Image16, x0: u32, y0: u32, width: u32, height: u32) -> u64 {
    // FNV-1a：每个方向 16 个采样点，共 256 个像素；对尺寸/缩放的敏感性足够，
    // 且强度远低于逐像素哈希（后者在 1600px 上也要 1ms 级别）。
    let mut hash = 0xcbf29ce484222325u64;
    let steps = 16u32;
    for row in 0..steps {
        let y = y0 + (row * height / steps).min(height.saturating_sub(1));
        for column in 0..steps {
            let x = x0 + (column * width / steps).min(width.saturating_sub(1));
            let pixel = image.get_pixel(x, y).0;
            for channel in 0..3 {
                hash ^= pixel[channel] as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
    }
    hash
}

fn parse_key(image: &Image16, face: &FaceFrame, roi: (u32, u32, u32, u32)) -> ParseKey {
    let (image_w, image_h) = image.dimensions();
    let quantize = |value: f32| -> u32 { (value * 4096.0).round().clamp(0.0, 1.0e9) as u32 };
    ParseKey {
        image_w,
        image_h,
        face: [
            quantize(face.x),
            quantize(face.y),
            quantize(face.width),
            quantize(face.height),
        ],
        sample_hash: hash_samples(image, roi.0, roi.1, roi.2, roi.3),
    }
}

fn parsing_bytes(parsing: &FaceParsing) -> usize {
    let mask_bytes = |mask: &Mask| mask.alpha.len() * std::mem::size_of::<f32>();
    mask_bytes(&parsing.skin)
        + mask_bytes(&parsing.hair)
        + mask_bytes(&parsing.lips)
        + mask_bytes(&parsing.mouth_inner)
        + mask_bytes(&parsing.eyes)
        + mask_bytes(&parsing.brows)
        + mask_bytes(&parsing.head)
        + std::mem::size_of::<FaceParsing>()
}

/// 人脸分区裁剪框：以人脸框中心为中心、边长 = 人脸框长边 × 1.25 的正方形（再夹到图内）。
fn face_roi(image: &Image16, face: &FaceFrame) -> (u32, u32, u32, u32) {
    let (image_w, image_h) = image.dimensions();
    let image_w_f = image_w as f32;
    let image_h_f = image_h as f32;
    let face_w = (face.width * image_w_f).max(1.0);
    let face_h = (face.height * image_h_f).max(1.0);
    let center_x = (face.x + face.width * 0.5) * image_w_f;
    let center_y = (face.y + face.height * 0.5) * image_h_f;
    let side = (face_w.max(face_h) * 1.25).max(24.0);
    let x0 = clamp_to_image(center_x - side * 0.5, (image_w_f - 1.0).max(0.0));
    let y0 = clamp_to_image(center_y - side * 0.5, (image_h_f - 1.0).max(0.0));
    let x1 = clamp_to_image(center_x + side * 0.5, image_w_f)
        .max(x0 + 1)
        .min(image_w);
    let y1 = clamp_to_image(center_y + side * 0.5, image_h_f)
        .max(y0 + 1)
        .min(image_h);
    (x0, y0, x1 - x0, y1 - y0)
}

/// 带缓存的人脸分区。模型缺失返回 `Ok(None)`；失败原因仍如实返回错误。
pub fn parse_face_cached(
    image: &Image16,
    face: &FaceFrame,
) -> Result<Option<Arc<FaceParsing>>, String> {
    if !available() {
        return Ok(None);
    }
    let roi = face_roi(image, face);
    let key = parse_key(image, face, roi);
    {
        let mut guard = cache()
            .lock()
            .map_err(|_| "人脸分区缓存锁异常".to_string())?;
        if let Some(parsing) = guard.get(&key) {
            return Ok(Some(parsing));
        }
        guard.misses += 1;
    }
    let Some(parsing) = parse_face(image, face)? else {
        return Ok(None);
    };
    let parsing = Arc::new(parsing);
    let bytes = parsing_bytes(&parsing);
    if let Ok(mut guard) = cache().lock() {
        guard.put(key, parsing.clone(), bytes);
    }
    Ok(Some(parsing))
}

/// 缓存统计：(命中, 未命中, 占用字节, 条目数)。
pub fn cache_stats() -> (u64, u64, usize, usize) {
    match cache().lock() {
        Ok(guard) => guard.stats(),
        Err(_) => (0, 0, 0, 0),
    }
}

pub fn clear_cache() {
    if let Ok(mut guard) = cache().lock() {
        guard.clear();
    }
}

/// 解析一张人脸。模型缺失/推理失败返回 `Ok(None)`（调用方回退），
/// 只有「模型存在但通道/形状异常」才返回错误，便于如实报告。
pub fn parse_face(image: &Image16, face: &FaceFrame) -> Result<Option<FaceParsing>, String> {
    if !available() {
        return Ok(None);
    }
    let started = std::time::Instant::now();
    let (image_w, image_h) = image.dimensions();
    if image_w == 0 || image_h == 0 {
        return Ok(None);
    }
    let (x0, y0, roi_w, roi_h) = face_roi(image, face);
    let (x1, y1) = (x0 + roi_w, y0 + roi_h);

    // 预处理：最近邻 + 双线性缩小到 512×512，RGB，ImageNet 均值/方差归一化。
    let mut plane = vec![0f32; 3 * INPUT_SIDE * INPUT_SIDE];
    let (mean, std) = ([0.485f32, 0.456, 0.406], [0.229f32, 0.224, 0.225]);
    for ty in 0..INPUT_SIDE {
        let sy = y0 as f32 + (ty as f32 + 0.5) * roi_h as f32 / INPUT_SIDE as f32;
        let sy = sy.floor().clamp(y0 as f32, (y1 - 1) as f32) as u32;
        for tx in 0..INPUT_SIDE {
            let sx = x0 as f32 + (tx as f32 + 0.5) * roi_w as f32 / INPUT_SIDE as f32;
            let sx = sx.floor().clamp(x0 as f32, (x1 - 1) as f32) as u32;
            let pixel = image.get_pixel(sx, sy).0;
            for channel in 0..3 {
                let value = pixel[channel] as f32 / 65535.0;
                plane[channel * INPUT_SIDE * INPUT_SIDE + ty * INPUT_SIDE + tx] =
                    (value - mean[channel]) / std[channel];
            }
        }
    }

    let session = load_plan()?;
    let input_tensor = Tensor::from_array(([1usize, 3, INPUT_SIDE, INPUT_SIDE], plane))
        .map_err(|error| format!("人脸分区输入张量构造失败：{error}"))?;
    let data: Vec<f32> = {
        let mut guard = session
            .lock()
            .map_err(|_| "人脸分区会话锁中毒".to_string())?;
        let outputs = guard
            .run(ort::inputs![input_tensor])
            .map_err(|error| format!("人脸分区推理失败：{error}"))?;
        let (shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|error| format!("人脸分区输出不是 f32 张量：{error}"))?;
        let dims: Vec<usize> = shape.iter().map(|&d| d.max(0) as usize).collect();
        if dims != [1, FACE_CLASSES, INPUT_SIDE, INPUT_SIDE] {
            return Err(format!(
                "人脸分区输出形状异常：期望 [1,{FACE_CLASSES},{INPUT_SIDE},{INPUT_SIDE}]，实际 {dims:?}"
            ));
        }
        raw.to_vec()
    };
    let at = |class: usize, ty: usize, tx: usize| -> f32 {
        data[(class * INPUT_SIDE + ty) * INPUT_SIDE + tx]
    };

    // argmax + 类别合并（只保留 8 类有用掩膜）。
    let mut skin_crop = vec![0f32; roi_w as usize * roi_h as usize];
    let mut hair_crop = vec![0f32; skin_crop.len()];
    let mut lips_crop = vec![0f32; skin_crop.len()];
    let mut mouth_crop = vec![0f32; skin_crop.len()];
    let mut eyes_crop = vec![0f32; skin_crop.len()];
    let mut brows_crop = vec![0f32; skin_crop.len()];
    let mut head_crop = vec![0f32; skin_crop.len()];
    let mut skin_prob_sum = 0f64;
    let mut head_prob_sum = 0f64;
    let mut head_pixels = 0u32;
    for dy in 0..roi_h {
        let ty = (dy as f32 * INPUT_SIDE as f32 / roi_h as f32).floor() as usize;
        for dx in 0..roi_w {
            let tx = (dx as f32 * INPUT_SIDE as f32 / roi_w as f32).floor() as usize;
            let tx = tx.min(INPUT_SIDE - 1);
            let ty = ty.min(INPUT_SIDE - 1);
            let mut best_class = 0usize;
            let mut best_value = f32::NEG_INFINITY;
            for class in 0..FACE_CLASSES {
                let value = at(class, ty, tx);
                if value > best_value {
                    best_value = value;
                    best_class = class;
                }
            }
            let index = dy as usize * roi_w as usize + dx as usize;
            match best_class {
                CLASS_SKIN | CLASS_NOSE => skin_crop[index] = 1.0,
                CLASS_NECK | CLASS_NECK_L => skin_crop[index] = 1.0,
                CLASS_HAIR | CLASS_HAT => hair_crop[index] = 1.0,
                CLASS_UPPER_LIP | CLASS_LOWER_LIP => lips_crop[index] = 1.0,
                CLASS_MOUTH_INNER => mouth_crop[index] = 1.0,
                CLASS_LEFT_EYE | CLASS_RIGHT_EYE | CLASS_EYE_GLASSES => eyes_crop[index] = 1.0,
                CLASS_LEFT_BROW | CLASS_RIGHT_BROW => brows_crop[index] = 1.0,
                _ => {}
            }
            let is_head = matches!(
                best_class,
                CLASS_SKIN
                    | CLASS_NOSE
                    | CLASS_HAIR
                    | CLASS_HAT
                    | CLASS_LEFT_EYE
                    | CLASS_RIGHT_EYE
                    | CLASS_EYE_GLASSES
                    | CLASS_LEFT_BROW
                    | CLASS_RIGHT_BROW
                    | CLASS_UPPER_LIP
                    | CLASS_LOWER_LIP
                    | CLASS_MOUTH_INNER
                    | CLASS_LEFT_EAR
                    | CLASS_RIGHT_EAR
            );
            if is_head && at(best_class, ty, tx) > 0.0 {
                head_pixels += 1;
                head_prob_sum += at(best_class, ty, tx) as f64;
            }
            if matches!(best_class, CLASS_SKIN | CLASS_NOSE) {
                skin_prob_sum += at(best_class, ty, tx) as f64;
            }
            head_crop[index] = if is_head { 1.0 } else { 0.0 };
        }
    }
    let head = Mask {
        x0: x0 as i32,
        y0: y0 as i32,
        width: roi_w,
        height: roi_h,
        alpha: head_crop,
    };
    let to_mask = |alpha: Vec<f32>| Mask {
        x0: x0 as i32,
        y0: y0 as i32,
        width: roi_w,
        height: roi_h,
        alpha,
    };
    let confidence = if head_pixels > 0 {
        ((head_prob_sum + skin_prob_sum) / (2.0 * head_pixels as f64)) as f32
    } else {
        0.0
    };
    Ok(Some(FaceParsing {
        face_id: face.id,
        skin: to_mask(skin_crop),
        hair: to_mask(hair_crop),
        lips: to_mask(lips_crop),
        mouth_inner: to_mask(mouth_crop),
        eyes: to_mask(eyes_crop),
        brows: to_mask(brows_crop),
        head,
        confidence: confidence.clamp(0.0, 1.0),
        elapsed_ms: started.elapsed().as_millis(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_constants_match_celebamask_layout() {
        // 顺序取自 CelebAMask-HQ 19 类（与 face-parsing.PyTorch 一致）；
        // 曾被写成另一种经验顺序导致分区错位，真实照片可视化后修正并锁定。
        assert_eq!(FACE_CLASSES, 19);
        assert_eq!(CLASS_SKIN, 1);
        assert_eq!(CLASS_NOSE, 10);
        assert_eq!(CLASS_MOUTH_INNER, 11);
        assert_eq!(CLASS_UPPER_LIP, 12);
        assert_eq!(CLASS_LOWER_LIP, 13);
        assert_eq!(CLASS_HAIR, 17);
        assert_eq!(CLASS_HAT, 18);
    }
}
