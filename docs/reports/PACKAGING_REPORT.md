# PACKAGING_REPORT — macOS Release 打包验收报告

> 阶段八交付物 · 构建命令：`pnpm tauri build --bundles app` · 校验命令：`pnpm test:packaging`

## 一、安装包与资源实测数据

- **安装包路径**：`src-tauri/target/release/bundle/macos/LUMI RETOUCH.app`
- **应用总体积**：**534.85 MiB**（磁盘占用 `535M`）
- **随包 `resources/` 总体积**：**543,596,544 Bytes**（约 518.4 MiB，远低于 3GB 上限 `3,221,225,472 Bytes`）
- **前端构建产物**：`vite build` 耗时 `139ms`，`dist/assets/index-*.js` `395.85 kB`（gzip `122.58 kB`）
- **Rust Release 编译耗时**：`2m 03s`

## 二、包内资源完整性校验（`scripts/verify_packaging.sh`）

以下全部资源已验证存在于 `LUMI RETOUCH.app/Contents/Resources/resources/`：
- 主执行文件：`Contents/MacOS/lumi-retouch`
- 模型：`skin/retouch_generator.onnx`、`skin/selfie_multiclass_256x256.onnx`、`blemish/local_detection.onnx`、`blemish/local_inpainting.onnx`、`face_parser/faceparser.onnx`、`yunet/face_detection_yunet_2023mar.onnx`、`mediapipe/face_landmarker.task`、`mediapipe/pose_landmarker_full.task`
- 运行时：`onnxruntime/libonnxruntime.1.32.0.dylib`、`perception_worker/perception_worker`（可执行自检通过）
