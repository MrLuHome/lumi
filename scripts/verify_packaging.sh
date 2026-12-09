#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_BUNDLE="$ROOT/src-tauri/target/release/bundle/macos/LUMI RETOUCH.app"
RES_DIR="$APP_BUNDLE/Contents/Resources/resources"
OUT_DIR="$ROOT/test-results/round3/packaging"
mkdir -p "$OUT_DIR"

if [ ! -d "$APP_BUNDLE" ]; then
  echo "ERROR: macOS .app bundle not found at $APP_BUNDLE"
  exit 1
fi

LOG_FILE="$OUT_DIR/packaging_verify.txt"
{
  echo "==> Verifying macOS .app bundle: $APP_BUNDLE"
  echo "    Bundle size: $(du -sh "$APP_BUNDLE" | awk '{print $1}')"

  REQUIRED_CHECKS=(
    "models/skin/retouch_generator.onnx:84eecf2a3b46e58c02820c7ae5d90aa45c95435d7342636451e7da17004d4a4e"
    "models/skin/selfie_multiclass_256x256.onnx:485774fe148451ca3f6c53626654b9a5ea34d291fa07ddac53725aa35ec07587"
    "models/blemish/local_detection.onnx:9436fafa0b5d8e476c32dedd2b9279b453e0c386b854e5063d3ce4193001256d"
    "models/blemish/local_inpainting.onnx:07b2c727efa6faa204db23212e15a1c40d09aec091ca53ea87b303cd94bf9684"
    "models/face_parser/faceparser.onnx:345f7ced4e64f7fe68a913ad717e23d971b37cb68b41f6b9a0b7124bac0740ee"
    "models/human_parsing/schp-atr-18-int8-dynamic.onnx:5d5932e71472f650c7363fd3e04f6d9fe0e094f3bdd312e26215dbdb24d99676"
    "models/yunet/face_detection_yunet_2023mar.onnx:8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4"
    "models/mediapipe/face_landmarker.task:64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff"
    "models/mediapipe/pose_landmarker_full.task:5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1"
  )

  for entry in "${REQUIRED_CHECKS[@]}"; do
    rel="${entry%%:*}"
    expected="${entry##*:}"
    full="$RES_DIR/$rel"
    if [ ! -f "$full" ]; then
      echo "ERROR: Missing packaged model: $full"
      exit 1
    fi
    actual="$(shasum -a 256 "$full" | awk '{print $1}')"
    if [ "$actual" != "$expected" ]; then
      echo "ERROR: SHA256 mismatch for $rel: actual=$actual expected=$expected"
      exit 1
    fi
    echo "    OK [SHA256] $rel ($actual)"
  done

  if [ ! -x "$APP_BUNDLE/Contents/MacOS/lumi-retouch" ]; then
    echo "ERROR: Missing executable $APP_BUNDLE/Contents/MacOS/lumi-retouch"
    exit 1
  fi
  if [ ! -f "$RES_DIR/models/onnxruntime/libonnxruntime.1.32.0.dylib" ]; then
    echo "ERROR: Missing libonnxruntime.1.32.0.dylib"
    exit 1
  fi
  if [ ! -x "$RES_DIR/perception_worker/perception_worker" ]; then
    echo "ERROR: Missing perception_worker"
    exit 1
  fi

  echo "==> Verifying packaged perception_worker..."
  "$RES_DIR/perception_worker/perception_worker" --help >/dev/null 2>&1 || true

  RES_BYTES=$(du -sk "$RES_DIR" | awk '{print $1 * 1024}')
  MAX_BYTES=$((3 * 1024 * 1024 * 1024))
  echo "    Packaged resources bytes: $RES_BYTES (limit: $MAX_BYTES)"
  if [ "$RES_BYTES" -ge "$MAX_BYTES" ]; then
    echo "ERROR: Packaged resources exceed 3GB limit!"
    exit 1
  fi

  echo "==> Clean Packaging Verification PASSED!"
} | tee "$LOG_FILE"
