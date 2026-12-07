//! 第四轮：面部塑形引擎。
//!
//! 管线位置：美肤之后、调色之前。输入是已经完成美肤的图像、稳定人脸 ID、
//! 5 点关键点与每张脸的塑形参数；输出是真实改变像素的结果 + 质量报告。
//!
//! 能力边界（重要）：
//! - 没有打包任何 68/106 点稠密关键点权重；
//! - 网格 = 脸型轮廓环（框级近似）+ 真实锚点（双眼/鼻尖/嘴角）；
//! - 眼睑、唇轮廓、鼻翼等需要稠密轮廓的参数在 UI 中禁用并提示；
//! - 所有变形限制在脸部椭圆内，外圈控制点固定，背景不会被弯曲。

pub mod ai_slim;
pub mod blending;
pub mod boundary;
pub mod contour;
pub mod deformation;
pub mod face_mesh;
pub mod identity;
pub mod landmark;
pub mod landmarker;
pub mod mask;
pub mod mesh;
pub mod operations;
pub mod presets;
pub mod quality;
pub mod triangulation;
pub mod warp;

use std::time::Instant;

use serde::Serialize;

use crate::ai_engine::face_frame::FaceFrame;
use crate::error::AppResult;
use crate::face_intelligence::quality::Level3Gate;
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::FaceReshape;

use self::boundary::AlphaRegion;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisabledParam {
    pub key: &'static str,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReshapeCapability {
    pub source: &'static str,
    pub dense_landmarks: bool,
    pub supported: Vec<&'static str>,
    pub disabled: Vec<DisabledParam>,
    pub note: &'static str,
}

