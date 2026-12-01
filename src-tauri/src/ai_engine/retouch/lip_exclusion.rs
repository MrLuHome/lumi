//! 唇部排除：把嘴/唇从皮肤处理权重中剔除（阶段 B 修复「嘴部误纳入」）。
//!
//! # 根因（阶段 0 实测）
//!
//! 阶段 0 审计中五官蒙版权重为：眼 0.00、鼻 0.00（正确排除）、**嘴 0.75–0.89**
//! （错误）。诊断测试定位到两层原因：
//!
//! 1. 语义分割只有 6 类（Selfie Multiclass），把唇判定为 `face_skin`
//!    （实测 Parsing face_skin ≈ 0.92），阶段 A 报告已声明 6 类分割**不是** Face Parsing，
//!    没有嘴唇类别；
//! 2. 几何保护 `skin_segmentation::feature_protection` 的嘴部椭圆半径 (0.44, 0.24) 以
//!    两嘴角中点为圆心，而 YuNet 的嘴角关键点约在 |u|≈0.5–0.6、v≈1.44 处，恰好落在
//!    椭圆边界（归一化距离 d≈0.96 → 保护权重只有约 0.06），于是嘴角蒙版 alpha 保留
//!    0.74–0.92，`build_texture_protection` 的 protect 也只有 0.78–0.95，真正被磨的
//!    就是嘴角区域（实测 process 权重 0.58–0.85）。
//!
//! # 本模块的修复方式
//!
//! 用 YuNet 5 点中的两个嘴角（`FaceGeometry::mouth`）构造一条**旋转唇带**
//! （沿嘴角连线、两端外延一个嘴角宽度、含半唇厚羽化），把唇带从 `SkinMask` 的
//! alpha 里剔除。剔除发生在 `apply_face_retouch` 入口，因此祛痘/磨皮/肤色/眼周
//! 全部不再处理嘴唇。
//!
//! # 限制（必须如实说明）
//!
//! - 只有 5 点关键点，无法区分上/下唇、唇峰、唇线，只能做几何近似；
//! - 侧脸、大幅低头/仰头时嘴角坐标误差会放大，唇带随之偏移；
//! - 唇带同时会排除嘴角附近的少量皮肤（外延 + 羽化），这是有意的保守取舍；
//! - 478 点与 Face Parsing 因许可未接入（阶段 A 报告），本模块是它们的临时替代品，
//!   不是语义级嘴唇分割。

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::skin_segmentation::SkinMask;
use crate::image_engine::color::smoothstep;

/// 两嘴角在局部坐标系（单位=眼距）下的最小可信张角。
pub const MOUTH_MIN_SPAN: f32 = 0.25;
/// 两嘴角局部坐标下的最大可信张角（超过说明关键点异常/侧脸过度）。
pub const MOUTH_MAX_SPAN: f32 = 1.6;
/// 唇带半宽（沿垂直嘴角连线方向，单位=眼距）。
pub const LIP_HALF_WIDTH: f32 = 0.16;
/// 唇带两端在嘴角之外的延伸（单位=眼距）。
pub const LIP_CORNER_MARGIN: f32 = 0.16;

/// 旋转唇带（局部坐标系），用于计算每像素的唇部软权重。
#[derive(Debug, Clone, Copy)]
pub struct LipBand {
    center: (f32, f32),
    axis: (f32, f32),
    perp: (f32, f32),
    half_len: f32,
    half_width: f32,
}

impl LipBand {
    /// 由嘴角关键点构造唇带；关键点异常时返回 `None`（宁可不对嘴唇做排除，
    /// 也不要排除到脸颊 / 下巴）。
    pub fn from_geometry(geometry: &FaceGeometry) -> Option<Self> {
        let m0 = geometry.to_local(geometry.mouth[0].0, geometry.mouth[0].1);
        let m1 = geometry.to_local(geometry.mouth[1].0, geometry.mouth[1].1);
        if !m0.0.is_finite() || !m0.1.is_finite() || !m1.0.is_finite() || !m1.1.is_finite() {
            return None;
        }
        let dx = m1.0 - m0.0;
        let dy = m1.1 - m0.1;
        let len = (dx * dx + dy * dy).sqrt();
        if !len.is_finite() || !(MOUTH_MIN_SPAN..=MOUTH_MAX_SPAN).contains(&len) {
            return None;
        }
        // 局部坐标系 v 向下；嘴角连线通常近似水平，但侧脸会倾斜，这里按实际方向旋转。
        let axis = (dx / len, dy / len);
        let perp = (-axis.1, axis.0);
        Some(Self {
            center: ((m0.0 + m1.0) * 0.5, (m0.1 + m1.1) * 0.5),
            axis,
            perp,
            half_len: len * 0.5 + LIP_CORNER_MARGIN,
            half_width: LIP_HALF_WIDTH,
        })
    }

