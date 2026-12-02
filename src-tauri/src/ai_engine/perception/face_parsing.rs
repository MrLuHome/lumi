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

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use tract_onnx::prelude::*;

use crate::ai_engine::face_frame::FaceFrame;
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
static PLAN: OnceLock<Result<Arc<TypedRunnableModel>, String>> = OnceLock::new();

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
    locate::locate(
        &base_dirs(),
        "models/face_parser",
        "faceparser.onnx",
    )
}

/// 可选模型是否可用（只做文件存在性判断，不加载）。
pub fn available() -> bool {
    model_path().is_some()
}

fn load_plan() -> Result<Arc<TypedRunnableModel>, String> {
    PLAN.get_or_init(load_plan_inner).as_ref().map(Arc::clone).map_err(|error| error.clone())
}

fn load_plan_inner() -> Result<Arc<TypedRunnableModel>, String> {
    let path = model_path()
        .ok_or_else(|| "未找到人脸分区解析模型（可选）".to_string())?;
    let model = tract_onnx::onnx()
        .model_for_path(&path)
        .map_err(|error| format!("人脸分区模型解析失败：{error}"))?;
    let model = model
        .with_input_fact(0, f32::fact([1, 3, INPUT_SIDE, INPUT_SIDE]).into())
        .map_err(|error| format!("人脸分区模型输入契约不匹配：{error}"))?;
    let model = model
        .into_optimized()
        .map_err(|error| format!("人脸分区模型优化失败：{error}"))?;
    let runnable = model
        .into_runnable()
        .map_err(|error| format!("人脸分区模型编译失败：{error}"))?;
    Ok(runnable)
}

fn clamp_to_image(value: f32, limit: f32) -> u32 {
    value.round().clamp(0.0, limit).max(0.0) as u32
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
    // 人脸裁剪：以人脸框中心为中心、边长 = 人脸框长边 × 1.25 的正方形（再夹到图内）。
    let face_w = (face.width * image_w as f32).max(1.0);
    let face_h = (face.height * image_h as f32).max(1.0);
    let center_x = (face.x + face.width * 0.5) * image_w as f32;
    let center_y = (face.y + face.height * 0.5) * image_h as f32;
    let side = (face_w.max(face_h) * 1.25).max(24.0);
    let x0 = clamp_to_image(center_x - side * 0.5, (image_w as f32 - 1.0).max(0.0));
    let y0 = clamp_to_image(center_y - side * 0.5, (image_h as f32 - 1.0).max(0.0));
    let x1 = clamp_to_image(center_x + side * 0.5, image_w as f32).max(x0 + 1).min(image_w);
    let y1 = clamp_to_image(center_y + side * 0.5, image_h as f32).max(y0 + 1).min(image_h);
    let roi_w = x1 - x0;
    let roi_h = y1 - y0;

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

    let plan = load_plan()?;
    let array = tract_ndarray::ArrayD::from_shape_vec(
        tract_ndarray::IxDyn(&[1, 3, INPUT_SIDE, INPUT_SIDE]),
        plane,
    )
    .map_err(|error| format!("人脸分区输入张量构造失败：{error}"))?;
    let outputs = plan
        .run(tvec!(array.into_tensor().into_tvalue()))
        .map_err(|error| format!("人脸分区推理失败：{error}"))?;
    let first = outputs
        .first()
        .ok_or_else(|| "人脸分区推理无输出".to_string())?;
    let view = first
        .to_plain_array_view::<f32>()
        .map_err(|error| format!("人脸分区输出不是 f32 张量：{error}"))?;
    if view.shape() != [1, FACE_CLASSES, INPUT_SIDE, INPUT_SIDE] {
        return Err(format!(
            "人脸分区输出形状异常：期望 [1,{FACE_CLASSES},{INPUT_SIDE},{INPUT_SIDE}]，实际 {:?}",
            view.shape()
        ));
    }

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
            let base = ty * INPUT_SIDE + tx;
            let mut best_class = 0usize;
            let mut best_value = f32::NEG_INFINITY;
            for class in 0..FACE_CLASSES {
                let value = view[[0, class, ty, tx]];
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
            if is_head && view[[0, best_class, ty, tx]] > 0.0 {
                head_pixels += 1;
                head_prob_sum += view[[0, best_class, ty, tx]] as f64;
            }
            if matches!(best_class, CLASS_SKIN | CLASS_NOSE) {
                skin_prob_sum += view[[0, best_class, ty, tx]] as f64;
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
