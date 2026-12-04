"""Derived confidence scores and per-region gating for perception results.

Why "derived"?  The MediaPipe Tasks Python API (mediapipe 1.2.3) exposes
landmarks, blendshapes and segmentation masks, but **not** the face detector's
score nor the pose detector's score.  The S1 implementation task explicitly
forbids inventing a detection probability, so the worker reports honestly
labelled derived quality scores:

* face: ``derived_quality_v1`` — geometric plausibility of the 478-point mesh
  (fraction of landmarks inside the image, facial transformation matrix
  orthonormality, normalized face size, landmark depth spread).  It is **not**
  a detector probability and a photorealistic mask/occlusion can still score
  high, because the metric cannot judge semantics.
* pose: ``derived_visibility_v1`` — derived from the model's own per-landmark
  ``visibility`` / ``presence`` fields (core torso landmarks + global visible
  fraction).  It is a visibility quality score, not a detector probability.

Per-region pose gates follow the S0 report convention: ``visibility >= 0.7`` ->
``full``, ``0.5..0.7`` -> ``reduced``, ``< 0.5`` or ``presence < 0.5`` ->
``skip`` (the region must not be reshaped).
"""

from __future__ import annotations

import math
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

import numpy as np

FACE_CONFIDENCE_SOURCE = "derived_quality_v1"
POSE_CONFIDENCE_SOURCE = "derived_visibility_v1"

# Face quality weights (renormalised per component when a component is
# unavailable, e.g. when the transformation matrix output is disabled).
_FACE_IN_FRAME_WEIGHT = 0.35
_FACE_MATRIX_WEIGHT = 0.25
_FACE_SIZE_WEIGHT = 0.20
_FACE_DEPTH_WEIGHT = 0.20

#: Normalized face bbox long side that reaches a full size score.
_FACE_SIZE_REFERENCE = 0.15
#: Landmark z spread (normalized units) that reaches a full depth score.
_FACE_DEPTH_REFERENCE = 0.03
#: Relative deviation of the rotation block's column norms / determinant from 1
#: that maps to a matrix score of zero.
_FACE_MATRIX_TOLERANCE = 0.10

# Pose region landmark indices (MediaPipe BlazePose 33-point topology).
POSE_REGIONS: Dict[str, Tuple[int, ...]] = {
    "head": (0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10),
    "left_arm": (11, 13, 15, 17, 19, 21),
    "right_arm": (12, 14, 16, 18, 20, 22),
    "torso": (11, 12, 23, 24),
    "left_leg": (23, 25, 27, 29, 31),
    "right_leg": (24, 26, 28, 30, 32),
}
#: Landmarks used for the pose visibility confidence (shoulders + hips).
POSE_CORE_INDICES: Tuple[int, ...] = (11, 12, 23, 24)

FULL_VISIBILITY = 0.7
REDUCED_VISIBILITY = 0.5
MIN_PRESENCE = 0.5


def clamp(value: float, minimum: float = 0.0, maximum: float = 1.0) -> float:
    if value < minimum:
        return minimum
    if value > maximum:
        return maximum
    return value


def _finite(value: Any, default: float = 0.0) -> float:
    try:
        number = float(value)
    except (TypeError, ValueError):
        return default
    return number if math.isfinite(number) else default


def _round(value: float, digits: int = 4) -> float:
    return round(float(value), digits)


# ---------------------------------------------------------------------------
# face geometry / confidence
# ---------------------------------------------------------------------------


def face_bbox(points: Sequence[Mapping[str, float]]) -> Dict[str, float]:
    """Axis-aligned normalized bbox, intersected with the image rectangle."""

    xs = [_finite(point.get("x")) for point in points]
    ys = [_finite(point.get("y")) for point in points]
    if not xs or not ys:
        return {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0}
    min_x, max_x = clamp(min(xs)), clamp(max(xs))
    min_y, max_y = clamp(min(ys)), clamp(max(ys))
    return {
        "x": _round(min_x, 6),
        "y": _round(min_y, 6),
        "width": _round(max(0.0, max_x - min_x), 6),
        "height": _round(max(0.0, max_y - min_y), 6),
    }


def _in_frame_fraction(points: Sequence[Mapping[str, float]]) -> float:
    if not points:
        return 0.0
    inside = 0
    for point in points:
        x = _finite(point.get("x"))
        y = _finite(point.get("y"))
        if 0.0 <= x <= 1.0 and 0.0 <= y <= 1.0:
            inside += 1
    return inside / len(points)


def _depth_score(points: Sequence[Mapping[str, float]]) -> Optional[float]:
    zs = [_finite(point.get("z")) for point in points]
    if len(zs) < 2:
        return None
    spread = max(zs) - min(zs)
    return clamp(spread / _FACE_DEPTH_REFERENCE)


