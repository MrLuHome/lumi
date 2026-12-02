#!/bin/sh
# 可选增强模型下载（缺失时引擎自动使用现有能力，不会报错）。
#
# 用法：
#   ./scripts/download_optional_models.sh            # 直连
#   HTTPS_PROXY=http://127.0.0.1:7890 ./scripts/download_optional_models.sh  # 走代理
#
# 许可证与来源见 docs/AI_ENGINE_STAGE1_AUDIT.md「可选增强模型」一节。
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROXY="${HTTPS_PROXY:-}"
CURL="curl -fL --retry 3 --retry-delay 2"
if [ -n "$PROXY" ]; then
  CURL="$CURL -x $PROXY"
fi

FACE_DIR="$ROOT/src-tauri/resources/models/face_parser"
mkdir -p "$FACE_DIR"
if [ ! -s "$FACE_DIR/faceparser.onnx" ]; then
  echo "下载人脸分区解析模型（BiSeNet, 53MB）..."
  $CURL -o "$FACE_DIR/faceparser.onnx" \
    "https://huggingface.co/bluefoxcreation/Face_parsing_onnx/resolve/main/faceparser.onnx"
fi
echo "可选模型就绪："
ls -l "$FACE_DIR" || true
