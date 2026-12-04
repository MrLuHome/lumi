"""Long-running stdin/stdout JSONL worker.

The worker is single-threaded by design: the Rust side owns the process pool
(``max_workers``) and the worker simply answers one request at a time, always
echoing the originating ``request_id``.  A single malformed request or image
must never terminate the process (only unrecoverable startup failures do).
"""

from __future__ import annotations

import logging
import os
import shutil
import sys
import tempfile
import time
from typing import Any, Dict, List, Mapping, Optional, Sequence, TextIO

from . import _stubs

# NB: _stubs must be installed before mediapipe is imported anywhere; runtime
# performs the install itself as its first statement, this import keeps the
# ordering explicit from the worker entry module as well.
_stubs.install()

from . import imaging, quality, runtime  # noqa: E402
from .protocol import (  # noqa: E402
    COORDINATE_SPACE,
    E_ALREADY_READY,
    E_BAD_JSON,
    E_BAD_MESSAGE,
    E_BAD_REQUEST,
    E_EXPECTED_HELLO,
    E_INTERNAL,
    E_MESSAGE_TOO_LONG,
    E_MODEL_DIR_NOT_FOUND,
    E_MODEL_LOAD_FAILED,
    E_PROTOCOL_VERSION,
    E_UNKNOWN_MESSAGE_TYPE,
    E_UNKNOWN_TASK,
    MAX_MESSAGE_BYTES,
    PROTOCOL_VERSION,
    SUPPORTED_TASKS,
    TASK_FACE_LANDMARKER,
    TASK_POSE_LANDMARKER,
    TASK_SELF_TEST,
    TASK_SHUTDOWN,
    WORKER_NAME,
    WORKER_VERSION,
    FaceOptions,
    PoseOptions,
    WorkerError,
    bye_message,
    check_protocol,
    dumps,
    model_info,
    parse_face_options,
    parse_message,
    parse_pose_options,
    ready_message,
    response,
    startup_error_message,
)

logger = logging.getLogger("lumi.perception_worker")

#: Exit codes used by the Rust supervisor to distinguish failure classes.
EXIT_OK = 0
EXIT_RUNTIME_ERROR = 1
EXIT_STARTUP_ERROR = 2

#: Stale mask files older than this are removed opportunistically.
MASK_MAX_AGE_SECONDS = 300.0


