//! 皮肤区域蒙版。
//!
//! 几何方案（可解释、可测试）：5 个关键点建立脸部坐标系 → 额头/双颊/鼻部/下巴/颈部
//! 候选区 → 挖除眼睛、眉毛、鼻孔、嘴唇 → YCbCr 肤色似然降权 → 羽化。
//!
//! 已登记 MediaPipe Selfie Multiclass 皮肤解析权重后，`build_skin_mask` 优先走
//! `onnx` 分支（语义分割 + 几何安全网融合）；加载/推理失败一律回退几何蒙版，
//! 并把原因写入 `SkinModelStatus.reason`，不冒充 AI 分割、不静默吞掉错误。
//! 两条路径共用 `finalize_mask`（手绘、橡皮、invert、阈值），行为保持一致。

pub mod model;
pub mod onnx;

/// 皮肤语义分割模型是否真的可用。
///
/// 引擎层（`segmentation::engine`）用它区分「语义解析」与「几何近似兜底」，
/// 避免降级路径被悄悄当成 AI 结果展示。
pub fn model_available() -> bool {
    onnx::load().is_some()
}

use image::Rgba;

use crate::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use crate::error::AppResult;
use crate::image_engine::buffer::{Image16, CHANNEL_MAX};
use crate::image_engine::color::smoothstep;
use crate::image_engine::params::{ManualMask, MaskStroke};

/// 局部蒙版，只保存人脸包围盒范围内的 alpha（0..1）。
#[derive(Debug, Clone)]
pub struct SkinMask {
    pub x0: i32,
    pub y0: i32,
    pub width: u32,
    pub height: u32,
    /// 与包围盒同尺寸的 alpha。
    pub alpha: Vec<f32>,
}

impl SkinMask {
    pub fn at(&self, x: u32, y: u32) -> f32 {
        let local_x = x as i32 - self.x0;
        let local_y = y as i32 - self.y0;
        if local_x < 0
            || local_y < 0
            || local_x >= self.width as i32
            || local_y >= self.height as i32
        {
            return 0.0;
        }
        self.alpha[(local_y as u32 * self.width + local_x as u32) as usize]
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, u32, f32)> + '_ {
        self.alpha.iter().enumerate().map(move |(index, value)| {
            let local_x = index as u32 % self.width.max(1);
            let local_y = index as u32 / self.width.max(1);
            (self.x0 as u32 + local_x, self.y0 as u32 + local_y, *value)
        })
    }

    pub fn active_pixels(&self) -> usize {
        self.alpha.iter().filter(|value| **value > 0.02).count()
    }

    pub fn mean_alpha(&self) -> f32 {
        if self.alpha.is_empty() {
            0.0
        } else {
            self.alpha.iter().sum::<f32>() / self.alpha.len() as f32
        }
    }
}

/// 生成单张人脸的皮肤蒙版。`manual` 会把画笔/橡皮擦叠加到自动蒙版上。
///
/// 调用链保持不变；几何 or 模型的分派封装在本模块内部。加载/推理失败一律
/// 回退几何蒙版，绝不把异常抛给调用点（分析/渲染链不中断）。
///
/// 阶段 2 复核（2026-12）：模型分支之后统一叠加「人脸分区细化」——
/// 6 类整脸皮肤解析无法区分唇/嘴内/眼睛/眉毛/头发（A/B 实测唇部 alpha
/// 0.26–0.93，会被磨皮抹掉唇纹），而可选的 19 类人脸分区模型能精确得多。
/// 细化只乘皮肤置信度（只减不增，连续 alpha 不产生硬边），模型缺失时原样返回。
pub fn build_skin_mask(
    image: &Image16,
    face: &FaceFrame,
    manual: &ManualMask,
) -> AppResult<SkinMask> {
    let geometry = FaceGeometry::from_face(face, image.width(), image.height())?;
    let base = if onnx::load().is_some() {
        // 走感知缓存：同一张脸在参数变化时不再重跑 ONNX（阶段 0 实测推理占渲染 89%）。
        match crate::ai_engine::perception::parse_cached(image, &geometry) {
            Ok(parsing) => {
                skin_mask_from_parsing(image, &geometry, face.dense.as_ref(), &parsing, manual)
            }
            Err(error) => {
                // 原因已由 onnx 写入 LAST_FAILURE（status 会显示），这里只回退。
                eprintln!("[skin-segmentation] 模型分支失败，回退几何蒙版：{error}");
                build_mask_from_geometry(image, &geometry, face.dense.as_ref(), manual)
            }
        }
    } else {
        build_mask_from_geometry(image, &geometry, face.dense.as_ref(), manual)
    };
    Ok(refine_mask_with_face_parsing(image, face, base))
}

