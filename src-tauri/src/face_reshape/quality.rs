//! 变形质量保护：三角翻转、网格折叠、位移上限、纹理拉伸。
//!
//! 所有自动塑形在写入像素前必须经过这里。旧实现一旦发现任何异常，就把**整张脸**
//! 按 0.75 的粗步进降强度，哪怕只是眼角/嘴角处几个 2px 级细长三角超限；结果是
//! 档位越高参数越大、降权次数越多，实际位移反而越小（档位倒挂），脸缘位移被压到
//! 肉眼不可见。同时旧日志只打印「拉伸 {max_ratio}×」这一个与失败原因无关的指标，
//! 真正触发的 `min_area_ratio < MIN_AREA_RATIO` 从不出现。
//!
//! 现在的策略是「先局部、后全局」：
//! 1. 全强度评估一次，通过则原样返回（`applied_scale = 1`）；
//! 2. 未通过时只对**违规三角的可动顶点**按 0.75 逐步回退，其余部位保持请求强度；
//! 3. 局部回退仍无法满足约束时，再对全局强度做二分搜索（精度约 0.0003），
//!    不再使用 0.75 的粗步进；
//! 4. 全程把真实门限与实测值写进 `notes`：min_area_ratio / MIN_AREA_RATIO、
//!    max_area_ratio / MAX_AREA_RATIO、位移比 / 上限、违规三角清单与强度来源链，
//!    不再用「拉伸倍数」冒充失败原因。

use serde::Serialize;

use crate::face_reshape::mesh::{ControlMesh, ControlTag};

/// 面部整体位移上限（相对眼距）。
pub const MAX_FACE_DISPLACEMENT_RATIO: f32 = 0.26;
/// 局部五官位移上限（相对眼距）。
pub const MAX_FEATURE_DISPLACEMENT_RATIO: f32 = 0.14;
/// 三角形面积比允许范围，超出视为明显拉伸/压缩。
pub const MIN_AREA_RATIO: f32 = 0.52;
pub const MAX_AREA_RATIO: f32 = 1.80;

/// 局部细化每次把违规顶点的强度乘以此系数。
const LOCAL_DAMP_STEP: f32 = 0.75;
/// 局部细化最多迭代轮数（0.75^10 ≈ 5.6%）。
const LOCAL_RELAX_ROUNDS: usize = 10;
/// 单个控制点的强度下限，避免无限回退。
const MIN_LOCAL_SCALE: f32 = 0.02;
/// 全局二分搜索次数（1 / 2^12 ≈ 0.00024）。
const GLOBAL_BISECTION_STEPS: usize = 12;
/// 源面积小于该值的三角视为退化，不参与面积比检查（与 mesh::area_ratio 一致）。
const MIN_SOURCE_AREA_PX: f32 = 1e-3;

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QualityReport {
    pub flipped_triangles: usize,
    pub min_area_ratio: f32,
    pub max_area_ratio: f32,
    pub max_displacement_ratio: f32,
    /// 最终采用的**全局**强度系数（1 表示没有整体降强度）。
    ///
    /// 局部回退只会降低个别控制点，不改变该值；受影响点数见 `damped_points`。
    pub applied_scale: f32,
    pub degraded: bool,
    /// 被局部回退降低强度的控制点数（0 表示整张网格都保持请求强度）。
    pub damped_points: usize,
    /// 局部回退后最低的单个控制点强度系数（1 表示没有局部回退）。
    pub min_local_scale: f32,
    pub notes: Vec<String>,
}

/// 单个违规三角的诊断信息。
struct TriangleIssue {
    index: usize,
    /// 面积比（目标/源，恒为正）。
    ratio: f32,
    source_area: f32,
    flipped: bool,
}

impl TriangleIssue {
    fn is_violation(&self) -> bool {
        self.flipped || self.ratio < MIN_AREA_RATIO || self.ratio > MAX_AREA_RATIO
    }
}

/// 当前网格的实测状态。
struct Evaluation {
    flipped: usize,
    min_ratio: f32,
    max_ratio: f32,
    issues: Vec<TriangleIssue>,
    max_point_displacement: f32,
}