    /// 局部坐标 (u, v) 处的唇部软权重：1=唇（完全排除），0=非唇。
    pub fn lip_weight(&self, u: f32, v: f32) -> f32 {
        let qx = u - self.center.0;
        let qy = v - self.center.1;
        let along = (qx * self.axis.0 + qy * self.axis.1).abs() / self.half_len;
        let across = (qx * self.perp.0 + qy * self.perp.1).abs() / self.half_width;
        let t = along.max(across);
        1.0 - smoothstep(0.88, 1.20, t)
    }

    /// 图像像素 (x, y) 处的处理权重：1=可处理，0=完全不动（唇）。
    pub fn process_weight(&self, geometry: &FaceGeometry, x: f32, y: f32) -> f32 {
        let (u, v) = geometry.to_local(x, y);
        1.0 - self.lip_weight(u, v)
    }
}

/// 几何上是否存在可信的嘴角（张角合理）。
pub fn has_reliable_mouth(geometry: &FaceGeometry) -> bool {
    LipBand::from_geometry(geometry).is_some()
}

/// 为一块 ROI（全图坐标 x0/y0 + 尺寸）计算逐像素处理权重（1=可处理，0=唇）。
///
/// 关键点不可信时返回 `None`（调用方应保持原样，不做排除）。
pub fn lip_soft_weight(
    geometry: &FaceGeometry,
    x0: i32,
    y0: i32,
    width: u32,
    height: u32,
) -> Option<Vec<f32>> {
    let band = LipBand::from_geometry(geometry)?;
    let mut out = Vec::with_capacity((width as usize) * (height as usize));
    for local_y in 0..height {
        let y = (y0 + local_y as i32) as f32;
        for local_x in 0..width {
            let x = (x0 + local_x as i32) as f32;
            out.push(band.process_weight(geometry, x, y));
        }
    }
    Some(out)
}

