"""MediaPipe Tasks runtime: model verification, landmarker cache, inference.

Everything in this module runs fully offline.  The only inputs are the two
official ``.task`` model bundles from ``model_dir`` (path supplied by Rust in
the hello handshake) and the raw RGB buffers described in
:mod:`perception_worker.protocol`.

Model pinning
-------------
The worker pins the exact official model files by size + SHA256 (the same files
audited in S0).  A mismatch is a startup error (``E_MODEL_HASH_MISMATCH``) so a
silent model swap can never invalidate the confidence/gating thresholds.

Coordinates
-----------
All landmark ``x``/``y`` values are normalized to the *input image* pixel
geometry (``[0, 1]`` for in-frame content); ``z`` keeps MediaPipe's normalized
depth scale (roughly image-width units, origin at the face/pose centre).  The
Rust side is responsible for the EXIF-corrected full-resolution <-> worker
image transform, because the worker only ever sees the pixels it is given.
"""

from __future__ import annotations

import hashlib
import logging
import math
import os
import time
from collections import OrderedDict
from dataclasses import dataclass
from typing import Any, Dict, List, Mapping, Optional, Sequence, Tuple

import numpy as np

from . import _stubs

# The stubs *must* be in sys.modules before mediapipe is imported: the official
# wheel imports OpenCV/Matplotlib at import time even though the worker never
# draws.  See perception_worker/_stubs.py.
_stubs.install()

import mediapipe as mp  # noqa: E402  (import order is intentional)
from mediapipe.tasks.python import vision  # noqa: E402

from . import quality  # noqa: E402
from .protocol import (  # noqa: E402
    E_MODEL_DIR_NOT_FOUND,
    E_MODEL_HASH_MISMATCH,
    E_MODEL_LOAD_FAILED,
    E_MODEL_NOT_FOUND,
    E_MODEL_SIZE_MISMATCH,
    FaceOptions,
    PoseOptions,
    WorkerError,
    model_info,
)

logger = logging.getLogger("lumi.perception_worker")

MEDIAPIPE_VERSION = getattr(mp, "__version__", "unknown")
FACE_LANDMARK_COUNT = 478
FACE_BLENDSHAPE_COUNT = 52
POSE_LANDMARK_COUNT = 33

_HASH_CHUNK_BYTES = 1024 * 1024


@dataclass(frozen=True)
class ModelSpec:
    """Pinned official MediaPipe Tasks model bundle."""

    key: str
    filename: str
    model_id: str
    version: str
    sha256: str
    size_bytes: int
    license: str = "Apache-2.0"

    @property
    def info(self) -> Dict[str, str]:
        return model_info(self.model_id, self.version, self.sha256)


#: Official MediaPipe Face Landmarker (float16 bundle, GCS version ``float16/1``).
#: Source: https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task
FACE_MODEL = ModelSpec(
    key="face_landmarker",
    filename="face_landmarker.task",
    model_id="mediapipe-face-landmarker",
    version="float16/1",
    sha256="64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff",
    size_bytes=3758596,
)

#: Official MediaPipe Pose Landmarker "full" bundle (float16, GCS version ``float16/1``).
#: Source: https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_full/float16/1/pose_landmarker_full.task
POSE_MODEL = ModelSpec(
    key="pose_landmarker_full",
    filename="pose_landmarker_full.task",
    model_id="mediapipe-pose-landmarker-full",
    version="float16/1",
    sha256="5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1",
    size_bytes=9398198,
)

REQUIRED_MODELS: Tuple[ModelSpec, ...] = (FACE_MODEL, POSE_MODEL)

#: Task name -> required model spec.
TASK_MODELS: Dict[str, ModelSpec] = {
    "face_landmarker": FACE_MODEL,
    "pose_landmarker": POSE_MODEL,
}

#: Maximum number of landmarker instances kept alive (one per distinct option set).
MAX_CACHED_LANDMARKERS = 6

#: Warm-up image side length (small, synthetic; no user data involved).
WARMUP_SIZE = 256


def sha256_file(path: str, chunk_bytes: int = _HASH_CHUNK_BYTES) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        while True:
            chunk = handle.read(chunk_bytes)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def _round6(value: Any) -> float:
    try:
        number = float(value)
    except (TypeError, ValueError):
        return 0.0
    if not math.isfinite(number):
        return 0.0
    return round(number, 6)


def _xyz(point: Any) -> Dict[str, float]:
    return {"x": _round6(point.x), "y": _round6(point.y), "z": _round6(point.z)}