def matrix_score(matrix: Optional[Sequence[float]]) -> Optional[float]:
    """Score a 4x4 facial transformation matrix (row-major, 16 floats).

    The canonical-face -> camera matrix is a rigid transform, so its upper-left
    3x3 block should be orthonormal with determinant +1.  Deviations indicate a
    degenerate/implausible fit.  Returns ``None`` when the matrix is unavailable
    or malformed (then the weight is redistributed instead of penalised).
    """

    if matrix is None:
        return None
    try:
        flat = np.asarray(matrix, dtype=np.float64).reshape(-1)
    except (TypeError, ValueError):
        return None
    if flat.size != 16 or not np.all(np.isfinite(flat)):
        return None
    rotation = flat.reshape(4, 4)[:3, :3]
    column_norms = np.linalg.norm(rotation, axis=0)
    scale_deviation = float(np.max(np.abs(column_norms - 1.0)))
    determinant_deviation = abs(float(np.linalg.det(rotation)) - 1.0)
    deviation = max(scale_deviation, determinant_deviation)
    return clamp(1.0 - deviation / _FACE_MATRIX_TOLERANCE)


def face_confidence(
    points: Sequence[Mapping[str, float]],
    bbox: Mapping[str, float],
    matrix: Optional[Sequence[float]],
) -> float:
    """Derived face quality in ``[0, 1]`` (NOT a detector probability)."""

    if not points:
        return 0.0
    components: List[Tuple[float, Optional[float]]] = [
        (_FACE_IN_FRAME_WEIGHT, _in_frame_fraction(points)),
        (
            _FACE_SIZE_WEIGHT,
            clamp(max(bbox.get("width", 0.0), bbox.get("height", 0.0)) / _FACE_SIZE_REFERENCE),
        ),
        (_FACE_DEPTH_WEIGHT, _depth_score(points)),
        (_FACE_MATRIX_WEIGHT, matrix_score(matrix)),
    ]
    total_weight = 0.0
    total = 0.0
    for weight, component in components:
        if component is None:
            continue
        total_weight += weight
        total += weight * component
    if total_weight <= 0.0:
        return 0.0
    return _round(clamp(total / total_weight))


# ---------------------------------------------------------------------------
# pose confidence / region gates
# ---------------------------------------------------------------------------


def _visibility(point: Mapping[str, float]) -> float:
    return clamp(_finite(point.get("visibility"), 0.0))


def _presence(point: Mapping[str, float]) -> float:
    return clamp(_finite(point.get("presence"), 0.0))


def pose_region_gates(
    points: Sequence[Mapping[str, float]],
    min_visibility_full: float = FULL_VISIBILITY,
    min_visibility_reduced: float = REDUCED_VISIBILITY,
    min_presence: float = MIN_PRESENCE,
) -> Dict[str, Dict[str, Any]]:
    """Per-region visibility gates consumed by the S2/S3 reshaping pipeline."""

    gates: Dict[str, Dict[str, Any]] = {}
    for region, indices in POSE_REGIONS.items():
        selected = [points[index] for index in indices if index < len(points)]
        if not selected:
            gates[region] = {
                "min_visibility": 0.0,
                "min_presence": 0.0,
                "level": "skip",
            }
            continue
        region_visibility = min(_visibility(point) for point in selected)
        region_presence = min(_presence(point) for point in selected)
        if region_presence < min_presence:
            level = "skip"
        elif region_visibility >= min_visibility_full:
            level = "full"
        elif region_visibility >= min_visibility_reduced:
            level = "reduced"
        else:
            level = "skip"
        gates[region] = {
            "min_visibility": _round(region_visibility),
            "min_presence": _round(region_presence),
            "level": level,
        }
    return gates


def pose_confidence(points: Sequence[Mapping[str, float]]) -> float:
    """Derived pose visibility quality in ``[0, 1]`` (NOT a detector score)."""

    if not points:
        return 0.0
    visibilities = [_visibility(point) for point in points]
    core = [visibilities[index] for index in POSE_CORE_INDICES if index < len(visibilities)]
    core_mean = sum(core) / len(core) if core else 0.0
    overall_mean = sum(visibilities) / len(visibilities)
    visible_fraction = sum(1 for value in visibilities if value >= REDUCED_VISIBILITY) / len(
        visibilities
    )
    score = 0.5 * core_mean + 0.3 * overall_mean + 0.2 * visible_fraction
    return _round(clamp(score))


def pose_landmark_count() -> int:
    """Number of BlazePose landmarks (33) — used by self-tests."""

    return 33
