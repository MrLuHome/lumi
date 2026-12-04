"""Shared fixtures for the perception worker test-suite.

Run from the repository root::

    upstream/.venv/bin/python -m pytest perception_worker/tests -q
"""

from __future__ import annotations

import importlib.util
import os
import sys

import pytest

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
if REPO_ROOT not in sys.path:  # pragma: no cover - pytest already adds rootdir
    sys.path.insert(0, REPO_ROOT)

MODEL_DIR = os.path.join(REPO_ROOT, "src-tauri", "resources", "models", "mediapipe")
TEST_ASSETS = os.path.join(REPO_ROOT, "test-assets")

FACE_MODEL_PATH = os.path.join(MODEL_DIR, "face_landmarker.task")
POSE_MODEL_PATH = os.path.join(MODEL_DIR, "pose_landmarker_full.task")


def mediapipe_installed() -> bool:
    return importlib.util.find_spec("mediapipe") is not None


requires_mediapipe = pytest.mark.skipif(
    not mediapipe_installed(), reason="mediapipe is not installed in this interpreter"
)
requires_models = pytest.mark.skipif(
    not (os.path.isfile(FACE_MODEL_PATH) and os.path.isfile(POSE_MODEL_PATH)),
    reason="pinned .task models are not present under src-tauri/resources/models/mediapipe",
)


@pytest.fixture()
def raw_rgba(tmp_path):
    """Factory: write a raw ``rgba8`` file from an ``(h, w, 3)`` uint8 array."""

    import numpy as np

    def _write(rgb, name: str = "frame.rgba"):
        rgb = np.asarray(rgb, dtype=np.uint8)
        height, width = rgb.shape[:2]
        rgba = np.dstack([rgb, np.full((height, width), 255, dtype=np.uint8)])
        path = tmp_path / name
        path.write_bytes(rgba.tobytes())
        return str(path), width, height

    return _write
