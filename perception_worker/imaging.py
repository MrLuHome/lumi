"""Raw image loading and raw segmentation-mask writing.

The Rust side sends uncompressed tightly packed pixels (``rgba8`` by default)
and receives segmentation masks as raw little-endian float32 files.  Keeping
pixels out of the JSON stream is a hard requirement of the S1.2 spec: base64
images would blow up both CPU and the IPC latency budget.
"""

from __future__ import annotations

import os
import re
import time
from typing import Optional, Tuple

import numpy as np

from .protocol import (
    E_IMAGE_NOT_FOUND,
    E_IMAGE_READ_FAILED,
    E_IMAGE_SIZE_MISMATCH,
    E_IMAGE_TOO_LARGE,
    E_MASK_WRITE_FAILED,
    E_UNSUPPORTED_PIXEL_FORMAT,
    MAX_IMAGE_DIMENSION,
    MAX_IMAGE_PIXELS,
    PIXEL_FORMATS,
    WorkerError,
)

_SAFE_NAME_RE = re.compile(r"[^A-Za-z0-9_-]+")
MASK_FORMAT = "f32le"


def _validate_dimensions(width: int, height: int) -> None:
    for value, name in ((width, "image_width"), (height, "image_height")):
        if isinstance(value, bool) or not isinstance(value, int):
            raise WorkerError(
                "E_BAD_REQUEST", f"{name} must be an integer, got {type(value).__name__}"
            )
        if value <= 0:
            raise WorkerError("E_BAD_REQUEST", f"{name} must be positive, got {value}")
        if value > MAX_IMAGE_DIMENSION:
            raise WorkerError(
                E_IMAGE_TOO_LARGE,
                f"{name}={value} exceeds the supported maximum {MAX_IMAGE_DIMENSION}",
            )
    if width * height > MAX_IMAGE_PIXELS:
        raise WorkerError(
            E_IMAGE_TOO_LARGE,
            f"image is {width}x{height} = {width * height} pixels, "
            f"which exceeds the supported maximum of {MAX_IMAGE_PIXELS} pixels",
        )


def load_rgb(
    path: str,
    width: int,
    height: int,
    pixel_format: str,
    max_pixels: int = MAX_IMAGE_PIXELS,
) -> np.ndarray:
    """Load a raw pixel file and return a packed ``uint8`` RGB array.

    ``rgba8`` files are ``width*height*4`` bytes (alpha is ignored, per the
    protocol) and ``rgb8`` files are ``width*height*3`` bytes.  The returned
    array is C-contiguous ``(height, width, 3)``; MediaPipe expects exactly
    that for ``mp.ImageFormat.SRGB``.
    """

    _validate_dimensions(width, height)
    if width * height > max_pixels:
        raise WorkerError(
            E_IMAGE_TOO_LARGE,
            f"image is {width}x{height} = {width * height} pixels, "
            f"which exceeds the supported maximum of {max_pixels} pixels",
        )
    if not isinstance(pixel_format, str) or pixel_format not in PIXEL_FORMATS:
        raise WorkerError(
            E_UNSUPPORTED_PIXEL_FORMAT,
            f"unsupported pixel_format {pixel_format!r}; supported: "
            f"{sorted(PIXEL_FORMATS)}",
            status="unsupported",
        )
    bytes_per_pixel = PIXEL_FORMATS[pixel_format]
    expected = width * height * bytes_per_pixel

    if not isinstance(path, str) or not path:
        raise WorkerError("E_BAD_REQUEST", "image_path must be a non-empty string")
    resolved = os.path.abspath(path)
    try:
        stat = os.stat(resolved)
    except FileNotFoundError as exc:
        raise WorkerError(E_IMAGE_NOT_FOUND, f"image file not found: {resolved}") from exc
    except OSError as exc:
        raise WorkerError(E_IMAGE_READ_FAILED, f"cannot stat image file {resolved}: {exc}") from exc
    if not os.path.isfile(resolved):
        raise WorkerError(E_IMAGE_READ_FAILED, f"image path is not a regular file: {resolved}")
    if stat.st_size != expected:
        raise WorkerError(
            E_IMAGE_SIZE_MISMATCH,
            f"image file {resolved} has {stat.st_size} bytes, expected {expected} "
            f"for {width}x{height} {pixel_format}",
        )

    try:
        pixels = np.fromfile(resolved, dtype=np.uint8)
    except (OSError, ValueError) as exc:
        raise WorkerError(E_IMAGE_READ_FAILED, f"cannot read image file {resolved}: {exc}") from exc
    if pixels.size != expected:  # size changed between stat and read
        raise WorkerError(
            E_IMAGE_SIZE_MISMATCH,
            f"image file {resolved} yielded {pixels.size} bytes, expected {expected}",
        )

    if pixel_format == "rgba8":
        rgba = pixels.reshape(height, width, 4)
        # The alpha channel is Rust-owned (it may carry EXIF-unrelated masks);
        # the worker only consumes colour.  Copy because MediaPipe needs a
        # contiguous RGB buffer.
        return np.ascontiguousarray(rgba[..., :3])
    return pixels.reshape(height, width, 3)


