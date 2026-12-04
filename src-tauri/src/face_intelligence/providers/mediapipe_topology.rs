//! MediaPipe FaceMesh 478 点官方拓扑（S1.3）。
//!
//! **禁止按 dlib/YuNet 点序解释这些下标。** 本文件的每个索引都直接来自随包
//! MediaPipe 1.2.3 `mediapipe.tasks.python.vision.FaceLandmarksConnections`
//! 官方连接表（生成脚本见 `scripts/gen_face_topology.py`，本文件为生成产物，
//! 请勿手改下标）。分区规则：
//! - 各特征分区的顶点取自官方连接表端点集；官方 9 组（oval/eye×2/brow×2/
//!   nose/lips/iris）两两不相交，共 162 个特征点。
//! - 外唇/内唇是官方 `FACE_LANDMARKS_LIPS` 连通分量拆出的两个 20 点闭环；
//!   以最小顶点号更小者为外唇（确定性规则，且含 MediaPipe 嘴角点 61/291）。
//! - 虹膜分区为包含官方 iris 连接端点的连续索引块（右 468..472、左 473..477），
//!   官方连接表只连环上 4 点，中心点 468/473 由连续块补齐。
//! - 478 = 162 特征点 + 316 网格内点；内点语义 ID 为 `mesh.<idx>`。

use super::super::types::{DenseRegion, Landmark, RegionKind};

/// 一条官方特征分区：`(RegionKind, 官方连接表名, 顶点下标升序, 是否闭环)`。
pub struct FaciaRegion {
    pub kind: RegionKind,
    pub source: &'static str,
    pub indices: &'static [u16],
    pub closed: bool,
}

pub static FACIAL_REGIONS: &[FaciaRegion] = &[
    FaciaRegion {
        kind: RegionKind::FaceContour,
        source: "FACE_OVAL",
        indices: &[
            10, 21, 54, 58, 67, 93, 103, 109, 127, 132, 136, 148, 149, 150, 152, 162, 172, 176,
            234, 251, 284, 288, 297, 323, 332, 338, 356, 361, 365, 377, 378, 379, 389, 397, 400,
            454,
        ],
        closed: true,
    },
    FaciaRegion {
        kind: RegionKind::RightEye,
        source: "RIGHT_EYE",
        indices: &[
            7, 33, 133, 144, 145, 153, 154, 155, 157, 158, 159, 160, 161, 163, 173, 246,
        ],
        closed: true,
    },
    FaciaRegion {
        kind: RegionKind::LeftEye,
        source: "LEFT_EYE",
        indices: &[
            249, 263, 362, 373, 374, 380, 381, 382, 384, 385, 386, 387, 388, 390, 398, 466,
        ],
        closed: true,
    },
    FaciaRegion {
        kind: RegionKind::RightEyebrow,
        source: "RIGHT_EYEBROW",
        indices: &[46, 52, 53, 55, 63, 65, 66, 70, 105, 107],
        closed: false,
    },
    FaciaRegion {
        kind: RegionKind::LeftEyebrow,
        source: "LEFT_EYEBROW",
        indices: &[276, 282, 283, 285, 293, 295, 296, 300, 334, 336],
        closed: false,
    },
    FaciaRegion {
        kind: RegionKind::Nose,
        source: "NOSE",
        indices: &[
            1, 2, 4, 5, 6, 19, 45, 48, 64, 94, 97, 98, 115, 168, 195, 197, 220, 275, 278, 294, 326,
            327, 344, 440,
        ],
        closed: false,
    },
    FaciaRegion {
        kind: RegionKind::OuterLips,
        source: "LIPS (outer loop)",
        indices: &[
            0, 17, 37, 39, 40, 61, 84, 91, 146, 181, 185, 267, 269, 270, 291, 314, 321, 375, 405,
            409,
        ],
        closed: true,
    },
    FaciaRegion {
        kind: RegionKind::InnerLips,
        source: "LIPS (inner loop)",
        indices: &[
            13, 14, 78, 80, 81, 82, 87, 88, 95, 178, 191, 308, 310, 311, 312, 317, 318, 324, 402,
            415,
        ],
        closed: true,
    },
    FaciaRegion {
        kind: RegionKind::Iris,
        source: "LEFT/RIGHT_IRIS (+centers)",
        indices: &[468, 469, 470, 471, 472, 473, 474, 475, 476, 477],
        closed: true,
    },
];

