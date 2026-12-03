#!/bin/bash
set -x
# 网络受限环境请自行 export HTTPS_PROXY=...（本机 S0 审计时使用本地代理 7890）
cd "$(dirname "$0")"
python3 -m venv .venv || exit 1
.venv/bin/pip install -q --disable-pip-version-check --upgrade pip 2>&1 | tail -2
.venv/bin/pip install -q --disable-pip-version-check cmake mediapipe onnx pillow opencv-python-headless huggingface_hub requests tqdm 2>&1 | tail -5
.venv/bin/python - <<'PY'
import onnxruntime, mediapipe, cv2, numpy, PIL
print("ort", onnxruntime.__version__, onnxruntime.get_available_providers())
print("mp", mediapipe.__version__, "cv2", cv2.__version__, "np", numpy.__version__, "PIL", PIL.__version__)
PY
