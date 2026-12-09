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

use std::sync::{Arc, Mutex, OnceLock};

use ort::session::Session;
use ort::value::Tensor;

use crate::ai_engine::cache::BudgetCache;
use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::inference::ort_backend::OrtBackend;
use crate::ai_engine::model_registry::{locate, manager};
use crate::ai_engine::perception::mask::Mask;
use crate::ai_engine::skin_segmentation::onnx;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};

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

// ───────────────────────── SCHP ATR-18 整图 18 类人体解析 ─────────────────────────

const SCHP_MODEL_ID: &str = "human-parsing-schp-atr18";
const SCHP_INPUT_SIDE: usize = 512;
const SCHP_MEAN: [f32; 3] = [0.406, 0.456, 0.485];
const SCHP_STD: [f32; 3] = [0.225, 0.224, 0.229];

static SCHP_SESSION: OnceLock<Result<Mutex<Session>, String>> = OnceLock::new();
static SCHP_CACHE: OnceLock<Mutex<BudgetCache<u64, Arc<Parsing>>>> = OnceLock::new();

fn schp_cache() -> &'static Mutex<BudgetCache<u64, Arc<Parsing>>> {
    SCHP_CACHE.get_or_init(|| Mutex::new(BudgetCache::new(32 * 1024 * 1024)))
}

fn schp_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = locate::dev_base_dirs();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.to_path_buf());
            dirs.push(parent.join("resources"));
            if let Some(res) = parent.parent().map(|p| p.join("Resources")) {
                dirs.push(res.clone());
                dirs.push(res.join("resources"));
            }
        }
    }
    dirs
}

fn schp_session() -> Result<&'static Mutex<Session>, String> {
    let res = SCHP_SESSION.get_or_init(|| {
        let spec = manager::MANAGED_MODELS
            .iter()
            .find(|m| m.id == SCHP_MODEL_ID)
            .ok_or_else(|| format!("模型 {SCHP_MODEL_ID} 未在 ModelManager 中登记"))?;
        let dirs = schp_dirs();
        let rep = manager::verify_model(spec, &dirs);
        if !rep.found || !rep.is_valid() {
            return Err(rep.error.unwrap_or_else(|| format!("模型 {SCHP_MODEL_ID} 不可用")));
        }
        let path = rep
            .path
            .ok_or_else(|| format!("模型 {SCHP_MODEL_ID} 路径缺失"))?;
        let backend = OrtBackend::from_env().map_err(|e| e.to_string())?;
        let sess = backend
            .build_session(std::path::Path::new(&path), SCHP_MODEL_ID)
            .map_err(|e| e.to_string())?;
        Ok(Mutex::new(sess))
    });
    match res {
        Ok(s) => Ok(s),
        Err(e) => Err(e.clone()),
    }
}

fn schp_fingerprint(image: &Image16) -> u64 {
    let w = image.width();
    let h = image.height();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |b: u8| {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for byte in w.to_le_bytes() {
        mix(byte);
    }
    for byte in h.to_le_bytes() {
        mix(byte);
    }
    for gy in 0..16u32 {
        let y = (gy * h) / 16;
        for gx in 0..16u32 {
            let x = (gx * w) / 16;
            let p = image.get_pixel(x.min(w - 1), y.min(h - 1)).0;
            mix((p[0] >> 8) as u8);
            mix((p[1] >> 8) as u8);
            mix((p[2] >> 8) as u8);
        }
    }
    hash
}

fn resize_to_full(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; dw * dh];
    let sx_scale = sw as f32 / dw.max(1) as f32;
    let sy_scale = sh as f32 / dh.max(1) as f32;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (sh.saturating_sub(1)) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh.saturating_sub(1));
        let wy = fy - y0 as f32;
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (sw.saturating_sub(1)) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw.saturating_sub(1));
            let wx = fx - x0 as f32;
            let v00 = src[y0 * sw + x0];
            let v10 = src[y0 * sw + x1];
            let v01 = src[y1 * sw + x0];
            let v11 = src[y1 * sw + x1];
            out[y * dw + x] =
                (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy) + (v01 * (1.0 - wx) + v11 * wx) * wy;
        }
    }
    out
}