/// 当前真实能力。UI 与报告都使用这一份描述，避免“面板有滑杆但算法没实现”。
pub fn capability() -> ReshapeCapability {
    ReshapeCapability {
        source: "yunet-5",
        dense_landmarks: false,
        supported: vec![
            "face.slim",
            "face.left",
            "face.right",
            "face.jaw",
            "face.cheekbone",
            "face.width",
            "face.length",
            "face.balance",
            "manual.push",
            "manual.pull",
            "manual.zoomIn",
            "manual.zoomOut",
            "manual.protect",
            "manual.restore",
        ],
        disabled: vec![
            DisabledParam {
                key: "eyes.*",
                reason: "LEVEL 3：需要通过质量验证的稠密眼睑轮廓；当前人脸未解锁",
            },
            DisabledParam {
                key: "eyes.corner",
                reason: "眼角需要稠密眼睑轮廓；当前人脸未解锁",
            },
            DisabledParam {
                key: "nose.*",
                reason: "LEVEL 3：需要稠密鼻部轮廓；当前人脸未解锁",
            },
            DisabledParam {
                key: "nose.alar",
                reason: "鼻翼宽度需要稠密鼻孔/鼻翼关键点；当前人脸未解锁",
            },
            DisabledParam {
                key: "nose.height",
                reason: "鼻梁视觉高度属于光影修饰，本轮不做几何变形",
            },
            DisabledParam {
                key: "mouth.*",
                reason: "LEVEL 3：需要稠密唇轮廓；当前人脸未解锁",
            },
            DisabledParam {
                key: "mouth.upper",
                reason: "上唇厚度需要上下唇轮廓线；当前人脸未解锁",
            },
            DisabledParam {
                key: "mouth.lower",
                reason: "下唇厚度需要上下唇轮廓线；当前人脸未解锁",
            },
            DisabledParam {
                key: "mouth.symmetry",
                reason: "唇形对称性需要完整唇轮廓；当前人脸未解锁",
            },
            DisabledParam {
                key: "chin.*",
                reason: "LEVEL 3：需要通过质量验证的下巴轮廓链；当前人脸未解锁",
            },
            DisabledParam {
                key: "chin.point",
                reason: "下巴尖度需要下巴轮廓链，当前只开放长度/宽度/下颌线",
            },
        ],
        note: "LEVEL 1 手动变形 + LEVEL 2 轮廓级调整常驻；LEVEL 3 由每张脸的 AI 稠密关键点实测门控决定，未达标时滑杆禁用并显示原因。",
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaceReshapeReport {
    pub face_id: u32,
    pub source: String,
    pub dense_landmarks: bool,
    pub confidence: f32,
    pub auto_scale: f32,
    pub control_points: usize,
    pub triangles: usize,
    pub flipped_triangles: usize,
    pub min_area_ratio: f32,
    pub max_area_ratio: f32,
    pub max_displacement_ratio: f32,
    /// 最终采用的**全局**强度系数。局部回退只降低个别控制点，不改变该值；
    /// 受影响点数见 `damped_points`，明细见 `notes` 的「强度来源链」。
    pub applied_scale: f32,
    /// 是否有整体（全局）降强度、低置信度降强度或拒绝。局部回退不算整体降级，
    /// 因为它只影响个别控制点，用户观感不变，明细通过 `damped_points`/`notes` 暴露。
    pub degraded: bool,
    /// 质量门局部回退涉及的控制点数（0 表示全部控制点保持请求强度）。
    pub damped_points: usize,
    /// 局部回退后最低的单个控制点强度系数（1 表示没有局部回退）。
    pub min_local_scale: f32,
    pub mesh_version: u32,
    pub warped_pixels: u32,
    pub elapsed_ms: f32,
    pub notes: Vec<String>,
}

struct Candidate {
    face_id: u32,
    landmarks: landmark::LandmarkSet,
    mesh: mesh::ControlMesh,
    quality: quality::QualityReport,
    region: AlphaRegion,
    params: FaceReshape,
    elapsed: f32,
    dense_source: Option<String>,
    dense_used: bool,
    gate_note: Option<String>,
}

/// LEVEL 3 不再由全局开关决定：每张脸根据 `FaceFrame.level3` 的实测门控
/// 逐项清零未解锁的参数，避免“滑杆能拖动但算法不生效”的假解锁。
fn sanitize(entry: &FaceReshape, gate: Option<&Level3Gate>) -> FaceReshape {
    let mut output = entry.clone();
    let enabled = |pick: fn(&Level3Gate) -> bool| gate.map(pick).unwrap_or(false);
    if !enabled(|value| value.eyes.enabled) {
        output.eyes = Default::default();
    }
    if !enabled(|value| value.nose.enabled) {
        output.nose = Default::default();
    }
    if !enabled(|value| value.mouth.enabled) {
        output.mouth = Default::default();
    }
    if !enabled(|value| value.chin.enabled) {
        output.chin = Default::default();
    }
    output
}

/// 对一张图里的所有人脸依次塑形。每张脸只改自己的椭圆区域，
/// 参数按稳定 face_uuid 匹配（旧数据回退 face_id）；检测顺序变化不会错配。
pub fn apply_face_reshape(
    image: &mut Image16,
    faces: &[FaceFrame],
    params: &[FaceReshape],
    cancel: &CancelToken,
) -> AppResult<Vec<FaceReshapeReport>> {
    let mut scratch = faces.to_vec();
    apply_face_reshape_aligned(image, &mut scratch, params, cancel)
}

/// A4：执行面部塑形并同步把 `faces`（5 点锚点、478 点稠密区域、人脸框）
/// 前向映射到变形后坐标系，保证下游追色/皮肤保护锐化使用一致的坐标。
pub fn apply_face_reshape_aligned(
    image: &mut Image16,
    faces: &mut [FaceFrame],
    params: &[FaceReshape],
    cancel: &CancelToken,
) -> AppResult<Vec<FaceReshapeReport>> {
    let mut reports = Vec::new();
    if params.is_empty() {
        return Ok(reports);
    }

    let mut candidates: Vec<(usize, Candidate)> = Vec::new();
    for (face_idx, face) in faces.iter().enumerate() {
        let Some(entry) = params.iter().find(|entry| {
            (!entry.face_uuid.is_empty() && entry.face_uuid == face.uuid)
                || entry.face_id == face.id
        }) else {
            continue;
        };
        if !entry.enabled || !entry.is_active() {
            continue;
        }
        let gate = face.level3.as_ref();
        let requested_level3 = !entry.eyes.is_neutral()
            || !entry.nose.is_neutral()
            || !entry.mouth.is_neutral()
            || !entry.chin.is_neutral();
        let level3_unlocked = gate.map(|value| value.any_enabled()).unwrap_or(false);
        let gate_note = requested_level3 && !level3_unlocked;
        let entry = sanitize(entry, gate);
        cancel.check()?;
        let started = Instant::now();
        let landmarks = match landmark::analyze(face, image.width(), image.height()) {
            Ok(value) => value,
            Err(error) => {
                reports.push(FaceReshapeReport {
                    face_id: face.id,
                    source: "yunet-5".into(),
                    dense_landmarks: false,
                    confidence: 0.0,
                    auto_scale: 0.0,
                    control_points: 0,
                    triangles: 0,
                    flipped_triangles: 0,
                    min_area_ratio: 1.0,
                    max_area_ratio: 1.0,
                    max_displacement_ratio: 0.0,
                    applied_scale: 0.0,
                    degraded: true,
                    damped_points: 0,
                    min_local_scale: 1.0,
                    mesh_version: mesh::MESH_VERSION,
                    warped_pixels: 0,
                    elapsed_ms: started.elapsed().as_secs_f32() * 1000.0,
                    notes: vec![error.to_string()],
                });
                continue;
            }
        };

        // 未解锁时稠密数据完全不参与网格构建：不是“有数据但不用”，
        // 而是从控制点层面就退回 5 点能力，避免锁定状态产生隐性差异。
        let dense = face.dense.as_ref().filter(|_| level3_unlocked);
        let dense_used = dense.is_some();
        let mut mesh = (*face_mesh::build_cached(&landmarks.geometry, &entry, dense)).clone();
        // 低置信度先整体降强度，再做质量检查，避免“勉强可用”的极端参数。
        deformation::scale_targets(&mut mesh.points, landmarks.auto_scale);
        let quality = quality::stabilize(&mut mesh, quality::MAX_FACE_DISPLACEMENT_RATIO);
        // 拒绝/降级必须留下可追溯的真实门限与实测值：只打印 min_area_ratio 与
        // MIN_AREA_RATIO 的关系，不再用「拉伸倍数」掩盖真正的失败原因。
        if quality.degraded {
            eprintln!(
                "face_reshape[质量门] 人脸 #{} 触发：applied_scale={:.3}（全局），局部回退 {} 点（最低 {:.0}%）；实测 min_area_ratio={:.3}（下限 {:.2}）、max_area_ratio={:.3}（上限 {:.2}）、maxDisplacementRatio={:.3}（上限 {:.2}）、翻转 {}",
                face.id,
                quality.applied_scale,
                quality.damped_points,
                quality.min_local_scale * 100.0,
                quality.min_area_ratio,
                quality::MIN_AREA_RATIO,
                quality.max_area_ratio,
                quality::MAX_AREA_RATIO,
                quality.max_displacement_ratio,
                quality::MAX_FACE_DISPLACEMENT_RATIO,
                quality.flipped_triangles,
            );
            for note in &quality.notes {
                eprintln!("face_reshape[质量门]   {note}");
            }
        }
        let Some(region) =
            boundary::build_region(&landmarks.geometry, image.width(), image.height())
        else {
            continue;
        };
        candidates.push((
            face_idx,
            Candidate {
                face_id: face.id,
                landmarks,
                mesh,
                quality,
                region,
                params: entry,
                elapsed: started.elapsed().as_secs_f32() * 1000.0,
                dense_source: if dense_used {
                    dense.map(|value| value.provider_id.clone())
                } else {
                    None
                },
                dense_used,
                gate_note: gate_note.then(|| {
                    gate.map(|value| value.summary.clone())
                        .unwrap_or_else(|| "当前人脸没有可用的稠密关键点".into())
                }),
            },
        ));
    }

    if candidates.is_empty() {
        return Ok(reports);
    }

    let mut regions: Vec<AlphaRegion> = candidates
        .iter()
        .map(|(_, entry)| entry.region.clone())
        .collect();
    boundary::apply_ownership(&mut regions);

    for ((face_idx, candidate), region) in candidates.into_iter().zip(regions) {
        cancel.check()?;
        let warp_started = Instant::now();
        let rect = region.rect;
        let original_roi = copy_roi(image, rect);
        let mut warped_pixels = 0u32;
        let mut extra_notes = Vec::new();

        if candidate.mesh.max_displacement() > 0.01 {
            // 变形前的 pristine 快照：warp 反向映射必须从快照采样，
            // 否则行序/三角覆盖会读到已写入的变形像素（方块/梳纹/鬼影）。
            let source = image.clone();
            let stats = warp::warp_mesh(image, &source, &candidate.mesh, &region, cancel)?;
            warped_pixels += stats.pixels;
            deform_frame_with_mesh(
                &mut faces[face_idx],
                &candidate.mesh,
                image.width(),
                image.height(),
            );
        }

        if candidate.params.manual.enabled && !candidate.params.manual.strokes.is_empty() {
            if let Some(effect) = operations::manual::build(
                &candidate.params.manual.strokes,
                image.width(),
                image.height(),
                candidate.landmarks.geometry.eye_distance,
            ) {
                let stats =
                    operations::manual::apply(image, &effect, &region, &original_roi, cancel)?;
                warped_pixels += stats.pixels;
                extra_notes.push(format!(
                    "手动笔触 {} 笔，最大位移 {:.1}px",
                    candidate.params.manual.strokes.len(),
                    stats.max_displacement
                ));
            }
        }

        let mut notes = candidate.landmarks.notes.clone();
        notes.extend(candidate.quality.notes.iter().cloned());
        notes.extend(extra_notes);
        if let Some(note) = &candidate.gate_note {
            notes.push(format!("LEVEL 3 参数已忽略：{note}"));
        }
        if candidate.dense_used {
            notes.push(format!(
                "网格已使用 {} 的稠密轮廓（{} 个控制点）",
                candidate.dense_source.as_deref().unwrap_or("AI Provider"),
                candidate.mesh.points.len()
            ));
        }
        if candidate.quality.applied_scale <= 0.0 && warped_pixels == 0 {
            notes.push("参数超出安全范围，本次未改变像素".into());
        }

        reports.push(FaceReshapeReport {
            face_id: candidate.face_id,
            source: candidate
                .dense_source
                .clone()
                .unwrap_or_else(|| candidate.landmarks.source.id().to_string()),
            dense_landmarks: candidate.dense_used,
            confidence: candidate.landmarks.confidence,
            auto_scale: candidate.landmarks.auto_scale,
            control_points: candidate.mesh.points.len(),
            triangles: candidate.mesh.triangles.len(),
            flipped_triangles: candidate.quality.flipped_triangles,
            min_area_ratio: candidate.quality.min_area_ratio,
            max_area_ratio: candidate.quality.max_area_ratio,
            max_displacement_ratio: candidate.quality.max_displacement_ratio,
            applied_scale: candidate.quality.applied_scale,
            degraded: candidate.quality.applied_scale < 0.999
                || candidate.landmarks.auto_scale < 0.999,
            damped_points: candidate.quality.damped_points,
            min_local_scale: candidate.quality.min_local_scale,
            mesh_version: candidate.mesh.version,
            warped_pixels,
            elapsed_ms: candidate.elapsed + warp_started.elapsed().as_secs_f32() * 1000.0,
            notes,
        });
    }

    Ok(reports)
}

fn deform_point_in_mesh(mesh: &mesh::ControlMesh, px: f32, py: f32) -> [f32; 2] {
    for tri in &mesh.triangles {
        let a = mesh.points[tri[0]].from;
        let b = mesh.points[tri[1]].from;
        let c = mesh.points[tri[2]].from;
        let denom = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
        if denom.abs() < 1e-6 {
            continue;
        }
        let w0 = ((b[1] - c[1]) * (px - c[0]) + (c[0] - b[0]) * (py - c[1])) / denom;
        let w1 = ((c[1] - a[1]) * (px - c[0]) + (a[0] - c[0]) * (py - c[1])) / denom;
        let w2 = 1.0 - w0 - w1;
        if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
            let ta = mesh.points[tri[0]].to;
            let tb = mesh.points[tri[1]].to;
            let tc = mesh.points[tri[2]].to;
            return [
                w0 * ta[0] + w1 * tb[0] + w2 * tc[0],
                w0 * ta[1] + w1 * tb[1] + w2 * tc[1],
            ];
        }
    }
    [px, py]
}

fn deform_frame_with_mesh(face: &mut FaceFrame, mesh: &mesh::ControlMesh, width: u32, height: u32) {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    for pt in &mut face.landmarks {
        let mapped = deform_point_in_mesh(mesh, pt.x * w, pt.y * h);
        pt.x = (mapped[0] / w).clamp(0.0, 1.0);
        pt.y = (mapped[1] / h).clamp(0.0, 1.0);
    }
    if let Some(dense) = &mut face.dense {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for region in &mut dense.regions {
            for pt in &mut region.points {
                let mapped = deform_point_in_mesh(mesh, pt.x * w, pt.y * h);
                pt.x = (mapped[0] / w).clamp(0.0, 1.0);
                pt.y = (mapped[1] / h).clamp(0.0, 1.0);
                min_x = min_x.min(pt.x);
                min_y = min_y.min(pt.y);
                max_x = max_x.max(pt.x);
                max_y = max_y.max(pt.y);
            }
        }
        if min_x.is_finite() && max_x > min_x && max_y > min_y {
            face.x = min_x;
            face.y = min_y;
            face.width = max_x - min_x;
            face.height = max_y - min_y;
        }
    }
}

fn copy_roi(image: &Image16, rect: boundary::Rect) -> Vec<u16> {
    let mut output = Vec::with_capacity(rect.width as usize * rect.height as usize * 4);
    for y in rect.y0..rect.y0 + rect.height as i32 {
        for x in rect.x0..rect.x0 + rect.width as i32 {
            output.extend_from_slice(&image.get_pixel(x as u32, y as u32).0);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::face_frame::NormPoint;
    use crate::image_engine::params::MaskPoint;
    use crate::image_engine::params::{FaceReshape, FaceShape, WarpMode, WarpStroke};
    use image::Rgba;

    fn face(id: u32, center_x: f32) -> FaceFrame {
        FaceFrame {
            id,
            uuid: String::new(),
            score: 0.95,
            x: center_x - 0.18,
            y: 0.25,
            width: 0.36,
            height: 0.36,
            landmarks: vec![
                NormPoint {
                    x: center_x - 0.06,
                    y: 0.40,
                },
                NormPoint {
                    x: center_x + 0.06,
                    y: 0.40,
                },
                NormPoint {
                    x: center_x,
                    y: 0.50,
                },
                NormPoint {
                    x: center_x - 0.05,
                    y: 0.58,
                },
                NormPoint {
                    x: center_x + 0.05,
                    y: 0.58,
                },
            ],
            dense: None,
            level3: None,
        }
    }

    fn photo() -> Image16 {
        Image16::from_fn(240, 240, |x, y| {
            Rgba([(x * 180) as u16, (y * 180) as u16, 30_000, 65535])
        })
    }

    #[test]
    fn slim_really_changes_pixels_inside_face() {
        let mut image = photo();
        let before = image.clone();
        let params = vec![FaceReshape {
            face: FaceShape {
                slim: 100.0,
                jaw: 80.0,
                ..Default::default()
            },
            ..FaceReshape::new(1)
        }];
        let reports = apply_face_reshape(
            &mut image,
            &[face(1, 0.5)],
            &params,
            &CancelToken::default(),
        )
        .unwrap();
        assert_eq!(reports.len(), 1);
        assert!(reports[0].warped_pixels > 100);
        assert_eq!(reports[0].source, "yunet-5");
        assert!(!reports[0].dense_landmarks);
        let changed = image
            .pixels()
            .zip(before.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 200);
    }

    #[test]
    fn background_pixels_are_untouched() {
        let mut image = photo();
        let before = image.clone();
        let params = vec![FaceReshape {
            face: FaceShape {
                slim: 100.0,
                length: 100.0,
                ..Default::default()
            },
            ..FaceReshape::new(1)
        }];
        apply_face_reshape(
            &mut image,
            &[face(1, 0.5)],
            &params,
            &CancelToken::default(),
        )
        .unwrap();
        for y in 0..240u32 {
            for x in 0..240u32 {
                if x < 20 || y < 20 || x > 220 || y > 220 {
                    assert_eq!(image.get_pixel(x, y), before.get_pixel(x, y));
                }
            }
        }
    }

    #[test]
    fn manual_push_moves_pixels_and_restore_works() {
        let mut image = photo();
        let before = image.clone();
        let params = vec![FaceReshape {
            manual: crate::image_engine::params::ManualWarp {
                enabled: true,
                strokes: vec![WarpStroke {
                    mode: WarpMode::Push,
                    radius: 0.06,
                    strength: 100.0,
                    feather: 80.0,
                    points: vec![MaskPoint { x: 0.45, y: 0.5 }, MaskPoint { x: 0.55, y: 0.5 }],
                }],
            },
            ..FaceReshape::new(1)
        }];
        let reports = apply_face_reshape(
            &mut image,
            &[face(1, 0.5)],
            &params,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(reports[0].warped_pixels > 50);
        assert_ne!(image.get_pixel(120, 120), before.get_pixel(120, 120));
    }

    #[test]
    fn inactive_or_disabled_params_are_noops() {
        let mut image = photo();
        let before = image.clone();
        let mut params = vec![FaceReshape {
            face: FaceShape {
                slim: 100.0,
                ..Default::default()
            },
            ..FaceReshape::new(1)
        }];
        params[0].enabled = false;
        let reports = apply_face_reshape(
            &mut image,
            &[face(1, 0.5)],
            &params,
            &CancelToken::default(),
        )
        .unwrap();
        assert!(reports.is_empty());
        assert_eq!(image.into_raw(), before.into_raw());
    }

    #[test]
    fn cap_scale_is_full_for_good_face() {
        let report = capability();
        assert!(!report.dense_landmarks);
        assert!(report
            .disabled
            .iter()
            .any(|entry| entry.key == "mouth.upper"));
        assert!(!report.supported.is_empty());
    }
}