fn signed_area(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]))
}

fn evaluate(mesh: &ControlMesh) -> Evaluation {
    let mut flipped = 0usize;
    let mut min_ratio = f32::INFINITY;
    let mut max_ratio = 0.0f32;
    let mut issues: Vec<TriangleIssue> = Vec::new();
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let points = [
            &mesh.points[triangle[0]],
            &mesh.points[triangle[1]],
            &mesh.points[triangle[2]],
        ];
        let source = signed_area(points[0].from, points[1].from, points[2].from).abs();
        if source < MIN_SOURCE_AREA_PX {
            continue;
        }
        let target_signed = signed_area(points[0].to, points[1].to, points[2].to);
        let ratio = target_signed.abs() / source;
        let is_flipped = source > 0.0 && target_signed < 0.0;
        if is_flipped {
            flipped += 1;
        }
        min_ratio = min_ratio.min(ratio);
        max_ratio = max_ratio.max(ratio);
        let issue = TriangleIssue {
            index,
            ratio,
            source_area: source,
            flipped: is_flipped,
        };
        if issue.is_violation() {
            issues.push(issue);
        }
    }
    if !min_ratio.is_finite() {
        min_ratio = 1.0;
    }
    Evaluation {
        flipped,
        min_ratio,
        max_ratio: max_ratio.max(1.0),
        issues,
        max_point_displacement: mesh.max_displacement_ratio(),
    }
}

fn describe_tag(tag: ControlTag) -> String {
    match tag {
        ControlTag::Fixed => "固定点".to_string(),
        ControlTag::Face { ring } => format!("脸环{ring}"),
        ControlTag::Eye { side, ring } => format!("眼{side}环{ring}"),
        ControlTag::Nose { ring } => format!("鼻环{ring}"),
        ControlTag::Mouth { ring } => format!("唇环{ring}"),
    }
}

fn describe_triangle(mesh: &ControlMesh, issue: &TriangleIssue) -> String {
    let triangle = mesh.triangles[issue.index];
    let tags: Vec<String> = triangle
        .iter()
        .map(|&index| describe_tag(mesh.points[index].tag))
        .collect();
    format!(
        "#{}（面积比 {:.3}，源面积 {:.1}px²，顶点 {}）",
        issue.index,
        issue.ratio,
        issue.source_area,
        tags.join("/")
    )
}

/// 当前网格是否满足全部约束。
fn passes(mesh: &ControlMesh, max_displacement_ratio: f32) -> bool {
    let state = evaluate(mesh);
    state.flipped == 0
        && state.min_ratio >= MIN_AREA_RATIO
        && state.max_ratio <= MAX_AREA_RATIO
        && state.max_point_displacement <= max_displacement_ratio + 1e-4
}

/// 按「控制点强度系数 × 全局系数」重算目标位置。
fn apply_strength(
    mesh: &mut ControlMesh,
    base: &[[f32; 2]],
    from: &[[f32; 2]],
    factors: &[f32],
    global: f32,
) {
    for (index, point) in mesh.points.iter_mut().enumerate() {
        let strength = factors[index] * global;
        point.to = [
            from[index][0] + (base[index][0] - from[index][0]) * strength,
            from[index][1] + (base[index][1] - from[index][1]) * strength,
        ];
    }
}

/// 只回退违规三角上的可动顶点；返回本轮被降低强度的顶点数。
fn damp_violating_points(
    mesh: &ControlMesh,
    factors: &mut [f32],
    issues: &[TriangleIssue],
) -> usize {
    let mut marked = vec![false; factors.len()];
    let mut touched = 0usize;
    for issue in issues.iter().filter(|issue| issue.is_violation()) {
        for &vertex in &mesh.triangles[issue.index] {
            if marked[vertex] {
                continue;
            }
            let point = &mesh.points[vertex];
            if point.weight <= 0.0 || point.displacement() <= 0.0 {
                continue;
            }
            marked[vertex] = true;
            if factors[vertex] > MIN_LOCAL_SCALE {
                factors[vertex] = (factors[vertex] * LOCAL_DAMP_STEP).max(MIN_LOCAL_SCALE);
                touched += 1;
            }
        }
    }
    touched
}

