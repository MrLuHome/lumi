#!/usr/bin/env python3
"""Generate the frozen MediaPipe FaceMesh 478-point Rust topology module.

The output `src-tauri/src/face_intelligence/providers/mediapipe_topology.rs`
carries index lists taken **verbatim** from the bundled MediaPipe 1.2.3
`mediapipe.tasks.python.vision.FaceLandmarksConnections` official connection
tables. Do not hand-edit the generated indices.

Usage (from the repository root):
    MPLCONFIGDIR=/tmp/mplcache upstream/.venv/bin/python scripts/gen_face_topology.py

The script rewrites the Rust module; review the git diff after running.
"""

import os
import sys

try:
    from mediapipe.tasks.python import vision
except Exception as exc:  # pragma: no cover - import guard
    sys.stderr.write("failed to import bundled mediapipe: %s\n" % exc)
    raise SystemExit(2)

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
OUT = os.path.join(
    ROOT, "src-tauri", "src", "face_intelligence", "providers", "mediapipe_topology.rs"
)

C = vision.FaceLandmarksConnections


def edges(name):
    return [(c.start, c.end) for c in getattr(C, name)]


def verts(name):
    return sorted({i for e in edges(name) for i in e})


def components(es):
    parent = {}

    def find(x):
        parent.setdefault(x, x)
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    def union(a, b):
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[ra] = rb

    for a, b in es:
        union(a, b)
    comp = {}
    for v in list(parent):
        comp.setdefault(find(v), []).append(v)
    return [sorted(c) for c in comp.values()]


lips = components(edges("FACE_LANDMARKS_LIPS"))
lips.sort(key=lambda c: min(c))  # deterministic: smaller min-index = OuterLips
outer, inner = lips[0], lips[1]
riris = verts("FACE_LANDMARKS_RIGHT_IRIS")
liris = verts("FACE_LANDMARKS_LEFT_IRIS")
riris_block = list(range(min(riris) - 1, max(riris) + 1))
liris_block = list(range(min(liris) - 1, max(liris) + 1))

regions = [
    ("FaceContour", "FACE_OVAL", verts("FACE_LANDMARKS_FACE_OVAL"), True),
    ("RightEye", "RIGHT_EYE", verts("FACE_LANDMARKS_RIGHT_EYE"), True),
    ("LeftEye", "LEFT_EYE", verts("FACE_LANDMARKS_LEFT_EYE"), True),
    ("RightEyebrow", "RIGHT_EYEBROW", verts("FACE_LANDMARKS_RIGHT_EYEBROW"), False),
    ("LeftEyebrow", "LEFT_EYEBROW", verts("FACE_LANDMARKS_LEFT_EYEBROW"), False),
    ("Nose", "NOSE", verts("FACE_LANDMARKS_NOSE"), False),
    ("OuterLips", "LIPS (outer loop)", outer, True),
    ("InnerLips", "LIPS (inner loop)", inner, True),
    ("Iris", "LEFT/RIGHT_IRIS (+centers)", riris_block + liris_block, True),
]

feature_total = sum(len(v) for _, _, v, _ in regions)


def rust_list(v):
    return "[" + ", ".join(str(i) for i in v) + "]"


HEADER = """\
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
"""

BODY_TEMPLATE = """\
];

/// MediaPipe FaceMesh landmark 总数（468 网格 + 10 虹膜）。
pub const LANDMARK_COUNT: usize = 478;

/// 特征分区覆盖的顶点总数（各分区两两不相交）。
pub const FEATURE_COUNT: usize = {feature_total};

/// 把 478 个归一化顶点切成「语义分区 + 全量关键点」。
///
/// `points` 为 worker 返回的 478 个 `FacePoint`（x/y 归一化 0..1，左上角原点）。
/// 返回 `(flat_landmarks, regions)`：`flat_landmarks` 覆盖全部 478 点，
/// 每点带 `semantic_id`；`regions` 是按官方拓扑分组的特征轮廓。
pub fn build_regions(points: &[(f32, f32, f32)], confidence: f32)
    -> (Vec<Landmark>, Vec<DenseRegion>)
{{
    assert_eq!(points.len(), LANDMARK_COUNT, "MediaPipe face 必须返回 478 点");
    let mut feature_of = [usize::MAX; LANDMARK_COUNT];
    let mut regions = Vec::with_capacity(FACIAL_REGIONS.len());
    for (ri, region) in FACIAL_REGIONS.iter().enumerate() {{
        let mut pts = Vec::with_capacity(region.indices.len());
        for (local, &idx) in region.indices.iter().enumerate() {{
            let i = idx as usize;
            feature_of[i] = ri;
            let (x, y, _z) = points[i];
            let id = format!("{{}}.{{}}", region.kind.prefix(), local);
            pts.push(Landmark::new(x, y, confidence, id));
        }}
        regions.push(DenseRegion {{ kind: region.kind, points: pts, closed: region.closed }});
    }}
    let flat = points.iter().enumerate().map(|(i, &(x, y, _z))| {{
        let id = if feature_of[i] == usize::MAX {{
            format!("{{}}.{{}}", RegionKind::FaceMesh.prefix(), i)
        }} else {{
            let region = &FACIAL_REGIONS[feature_of[i]];
            let local = region.indices.iter().position(|&idx| idx as usize == i).unwrap();
            format!("{{}}.{{}}", region.kind.prefix(), local)
        }};
        Landmark::new(x, y, confidence, id)
    }}).collect();
    (flat, regions)
}}

#[cfg(test)]
mod tests {{
    use super::*;

    fn dummy_points() -> Vec<(f32, f32, f32)> {{
        (0..LANDMARK_COUNT).map(|i| (i as f32 / 478.0, 0.5, 0.0)).collect()
    }}

    #[test]
    fn regions_are_disjoint_and_cover_features() {{
        let mut seen = [false; LANDMARK_COUNT];
        let mut total = 0usize;
        for region in FACIAL_REGIONS {{
            for &idx in region.indices {{
                assert!(!seen[idx as usize], "顶点 {{}} 出现在多个分区", idx);
                seen[idx as usize] = true;
                total += 1;
            }}
        }}
        assert_eq!(total, FEATURE_COUNT);
    }}

    #[test]
    fn build_regions_returns_478_flat_and_grouped() {{
        let (flat, regions) = build_regions(&dummy_points(), 0.9);
        assert_eq!(flat.len(), 478);
        assert_eq!(regions.len(), FACIAL_REGIONS.len());
        let region_total: usize = regions.iter().map(|r| r.points.len()).sum();
        assert_eq!(region_total, FEATURE_COUNT);
        for region in &regions {{
            for p in &region.points {{
                assert!(p.semantic_id.starts_with(region.kind.prefix()));
            }}
        }}
    }}
}}
"""


def main():
    parts = [HEADER]
    for kind, src, v, closed in regions:
        parts.append(
            "    FaciaRegion {\n"
            "        kind: RegionKind::%s,\n"
            '        source: "%s",\n'
            "        indices: &%s,\n"
            "        closed: %s,\n"
            "    },\n" % (kind, src, rust_list(v), "true" if closed else "false")
        )
    parts.append(BODY_TEMPLATE.format(feature_total=feature_total))
    with open(OUT, "w", encoding="utf-8") as fh:
        fh.write("".join(parts))
    print("wrote", OUT)
    print("feature_total", feature_total)


if __name__ == "__main__":
    main()
