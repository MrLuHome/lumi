"""LUMI perception worker — a long-running MediaPipe Tasks subprocess.

The worker is launched by the Rust side and speaks the JSONL protocol described
in :mod:`perception_worker.protocol` over stdin/stdout.  It is packaged as a
self-contained, relocatable, offline PyInstaller onedir artifact (see
``scripts/build_perception_worker.sh`` and ``docs/S1_WORKER_PACKAGING.md``).

Importing submodules that touch MediaPipe requires the optional-dependency
stubs in :mod:`perception_worker._stubs` to be installed first; the worker entry
points (``perception_worker.main`` / ``__main__`` / ``runtime``) do that
automatically.
"""

__version__ = "1.0.0"
WORKER_NAME = "lumi-perception-worker"