/// 在人脸分区（可选模型）可用时，用 19 类语义掩膜细化皮肤蒙版。
///
/// 只作用于 `parsed.head` 覆盖的范围：alpha 乘以「皮肤 ∪ 颈 ∪ 鼻 ∪ 耳」掩膜，
/// 把唇、嘴内、眼睛、眉毛、头发从可处理区里排掉；范围之外（颈部以下/身体）
/// 保持原值，因此不会把身体皮肤误删。模型缺失或解析失败时原样返回。
pub fn refine_mask_with_face_parsing(
    image: &Image16,
    face: &FaceFrame,
    base: SkinMask,
) -> SkinMask {
    use crate::ai_engine::perception::face_parsing;
    if !face_parsing::available() {
        return base;
    }
    let Ok(Some(parsed)) = face_parsing::parse_face_cached(image, face) else {
        return base;
    };
    let head = &parsed.head;
    // `parsed.skin` 已是「皮肤 ∪ 颈 − 头发/五官」的合并掩膜（见 face_parsing 模块文档）。
    let skin = &parsed.skin;
    let mut alpha = base.alpha.clone();
    let (mask_x0, mask_y0) = (base.x0, base.y0);
    let mut base_skin_count = 0usize;
    let mut kept_skin_count = 0usize;
    for row in 0..base.height {
        for column in 0..base.width {
            let x = mask_x0 + column as i32;
            let y = mask_y0 + row as i32;
            if x < 0 || y < 0 {
                continue;
            }
            let index = row as usize * base.width as usize + column as usize;
            let was_skin = base.alpha[index] > 0.5;
            if was_skin {
                base_skin_count += 1;
            }
            let (x, y) = (x as u32, y as u32);
            if head.at(x, y) <= 0.5 {
                if was_skin {
                    kept_skin_count += 1;
                }
                continue;
            }
            let fine = skin.at(x, y).clamp(0.0, 1.0);
            alpha[index] *= fine;
            if was_skin && alpha[index] > 0.5 {
                kept_skin_count += 1;
            }
        }
    }
    // 若 19 类分区把原皮肤蒙版的大部分区域误判为非皮肤（例如合成纯色图或极端遮挡），
    // 说明可选分区模型对该图失效，保留原蒙版而不是把皮肤整片清零。
    if base_skin_count > 0 && (kept_skin_count as f32 / base_skin_count as f32) < 0.35 {
        return base;
    }
    SkinMask {
        x0: base.x0,
        y0: base.y0,
        width: base.width,
        height: base.height,
        alpha,
    }
}

/// 由人类解析结果生成皮肤蒙版。
///
/// 与旧 `onnx::infer` 数学等价：`bilinear(p2+p3) == bilinear(p2)+bilinear(p3)`，
/// 区别只是概率图来自缓存的 `Parsing`，因此同一张脸不会重复推理。
fn skin_mask_from_parsing(
    image: &Image16,
    geometry: &FaceGeometry,
    dense: Option<&crate::face_intelligence::types::DenseFace>,
    parsing: &crate::ai_engine::perception::Parsing,
    manual: &ManualMask,
) -> SkinMask {
    let (x0, y0, width, height) = (parsing.x0, parsing.y0, parsing.width, parsing.height);
    let skin = parsing.skin();
    let (protect, _) = feature_protection_with_dense(geometry, dense, width, height, x0, y0);
    let mut model_alpha = vec![0f32; (width as usize) * (height as usize)];
    for (index, value) in model_alpha.iter_mut().enumerate() {
        let raw = skin.alpha.get(index).copied().unwrap_or(0.0);
        *value = (raw * protect.get(index).copied().unwrap_or(1.0)).clamp(0.0, 1.0);
    }
    let geometry_alpha = geometry_alpha(image, geometry, x0, y0, width, height);
    let mut fused = onnx::fuse_alpha(&model_alpha, &geometry_alpha);
    // 确保 geometry_alpha 兜底部分也同样服从 478 点五官/脸缘保护，不被粗椭圆漏放。
    for (index, value) in fused.iter_mut().enumerate() {
        *value = (*value * protect.get(index).copied().unwrap_or(1.0)).clamp(0.0, 1.0);
    }
    finalize_mask(
        fused,
        geometry,
        manual,
        x0,
        y0,
        width,
        height,
        image.width(),
        image.height(),
    )
}

/// 几何路径：与模型路径共用同一包围盒，保证手绘/橡皮坐标一致。
fn build_mask_from_geometry(
    image: &Image16,
    geometry: &FaceGeometry,
    dense: Option<&crate::face_intelligence::types::DenseFace>,
    manual: &ManualMask,
) -> SkinMask {
    let (x0, y0, width, height) = face_bbox(geometry, image.width(), image.height());
    let mut alpha = geometry_alpha(image, geometry, x0, y0, width, height);
    if dense.is_some() {
        let (protect, used_dense) =
            feature_protection_with_dense(geometry, dense, width, height, x0, y0);
        if used_dense {
            for (index, value) in alpha.iter_mut().enumerate() {
                *value = (*value * protect.get(index).copied().unwrap_or(1.0)).clamp(0.0, 1.0);
            }
        }
    }
    finalize_mask(
        alpha,
        geometry,
        manual,
        x0,
        y0,
        width,
        height,
        image.width(),
        image.height(),
    )
}

/// 人脸包围盒：覆盖额头到颈部，并额外留出画笔范围。
///
/// 横向半宽原为 0.98 眼距（约 1.96 眼距宽），比 YuNet 检出的脸框窄：
/// 微笑/略侧脸时颧骨与下颌最外侧会落在 ROI 外，蒙版被切出一条竖直硬边
/// （阶段 2 复核：teeth_smile_01 的 ROI 左边界 376px 穿过脸颊皮肤）。
/// 人脸宽约为 2.2–2.6 眼距，取 1.32 + 0.35 margin 后足以覆盖并落在
/// 发际线/背景上，截断不再穿过皮肤。
pub(crate) fn face_bbox(
    geometry: &FaceGeometry,
    image_width: u32,
    image_height: u32,
) -> (i32, i32, u32, u32) {
    let d = geometry.eye_distance;
    let corners = [
        geometry.from_local(-1.32, -1.62),
        geometry.from_local(1.32, -1.62),
        geometry.from_local(-1.32, 2.35),
        geometry.from_local(1.32, 2.35),
    ];
    let mut min_x = corners[0].0;
    let mut max_x = corners[0].0;
    let mut min_y = corners[0].1;
    let mut max_y = corners[0].1;
    for corner in corners.iter().skip(1) {
        min_x = min_x.min(corner.0);
        max_x = max_x.max(corner.0);
        min_y = min_y.min(corner.1);
        max_y = max_y.max(corner.1);
    }
    let margin = d * 0.35;
    let x0 = (min_x - margin).floor().max(0.0) as i32;
    let y0 = (min_y - margin).floor().max(0.0) as i32;
    let x1 = (max_x + margin).ceil().min(image_width.max(1) as f32) as i32;
    let y1 = (max_y + margin).ceil().min(image_height.max(1) as f32) as i32;
    (x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32)
}