/// MediaPipe FaceMesh landmark 总数（468 网格 + 10 虹膜）。
pub const LANDMARK_COUNT: usize = 478;

/// 特征分区覆盖的顶点总数（各分区两两不相交）。
pub const FEATURE_COUNT: usize = 162;

/// 把 478 个归一化顶点切成「语义分区 + 全量关键点」。
///
/// `points` 为 worker 返回的 478 个 `FacePoint`（x/y 归一化 0..1，左上角原点）。
/// 返回 `(flat_landmarks, regions)`：`flat_landmarks` 覆盖全部 478 点，
/// 每点带 `semantic_id`；`regions` 是按官方拓扑分组的特征轮廓。
pub fn build_regions(
    points: &[(f32, f32, f32)],
    confidence: f32,
) -> (Vec<Landmark>, Vec<DenseRegion>) {
    assert_eq!(
        points.len(),
        LANDMARK_COUNT,
        "MediaPipe face 必须返回 478 点"
    );
    let mut feature_of = [usize::MAX; LANDMARK_COUNT];
    let mut regions = Vec::with_capacity(FACIAL_REGIONS.len());
    for (ri, region) in FACIAL_REGIONS.iter().enumerate() {
        let mut pts = Vec::with_capacity(region.indices.len());
        for (local, &idx) in region.indices.iter().enumerate() {
            let i = idx as usize;
            feature_of[i] = ri;
            let (x, y, z) = points[i];
            let id = format!("{}.{}", region.kind.prefix(), local);
            pts.push(Landmark::with_z(x, y, z, confidence, id));
        }
        regions.push(DenseRegion {
            kind: region.kind,
            points: pts,
            closed: region.closed,
        });
    }
    let flat = points
        .iter()
        .enumerate()
        .map(|(i, &(x, y, z))| {
            let id = if feature_of[i] == usize::MAX {
                format!("{}.{}", RegionKind::FaceMesh.prefix(), i)
            } else {
                let region = &FACIAL_REGIONS[feature_of[i]];
                let local = region
                    .indices
                    .iter()
                    .position(|&idx| idx as usize == i)
                    .unwrap();
                format!("{}.{}", region.kind.prefix(), local)
            };
            Landmark::with_z(x, y, z, confidence, id)
        })
        .collect();
    (flat, regions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_points() -> Vec<(f32, f32, f32)> {
        (0..LANDMARK_COUNT)
            .map(|i| (i as f32 / 478.0, 0.5, 0.0))
            .collect()
    }

    #[test]
    fn regions_are_disjoint_and_cover_features() {
        let mut seen = [false; LANDMARK_COUNT];
        let mut total = 0usize;
        for region in FACIAL_REGIONS {
            for &idx in region.indices {
                assert!(!seen[idx as usize], "顶点 {} 出现在多个分区", idx);
                seen[idx as usize] = true;
                total += 1;
            }
        }
        assert_eq!(total, FEATURE_COUNT);
    }

    #[test]
    fn build_regions_returns_478_flat_and_grouped() {
        let (flat, regions) = build_regions(&dummy_points(), 0.9);
        assert_eq!(flat.len(), 478);
        assert_eq!(regions.len(), FACIAL_REGIONS.len());
        let region_total: usize = regions.iter().map(|r| r.points.len()).sum();
        assert_eq!(region_total, FEATURE_COUNT);
        for region in &regions {
            for p in &region.points {
                assert!(p.semantic_id.starts_with(region.kind.prefix()));
            }
        }
    }
}