/// 单点位移超过上限时直接按比例回退该点（比整体降强度更精确）。
fn clamp_point_displacements(
    mesh: &ControlMesh,
    factors: &mut [f32],
    max_displacement_px: f32,
) -> usize {
    let mut touched = 0usize;
    for (index, point) in mesh.points.iter().enumerate() {
        if point.weight <= 0.0 {
            continue;
        }
        let displacement = point.displacement();
        if displacement > max_displacement_px && displacement > 0.0 {
            factors[index] =
                (factors[index] * max_displacement_px / displacement).max(MIN_LOCAL_SCALE);
            touched += 1;
        }
    }
    touched
}

/// 局部回退后仍不通过时，二分搜索最大的可用全局系数（lo 一定通过）。
fn best_global_scale(
    mesh: &mut ControlMesh,
    base: &[[f32; 2]],
    from: &[[f32; 2]],
    factors: &[f32],
    max_displacement_ratio: f32,
) -> f32 {
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    for _ in 0..GLOBAL_BISECTION_STEPS {
        let mid = (lo + hi) * 0.5;
        apply_strength(mesh, base, from, factors, mid);
        if passes(mesh, max_displacement_ratio) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    apply_strength(mesh, base, from, factors, lo);
    lo
}

fn build_report(
    state: &Evaluation,
    applied_scale: f32,
    damped_points: usize,
    min_local_scale: f32,
    notes: Vec<String>,
) -> QualityReport {
    QualityReport {
        flipped_triangles: state.flipped,
        min_area_ratio: state.min_ratio,
        max_area_ratio: state.max_ratio,
        max_displacement_ratio: state.max_point_displacement,
        applied_scale,
        degraded: damped_points > 0 || applied_scale < 0.999,
        damped_points,
        min_local_scale,
        notes,
    }
}

/// 检查并降强度。返回的报告会写入渲染结果，前端据此提示用户。
pub fn stabilize(mesh: &mut ControlMesh, max_displacement_ratio: f32) -> QualityReport {
    if mesh.points.is_empty() || mesh.triangles.is_empty() {
        return QualityReport {
            min_area_ratio: 1.0,
            max_area_ratio: 1.0,
            applied_scale: 1.0,
            min_local_scale: 1.0,
            ..QualityReport::default()
        };
    }
    let base: Vec<[f32; 2]> = mesh.points.iter().map(|point| point.to).collect();
    let from: Vec<[f32; 2]> = mesh.points.iter().map(|point| point.from).collect();
    let max_displacement_px = max_displacement_ratio * mesh.eye_distance;
    let mut factors = vec![1.0f32; mesh.points.len()];
    apply_strength(mesh, &base, &from, &factors, 1.0);

    // 1. 全强度通过：原样返回，不降任何强度。
    if passes(mesh, max_displacement_ratio) {
        let state = evaluate(mesh);
        return build_report(&state, 1.0, 0, 1.0, Vec::new());
    }

    // 记录全强度下真实的失败原因（旧实现只打印拉伸倍数，掩盖了面积压缩）。
    let first = evaluate(mesh);
    let mut notes: Vec<String> = Vec::new();
    notes.push(format!(
        "网格检查未通过（全强度）：min_area_ratio={:.3}（下限 MIN_AREA_RATIO={:.2}）{}；max_area_ratio={:.3}（上限 MAX_AREA_RATIO={:.2}）{}；maxDisplacementRatio={:.3}（上限 {:.2}）{}；翻转 {}；违规三角 {} 个",
        first.min_ratio,
        MIN_AREA_RATIO,
        if first.min_ratio < MIN_AREA_RATIO { "＜超限" } else { " 未超" },
        first.max_ratio,
        MAX_AREA_RATIO,
        if first.max_ratio > MAX_AREA_RATIO { "＞超限" } else { " 未超" },
        first.max_point_displacement,
        max_displacement_ratio,
        if first.max_point_displacement > max_displacement_ratio {
            "＞超限"
        } else {
            " 未超"
        },
        first.flipped,
        first.issues.len(),
    ));
    if let Some(worst) = first.issues.iter().min_by(|a, b| {
        a.ratio
            .partial_cmp(&b.ratio)
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        notes.push(format!("最差三角 {}", describe_triangle(mesh, worst)));
    }

    // 2. 局部细化回退：只压违规位置，其余部位保持 100% 强度。
    for _round in 0..LOCAL_RELAX_ROUNDS {
        let issues = evaluate(mesh).issues;
        let mut touched = damp_violating_points(mesh, &mut factors, &issues);
        touched += clamp_point_displacements(mesh, &mut factors, max_displacement_px);
        if touched == 0 {
            break;
        }
        apply_strength(mesh, &base, &from, &factors, 1.0);
        if passes(mesh, max_displacement_ratio) {
            break;
        }
    }
    let damped_points = factors.iter().filter(|factor| **factor < 0.999).count();
    let min_local_scale = factors.iter().copied().fold(1.0f32, f32::min);

    // 3. 局部回退后仍不通过：再做细粒度全局回退。
    let mut applied_scale = 1.0f32;
    if !passes(mesh, max_displacement_ratio) {
        applied_scale = best_global_scale(mesh, &base, &from, &factors, max_displacement_ratio);
    }

    let final_state = evaluate(mesh);
    if damped_points > 0 {
        notes.push(format!(
            "网格局部回退：{} 个控制点强度降至最低 {:.0}%，其余部位保持 100%",
            damped_points,
            min_local_scale * 100.0
        ));
    }
    if applied_scale < 0.999 {
        notes.push(format!(
            "局部回退后仍不满足约束，全局强度由 100% 降至 {:.1}%",
            applied_scale * 100.0
        ));
    }
    notes.push(format!(
        "强度来源链：请求 100% → 局部回退 {} 点（最低 {:.0}%）→ 全局 applied_scale={:.3}；最终实测 min_area_ratio={:.3}（下限 {:.2}）、max_area_ratio={:.3}（上限 {:.2}）、maxDisplacementRatio={:.3}（上限 {:.2}）、翻转 {}",
        damped_points,
        min_local_scale * 100.0,
        applied_scale,
        final_state.min_ratio,
        MIN_AREA_RATIO,
        final_state.max_ratio,
        MAX_AREA_RATIO,
        final_state.max_point_displacement,
        max_displacement_ratio,
        final_state.flipped,
    ));
    if final_state.flipped > 0
        || final_state.min_ratio < MIN_AREA_RATIO
        || final_state.max_ratio > MAX_AREA_RATIO
    {
        notes.push("全强度与局部回退均未通过，本次未改变像素".to_string());
        apply_strength(mesh, &base, &from, &factors, 0.0);
        let zero = evaluate(mesh);
        return build_report(&zero, 0.0, damped_points, min_local_scale, notes);
    }
    build_report(
        &final_state,
        applied_scale,
        damped_points,
        min_local_scale,
        notes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::face_reshape::mesh::{ControlPoint, ControlTag};

    fn mesh(points: Vec<(ControlTag, f32, [f32; 2], [f32; 2])>) -> ControlMesh {
        let points = points
            .into_iter()
            .map(|(tag, weight, from, to)| ControlPoint {
                local: [0.0, 0.0],
                local_to: [0.0, 0.0],
                from,
                to,
                tag,
                weight,
            })
            .collect();
        let mut mesh = ControlMesh {
            points,
            triangles: Vec::new(),
            eye_distance: 20.0,
            bbox: [0.0, 0.0, 20.0, 20.0],
            version: 1,
            signature: String::new(),
        };
        mesh.rebuild_triangles();
        mesh
    }

    #[test]
    fn safe_mesh_is_kept_as_is() {
        let mut mesh = mesh(vec![
            (ControlTag::Fixed, 0.0, [0.0, 0.0], [0.0, 0.0]),
            (ControlTag::Fixed, 0.0, [10.0, 0.0], [10.0, 0.0]),
            (ControlTag::Fixed, 0.0, [0.0, 10.0], [0.0, 10.0]),
            (ControlTag::Fixed, 0.0, [2.0, 2.0], [2.0, 2.0]),
        ]);
        let report = stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
        assert_eq!(report.applied_scale, 1.0);
        assert!(!report.degraded);
        assert_eq!(report.flipped_triangles, 0);
        assert_eq!(report.damped_points, 0);
    }

    #[test]
    fn extreme_displacement_is_reduced() {
        let mut mesh = mesh(vec![
            (ControlTag::Fixed, 0.0, [0.0, 0.0], [0.0, 0.0]),
            (ControlTag::Fixed, 0.0, [10.0, 0.0], [10.0, 0.0]),
            (ControlTag::Fixed, 0.0, [0.0, 10.0], [0.0, 10.0]),
            (ControlTag::Fixed, 0.0, [2.0, 2.0], [60.0, 2.0]),
        ]);
        let report = stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
        assert!(report.degraded);
        assert!(report.applied_scale < 1.0);
        assert!(mesh.max_displacement_ratio() <= MAX_FACE_DISPLACEMENT_RATIO + 1e-3);
    }

    #[test]
    fn flipped_mesh_is_repaired_by_scaling() {
        let mut mesh = mesh(vec![
            (ControlTag::Fixed, 0.0, [0.0, 0.0], [0.0, 0.0]),
            (ControlTag::Fixed, 0.0, [0.0, 10.0], [10.0, 0.0]),
            (ControlTag::Fixed, 0.0, [10.0, 0.0], [0.0, 10.0]),
            (ControlTag::Fixed, 0.0, [10.0, 10.0], [10.0, 10.0]),
        ]);
        let report = stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
        assert_eq!(report.flipped_triangles, 0);
        assert!(report.degraded);
    }

    /// 只有一个三角被压缩时，只回退该三角的可动顶点，其余顶点保持全强度。
    #[test]
    fn local_fallback_keeps_unaffected_points_at_full_strength() {
        let mut mesh = mesh(vec![
            (ControlTag::Fixed, 0.0, [0.0, 0.0], [0.0, 0.0]),
            (ControlTag::Fixed, 0.0, [100.0, 0.0], [100.0, 0.0]),
            (ControlTag::Fixed, 0.0, [0.0, 100.0], [0.0, 100.0]),
            (ControlTag::Face { ring: 3 }, 1.0, [50.0, 1.0], [50.0, 2.0]),
            (
                ControlTag::Face { ring: 3 },
                1.0,
                [80.0, 40.0],
                [82.0, 41.0],
            ),
        ]);
        let report = stabilize(&mut mesh, MAX_FACE_DISPLACEMENT_RATIO);
        assert!(report.degraded);
        assert_eq!(report.applied_scale, 1.0);
        assert!(report.damped_points >= 1);
        assert!(report.min_local_scale < 1.0);
        // 与违规三角无关、位移本身健康的控制点保持原位移。
        let healthy = &mesh.points[4];
        assert!((healthy.to[0] - 82.0).abs() < 1e-4);
        assert!((healthy.to[1] - 41.0).abs() < 1e-4);
        // 日志必须打印真实门限与实测值，不能只写「拉伸」。
        let joined = report.notes.join("\n");
        assert!(
            joined.contains("min_area_ratio="),
            "notes 缺少真实实测值：{joined}"
        );
        assert!(
            joined.contains("MIN_AREA_RATIO=0.52"),
            "notes 缺少真实门限：{joined}"
        );
        assert!(
            joined.contains("MAX_AREA_RATIO=1.80"),
            "notes 缺少拉伸上限：{joined}"
        );
        assert!(
            joined.contains("applied_scale="),
            "notes 缺少强度来源链：{joined}"
        );
    }
}