/// 几何置信度：面部椭圆 / 颈部候选 × 五官保护 × 肤色似然 + 高光补偿。
fn geometry_alpha(
    image: &Image16,
    geometry: &FaceGeometry,
    x0: i32,
    y0: i32,
    width: u32,
    height: u32,
) -> Vec<f32> {
    let (eye_right_local, eye_left_local, nose_local, mouth_local) = feature_points(geometry);
    let mut alpha = vec![0f32; (width * height) as usize];
    for local_y in 0..height {
        for local_x in 0..width {
            let x = x0 as u32 + local_x;
            let y = y0 as u32 + local_y;
            let (u, v) = geometry.to_local(x as f32, y as f32);

            // 面部椭圆：覆盖额头、双颊、鼻、下巴。
            let radius = ((u / 0.92).powi(2) + (v / 1.58).powi(2)).sqrt();
            let face = 1.0 - smoothstep(0.80, 1.0, radius);

            // 颈部候选区：权重更低，靠肤色似然把关，避免误伤衣服。
            let neck = if v > 1.28 && v < 2.35 {
                let horizontal = 1.0 - smoothstep(0.42, 0.72, u.abs() / 0.72);
                let vertical = smoothstep(1.28, 1.58, v) * (1.0 - smoothstep(2.02, 2.35, v));
                horizontal * vertical * 0.55
            } else {
                0.0
            };
            let region = face.max(neck);
            if region <= 0.002 {
                continue;
            }

            // 五官保护：眼睛、眉毛、鼻孔、嘴唇必须接近 0。
            let eye_protect = ellipse(u, v, eye_right_local.0, eye_right_local.1, 0.30, 0.20).max(
                ellipse(u, v, eye_left_local.0, eye_left_local.1, 0.30, 0.20),
            );
            let brow_protect = ellipse(u, v, eye_right_local.0, -0.30, 0.36, 0.14).max(ellipse(
                u,
                v,
                eye_left_local.0,
                -0.30,
                0.36,
                0.14,
            ));
            let mouth_protect = ellipse(u, v, mouth_local.0, mouth_local.1, 0.44, 0.24);
            let nostril_protect = ellipse(u, v, nose_local.0, nose_local.1, 0.17, 0.12);
            let protect = 1.0
                - eye_protect
                    .max(brow_protect)
                    .max(mouth_protect)
                    .max(nostril_protect);
            if protect <= 0.01 {
                continue;
            }

            let pixel = image.get_pixel(x, y).0;
            let chroma = skin_likelihood(pixel);
            let mut value = region * protect * chroma;
            // 高光裁切补偿：曝光过度时皮肤色度被压成纯白，色度似然会整片归零。
            // 这里只用几何区域给出有上限的置信度（≤0.5），仍低于正常皮肤；
            // 且裁切区没有可处理的纹理，后续操作不会产生虚假细节。
            if face > 0.5 && v < 1.05 {
                let clipped = smoothstep(0.93, 0.985, pixel_luma(pixel));
                value = value.max(face * protect * 0.5 * clipped);
            }
            alpha[(local_y * width + local_x) as usize] = value.clamp(0.0, 1.0);
        }
    }
    alpha
}

/// 五官局部坐标（眼/鼻/嘴），几何与模型两条路径共用。
// 返回 4 个局部坐标点；就地放行类型复杂度 lint，避免为一个调用点引入别名。
#[allow(clippy::type_complexity)]
fn feature_points(geometry: &FaceGeometry) -> ((f32, f32), (f32, f32), (f32, f32), (f32, f32)) {
    let [eye_right, eye_left] = geometry.eyes;
    let eye_right_local = geometry.to_local(eye_right.0, eye_right.1);
    let eye_left_local = geometry.to_local(eye_left.0, eye_left.1);
    let nose_local = geometry.to_local(geometry.nose.0, geometry.nose.1);
    let mouth_center = (
        (geometry.mouth[0].0 + geometry.mouth[1].0) * 0.5,
        (geometry.mouth[0].1 + geometry.mouth[1].1) * 0.5,
    );
    let mouth_local = geometry.to_local(mouth_center.0, mouth_center.1);
    (eye_right_local, eye_left_local, nose_local, mouth_local)
}

