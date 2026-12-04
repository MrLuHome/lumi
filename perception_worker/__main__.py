"""``python -m perception_worker`` entry point."""

from perception_worker import _stubs

_stubs.install()

from perception_worker.main import main  # noqa: E402

if __name__ == "__main__":
    raise SystemExit(main())
