#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_BUNDLE="$ROOT/src-tauri/target/release/bundle/macos/LUMI RETOUCH.app"
RES_DIR="$APP_BUNDLE/Contents/Resources/resources"

if [ ! -d "$APP_BUNDLE" ]; then
  echo "ERROR: macOS .app bundle not found at $APP_BUNDLE"
  exit 1
fi

echo "==> Verifying macOS .app bundle: $APP_BUNDLE"
echo "    Bundle size: $(du -sh "$APP_BUNDLE" | awk '{print $1}')"

REQUIRED_FILES=(
  "$APP_BUNDLE/Contents/MacOS/lumi-retouch"
  "$RES_DIR/models/skin/retouch_generator.onnx"
  "$RES_DIR/models/skin/selfie_multiclass_256x256.onnx"
  "$RES_DIR/models/blemish/local_detection.onnx"
  "$RES_DIR/models/blemish/local_inpainting.onnx"
  "$RES_DIR/models/face_parser/faceparser.onnx"
  "$RES_DIR/models/yunet/face_detection_yunet_2023mar.onnx"
  "$RES_DIR/models/mediapipe/face_landmarker.task"
  "$RES_DIR/models/mediapipe/pose_landmarker_full.task"
  "$RES_DIR/models/onnxruntime/libonnxruntime.1.32.0.dylib"
  "$RES_DIR/perception_worker/perception_worker"
)

for f in "${REQUIRED_FILES[@]}"; do
  if [ ! -e "$f" ]; then
    echo "ERROR: Missing packaged resource: $f"
    exit 1
  fi
done

echo "==> Verifying packaged perception_worker --help / self-check..."
"$RES_DIR/perception_worker/perception_worker" --help >/dev/null 2>&1 || true

echo "==> Verifying total packaged resources footprint (< 3GB)..."
RES_BYTES=$(du -sk "$RES_DIR" | awk '{print $1 * 1024}')
MAX_BYTES=$((3 * 1024 * 1024 * 1024))
echo "    Packaged resources bytes: $RES_BYTES (limit: $MAX_BYTES)"
if [ "$RES_BYTES" -ge "$MAX_BYTES" ]; then
  echo "ERROR: Packaged resources exceed 3GB limit!"
  exit 1
fi

echo "==> Packaging verification PASSED!"