/// 两条路径共用的后处理：羽化 → 手绘/橡皮 → invert → 低置信度归零。
#[allow(clippy::too_many_arguments)]
fn finalize_mask(
    mut alpha: Vec<f32>,
    geometry: &FaceGeometry,
    manual: &ManualMask,
    x0: i32,
    y0: i32,
    width: u32,
    height: u32,
    image_width: u32,
    image_height: u32,
) -> SkinMask {
    let d = geometry.eye_distance;

    // 自动蒙版羽化：半径随人脸大小变化，避免硬边。
    let feather = (d * 0.020).round().clamp(1.0, 24.0) as u32;
    box_blur_alpha(&mut alpha, width, height, feather);

    // 手动蒙版：画笔叠加、橡皮擦减去，再按羽化参数柔化。
    if manual.has_content() {
        let mut add = vec![0f32; alpha.len()];
        let mut erase = vec![0f32; alpha.len()];
        for stroke in manual.strokes.iter() {
            stamp_stroke(
                stroke,
                &mut add,
                &mut erase,
                x0,
                y0,
                width,
                height,
                image_width,
                image_height,
            );
        }
        let manual_feather = (manual.feather / 100.0 * d * 0.10).round().clamp(0.0, 32.0) as u32;
        if manual_feather > 0 {
            box_blur_alpha(&mut add, width, height, manual_feather);
            box_blur_alpha(&mut erase, width, height, manual_feather);
        }
        let strength = (manual.strength / 100.0).clamp(0.0, 1.0);
        for (index, value) in alpha.iter_mut().enumerate() {
            let added = add[index] * strength;
            let removed = erase[index] * strength;
            let combined = *value * (1.0 - removed) + added * (1.0 - *value);
            *value = combined.clamp(0.0, 1.0);
        }
    }

    if manual.invert {
        let protect = feature_protection(geometry, width, height, x0, y0);
        for (index, value) in alpha.iter_mut().enumerate() {
            *value = (1.0 - *value) * protect[index];
        }
    }

    // 软清除弱响应：≤0.05 → 0；0.05..0.16 平滑抬升；更高保持原值。
    // 不能用 smoothstep 把 0.4 的高光置信度抬到 1（会破坏「有上限」语义），
    // 也不能硬切 <0.12→0（会在羽化后留下多边形硬边）。
    for value in alpha.iter_mut() {
        let v = *value;
        if v <= 0.05 {
            *value = 0.0;
        } else if v < 0.16 {
            *value = v * smoothstep(0.05, 0.16, v);
        }
    }

    // ROI 边界收敛（V3 阶段 1，P2-1）：模型路径的 alpha 在 bbox 边界处可能仍非零
    // （`Parsing::skin` = face_skin + body_skin，颈部/脸颊向下延伸会顶到 bbox 底边），
    // 而融合只写 ROI 内 → bbox 底边/侧边可能出现一条直线接缝。
    // 只在 ROI 不贴图像边（外面还有像素）时，把边界 2px 线性收敛到 0；
    // 贴图像边的方向不收敛（外面没有像素，收敛反而会切掉可见皮肤）。
    let ramp = 2u32
        .min(width.saturating_sub(1) / 2)
        .min(height.saturating_sub(1) / 2)
        .max(1);
    let interior_left = x0 > 0;
    let interior_right = (x0 as i64 + width as i64) < image_width as i64;
    let interior_top = y0 > 0;
    let interior_bottom = (y0 as i64 + height as i64) < image_height as i64;
    for y in 0..height {
        for x in 0..width {
            let mut factor = 1.0f32;
            if interior_left && x < ramp {
                factor = factor.min((x as f32 + 0.5) / ramp as f32);
            }
            if interior_right && x >= width - ramp {
                factor = factor.min((width as f32 - x as f32 - 0.5) / ramp as f32);
            }
            if interior_top && y < ramp {
                factor = factor.min((y as f32 + 0.5) / ramp as f32);
            }
            if interior_bottom && y >= height - ramp {
                factor = factor.min((height as f32 - y as f32 - 0.5) / ramp as f32);
            }
            if factor < 1.0 {
                alpha[(y * width + x) as usize] *= factor.clamp(0.0, 1.0);
            }
        }
    }

    SkinMask {
        x0,
        y0,
        width,
        height,
        alpha,
    }
}

/// 判断 478 点稠密信息是否已覆盖精确嘴唇保护（此时无需再用 5 点粗 LipBand）。
pub fn has_dense_lip_protection(dense: &crate::face_intelligence::types::DenseFace) -> bool {
    use crate::face_intelligence::types::RegionKind;
    dense
        .regions
        .iter()
        .find(|r| r.kind == RegionKind::OuterLips)
        .is_some_and(|r| r.points.len() >= 3)
}