/// 从 `SkinMask` 中剔除唇带，返回过滤后的蒙版。
///
/// - 关键点不可信 → `None`（不改变蒙版）；
/// - 唇带内没有任何有效像素（例如整张脸都在 ROI 外）→ `None`；
/// - 否则返回 alpha 已乘唇权重的新蒙版（原蒙版不修改）。
pub fn exclude_lips_from_mask(mask: &SkinMask, geometry: &FaceGeometry) -> Option<SkinMask> {
    let band = LipBand::from_geometry(geometry)?;
    let mut filtered = mask.clone();
    let mut removed = 0.0f64;
    for local_y in 0..mask.height {
        let y = (mask.y0 + local_y as i32) as f32;
        for local_x in 0..mask.width {
            let index = (local_y as usize) * (mask.width as usize) + local_x as usize;
            let alpha = filtered.alpha[index];
            if alpha <= 1e-6 {
                continue;
            }
            let x = (mask.x0 + local_x as i32) as f32;
            let weight = band.process_weight(geometry, x, y);
            if weight < 0.9999 {
                let next = alpha * weight;
                removed += (alpha - next) as f64;
                filtered.alpha[index] = next;
            }
        }
    }
    // 完全没有任何像素落在唇带里时视为「无可排除」，避免调用方误以为做了处理。
    if removed < 1e-6 {
        return None;
    }
    Some(filtered)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造一张正脸几何：origin=(100,100)、眼距 40、眼睛在原点、鼻子下方 v=0.85、
    /// 嘴角在局部 (±0.45, 1.50)。
    fn front_face() -> FaceGeometry {
        let origin = (100.0f32, 100.0f32);
        let eye_distance = 40.0f32;
        let local = |u: f32, v: f32| {
            (
                origin.0 + u * eye_distance,
                origin.1 + v * eye_distance,
            )
        };
        FaceGeometry {
            id: 0,
            width: 200,
            height: 260,
            origin,
            axis_x: (1.0, 0.0),
            axis_y: (0.0, 1.0),
            eye_distance,
            eyes: [local(-0.5, 0.0), local(0.5, 0.0)],
            nose: local(0.0, 0.85),
            mouth: [local(-0.45, 1.50), local(0.45, 1.50)],
        }
    }

    fn full_mask() -> SkinMask {
        SkinMask {
            x0: 0,
            y0: 0,
            width: 200,
            height: 260,
            alpha: vec![1.0; 200 * 260],
        }
    }

    #[test]
    fn lip_band_removes_mouth_corners_and_center() {
        let geometry = front_face();
        let filtered = exclude_lips_from_mask(&full_mask(), &geometry).expect("应有唇带");
        // 两嘴角：局部 (±0.45, 1.50) → 全图 (82,160) / (118,160)。
        assert!(
            filtered.at(82, 160) < 0.05,
            "左嘴角应被排除，实测 {}",
            filtered.at(82, 160)
        );
        assert!(
            filtered.at(118, 160) < 0.05,
            "右嘴角应被排除，实测 {}",
            filtered.at(118, 160)
        );
        // 唇中心（两嘴角中点）。
        assert!(
            filtered.at(100, 160) < 0.05,
            "唇中心应被排除，实测 {}",
            filtered.at(100, 160)
        );
        // 上唇（v=1.44）。
        assert!(
            filtered.at(100, 156) < 0.10,
            "上唇应基本排除，实测 {}",
            filtered.at(100, 156)
        );
    }

    #[test]
    fn lip_band_keeps_chin_philtrum_and_cheeks() {
        let geometry = front_face();
        let filtered = exclude_lips_from_mask(&full_mask(), &geometry).expect("应有唇带");
        // 下巴 v≈2.0；人中 v≈1.25；脸颊 v≈0.9。
        for (x, y, name) in [
            (100u32, 180u32, "下巴"),
            (100, 150, "人中"),
            (100, 136, "鼻下"),
            (70, 140, "左脸颊"),
        ] {
            let weight = filtered.at(x, y);
            assert!(
                weight > 0.95,
                "{name} 不应被唇带排除，实测 {weight} at ({x},{y})"
            );
        }
    }

    #[test]
    fn degenerate_mouth_is_rejected() {
        let mut geometry = front_face();
        // 嘴角几乎重合 → 不可信，不做排除。
        geometry.mouth = [(100.0, 160.0), (101.0, 160.0)];
        assert!(!has_reliable_mouth(&geometry));
        assert!(exclude_lips_from_mask(&full_mask(), &geometry).is_none());
    }

    #[test]
    fn absurd_mouth_span_is_rejected() {
        let mut geometry = front_face();
        // 嘴角张角 2.2 眼距（超过上限）→ 不可信。
        geometry.mouth = [(12.0, 160.0), (188.0, 160.0)];
        assert!(!has_reliable_mouth(&geometry));
    }

    #[test]
    fn rotated_band_follows_tilted_mouth() {
        // 侧脸/歪头：嘴角连线倾斜 30°，唇带应随之旋转。
        let mut geometry = front_face();
        let center = (100.0f32, 160.0f32);
        let radius = 0.45 * geometry.eye_distance;
        let angle = 30.0f32.to_radians();
        geometry.mouth = [
            (
                center.0 + radius * angle.cos(),
                center.1 + radius * angle.sin(),
            ),
            (
                center.0 - radius * angle.cos(),
                center.1 - radius * angle.sin(),
            ),
        ];
        assert!(has_reliable_mouth(&geometry));
        let weight = lip_soft_weight(&geometry, 0, 0, 200, 260).expect("应有唇带");
        let at = |x: usize, y: usize| weight[y * 200 + x];
        assert!(at(100, 160) < 0.05, "倾斜唇带中心应排除");
        // 两个嘴角像素（30° 倾斜后分别落在 (116,169)/(84,151) 附近）。
        assert!(at(116, 169) < 0.05, "倾斜轴左嘴角应排除");
        assert!(at(84, 151) < 0.05, "倾斜轴右嘴角应排除");
        assert!(at(100, 200) > 0.95, "下巴不应被排除");
    }
}