def _pose_point(point: Any) -> Dict[str, float]:
    if point is None:
        return {"x": 0.0, "y": 0.0, "z": 0.0, "visibility": 0.0, "presence": 0.0}
    return {
        "x": _round6(point.x),
        "y": _round6(point.y),
        "z": _round6(point.z),
        "visibility": _round6(point.visibility if point.visibility is not None else 0.0),
        "presence": _round6(point.presence if point.presence is not None else 0.0),
    }


class ModelRegistry:
    """Verifies model files, owns the landmarker instances and runs inference."""

    def __init__(self, model_dir: str) -> None:
        if not isinstance(model_dir, str) or not model_dir:
            raise WorkerError(E_MODEL_DIR_NOT_FOUND, "model_dir must be a non-empty path")
        self.model_dir = os.path.abspath(model_dir)
        if not os.path.isdir(self.model_dir):
            raise WorkerError(
                E_MODEL_DIR_NOT_FOUND,
                f"model_dir does not exist or is not a directory: {self.model_dir}",
            )
        self._paths: Dict[str, str] = {}
        self._infos: Dict[str, Dict[str, str]] = {}
        self._verified: Dict[str, Dict[str, Any]] = {}
        for spec in REQUIRED_MODELS:
            self._verify_model(spec)
        self._face_cache: "OrderedDict[tuple, Any]" = OrderedDict()
        self._pose_cache: "OrderedDict[tuple, Any]" = OrderedDict()
        self._closed = False
        logger.info(
            "model registry ready: dir=%s mediapipe=%s face=%s pose=%s",
            self.model_dir,
            MEDIAPIPE_VERSION,
            FACE_MODEL.sha256[:12],
            POSE_MODEL.sha256[:12],
        )

    # -- verification -----------------------------------------------------

    def _verify_model(self, spec: ModelSpec) -> None:
        path = os.path.join(self.model_dir, spec.filename)
        if not os.path.isfile(path):
            raise WorkerError(
                E_MODEL_NOT_FOUND,
                f"required model file is missing: {path} (expected {spec.filename})",
            )
        try:
            size = os.path.getsize(path)
        except OSError as exc:
            raise WorkerError(E_MODEL_NOT_FOUND, f"cannot stat model file {path}: {exc}") from exc
        if size != spec.size_bytes:
            raise WorkerError(
                E_MODEL_SIZE_MISMATCH,
                f"model file {path} has {size} bytes, expected {spec.size_bytes} "
                f"({spec.filename})",
            )
        try:
            actual = sha256_file(path)
        except OSError as exc:
            raise WorkerError(E_MODEL_NOT_FOUND, f"cannot read model file {path}: {exc}") from exc
        if actual != spec.sha256:
            raise WorkerError(
                E_MODEL_HASH_MISMATCH,
                f"model file {path} SHA256 {actual} does not match the pinned "
                f"{spec.sha256}; refusing to run with an unverified model",
            )
        self._paths[spec.key] = path
        self._infos[spec.key] = spec.info
        self._verified[spec.key] = {
            "path": path,
            "size_bytes": spec.size_bytes,
            "sha256": spec.sha256,
            "license": spec.license,
        }

    # -- metadata ---------------------------------------------------------

    def model_infos(self) -> Dict[str, Dict[str, str]]:
        """Models object for the ready handshake, keyed per protocol."""

        return {spec.key: dict(self._infos[spec.key]) for spec in REQUIRED_MODELS}

    def model_info_for_task(self, task: str) -> Dict[str, str]:
        spec = TASK_MODELS.get(task)
        if spec is None:
            raise WorkerError("E_UNKNOWN_TASK", f"unknown task {task!r}")
        return dict(self._infos[spec.key])

    def model_details(self) -> Dict[str, Dict[str, Any]]:
        """Diagnostic view used by the ``self_test`` task."""

        return {spec.key: dict(self._verified[spec.key]) for spec in REQUIRED_MODELS}

    def model_path(self, key: str) -> str:
        return self._paths[key]

    # -- landmarker cache -------------------------------------------------

    def _evict(self, cache: "OrderedDict[tuple, Any]") -> None:
        while len(cache) >= MAX_CACHED_LANDMARKERS:
            _, landmarker = cache.popitem(last=False)
            try:
                landmarker.close()
            except Exception:  # pragma: no cover - defensive close
                logger.warning("failed to close evicted landmarker", exc_info=True)

    def face_landmarker(self, options: FaceOptions) -> Any:
        key = options.cache_key
        cached = self._face_cache.get(key)
        if cached is not None:
            self._face_cache.move_to_end(key)
            return cached
        self._evict(self._face_cache)
        mp_options = vision.FaceLandmarkerOptions(
            base_options=mp.tasks.BaseOptions(model_asset_path=self._paths[FACE_MODEL.key]),
            running_mode=vision.RunningMode.IMAGE,
            num_faces=options.num_faces,
            min_face_detection_confidence=options.min_face_detection_confidence,
            min_face_presence_confidence=options.min_face_presence_confidence,
            min_tracking_confidence=0.5,
            output_face_blendshapes=options.output_blendshapes,
            output_facial_transformation_matrixes=options.output_transformation_matrix,
        )
        try:
            landmarker = vision.FaceLandmarker.create_from_options(mp_options)
        except Exception as exc:  # noqa: BLE001 - report every load failure explicitly
            raise WorkerError(
                E_MODEL_LOAD_FAILED,
                f"failed to create FaceLandmarker from {self._paths[FACE_MODEL.key]}: {exc}",
            ) from exc
        self._face_cache[key] = landmarker
        logger.info(
            "created FaceLandmarker (num_faces=%s det_conf=%s blendshapes=%s matrix=%s)",
            options.num_faces,
            options.min_face_detection_confidence,
            options.output_blendshapes,
            options.output_transformation_matrix,
        )
        return landmarker

    def pose_landmarker(self, options: PoseOptions) -> Any:
        key = options.cache_key
        cached = self._pose_cache.get(key)
        if cached is not None:
            self._pose_cache.move_to_end(key)
            return cached
        self._evict(self._pose_cache)
        mp_options = vision.PoseLandmarkerOptions(
            base_options=mp.tasks.BaseOptions(model_asset_path=self._paths[POSE_MODEL.key]),
            running_mode=vision.RunningMode.IMAGE,
            num_poses=options.num_poses,
            min_pose_detection_confidence=options.min_pose_detection_confidence,
            min_pose_presence_confidence=options.min_pose_presence_confidence,
            min_tracking_confidence=0.5,
            output_segmentation_masks=options.output_segmentation_mask,
        )
        try:
            landmarker = vision.PoseLandmarker.create_from_options(mp_options)
        except Exception as exc:  # noqa: BLE001
            raise WorkerError(
                E_MODEL_LOAD_FAILED,
                f"failed to create PoseLandmarker from {self._paths[POSE_MODEL.key]}: {exc}",
            ) from exc
        self._pose_cache[key] = landmarker
        logger.info(
            "created PoseLandmarker (num_poses=%s det_conf=%s mask=%s)",
            options.num_poses,
            options.min_pose_detection_confidence,
            options.output_segmentation_mask,
        )
        return landmarker

    # -- warm-up ----------------------------------------------------------

    def warmup(self) -> Dict[str, float]:
        """Create both default landmarkers and run one synthetic-image detect.

        No user data is involved: a black RGB image cannot contain a face/pose,
        so this only exercises the model loading + inference graph plumbing.
        The returned individual timings are for diagnostics only.
        """

        timings: Dict[str, float] = {}
        image = np.zeros((WARMUP_SIZE, WARMUP_SIZE, 3), dtype=np.uint8)
        mp_image = mp.Image(image_format=mp.ImageFormat.SRGB, data=image)

        started = time.perf_counter()
        face = self.face_landmarker(FaceOptions())
        face.detect(mp_image)
        timings["face_ms"] = round((time.perf_counter() - started) * 1000.0, 2)

        started = time.perf_counter()
        pose = self.pose_landmarker(PoseOptions())
        pose.detect(mp_image)
        timings["pose_ms"] = round((time.perf_counter() - started) * 1000.0, 2)

        timings["total_ms"] = round(timings["face_ms"] + timings["pose_ms"], 2)
        logger.info(
            "warmup done: face=%sms pose=%sms", timings["face_ms"], timings["pose_ms"]
        )
        return timings

    # -- inference --------------------------------------------------------

    @staticmethod
    def _make_mp_image(rgb: np.ndarray) -> Any:
        if rgb.dtype != np.uint8 or rgb.ndim != 3 or rgb.shape[2] != 3:
            raise WorkerError(
                "E_INTERNAL",
                f"internal error: expected (h,w,3) uint8 RGB buffer, got "
                f"{rgb.dtype} {rgb.shape}",
            )
        return mp.Image(image_format=mp.ImageFormat.SRGB, data=rgb)

    def _extract_faces(
        self,
        result: Any,
        options: FaceOptions,
        crop_box: Optional[Tuple[int, int, int, int]] = None,
        full_size: Optional[Tuple[int, int]] = None,
    ) -> List[Dict[str, Any]]:
        landmark_lists: Sequence[Sequence[Any]] = result.face_landmarks or []
        blendshape_lists: Sequence[Sequence[Any]] = result.face_blendshapes or []
        matrix_list: Sequence[Any] = result.facial_transformation_matrixes or []

        faces: List[Dict[str, Any]] = []
        for index, landmarks in enumerate(landmark_lists):
            if not landmarks:
                continue
            if crop_box is not None and full_size is not None:
                tx0, ty0, tw, th = crop_box
                fw, fh = full_size
                scale_x = tw / max(1, fw)
                scale_y = th / max(1, fh)
                ox = tx0 / max(1, fw)
                oy = ty0 / max(1, fh)
                points = [
                    {
                        "x": _round6(ox + float(point.x) * scale_x),
                        "y": _round6(oy + float(point.y) * scale_y),
                        "z": _round6(float(point.z) * scale_x),
                    }
                    for point in landmarks
                ]
            else:
                points = [_xyz(point) for point in landmarks]

            bbox = quality.face_bbox(points)

            matrix: Optional[List[float]] = None
            if options.output_transformation_matrix:
                raw_matrix = matrix_list[index] if index < len(matrix_list) else None
                if raw_matrix is not None:
                    flat = np.asarray(raw_matrix, dtype=np.float64).reshape(-1)
                    if flat.size == 16 and np.all(np.isfinite(flat)):
                        matrix = [round(float(value), 6) for value in flat.tolist()]
                    else:
                        logger.warning(
                            "face %s returned a malformed transformation matrix (size=%s)",
                            index,
                            flat.size,
                        )

            blendshapes: List[Dict[str, Any]] = []
            if options.output_blendshapes and index < len(blendshape_lists):
                for category in blendshape_lists[index] or []:
                    blendshapes.append(
                        {
                            "name": getattr(category, "category_name", ""),
                            "score": _round6(getattr(category, "score", 0.0)),
                        }
                    )

            faces.append(
                {
                    "face_id": f"f{index}",
                    "confidence": quality.face_confidence(points, bbox, matrix),
                    "confidence_source": quality.FACE_CONFIDENCE_SOURCE,
                    "bbox": bbox,
                    "landmarks": points,
                    "blendshapes": blendshapes,
                    "transformation_matrix": matrix if matrix is not None else [],
                }
            )
        return faces

    @staticmethod
    def _bbox_iou(a: Mapping[str, float], b: Mapping[str, float]) -> float:
        ax0, ay0 = a["x"], a["y"]
        ax1, ay1 = ax0 + a["width"], ay0 + a["height"]
        bx0, by0 = b["x"], b["y"]
        bx1, by1 = bx0 + b["width"], by0 + b["height"]
        ix = max(0.0, min(ax1, bx1) - max(ax0, bx0))
        iy = max(0.0, min(ay1, by1) - max(ay0, by0))
        inter = ix * iy
        if inter <= 0.0:
            return 0.0
        union = a["width"] * a["height"] + b["width"] * b["height"] - inter
        return inter / union if union > 0.0 else 0.0

    @staticmethod
    def _tile_windows(width: int, height: int, grid: int, tile_frac: float) -> List[Tuple[int, int, int, int]]:
        tw = max(64, int(round(width * tile_frac)))
        th = max(64, int(round(height * tile_frac)))
        if tw >= width and th >= height:
            return [(0, 0, width, height)]
        xs = [0] if grid <= 1 or tw >= width else [
            int(round(i * (width - tw) / (grid - 1))) for i in range(grid)
        ]
        ys = [0] if grid <= 1 or th >= height else [
            int(round(j * (height - th) / (grid - 1))) for j in range(grid)
        ]
        windows: List[Tuple[int, int, int, int]] = []
        for ty in ys:
            for tx in xs:
                windows.append((tx, ty, min(tw, width - tx), min(th, height - ty)))
        return windows

    def detect_face(
        self, rgb: np.ndarray, options: FaceOptions
    ) -> Tuple[List[Dict[str, Any]], float]:
        """Run FaceLandmarker in IMAGE mode; falls back to multi-scale tiles for distant faces."""

        landmarker = self.face_landmarker(options)
        mp_image = self._make_mp_image(rgb)
        started = time.perf_counter()
        try:
            result = landmarker.detect(mp_image)
        except Exception as exc:  # noqa: BLE001 - report, keep the worker alive
            raise WorkerError(
                "E_INFERENCE_FAILED", f"FaceLandmarker inference failed: {exc}"
            ) from exc

        faces = self._extract_faces(result, options)

        # 远景/全身照兜底：MediaPipe 内部 BlazeFace 会把全图缩到 ~192px，远景小脸容易漏检；
        # 仅在全图返回 0 张人脸时触发重叠分块多尺度检测，近景照零额外耗时。
        if not faces and rgb.shape[0] >= 256 and rgb.shape[1] >= 256:
            h, w = rgb.shape[:2]
            tile_options = FaceOptions(
                num_faces=options.num_faces,
                min_face_detection_confidence=min(options.min_face_detection_confidence, 0.35),
                min_face_presence_confidence=min(options.min_face_presence_confidence, 0.35),
                output_blendshapes=options.output_blendshapes,
                output_transformation_matrix=options.output_transformation_matrix,
            )
            tile_landmarker = self.face_landmarker(tile_options)
            collected: List[Dict[str, Any]] = []

            for grid, frac in ((2, 0.60), (3, 0.42)):
                for tx, ty, tw, th in self._tile_windows(w, h, grid, frac):
                    crop = np.ascontiguousarray(rgb[ty : ty + th, tx : tx + tw])
                    tile_mp = self._make_mp_image(crop)
                    try:
                        tile_res = tile_landmarker.detect(tile_mp)
                    except Exception:
                        continue
                    collected.extend(
                        self._extract_faces(
                            tile_res,
                            tile_options,
                            crop_box=(tx, ty, tw, th),
                            full_size=(w, h),
                        )
                    )
                if collected:
                    break

            collected.sort(key=lambda item: item["confidence"], reverse=True)
            deduped: List[Dict[str, Any]] = []
            for cand in collected:
                if all(self._bbox_iou(cand["bbox"], kept["bbox"]) <= 0.45 for kept in deduped):
                    cand["face_id"] = f"f{len(deduped)}"
                    deduped.append(cand)
                if len(deduped) >= options.num_faces:
                    break
            faces = deduped

        inference_ms = (time.perf_counter() - started) * 1000.0
        return faces, round(inference_ms, 3)

    def detect_pose(
        self, rgb: np.ndarray, options: PoseOptions
    ) -> Tuple[List[Dict[str, Any]], float]:
        """Run PoseLandmarker in IMAGE mode; returns (poses, inference_ms).

        Each pose dict contains a private ``_mask_array`` key holding the raw
        segmentation mask (``np.ndarray``); the worker replaces it with the
        on-disk ``mask_*`` fields before serialising the response.
        """

        landmarker = self.pose_landmarker(options)
        mp_image = self._make_mp_image(rgb)
        started = time.perf_counter()
        try:
            result = landmarker.detect(mp_image)
        except Exception as exc:  # noqa: BLE001
            raise WorkerError(
                "E_INFERENCE_FAILED", f"PoseLandmarker inference failed: {exc}"
            ) from exc
        inference_ms = (time.perf_counter() - started) * 1000.0

        normalized_lists: Sequence[Sequence[Any]] = result.pose_landmarks or []
        world_lists: Sequence[Sequence[Any]] = result.pose_world_landmarks or []
        masks: Sequence[Any] = result.segmentation_masks or []

        poses: List[Dict[str, Any]] = []
        for index, landmarks in enumerate(normalized_lists):
            if not landmarks:
                continue
            points = [_pose_point(point) for point in landmarks]
            world_points = (
                [_pose_point(point) for point in world_lists[index]]
                if index < len(world_lists) and world_lists[index]
                else []
            )
            pose: Dict[str, Any] = {
                "pose_id": f"p{index}",
                "confidence": quality.pose_confidence(points),
                "confidence_source": quality.POSE_CONFIDENCE_SOURCE,
                "landmarks": points,
                "world_landmarks": world_points,
                "region_gates": quality.pose_region_gates(points),
                "mask_path": None,
                "mask_width": None,
                "mask_height": None,
                "mask_format": None,
            }
            if options.output_segmentation_mask and index < len(masks) and masks[index] is not None:
                mask_view = masks[index].numpy_view()
                pose["_mask_array"] = np.array(mask_view, dtype=np.float32, copy=True)
            poses.append(pose)

        return poses, round(inference_ms, 3)

    # -- lifecycle --------------------------------------------------------

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        for cache in (self._face_cache, self._pose_cache):
            while cache:
                _, landmarker = cache.popitem(last=False)
                try:
                    landmarker.close()
                except Exception:  # pragma: no cover
                    logger.warning("failed to close landmarker", exc_info=True)

    def cache_stats(self) -> Dict[str, int]:
        return {
            "face_landmarkers": len(self._face_cache),
            "pose_landmarkers": len(self._pose_cache),
            "mediapipe_version_major": int(str(MEDIAPIPE_VERSION).split(".")[0] or 0),
        }