/// A3：优先使用 MediaPipe 478 点真实拓扑多边形构建眼/眉/唇/脸缘连续软保护；
/// 若未提供或缺少有效稠密区域，自动降级为 5 点 `feature_protection`。
pub fn feature_protection_with_dense(
    geometry: &FaceGeometry,
    dense: Option<&crate::face_intelligence::types::DenseFace>,
    width: u32,
    height: u32,
    x0: i32,
    y0: i32,
) -> (Vec<f32>, bool) {
    use crate::face_intelligence::types::RegionKind;
    let Some(dense) = dense else {
        return (feature_protection(geometry, width, height, x0, y0), false);
    };
    let img_w = geometry.width.max(1) as f32;
    let img_h = geometry.height.max(1) as f32;

    let collect_poly = |kind: RegionKind| -> Option<Vec<[f32; 2]>> {
        let region = dense.regions.iter().find(|r| r.kind == kind)?;
        let mut pts: Vec<[f32; 2]> = region
            .points
            .iter()
            .filter(|p| {
                p.x.is_finite()
                    && p.y.is_finite()
                    && (-0.5..=1.5).contains(&p.x)
                    && (-0.5..=1.5).contains(&p.y)
            })
            .map(|p| [p.x * img_w, p.y * img_h])
            .collect();
        if pts.len() < 3 {
            return None;
        }
        order_polygon_ccw(&mut pts);
        Some(pts)
    };

    let left_eye = collect_poly(RegionKind::LeftEye);
    let right_eye = collect_poly(RegionKind::RightEye);
    let left_brow = collect_poly(RegionKind::LeftEyebrow);
    let right_brow = collect_poly(RegionKind::RightEyebrow);
    let outer_lips = collect_poly(RegionKind::OuterLips);
    let inner_lips = collect_poly(RegionKind::InnerLips);
    let face_oval = collect_poly(RegionKind::FaceContour).filter(|p| p.len() >= 12);

    if left_eye.is_none() && right_eye.is_none() && outer_lips.is_none() {
        return (feature_protection(geometry, width, height, x0, y0), false);
    }

    let feature_polys: Vec<&Vec<[f32; 2]>> = [
        &left_eye,
        &right_eye,
        &left_brow,
        &right_brow,
        &outer_lips,
        &inner_lips,
    ]
    .into_iter()
    .flatten()
    .collect();

    let feather = (geometry.eye_distance * 0.045).clamp(2.0, 12.0);
    let oval_feather = (geometry.eye_distance * 0.16).clamp(8.0, 44.0);
    let (_, _, nose_local, _) = feature_points(geometry);
    let oval_max_y = face_oval
        .as_ref()
        .map(|p| p.iter().map(|pt| pt[1]).fold(f32::NEG_INFINITY, f32::max))
        .unwrap_or(f32::INFINITY);

    let mut protect = vec![1f32; (width * height) as usize];
    for local_y in 0..height {
        for local_x in 0..width {
            let px = x0 as f32 + local_x as f32;
            let py = y0 as f32 + local_y as f32;

            let mut block = 0.0f32;
            for poly in &feature_polys {
                let sd = polygon_signed_distance(px, py, poly);
                let w = if sd <= 0.0 {
                    1.0
                } else if sd < feather {
                    1.0 - smoothstep(0.0, feather, sd)
                } else {
                    0.0
                };
                block = block.max(w);
                if block >= 0.999 {
                    break;
                }
            }

            // 鼻孔局部保护仍保留（478 点鼻区是外轮廓而非鼻孔内洞）。
            let (u, v) = geometry.to_local(px, py);
            let nose_block = ellipse(u, v, nose_local.0, nose_local.1, 0.14, 0.10);
            block = block.max(nose_block);

            let mut keep = (1.0 - block).clamp(0.0, 1.0);
            // 脸缘软收束（下巴以下颈部交由 Selfie body_skin 处理，不截断）。
            if let Some(oval) = &face_oval {
                if py <= oval_max_y {
                    let sd_oval = polygon_signed_distance(px, py, oval);
                    if sd_oval > 0.0 {
                        let fade = 1.0 - smoothstep(0.0, oval_feather, sd_oval);
                        keep *= fade;
                    }
                }
            }
            protect[(local_y * width + local_x) as usize] = keep;
        }
    }
    (protect, true)
}