def _safe_request_component(value: str) -> str:
    cleaned = _SAFE_NAME_RE.sub("_", value)[:64].strip("_")
    return cleaned or "unknown"


def write_mask_f32(
    directory: str,
    request_id: str,
    pose_id: str,
    mask: np.ndarray,
) -> Tuple[str, int, int]:
    """Write a segmentation mask as a raw f32le file inside ``directory``.

    The mask is written to a temporary file, fsynced and atomically renamed so
    that the Rust side can never observe a partially written mask after the
    response line arrives.  Returns ``(path, width, height)``.
    """

    array = np.asarray(mask)
    if array.ndim == 3 and array.shape[2] == 1:
        array = array[..., 0]
    elif array.ndim != 2:
        raise WorkerError(
            E_MASK_WRITE_FAILED,
            f"segmentation mask has unsupported shape {array.shape}; expected (h,w) or (h,w,1)",
        )
    height, width = int(array.shape[0]), int(array.shape[1])
    if height <= 0 or width <= 0:
        raise WorkerError(E_MASK_WRITE_FAILED, "segmentation mask is empty")
    try:
        contiguous = np.ascontiguousarray(array, dtype=np.float32)
        # MediaPipe 的 mask 视图可能带有近零 denormal/NaN 数值噪声；mask 的公开
        # 语义是 0..1 概率，写盘前统一清洗，避免 Rust 侧读到非有限值。
        np.nan_to_num(contiguous, copy=False, nan=0.0, posinf=1.0, neginf=0.0)
        np.clip(contiguous, 0.0, 1.0, out=contiguous)
    except (TypeError, ValueError) as exc:
        raise WorkerError(E_MASK_WRITE_FAILED, f"cannot convert mask to float32: {exc}") from exc

    name = "mask_{}_{}.f32".format(
        _safe_request_component(request_id), _safe_request_component(pose_id)
    )
    final_path = os.path.join(directory, name)
    temp_path = final_path + ".tmp"
    try:
        with open(temp_path, "wb") as handle:
            handle.write(contiguous.tobytes(order="C"))
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temp_path, final_path)
    except OSError as exc:
        raise WorkerError(E_MASK_WRITE_FAILED, f"cannot write mask {final_path}: {exc}") from exc
    return final_path, width, height


def cleanup_stale_masks(directory: str, max_age_seconds: float = 120.0) -> int:
    """Delete ``mask_*.f32`` leftovers the Rust side never collected."""

    removed = 0
    now = time.time()
    try:
        entries = list(os.scandir(directory))
    except OSError:
        return 0
    for entry in entries:
        if not entry.name.startswith("mask_") or not entry.name.endswith((".f32", ".f32.tmp")):
            continue
        try:
            if now - entry.stat(follow_symlinks=False).st_mtime < max_age_seconds:
                continue
            os.unlink(entry.path)
            removed += 1
        except OSError:
            continue
    return removed


def cleanup_stale_worker_dirs(
    temp_root: Optional[str] = None,
    prefix: str = "lumi_perception_worker_",
    max_age_seconds: float = 86_400.0,
) -> int:
    """Remove abandoned worker temp dirs older than ``max_age_seconds``."""

    import shutil
    import tempfile

    root = temp_root or tempfile.gettempdir()
    removed = 0
    now = time.time()
    try:
        entries = list(os.scandir(root))
    except OSError:
        return 0
    for entry in entries:
        if not entry.name.startswith(prefix) or not entry.is_dir(follow_symlinks=False):
            continue
        try:
            if now - entry.stat(follow_symlinks=False).st_mtime < max_age_seconds:
                continue
            shutil.rmtree(entry.path, ignore_errors=True)
            removed += 1
        except OSError:
            continue
    return removed
