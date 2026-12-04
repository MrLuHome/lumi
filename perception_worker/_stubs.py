"""Lightweight stand-ins for MediaPipe's optional drawing / audio dependencies.

The official ``mediapipe`` 1.2.3 wheel imports three heavy optional packages at
*import time*, even though the LUMI perception worker never uses them:

* ``mediapipe/tasks/python/vision/drawing_utils.py`` does ``import cv2`` and
  ``import matplotlib.pyplot as plt`` at module scope;
* ``mediapipe/tasks/python/audio/audio_record.py`` imports ``sounddevice``
  (guarded by try/except, but the wheel is still a declared dependency so it is
  installed and pulled in whenever ``mediapipe`` is imported).

The LUMI worker receives raw RGB(A) buffers from Rust and never draws
annotations, and it never records audio.  Keeping OpenCV + Matplotlib out of
the frozen artifact saves ~109 MB.  The frozen build excludes the real packages
(``cv2`` / ``matplotlib`` / ``sounddevice`` / ``PIL``) and this module installs
empty module objects up-front so MediaPipe's unconditional imports still
succeed.  Nothing in the LUMI code path ever calls into these stubs.

The stubbing is applied unconditionally (source runs included) so that source
mode exercises exactly the same import graph as the frozen artifact.
"""

from __future__ import annotations

import sys
import types

STATUS = "lumi-perception-worker-stub"
_STUB_MODULES = ("cv2", "matplotlib", "matplotlib.pyplot", "sounddevice")

_STUB_ATTRIBUTES = {
    "cv2": {
        "__version__": "0.0.0-lumi-stub",
        "LINE_AA": 16,
        "LINE_8": 8,
        "LINE_4": 4,
        "FILLED": -1,
    },
    "matplotlib": {"__version__": "0.0.0-lumi-stub"},
    "matplotlib.pyplot": {
        "__version__": "0.0.0-lumi-stub",
        "figure": lambda *a, **k: types.SimpleNamespace(
            add_subplot=lambda *a2, **k2: types.SimpleNamespace(
                imshow=lambda *a3, **k3: None, axis=lambda *a4, **k4: None
            ),
            savefig=lambda *a5, **k5: None,
            show=lambda *a6, **k6: None,
        ),
    },
    "sounddevice": {
        "__version__": "0.0.0-lumi-stub",
        "query_devices": lambda *a, **k: [],
        "InputStream": None,
        "default": types.SimpleNamespace(device=(None, None)),
    },
}


def install() -> None:
    """Install the stub modules into :data:`sys.modules` (idempotent)."""

    for name in _STUB_MODULES:
        if name in sys.modules:
            continue
        module = types.ModuleType(name)
        module.__doc__ = (
            f"LUMI perception worker stub for {name!r}; the real package is not "
            "bundled because the worker never draws annotations or records audio."
        )
        module.__lumi_stub__ = STATUS  # type: ignore[attr-defined]
        for attr, value in _STUB_ATTRIBUTES.get(name, {}).items():
            setattr(module, attr, value)
        sys.modules[name] = module

    # ``import matplotlib.pyplot as plt`` requires the ``pyplot`` attribute on the
    # parent package as well; a plain ``sys.modules`` entry is not enough.
    matplotlib = sys.modules.get("matplotlib")
    pyplot = sys.modules.get("matplotlib.pyplot")
    if matplotlib is not None and pyplot is not None and not hasattr(matplotlib, "pyplot"):
        setattr(matplotlib, "pyplot", pyplot)


def is_installed() -> bool:
    """Return ``True`` when all stub modules are present."""

    return all(name in sys.modules for name in _STUB_MODULES)


def is_stub(name: str) -> bool:
    """Return ``True`` if ``name`` refers to one of the LUMI stub modules."""

    module = sys.modules.get(name)
    return getattr(module, "__lumi_stub__", None) == STATUS
