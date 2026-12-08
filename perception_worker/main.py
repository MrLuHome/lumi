"""Entry point for the LUMI perception worker.

Run from source::

    upstream/.venv/bin/python -m perception_worker.main --model-dir <abs dir>

or, in the packaged product, the frozen executable
``src-tauri/resources/perception_worker/perception_worker`` (same arguments).
The process speaks JSONL on stdin/stdout; logs go to stderr only.
"""

from __future__ import annotations

# Measured as early as Python code can observe it; the Rust supervisor measures
# spawn -> ready end-to-end itself (this value excludes the frozen bootloader
# and interpreter start-up, see docs/S1_WORKER_PACKAGING.md).
import time

_PROCESS_START = time.perf_counter()

import argparse
import json
import logging
import os
import sys

_REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def _ensure_import_path() -> None:
    """Support ``python perception_worker/main.py`` as well as ``-m`` / frozen."""

    if __package__ in (None, ""):
        if _REPO_ROOT not in sys.path:
            sys.path.insert(0, _REPO_ROOT)


_ensure_import_path()

from perception_worker import __version__, _stubs  # noqa: E402

_stubs.install()

from perception_worker.protocol import (  # noqa: E402
    PROTOCOL_VERSION,
    WORKER_NAME,
)

logger = logging.getLogger("lumi.perception_worker")

_NETWORK_AUDIT_EVENTS = (
    "socket.connect",
    "socket.bind",
    "socket.getaddrinfo",
    "socket.gethostbyname",
    "socket.sendto",
    "urllib.Request",
    "http.client.connect",
)


def _install_network_audit() -> None:
    """Enforce strict offline isolation and optional audit logging.

    By default, any outbound socket/HTTP/DNS attempt inside the worker process
    is blocked with PermissionError so third-party libraries (including MediaPipe)
    cannot phone home. When ``LUMI_WORKER_NETWORK_AUDIT=1`` is set, every
    attempted event is also logged to stderr as ``[net-audit]``.
    """

    audit_log = os.environ.get("LUMI_WORKER_NETWORK_AUDIT") == "1"
    allow_net = os.environ.get("LUMI_WORKER_ALLOW_NET") == "1"

    def _hook(event: str, args: tuple) -> None:  # pragma: no cover - evidence path
        if event in _NETWORK_AUDIT_EVENTS:
            if audit_log:
                sys.stderr.write(f"[net-audit] {event} {args!r}\n")
                sys.stderr.flush()
            if not allow_net:
                raise PermissionError(f"LUMI offline guard blocked {event}")

    sys.addaudithook(_hook)


# Suppress MediaPipe/TFLite C++ verbose logs and ensure offline/CPU deterministic mode.
os.environ.setdefault("GLOG_minloglevel", "2")
os.environ.setdefault("TF_CPP_MIN_LOG_LEVEL", "2")
os.environ.setdefault("MEDIAPIPE_DISABLE_GPU", "1")


def _build_info() -> dict:
    """Best-effort build metadata written next to the frozen executable."""

    candidates = [
        os.path.join(os.path.dirname(sys.executable), "BUILD_INFO.json"),
        os.path.join(_REPO_ROOT, "perception_worker", "packaging", "BUILD_INFO.json"),
    ]
    for path in candidates:
        try:
            with open(path, "r", encoding="utf-8") as handle:
                data = json.load(handle)
            if isinstance(data, dict):
                return data
        except (OSError, ValueError):
            continue
    return {}


def _version_payload() -> dict:
    import platform

    payload = {
        "worker": WORKER_NAME,
        "version": __version__,
        "protocol": PROTOCOL_VERSION,
        "python": platform.python_version(),
        "platform": platform.platform(),
        "frozen": bool(getattr(sys, "frozen", False)),
        "executable": sys.executable,
    }
    build_info = _build_info()
    if build_info:
        payload["build"] = build_info
    return payload


def _configure_stdio() -> None:
    for stream, kwargs in (
        (sys.stdin, {"encoding": "utf-8", "errors": "strict"}),
        (sys.stdout, {"encoding": "utf-8", "errors": "strict", "newline": "\n"}),
        (sys.stderr, {"encoding": "utf-8", "errors": "replace", "newline": "\n"}),
    ):
        try:
            stream.reconfigure(**kwargs)  # type: ignore[union-attr]
        except (AttributeError, ValueError):
            continue


def _parse_args(argv) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="perception_worker",
        description="LUMI perception worker: MediaPipe Face/Pose Landmarker over JSONL "
        "stdin/stdout",
    )
    parser.add_argument(
        "--model-dir",
        default=None,
        help="absolute directory containing the pinned .task model bundles "
        "(the hello handshake's model_dir takes precedence when both are set)",
    )
    parser.add_argument(
        "--log-level",
        default=os.environ.get("LUMI_WORKER_LOG_LEVEL", "info"),
        choices=("debug", "info", "warning", "error"),
        help="stderr log verbosity (default: info)",
    )
    parser.add_argument(
        "--version",
        action="store_true",
        help="print worker/build metadata as JSON and exit",
    )
    return parser.parse_args(argv)


def main(argv=None) -> int:
    args = _parse_args(sys.argv[1:] if argv is None else argv)
    _configure_stdio()
    logging.basicConfig(
        stream=sys.stderr,
        level=getattr(logging, args.log_level.upper()),
        format="%(asctime)s [lumi-perception-worker] %(levelname)s %(message)s",
    )
    _install_network_audit()

    if args.version:
        sys.stdout.write(json.dumps(_version_payload(), ensure_ascii=True) + "\n")
        sys.stdout.flush()
        return 0

    if args.model_dir is not None and not os.path.isabs(args.model_dir):
        logger.error("--model-dir must be an absolute path, got %r", args.model_dir)
        return 2

    from perception_worker.worker import Worker  # imported lazily: loads MediaPipe

    worker = Worker(model_dir=args.model_dir, process_start=_PROCESS_START)
    return worker.run(sys.stdin, sys.stdout)


if __name__ == "__main__":
    raise SystemExit(main())