/// 使用 SCHP ATR-18（512×512，18 类）执行整图人体语义解析（带缓存）。
///
/// ATR-18 类别映射：
/// - 0: Background
/// - 1: Hat, 2: Hair → `hair`
/// - 3: Sunglasses → `others`
/// - 4: Upper-clothes, 5: Skirt, 6: Pants, 7: Dress, 8: Belt, 9/10: Shoes, 16: Bag, 17: Scarf → `clothes`
/// - 11: Face → `face_skin`
/// - 12: Left-leg, 13: Right-leg, 14: Left-arm, 15: Right-arm → `body_skin`
pub fn parse_full_body_schp(image: &Image16) -> AppResult<Option<Arc<Parsing>>> {
    let w = image.width() as usize;
    let h = image.height() as usize;
    if w < 16 || h < 16 {
        return Ok(None);
    }
    let fp = schp_fingerprint(image);
    if let Ok(mut guard) = schp_cache().lock() {
        if let Some(hit) = guard.get(&fp).cloned() {
            return Ok(Some(hit));
        }
    }
    let Ok(sess_mtx) = schp_session() else {
        return Ok(None);
    };

    let side = SCHP_INPUT_SIDE;
    let plane = side * side;
    let mut chw = vec![0.0f32; 3 * plane];
    let sx_scale = w as f32 / side as f32;
    let sy_scale = h as f32 / side as f32;
    for y in 0..side {
        let fy = ((y as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (h - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(h - 1);
        let wy = fy - y0 as f32;
        for x in 0..side {
            let fx = ((x as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (w - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let wx = fx - x0 as f32;
            let p00 = image.get_pixel(x0 as u32, y0 as u32).0;
            let p10 = image.get_pixel(x1 as u32, y0 as u32).0;
            let p01 = image.get_pixel(x0 as u32, y1 as u32).0;
            let p11 = image.get_pixel(x1 as u32, y1 as u32).0;
            let idx = y * side + x;
            for c in 0..3 {
                let v00 = p00[c] as f32 / CHANNEL_MAX;
                let v10 = p10[c] as f32 / CHANNEL_MAX;
                let v01 = p01[c] as f32 / CHANNEL_MAX;
                let v11 = p11[c] as f32 / CHANNEL_MAX;
                let val = (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy)
                    + (v01 * (1.0 - wx) + v11 * wx) * wy;
                chw[c * plane + idx] = (val - SCHP_MEAN[c]) / SCHP_STD[c];
            }
        }
    }

    let tensor = Tensor::from_array(([1usize, 3, side, side], chw))
        .map_err(|e| AppError::Task(format!("构建 SCHP 输入张量失败：{e}")))?;

    let (classes, out_h, out_w, logits) = {
        let mut guard = sess_mtx
            .lock()
            .map_err(|_| AppError::Task("SCHP 会话锁中毒".into()))?;
        let outputs = guard
            .run(ort::inputs!["pixel_values" => tensor])
            .map_err(|e| AppError::Task(format!("SCHP 推理失败：{e}")))?;
        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| AppError::Task(format!("读取 SCHP 输出失败：{e}")))?;
        if shape.len() != 4 || shape[1] < 18 {
            return Err(AppError::Task(format!("SCHP 输出形状异常：{shape:?}")));
        }
        (
            shape[1] as usize,
            shape[2] as usize,
            shape[3] as usize,
            data.to_vec(),
        )
    };

    let out_plane = out_h * out_w;
    let mut bg_s = vec![0.0f32; out_plane];
    let mut hair_s = vec![0.0f32; out_plane];
    let mut clothes_s = vec![0.0f32; out_plane];
    let mut face_s = vec![0.0f32; out_plane];
    let mut body_s = vec![0.0f32; out_plane];
    let mut others_s = vec![0.0f32; out_plane];

    for i in 0..out_plane {
        let mut max_l = f32::NEG_INFINITY;
        for c in 0..classes {
            let v = logits[c * out_plane + i];
            if v > max_l {
                max_l = v;
            }
        }
        let mut sum_e = 0.0f32;
        let mut probs = [0.0f32; 18];
        for c in 0..18 {
            let e = (logits[c * out_plane + i] - max_l).exp();
            probs[c] = e;
            sum_e += e;
        }
        let inv = if sum_e > 0.0 { 1.0 / sum_e } else { 0.0 };
        bg_s[i] = probs[0] * inv;
        hair_s[i] = (probs[1] + probs[2]) * inv;
        others_s[i] = probs[3] * inv;
        clothes_s[i] = (probs[4]
            + probs[5]
            + probs[6]
            + probs[7]
            + probs[8]
            + probs[9]
            + probs[10]
            + probs[16]
            + probs[17])
            * inv;
        face_s[i] = probs[11] * inv;
        body_s[i] = (probs[12] + probs[13] + probs[14] + probs[15]) * inv;
    }

    let bg = resize_to_full(&bg_s, out_w, out_h, w, h);
    let hair = resize_to_full(&hair_s, out_w, out_h, w, h);
    let clothes = resize_to_full(&clothes_s, out_w, out_h, w, h);
    let face_skin = resize_to_full(&face_s, out_w, out_h, w, h);
    let body_skin = resize_to_full(&body_s, out_w, out_h, w, h);
    let others = resize_to_full(&others_s, out_w, out_h, w, h);

    let fg_mean = bg.iter().map(|&b| 1.0 - b).sum::<f32>() / (w * h).max(1) as f32;
    let parsed = Arc::new(Parsing {
        x0: 0,
        y0: 0,
        width: w as u32,
        height: h as u32,
        face_skin: Mask::from_alpha(0, 0, w as u32, h as u32, face_skin),
        body_skin: Mask::from_alpha(0, 0, w as u32, h as u32, body_skin),
        hair: Mask::from_alpha(0, 0, w as u32, h as u32, hair),
        clothes: Mask::from_alpha(0, 0, w as u32, h as u32, clothes),
        background: Mask::from_alpha(0, 0, w as u32, h as u32, bg),
        others: Mask::from_alpha(0, 0, w as u32, h as u32, others),
        confidence: fg_mean.clamp(0.0, 1.0),
    });

    if let Ok(mut guard) = schp_cache().lock() {
        let bytes = parsed.face_skin.alpha.len() * std::mem::size_of::<f32>() * 6;
        guard.insert(fp, Arc::clone(&parsed), bytes.max(1));
    }
    Ok(Some(parsed))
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

    #[test]
    fn schp_atr18_parses_real_full_body_portrait() {
        let photo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("test-assets/ai-suite/body_standing_01.jpg");
        let img = crate::image_engine::decoder::decode(&photo)
            .expect("测试全身人像应可读")
            .image;
        let parsed = parse_full_body_schp(&img)
            .expect("SCHP ATR-18 推理不应报错")
            .expect("SCHP ATR-18 模型必须存在并可用");
        assert_eq!(parsed.width, img.width());
        assert_eq!(parsed.height, img.height());
        let rep = parsed.coverage_report();
        assert!(rep.clothes > 0.03, "应检出衣物区域，实际: {rep:?}");
        assert!(rep.background > 0.20, "应检出背景区域，实际: {rep:?}");
    }
}
