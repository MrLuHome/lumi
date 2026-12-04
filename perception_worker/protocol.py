"""IPC protocol v1 for the LUMI perception worker.

Transport
---------
stdin/stdout, one UTF-8 JSON object per line (JSONL).  ``stderr`` is log-only.
Image pixels are **never** embedded in the JSON: requests point at a raw pixel
file produced by the Rust side, and large arrays (segmentation masks) are
written back as raw ``f32le`` files whose paths live inside the worker's own
temporary directory.

This module is deliberately dependency-free (Python stdlib only) so the
protocol layer can be unit-tested without MediaPipe installed.

Message summary
---------------
hello (Rust -> worker)::

    {"protocol":1,"type":"hello","model_dir":"/abs/path","max_workers":1,"warmup":true}

ready (worker -> Rust)::

    {"protocol":1,"type":"ready","worker_pid":123,
     "mediapipe_version":"1.2.3","cold_start_ms":123.4,
     "models":{"face_landmarker":{"id":...,"version":...,"sha256":...},
               "pose_landmarker_full":{"id":...,"version":...,"sha256":...}}}

request (Rust -> worker)::

    {"protocol":1,"type":"request","request_id":"<uuid>",
     "task":"face_landmarker","image_path":"/tmp/x.rgba",
     "image_width":1920,"image_height":1280,"pixel_format":"rgba8",
     "options":{...}}

response (worker -> Rust)::

    {"protocol":1,"type":"response","request_id":"<uuid>","task":"...",
     "status":"ok|no_detection|unsupported|error","elapsed_ms":12.3,
     "model":{"id":...,"version":...,"sha256":...},
     "coordinate_space":"image_pixels_normalized","image_size":[w,h],
     "results":{...}[,"error":{"code":"E_...","message":"..."}]}

Startup failures are reported as ``{"protocol":1,"type":"error","error":{...}}``
before the worker exits.  A ``{"type":"shutdown"}`` message makes the worker
reply ``{"protocol":1,"type":"bye"}`` and exit cleanly (optional; the Rust side
may also just close stdin / kill the process).
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import Any, Dict, Mapping, Optional

# ---------------------------------------------------------------------------
# constants
# ---------------------------------------------------------------------------

PROTOCOL_VERSION = 1
WORKER_NAME = "lumi-perception-worker"
WORKER_VERSION = "1.0.0"

TASK_FACE_LANDMARKER = "face_landmarker"
TASK_POSE_LANDMARKER = "pose_landmarker"
TASK_SELF_TEST = "self_test"
TASK_SHUTDOWN = "shutdown"

SUPPORTED_TASKS = (TASK_FACE_LANDMARKER, TASK_POSE_LANDMARKER, TASK_SELF_TEST)

#: pixel_format -> bytes per pixel.  The Rust side sends tightly packed raw
#: files; ``rgba8`` is the primary format (alpha is ignored), ``rgb8`` is
#: accepted as a convenience for diagnostics / other call sites.
PIXEL_FORMATS: Dict[str, int] = {"rgba8": 4, "rgb8": 3}

COORDINATE_SPACE = "image_pixels_normalized"
MAX_MESSAGE_BYTES = 1 << 20  # 1 MiB: request lines only carry metadata

#: Hard guard against pathological inputs (100 MP RGBA is already 400 MB).
MAX_IMAGE_PIXELS = 100_000_000
MAX_IMAGE_DIMENSION = 100_000

# error codes ---------------------------------------------------------------
E_BAD_JSON = "E_BAD_JSON"
E_BAD_MESSAGE = "E_BAD_MESSAGE"
E_MESSAGE_TOO_LONG = "E_MESSAGE_TOO_LONG"
E_PROTOCOL_VERSION = "E_PROTOCOL_VERSION"
E_EXPECTED_HELLO = "E_EXPECTED_HELLO"
E_ALREADY_READY = "E_ALREADY_READY"
E_BAD_HELLO = "E_BAD_HELLO"
E_NO_MODEL_DIR = "E_NO_MODEL_DIR"
E_MODEL_DIR_NOT_FOUND = "E_MODEL_DIR_NOT_FOUND"
E_MODEL_NOT_FOUND = "E_MODEL_NOT_FOUND"
E_MODEL_SIZE_MISMATCH = "E_MODEL_SIZE_MISMATCH"
E_MODEL_HASH_MISMATCH = "E_MODEL_HASH_MISMATCH"
E_MODEL_LOAD_FAILED = "E_MODEL_LOAD_FAILED"
E_UNKNOWN_TASK = "E_UNKNOWN_TASK"
E_UNKNOWN_MESSAGE_TYPE = "E_UNKNOWN_MESSAGE_TYPE"
E_BAD_REQUEST = "E_BAD_REQUEST"
E_BAD_OPTIONS = "E_BAD_OPTIONS"
E_UNSUPPORTED_PIXEL_FORMAT = "E_UNSUPPORTED_PIXEL_FORMAT"
E_IMAGE_NOT_FOUND = "E_IMAGE_NOT_FOUND"
E_IMAGE_READ_FAILED = "E_IMAGE_READ_FAILED"
E_IMAGE_SIZE_MISMATCH = "E_IMAGE_SIZE_MISMATCH"
E_IMAGE_TOO_LARGE = "E_IMAGE_TOO_LARGE"
E_INFERENCE_FAILED = "E_INFERENCE_FAILED"
E_MASK_WRITE_FAILED = "E_MASK_WRITE_FAILED"
E_INTERNAL = "E_INTERNAL"


class WorkerError(Exception):
    """A protocol-visible error raised by the worker.

    ``status`` is one of ``"error"`` / ``"unsupported"``; it is copied into the
    response envelope so that Rust can distinguish "this request is invalid"
    from "this request is valid but this capability is not supported".
    """

    def __init__(self, code: str, message: str, status: str = "error") -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.status = status

    def to_dict(self) -> Dict[str, str]:
        return {"code": self.code, "message": self.message}

    def __reduce__(self):  # pragma: no cover - friendlier pickling/debugging
        return (self.__class__, (self.code, self.message, self.status))


# ---------------------------------------------------------------------------
# JSON helpers
# ---------------------------------------------------------------------------


def dumps(message: Mapping[str, Any]) -> str:
    """Serialise a protocol message deterministically (compact, ASCII)."""

    return json.dumps(message, ensure_ascii=True, separators=(",", ":"), allow_nan=False)


def parse_message(line: str) -> Dict[str, Any]:
    """Parse one JSONL line into a dict, raising :class:`WorkerError`."""

    try:
        payload = json.loads(line)
    except (ValueError, TypeError) as exc:
        raise WorkerError(E_BAD_JSON, f"invalid JSON line: {exc}") from exc
    if not isinstance(payload, dict):
        raise WorkerError(E_BAD_MESSAGE, "protocol message must be a JSON object")
    return payload


def check_protocol(payload: Mapping[str, Any], require: bool = False) -> None:
    """Validate the ``protocol`` field.

    ``require=False`` treats a missing field as protocol 1 (lenient for
    hand-written diagnostics), but any *present* value must match.
    """

    if "protocol" not in payload:
        if require:
            raise WorkerError(
                E_PROTOCOL_VERSION,
                f"missing protocol field; expected {PROTOCOL_VERSION}",
            )
        return
    value = payload["protocol"]
    if isinstance(value, bool) or not isinstance(value, int) or value != PROTOCOL_VERSION:
        raise WorkerError(
            E_PROTOCOL_VERSION,
            f"unsupported protocol {value!r}; this worker speaks protocol {PROTOCOL_VERSION}",
        )


# ---------------------------------------------------------------------------
# response / handshake builders
# ---------------------------------------------------------------------------


def response(
    request_id: Optional[str],
    task: Optional[str],
    status: str,
    elapsed_ms: float,
    *,
    model: Optional[Mapping[str, str]] = None,
    coordinate_space: Optional[str] = None,
    image_size: Optional[list] = None,
    results: Optional[Mapping[str, Any]] = None,
    error: Optional[Mapping[str, str]] = None,
) -> Dict[str, Any]:
    """Build a response envelope (the single response shape of protocol v1)."""

    message: Dict[str, Any] = {
        "protocol": PROTOCOL_VERSION,
        "type": "response",
        "request_id": request_id,
        "task": task,
        "status": status,
        "elapsed_ms": round(float(elapsed_ms), 3),
        "model": dict(model) if model is not None else None,
        "coordinate_space": coordinate_space,
        "image_size": list(image_size) if image_size is not None else None,
        "results": dict(results) if results is not None else None,
    }
    if error is not None:
        message["error"] = dict(error)
    return message


def model_info(model_id: str, version: str, sha256: str) -> Dict[str, str]:
    """The ``model`` object echoed in responses and the ready handshake."""

    return {"id": model_id, "version": version, "sha256": sha256}


def ready_message(
    worker_pid: int,
    mediapipe_version: str,
    models: Mapping[str, Mapping[str, str]],
    cold_start_ms: float,
) -> Dict[str, Any]:
    return {
        "protocol": PROTOCOL_VERSION,
        "type": "ready",
        "worker_pid": worker_pid,
        "mediapipe_version": mediapipe_version,
        "models": {key: dict(value) for key, value in models.items()},
        "cold_start_ms": round(float(cold_start_ms), 2),
    }


def startup_error_message(code: str, message: str) -> Dict[str, Any]:
    return {
        "protocol": PROTOCOL_VERSION,
        "type": "error",
        "error": {"code": code, "message": message},
    }


def bye_message() -> Dict[str, Any]:
    return {"protocol": PROTOCOL_VERSION, "type": "bye", "status": "ok"}


# ---------------------------------------------------------------------------
# request options
# ---------------------------------------------------------------------------


def _option_error(name: str, detail: str) -> WorkerError:
    return WorkerError(E_BAD_OPTIONS, f"invalid option {name!r}: {detail}")


def _opt_number(value: Any, name: str, minimum: float, maximum: float) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise _option_error(name, f"expected a number, got {type(value).__name__}")
    number = float(value)
    if not (minimum <= number <= maximum):
        raise _option_error(name, f"expected {minimum} <= value <= {maximum}, got {number}")
    return number


def _opt_int(value: Any, name: str, minimum: int, maximum: int) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise _option_error(name, f"expected an integer, got {type(value).__name__}")
    if not (minimum <= value <= maximum):
        raise _option_error(name, f"expected {minimum} <= value <= {maximum}, got {value}")
    return value


def _opt_bool(value: Any, name: str) -> bool:
    if not isinstance(value, bool):
        raise _option_error(name, f"expected true/false, got {type(value).__name__}")
    return value


def _options(raw: Any) -> Mapping[str, Any]:
    if raw is None:
        return {}
    if not isinstance(raw, dict):
        raise WorkerError(E_BAD_OPTIONS, "options must be a JSON object")
    return raw


@dataclass(frozen=True)
class FaceOptions:
    """Face landmarker options (mirrors the documented IPC options)."""

    num_faces: int = 4
    min_face_detection_confidence: float = 0.5
    min_face_presence_confidence: float = 0.5
    output_blendshapes: bool = True
    output_transformation_matrix: bool = True

    @property
    def cache_key(self) -> tuple:
        return (
            self.num_faces,
            self.min_face_detection_confidence,
            self.min_face_presence_confidence,
            self.output_blendshapes,
            self.output_transformation_matrix,
        )

    def describe(self) -> Dict[str, Any]:
        return {
            "num_faces": self.num_faces,
            "min_face_detection_confidence": self.min_face_detection_confidence,
            "min_face_presence_confidence": self.min_face_presence_confidence,
            "output_blendshapes": self.output_blendshapes,
            "output_transformation_matrix": self.output_transformation_matrix,
        }


@dataclass(frozen=True)
class PoseOptions:
    """Pose landmarker options (mirrors the documented IPC options)."""

    num_poses: int = 1
    min_pose_detection_confidence: float = 0.5
    min_pose_presence_confidence: float = 0.5
    output_segmentation_mask: bool = True

    @property
    def cache_key(self) -> tuple:
        return (
            self.num_poses,
            self.min_pose_detection_confidence,
            self.min_pose_presence_confidence,
            self.output_segmentation_mask,
        )

    def describe(self) -> Dict[str, Any]:
        return {
            "num_poses": self.num_poses,
            "min_pose_detection_confidence": self.min_pose_detection_confidence,
            "min_pose_presence_confidence": self.min_pose_presence_confidence,
            "output_segmentation_mask": self.output_segmentation_mask,
        }


def parse_face_options(raw: Any) -> FaceOptions:
    options = _options(raw)
    defaults = FaceOptions()
    return FaceOptions(
        num_faces=_opt_int(options.get("num_faces", defaults.num_faces), "num_faces", 1, 16),
        min_face_detection_confidence=_opt_number(
            options.get(
                "min_face_detection_confidence", defaults.min_face_detection_confidence
            ),
            "min_face_detection_confidence",
            0.0,
            1.0,
        ),
        min_face_presence_confidence=_opt_number(
            options.get("min_face_presence_confidence", defaults.min_face_presence_confidence),
            "min_face_presence_confidence",
            0.0,
            1.0,
        ),
        output_blendshapes=_opt_bool(
            options.get("output_blendshapes", defaults.output_blendshapes),
            "output_blendshapes",
        ),
        output_transformation_matrix=_opt_bool(
            options.get("output_transformation_matrix", defaults.output_transformation_matrix),
            "output_transformation_matrix",
        ),
    )


def parse_pose_options(raw: Any) -> PoseOptions:
    options = _options(raw)
    defaults = PoseOptions()
    return PoseOptions(
        num_poses=_opt_int(options.get("num_poses", defaults.num_poses), "num_poses", 1, 8),
        min_pose_detection_confidence=_opt_number(
            options.get(
                "min_pose_detection_confidence", defaults.min_pose_detection_confidence
            ),
            "min_pose_detection_confidence",
            0.0,
            1.0,
        ),
        min_pose_presence_confidence=_opt_number(
            options.get("min_pose_presence_confidence", defaults.min_pose_presence_confidence),
            "min_pose_presence_confidence",
            0.0,
            1.0,
        ),
        output_segmentation_mask=_opt_bool(
            options.get("output_segmentation_mask", defaults.output_segmentation_mask),
            "output_segmentation_mask",
        ),
    )
