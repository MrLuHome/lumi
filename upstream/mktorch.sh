#!/bin/bash
set -x
# 网络受限环境请自行 export HTTPS_PROXY=...（本机 S0 审计时使用本地代理 7890）
cd "$(dirname "$0")"
python3 -m venv .venv-torch
.venv-torch/bin/pip install -q --disable-pip-version-check --upgrade pip
.venv-torch/bin/pip install -q --disable-pip-version-check "numpy<2" torch torchvision timm safetensors pillow "opencv-python-headless" scipy einops kornia onnx onnxruntime huggingface_hub 2>&1 | tail -5
.venv-torch/bin/python -c "import torch, timm, onnx; print('torch', torch.__version__, 'timm', timm.__version__)"