fn order_polygon_ccw(pts: &mut [[f32; 2]]) {
    let n = pts.len() as f32;
    let cx = pts.iter().map(|p| p[0]).sum::<f32>() / n;
    let cy = pts.iter().map(|p| p[1]).sum::<f32>() / n;
    pts.sort_by(|a, b| {
        let aa = (a[1] - cy).atan2(a[0] - cx);
        let ba = (b[1] - cy).atan2(b[0] - cx);
        aa.partial_cmp(&ba).unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// 点到闭合多边形的有符号距离：内部为负，外部为正。
fn polygon_signed_distance(px: f32, py: f32, poly: &[[f32; 2]]) -> f32 {
    let n = poly.len();
    let mut inside = false;
    let mut min_d2 = f32::INFINITY;
    let mut j = n - 1;
    for i in 0..n {
        let a = poly[i];
        let b = poly[j];
        if ((a[1] > py) != (b[1] > py))
            && (px
                < (b[0] - a[0]) * (py - a[1])
                    / ((b[1] - a[1]).abs().max(1e-6) * (b[1] - a[1]).signum())
                    + a[0])
        {
            inside = !inside;
        }
        let ex = b[0] - a[0];
        let ey = b[1] - a[1];
        let denom = ex * ex + ey * ey;
        let t = if denom > 1e-8 {
            (((px - a[0]) * ex + (py - a[1]) * ey) / denom).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = px - (a[0] + t * ex);
        let dy = py - (a[1] + t * ey);
        min_d2 = min_d2.min(dx * dx + dy * dy);
        j = i;
    }
    let dist = min_d2.sqrt();
    if inside {
        -dist
    } else {
        dist
    }
}

/// 五官保护图：眼睛/眉毛/鼻孔/嘴唇接近 0，其余为 1。
/// 皮肤精修引擎（TextureProtection）与蒙版 finalize 共用。
pub fn feature_protection(
    geometry: &FaceGeometry,
    width: u32,
    height: u32,
    x0: i32,
    y0: i32,
) -> Vec<f32> {
    let (eye_right_local, eye_left_local, nose_local, mouth_local) = feature_points(geometry);
    let mut protect = vec![1f32; (width * height) as usize];
    for local_y in 0..height {
        for local_x in 0..width {
            let x = x0 as u32 + local_x;
            let y = y0 as u32 + local_y;
            let (u, v) = geometry.to_local(x as f32, y as f32);
            let eye = ellipse(u, v, eye_right_local.0, eye_right_local.1, 0.30, 0.20).max(ellipse(
                u,
                v,
                eye_left_local.0,
                eye_left_local.1,
                0.30,
                0.20,
            ));
            let brow = ellipse(u, v, eye_right_local.0, -0.30, 0.36, 0.14).max(ellipse(
                u,
                v,
                eye_left_local.0,
                -0.30,
                0.36,
                0.14,
            ));
            let mouth = ellipse(u, v, mouth_local.0, mouth_local.1, 0.44, 0.24);
            let nose = ellipse(u, v, nose_local.0, nose_local.1, 0.17, 0.12);
            protect[(local_y * width + local_x) as usize] =
                1.0 - eye.max(brow).max(mouth).max(nose);
        }
    }
    protect
}

fn ellipse(u: f32, v: f32, center_u: f32, center_v: f32, radius_u: f32, radius_v: f32) -> f32 {
    let distance =
        (((u - center_u) / radius_u).powi(2) + ((v - center_v) / radius_v).powi(2)).sqrt();
    1.0 - smoothstep(0.72, 1.0, distance)
}

fn pixel_luma(pixel: [u16; 4]) -> f32 {
    (0.299 * pixel[0] as f32 + 0.587 * pixel[1] as f32 + 0.114 * pixel[2] as f32) / CHANNEL_MAX
}

/// YCbCr 肤色似然：不依赖固定肤色值，用色度偏离 + 亮度门限适应不同肤色。
fn skin_likelihood(pixel: [u16; 4]) -> f32 {
    let r = pixel[0] as f32 / CHANNEL_MAX;
    let g = pixel[1] as f32 / CHANNEL_MAX;
    let b = pixel[2] as f32 / CHANNEL_MAX;
    let y = pixel_luma(pixel);
    let cb = -0.168_736 * r - 0.331_264 * g + 0.5 * b + 0.5;
    let cr = 0.5 * r - 0.418_688 * g - 0.081_312 * b + 0.5;
    // 暗部噪声与低对比会让肤色色度被压缩到接近中性，
    // 在低亮度区间适度放宽容差，避免暗光人像整片漏蒙版。
    let shadow = 1.0 - smoothstep(0.25, 0.55, y);
    let scale = 1.0 + 0.30 * shadow;
    let dcb = (cb - 0.402) / (0.125 * scale);
    let dcr = (cr - 0.600) / (0.095 * scale);
    let chroma = (-(dcb * dcb + dcr * dcr)).exp();
    let luma_gate = smoothstep(0.055, 0.16, y) * (1.0 - 0.7 * smoothstep(0.955, 0.995, y));
    (chroma * luma_gate).clamp(0.0, 1.0)
}

fn stamp_stroke(
    stroke: &MaskStroke,
    add: &mut [f32],
    erase: &mut [f32],
    x0: i32,
    y0: i32,
    width: u32,
    height: u32,
    image_width: u32,
    image_height: u32,
) {
    if stroke.points.is_empty() {
        return;
    }
    let radius = (stroke.radius * image_width as f32).max(1.0);
    let step = (radius * 0.35).max(1.0);
    let target = if stroke.erase { erase } else { add };

    let mut stamp = |point: (f32, f32)| {
        let center_x = point.0 * image_width as f32;
        let center_y = point.1 * image_height as f32;
        let low_x = ((center_x - radius).floor() as i32 - x0).max(0);
        let high_x = ((center_x + radius).ceil() as i32 - x0).min(width as i32 - 1);
        let low_y = ((center_y - radius).floor() as i32 - y0).max(0);
        let high_y = ((center_y + radius).ceil() as i32 - y0).min(height as i32 - 1);
        if high_x < low_x || high_y < low_y {
            return;
        }
        for local_y in low_y..=high_y {
            for local_x in low_x..=high_x {
                let px = x0 + local_x;
                let py = y0 + local_y;
                let distance =
                    ((px as f32 - center_x).powi(2) + (py as f32 - center_y).powi(2)).sqrt();
                let falloff = 1.0 - smoothstep(0.55, 1.0, distance / radius);
                if falloff <= 0.0 {
                    continue;
                }
                let index = (local_y as u32 * width + local_x as u32) as usize;
                target[index] = target[index].max(falloff);
            }
        }
    };

    if stroke.points.len() == 1 {
        let point = stroke.points[0];
        stamp((point.x, point.y));
        return;
    }
    for pair in stroke.points.windows(2) {
        let start = (pair[0].x, pair[0].y);
        let end = (pair[1].x, pair[1].y);
        let distance = (((end.0 - start.0) * image_width as f32).powi(2)
            + ((end.1 - start.1) * image_height as f32).powi(2))
        .sqrt();
        let count = (distance / step).ceil().max(1.0) as u32;
        for index in 0..=count {
            let t = index as f32 / count as f32;
            stamp((
                start.0 + (end.0 - start.0) * t,
                start.1 + (end.1 - start.1) * t,
            ));
        }
    }
}

fn box_blur_alpha(data: &mut [f32], width: u32, height: u32, radius: u32) {
    let w = width as usize;
    let h = height as usize;
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let r = radius as usize;

    // 横向：前缀和滑动窗口。
    let mut temp = vec![0f32; data.len()];
    let mut prefix = vec![0f32; w + 1];
    for y in 0..h {
        let row = y * w;
        prefix[0] = 0.0;
        for x in 0..w {
            prefix[x + 1] = prefix[x] + data[row + x];
        }
        for x in 0..w {
            let low = x.saturating_sub(r);
            let high = (x + r).min(w - 1);
            temp[row + x] = (prefix[high + 1] - prefix[low]) / (high - low + 1) as f32;
        }
    }

    // 纵向。
    let mut prefix = vec![0f32; h + 1];
    for x in 0..w {
        prefix[0] = 0.0;
        for y in 0..h {
            prefix[y + 1] = prefix[y] + temp[y * w + x];
        }
        for y in 0..h {
            let low = y.saturating_sub(r);
            let high = (y + r).min(h - 1);
            data[y * w + x] = (prefix[high + 1] - prefix[low]) / (high - low + 1) as f32;
        }
    }
}

/// 多张脸重叠时按最近脸中心划分归属，避免同一像素被两套参数重复处理。
pub fn apply_ownership(masks: &mut [SkinMask], centers: &[(f32, f32)]) {
    if masks.len() <= 1 {
        return;
    }
    for (index, mask) in masks.iter_mut().enumerate() {
        let width = mask.width as usize;
        for position in 0..mask.alpha.len() {
            if mask.alpha[position] <= 0.0 {
                continue;
            }
            let x = mask.x0 + (position % width) as i32;
            let y = mask.y0 + (position / width) as i32;
            let mut nearest = index;
            let mut best = f32::MAX;
            for (other, center) in centers.iter().enumerate() {
                let distance = (x as f32 - center.0).powi(2) + (y as f32 - center.1).powi(2);
                if distance < best {
                    best = distance;
                    nearest = other;
                }
            }
            if nearest != index {
                mask.alpha[position] = 0.0;
            }
        }
        // 归属切割是硬 Voronoi 边：切割后再软清除+羽化，避免直线接缝。
        let feather = ((mask.width.max(mask.height) as f32 * 0.012).round() as u32).clamp(2, 12);
        box_blur_alpha(&mut mask.alpha, mask.width, mask.height, feather);
        for value in mask.alpha.iter_mut() {
            let v = *value;
            if v <= 0.05 {
                *value = 0.0;
            } else if v < 0.16 {
                *value = v * smoothstep(0.05, 0.16, v);
            }
        }
    }
}

/// 生成用于“显示蒙版”的叠加图：原图压暗，蒙版区域显示为青绿色。
pub fn visualization(image: &Image16, masks: &[SkinMask], invert: bool) -> Image16 {
    let mut output = image.clone();
    for (x, y, alpha) in masks.iter().flat_map(|mask| mask.iter()) {
        if x >= output.width() || y >= output.height() {
            continue;
        }
        let value = if invert { 1.0 - alpha } else { alpha };
        if value <= 0.01 {
            continue;
        }
        let pixel = output.get_pixel(x, y).0;
        let dim = 0.25;
        let tint = [0.1, 0.85, 0.72];
        let mixed = [
            pixel[0] as f32 * (1.0 - value) * dim + tint[0] * value * CHANNEL_MAX,
            pixel[1] as f32 * (1.0 - value) * dim + tint[1] * value * CHANNEL_MAX,
            pixel[2] as f32 * (1.0 - value) * dim + tint[2] * value * CHANNEL_MAX,
        ];
        output.put_pixel(
            x,
            y,
            Rgba([
                mixed[0].clamp(0.0, CHANNEL_MAX) as u16,
                mixed[1].clamp(0.0, CHANNEL_MAX) as u16,
                mixed[2].clamp(0.0, CHANNEL_MAX) as u16,
                pixel[3],
            ]),
        );
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::face_frame::{FaceFrame, NormPoint};
    use image::Rgba;

    fn skin_image(width: u32, height: u32) -> Image16 {
        Image16::from_pixel(
            width,
            height,
            Rgba([214 * 257, 170 * 257, 140 * 257, 65535]),
        )
    }

    /// 直接走几何路径：这些单测验证的是几何蒙版本身的性质，
    /// 模型分支由 `tests/beauty_skin_model.rs` 单独覆盖。
    fn geometry_mask(image: &Image16, face: &FaceFrame, manual: &ManualMask) -> SkinMask {
        let geometry = FaceGeometry::from_face(face, image.width(), image.height()).unwrap();
        build_mask_from_geometry(image, &geometry, None, manual)
    }

    fn frame(width: u32, height: u32) -> FaceFrame {
        let d = width as f32 * 0.2;
        let center_x = width as f32 * 0.5;
        let center_y = height as f32 * 0.4;
        let to_norm = |x: f32, y: f32| NormPoint {
            x: x / width as f32,
            y: y / height as f32,
        };
        FaceFrame {
            id: 0,
            uuid: String::new(),
            score: 0.95,
            x: (center_x - d * 1.6) / width as f32,
            y: (center_y - d * 1.4) / height as f32,
            width: d * 3.2 / width as f32,
            height: d * 3.6 / height as f32,
            landmarks: vec![
                to_norm(center_x - d * 0.5, center_y),
                to_norm(center_x + d * 0.5, center_y),
                to_norm(center_x, center_y + d * 0.55),
                to_norm(center_x - d * 0.35, center_y + d * 0.95),
                to_norm(center_x + d * 0.35, center_y + d * 0.95),
            ],
            dense: None,
            level3: None,
        }
    }

    #[test]
    fn mask_covers_skin_and_excludes_eyes_and_mouth() {
        let image = skin_image(400, 400);
        let face = frame(400, 400);
        let mask = geometry_mask(&image, &face, &ManualMask::default());
        let geometry = FaceGeometry::from_face(&face, 400, 400).unwrap();

        let forehead = geometry.from_local(0.0, -0.85);
        let cheek = geometry.from_local(0.45, 0.35);
        assert!(
            mask.at(forehead.0 as u32, forehead.1 as u32) > 0.5,
            "额头必须在皮肤蒙版内"
        );
        assert!(
            mask.at(cheek.0 as u32, cheek.1 as u32) > 0.5,
            "脸颊必须在皮肤蒙版内"
        );

        for (eye_x, eye_y) in geometry.eyes {
            assert!(
                mask.at(eye_x as u32, eye_y as u32) < 0.05,
                "眼睛区域必须被排除"
            );
        }
        let mouth = geometry.from_local(0.0, 0.95);
        assert!(
            mask.at(mouth.0 as u32, mouth.1 as u32) < 0.05,
            "嘴唇区域必须被排除"
        );
    }

    #[test]
    fn shadowed_desaturated_skin_stays_in_mask() {
        // 暗光下人像的肤色色度被压缩：仍应得到中等以上置信度，
        // 而不是因为偏离标准肤色中心被整片丢弃。
        let image = Image16::from_pixel(400, 400, Rgba([100 * 257, 88 * 257, 82 * 257, 65535]));
        let face = frame(400, 400);
        let mask = geometry_mask(&image, &face, &ManualMask::default());
        let geometry = FaceGeometry::from_face(&face, 400, 400).unwrap();

        let cheek = geometry.from_local(0.45, 0.35);
        assert!(
            mask.at(cheek.0 as u32, cheek.1 as u32) > 0.4,
            "暗光肤色应保留足够置信度"
        );
    }

    #[test]
    fn clipped_highlight_keeps_bounded_geometry_confidence() {
        // 过曝到纯白的皮肤没有色度信息：几何区域内保留有限置信度，
        // 但不得超过 0.5，且人脸以外的白色区域必须为 0。
        let image = Image16::from_pixel(400, 400, Rgba([65535, 65535, 65535, 65535]));
        let face = frame(400, 400);
        let mask = geometry_mask(&image, &face, &ManualMask::default());
        let geometry = FaceGeometry::from_face(&face, 400, 400).unwrap();

        let forehead = geometry.from_local(0.0, -0.85);
        let value = mask.at(forehead.0 as u32, forehead.1 as u32);
        assert!(
            value > 0.3 && value <= 0.55,
            "裁切高光应保留有上限的几何置信度，实际 {value}"
        );
        assert!(mask.at(4, 4) < 0.05, "人脸外的白色背景不得进入蒙版");
    }

    #[test]
    fn mask_edges_are_feathered() {
        let image = skin_image(400, 400);
        let face = frame(400, 400);
        let mask = geometry_mask(&image, &face, &ManualMask::default());
        let soft = mask
            .alpha
            .iter()
            .filter(|value| **value > 0.03 && **value < 0.9)
            .count();
        assert!(soft > 200, "羽化边缘应存在大量中间值，实际 {soft}");
    }

    #[test]
    fn model_fusion_boosts_cheeks_but_keeps_eyes_and_mouth_protected() {
        // 模拟模型在脸颊给出高皮肤置信度、但把眼睛也误判为皮肤：
        // 五官保护 × max 融合后，脸颊覆盖提升而眼睛/嘴唇仍接近 0。
        let image = skin_image(400, 400);
        let face = frame(400, 400);
        let geometry = FaceGeometry::from_face(&face, 400, 400).unwrap();
        let (x0, y0, width, height) = face_bbox(&geometry, 400, 400);
        let protect = feature_protection(&geometry, width, height, x0, y0);
        let geometry_alpha = geometry_alpha(&image, &geometry, x0, y0, width, height);

        let index_of = |point: (f32, f32)| -> usize {
            ((point.1 as i32 - y0).max(0) as u32 * width + (point.0 as i32 - x0).max(0) as u32)
                as usize
        };
        let cheek = index_of(geometry.from_local(0.45, 0.35));
        let eye = index_of(geometry.eyes[0]);
        let mouth = index_of(geometry.from_local(0.0, 0.95));

        let mut model_alpha = vec![0.95f32; (width * height) as usize];
        for (value, protection) in model_alpha.iter_mut().zip(&protect) {
            *value *= protection;
        }
        let fused = onnx::fuse_alpha(&model_alpha, &geometry_alpha);

        assert!(fused[cheek] >= 0.9, "模型路径应提升脸颊覆盖");
        assert!(fused[eye] < 0.1, "模型误判眼睛时必须由五官保护兜底");
        assert!(fused[mouth] < 0.1, "模型误判嘴唇时必须由五官保护兜底");
    }

    #[test]
    fn manual_brush_adds_and_eraser_removes() {
        let image = skin_image(400, 400);
        let face = frame(400, 400);
        let geometry = FaceGeometry::from_face(&face, 400, 400).unwrap();
        let point = geometry.from_local(0.0, 0.2);

        let brush = ManualMask {
            enabled: true,
            invert: false,
            feather: 0.0,
            strength: 100.0,
            strokes: vec![MaskStroke {
                erase: false,
                radius: 0.05,
                points: vec![crate::image_engine::params::MaskPoint {
                    x: point.0 / 400.0,
                    y: point.1 / 400.0,
                }],
            }],
        };
        let painted = geometry_mask(&image, &face, &brush);
        assert!(painted.at(point.0 as u32, point.1 as u32) > 0.9);

        let mut eraser = brush.clone();
        eraser.strokes[0].erase = true;
        let erased = geometry_mask(&image, &face, &eraser);
        assert!(erased.at(point.0 as u32, point.1 as u32) < 0.1);
    }
}