class Worker:
    """Protocol state machine for the perception worker."""

    def __init__(
        self,
        model_dir: Optional[str] = None,
        process_start: Optional[float] = None,
    ) -> None:
        self._cli_model_dir = model_dir
        self._process_start = process_start if process_start is not None else time.perf_counter()
        self._registry: Optional[runtime.ModelRegistry] = None
        self._temp_dir: Optional[str] = None
        self._ready = False
        self._stop = False
        self._cold_start_ms: Optional[float] = None
        self._warmup_timings: Optional[Dict[str, float]] = None
        self._requests_served = 0
        self._started_epoch = time.time()

    # ------------------------------------------------------------------
    # public API
    # ------------------------------------------------------------------

    @property
    def registry(self) -> runtime.ModelRegistry:
        if self._registry is None:
            raise WorkerError(E_INTERNAL, "internal error: worker is not initialised")
        return self._registry

    @property
    def temp_dir(self) -> str:
        if self._temp_dir is None:
            raise WorkerError(E_INTERNAL, "internal error: worker temp dir is not initialised")
        return self._temp_dir

    def run(self, stdin: TextIO, stdout: TextIO) -> int:
        """Run the handshake + request loop; returns the process exit code."""

        try:
            if not self._handshake(stdin, stdout):
                return EXIT_STARTUP_ERROR
            return self._serve(stdin, stdout)
        except KeyboardInterrupt:  # pragma: no cover - interactive dev only
            logger.warning("interrupted")
            return 130
        finally:
            self._shutdown()

    # ------------------------------------------------------------------
    # handshake
    # ------------------------------------------------------------------

    def _handshake(self, stdin: TextIO, stdout: TextIO) -> bool:
        line = self._read_line(stdin)
        if line is None:
            logger.warning("stdin closed before hello handshake; exiting")
            return False
        if not line.strip():
            logger.warning("empty first line instead of hello handshake; exiting")
            self._write(stdout, startup_error_message(E_EXPECTED_HELLO, "expected hello message"))
            return False
        try:
            message = parse_message(line)
            check_protocol(message, require=True)
            if message.get("type") != "hello":
                raise WorkerError(E_EXPECTED_HELLO, "first message must have type 'hello'")
            hello = self._parse_hello(message)
            self._startup(hello, stdout)
            return True
        except WorkerError as err:
            logger.error("startup failed: %s: %s", err.code, err.message)
            self._write(stdout, startup_error_message(err.code, err.message))
            return False
        except Exception as exc:  # noqa: BLE001 - startup must never crash silently
            logger.exception("unexpected startup failure")
            self._write(
                stdout,
                startup_error_message(
                    E_MODEL_LOAD_FAILED, f"unexpected startup failure: {exc}"
                ),
            )
            return False

    def _parse_hello(self, message: Mapping[str, Any]) -> Dict[str, Any]:
        model_dir = message.get("model_dir")
        if model_dir is None:
            model_dir = self._cli_model_dir
        elif not isinstance(model_dir, str) or not model_dir:
            raise WorkerError(E_BAD_REQUEST, "hello.model_dir must be a non-empty string")
        if not model_dir:
            raise WorkerError(
                E_MODEL_DIR_NOT_FOUND,
                "no model directory supplied: set hello.model_dir or start the worker "
                "with --model-dir",
            )
        if not os.path.isabs(model_dir):
            raise WorkerError(E_BAD_REQUEST, "hello.model_dir must be an absolute path")

        warmup = message.get("warmup", True)
        if not isinstance(warmup, bool):
            raise WorkerError(E_BAD_REQUEST, "hello.warmup must be true/false")

        max_workers = message.get("max_workers", 1)
        if isinstance(max_workers, bool) or not isinstance(max_workers, int) or max_workers < 1:
            raise WorkerError(E_BAD_REQUEST, "hello.max_workers must be a positive integer")
        if max_workers != 1:
            logger.info(
                "hello.max_workers=%s ignored: one worker process handles one request at a time",
                max_workers,
            )
        return {"model_dir": model_dir, "warmup": warmup}

    def _startup(self, hello: Mapping[str, Any], stdout: TextIO) -> None:
        logger.info(
            "starting %s v%s (protocol %s, python %s, frozen=%s)",
            WORKER_NAME,
            WORKER_VERSION,
            PROTOCOL_VERSION,
            sys.version.split()[0],
            getattr(sys, "frozen", False),
        )
        try:
            imaging.cleanup_stale_worker_dirs()
        except Exception:  # pragma: no cover - cleanup is best effort
            logger.warning("stale worker temp dir cleanup failed", exc_info=True)

        try:
            self._registry = runtime.ModelRegistry(str(hello["model_dir"]))
        except WorkerError:
            raise
        except Exception as exc:  # noqa: BLE001
            raise WorkerError(E_MODEL_LOAD_FAILED, f"failed to initialise models: {exc}") from exc

        self._temp_dir = tempfile.mkdtemp(prefix="lumi_perception_worker_")
        os.chmod(self._temp_dir, 0o700)
        logger.info("worker temp dir: %s", self._temp_dir)

        if hello["warmup"]:
            try:
                self._warmup_timings = self.registry.warmup()
            except WorkerError:
                raise
            except Exception as exc:  # noqa: BLE001
                raise WorkerError(E_MODEL_LOAD_FAILED, f"model warm-up failed: {exc}") from exc

        self._cold_start_ms = round((time.perf_counter() - self._process_start) * 1000.0, 2)
        self._ready = True
        ready = ready_message(
            worker_pid=os.getpid(),
            mediapipe_version=runtime.MEDIAPIPE_VERSION,
            models=self.registry.model_infos(),
            cold_start_ms=self._cold_start_ms,
        )
        self._write(stdout, ready)
        logger.info(
            "ready: pid=%s mediapipe=%s cold_start_ms=%s warmup=%s",
            os.getpid(),
            runtime.MEDIAPIPE_VERSION,
            self._cold_start_ms,
            self._warmup_timings,
        )

    # ------------------------------------------------------------------
    # request loop
    # ------------------------------------------------------------------

    def _serve(self, stdin: TextIO, stdout: TextIO) -> int:
        while not self._stop:
            try:
                line = self._read_line(stdin)
            except (OSError, ValueError) as exc:
                logger.warning("stdin read failed: %s", exc)
                return EXIT_RUNTIME_ERROR
            if line is None:
                logger.info("stdin closed; exiting cleanly")
                return EXIT_OK
            if not line.strip():
                continue

            request_started = time.perf_counter()
            if len(line) > MAX_MESSAGE_BYTES:
                self._emit(
                    stdout,
                    response(
                        None,
                        None,
                        "error",
                        (time.perf_counter() - request_started) * 1000.0,
                        error=WorkerError(
                            E_MESSAGE_TOO_LONG,
                            f"message line exceeds {MAX_MESSAGE_BYTES} bytes",
                        ).to_dict(),
                    ),
                )
                continue

            try:
                message = parse_message(line)
            except WorkerError as err:
                self._emit(
                    stdout,
                    response(
                        None,
                        None,
                        err.status,
                        (time.perf_counter() - request_started) * 1000.0,
                        error=err.to_dict(),
                    ),
                )
                continue

            try:
                check_protocol(message)
            except WorkerError as err:
                self._emit(
                    stdout,
                    self._error_envelope(message, err, request_started),
                )
                continue

            message_type = message.get("type")
            if not isinstance(message_type, str):
                self._emit(
                    stdout,
                    self._error_envelope(
                        message,
                        WorkerError(E_BAD_MESSAGE, "message.type must be a string"),
                        request_started,
                    ),
                )
                continue

            if message_type == "request":
                result = self._handle_request(message, request_started)
                if result is not None:
                    self._emit(stdout, result)
            elif message_type == TASK_SHUTDOWN:
                logger.info("shutdown requested; exiting cleanly")
                self._emit(stdout, bye_message())
                return EXIT_OK
            elif message_type == "hello":
                self._emit(
                    stdout,
                    self._error_envelope(
                        message,
                        WorkerError(E_ALREADY_READY, "worker is already initialised"),
                        request_started,
                    ),
                )
            else:
                self._emit(
                    stdout,
                    self._error_envelope(
                        message,
                        WorkerError(
                            E_UNKNOWN_MESSAGE_TYPE,
                            f"unknown message type {message_type!r}; supported: "
                            f"hello, request, shutdown",
                        ),
                        request_started,
                    ),
                )
        return EXIT_OK

    # ------------------------------------------------------------------
    # request handling
    # ------------------------------------------------------------------

    def _handle_request(
        self, message: Mapping[str, Any], started: float
    ) -> Optional[Dict[str, Any]]:
        request_id = message.get("request_id")
        if not isinstance(request_id, str) or not request_id:
            request_id = None
        task = message.get("task")
        if not isinstance(task, str) or not task:
            task = None

        try:
            if request_id is None:
                raise WorkerError(E_BAD_REQUEST, "request_id must be a non-empty string")
            if task is None:
                raise WorkerError(E_BAD_REQUEST, "task must be a non-empty string")
            if task not in SUPPORTED_TASKS:
                raise WorkerError(
                    E_UNKNOWN_TASK,
                    f"unknown task {task!r}; supported: {list(SUPPORTED_TASKS)}",
                )
            if task == TASK_SELF_TEST:
                results = self._self_test()
                return response(
                    request_id,
                    task,
                    "ok",
                    (time.perf_counter() - started) * 1000.0,
                    results=results,
                )
            return self._handle_inference(message, request_id, task, started)
        except WorkerError as err:
            logger.warning(
                "request %s task=%s failed: %s: %s", request_id, task, err.code, err.message
            )
            return self._error_envelope(message, err, started)
        except Exception as exc:  # noqa: BLE001 - a bad request must not kill the worker
            logger.exception("internal error while handling request %s", request_id)
            return self._error_envelope(
                message,
                WorkerError(E_INTERNAL, f"internal error: {exc}"),
                started,
            )

    def _error_envelope(
        self, message: Mapping[str, Any], error: WorkerError, started: float
    ) -> Dict[str, Any]:
        request_id = message.get("request_id")
        if not isinstance(request_id, str) or not request_id:
            request_id = None
        task = message.get("task")
        if not isinstance(task, str) or not task:
            task = None

        model: Optional[Dict[str, str]] = None
        if task in runtime.TASK_MODELS and self._registry is not None:
            try:
                model = self.registry.model_info_for_task(task)
            except WorkerError:  # pragma: no cover - defensive
                model = None

        image_size: Optional[List[int]] = None
        coordinate_space: Optional[str] = None
        if task in (TASK_FACE_LANDMARKER, TASK_POSE_LANDMARKER):
            coordinate_space = COORDINATE_SPACE
            width = message.get("image_width")
            height = message.get("image_height")
            if (
                isinstance(width, int)
                and isinstance(height, int)
                and not isinstance(width, bool)
                and not isinstance(height, bool)
                and width > 0
                and height > 0
            ):
                image_size = [width, height]

        return response(
            request_id,
            task,
            error.status,
            (time.perf_counter() - started) * 1000.0,
            model=model,
            coordinate_space=coordinate_space,
            image_size=image_size,
            results=None,
            error=error.to_dict(),
        )

    def _handle_inference(
        self,
        message: Mapping[str, Any],
        request_id: str,
        task: str,
        started: float,
    ) -> Dict[str, Any]:
        width = message.get("image_width")
        height = message.get("image_height")
        if (
            isinstance(width, bool)
            or isinstance(height, bool)
            or not isinstance(width, int)
            or not isinstance(height, int)
            or width <= 0
            or height <= 0
        ):
            raise WorkerError(
                E_BAD_REQUEST, "image_width and image_height must be positive integers"
            )
        image_path = message.get("image_path")
        if not isinstance(image_path, str) or not image_path:
            raise WorkerError(E_BAD_REQUEST, "image_path must be a non-empty string")
        pixel_format = message.get("pixel_format", "rgba8")
        if not isinstance(pixel_format, str):
            raise WorkerError(E_BAD_REQUEST, "pixel_format must be a string")

        model = self.registry.model_info_for_task(task)
        try:
            imaging.cleanup_stale_masks(self.temp_dir, MASK_MAX_AGE_SECONDS)
        except Exception:  # pragma: no cover - best effort
            logger.warning("stale mask cleanup failed", exc_info=True)

        face_options: Optional[FaceOptions] = None
        pose_options: Optional[PoseOptions] = None
        if task == TASK_FACE_LANDMARKER:
            face_options = parse_face_options(message.get("options"))
        else:
            pose_options = parse_pose_options(message.get("options"))

        # Load pixels before touching the model so that bad inputs fail fast and
        # cheaply.
        rgb = imaging.load_rgb(image_path, width, height, pixel_format)
        try:
            if face_options is not None:
                items, inference_ms = self.registry.detect_face(rgb, face_options)
                results: Dict[str, Any] = {"faces": items}
            else:
                assert pose_options is not None
                items, inference_ms = self.registry.detect_pose(rgb, pose_options)
                for pose in items:
                    mask_array = pose.pop("_mask_array", None)
                    if mask_array is not None:
                        mask_path, mask_width, mask_height = imaging.write_mask_f32(
                            self.temp_dir, request_id, str(pose["pose_id"]), mask_array
                        )
                        pose["mask_path"] = mask_path
                        pose["mask_width"] = mask_width
                        pose["mask_height"] = mask_height
                        pose["mask_format"] = imaging.MASK_FORMAT
                results = {"poses": items}
        finally:
            del rgb

        status = "ok" if items else "no_detection"
        elapsed_ms = (time.perf_counter() - started) * 1000.0
        self._requests_served += 1
        logger.debug(
            "request %s task=%s status=%s elapsed_ms=%.2f inference_ms=%.2f count=%d",
            request_id,
            task,
            status,
            elapsed_ms,
            inference_ms,
            len(items),
        )
        return response(
            request_id,
            task,
            status,
            elapsed_ms,
            model=model,
            coordinate_space=COORDINATE_SPACE,
            image_size=[width, height],
            results=results,
        )

    # ------------------------------------------------------------------
    # self test / diagnostics
    # ------------------------------------------------------------------

    def _self_test(self) -> Dict[str, Any]:
        uptime_ms = (time.time() - self._started_epoch) * 1000.0
        return {
            "worker": {
                "name": WORKER_NAME,
                "version": WORKER_VERSION,
                "protocol": PROTOCOL_VERSION,
                "pid": os.getpid(),
                "python": sys.version.split()[0],
                "frozen": bool(getattr(sys, "frozen", False)),
                "executable": sys.executable,
                "uptime_ms": round(uptime_ms, 1),
                "requests_served": self._requests_served,
            },
            "mediapipe_version": runtime.MEDIAPIPE_VERSION,
            "models": self.registry.model_infos(),
            "model_details": self.registry.model_details(),
            "capabilities": {
                "tasks": list(SUPPORTED_TASKS),
                "pixel_formats": ["rgba8", "rgb8"],
                "face_landmark_count": runtime.FACE_LANDMARK_COUNT,
                "face_blendshape_count": runtime.FACE_BLENDSHAPE_COUNT,
                "pose_landmark_count": runtime.POSE_LANDMARK_COUNT,
                "coordinate_space": COORDINATE_SPACE,
                "confidence_sources": {
                    "face_landmarker": quality.FACE_CONFIDENCE_SOURCE,
                    "pose_landmarker": quality.POSE_CONFIDENCE_SOURCE,
                },
            },
            "temp_dir": self.temp_dir,
            "timings": {
                "cold_start_ms": self._cold_start_ms,
                "warmup": self._warmup_timings,
            },
            "landmarker_cache": self.registry.cache_stats(),
        }

    # ------------------------------------------------------------------
    # io / lifecycle helpers
    # ------------------------------------------------------------------

    @staticmethod
    def _read_line(stdin: TextIO) -> Optional[str]:
        line = stdin.readline()
        if line == "":
            return None
        return line.rstrip("\n").rstrip("\r")

    @staticmethod
    def _write(stdout: TextIO, message: Mapping[str, Any]) -> bool:
        try:
            stdout.write(dumps(message))
            stdout.write("\n")
            stdout.flush()
            return True
        except BrokenPipeError:  # Rust side closed the pipe; nothing to do
            return False
        except (OSError, ValueError):
            return False

    def _emit(self, stdout: TextIO, message: Mapping[str, Any]) -> None:
        if not self._write(stdout, message):
            self._stop = True

    def _shutdown(self) -> None:
        if self._registry is not None:
            try:
                self._registry.close()
            except Exception:  # pragma: no cover
                logger.warning("failed to close model registry", exc_info=True)
            self._registry = None
        if self._temp_dir is not None:
            try:
                shutil.rmtree(self._temp_dir, ignore_errors=True)
            except Exception:  # pragma: no cover
                logger.warning("failed to remove temp dir %s", self._temp_dir, exc_info=True)
            self._temp_dir = None
        self._ready = False
