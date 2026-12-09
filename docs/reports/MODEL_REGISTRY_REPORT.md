# MODEL_REGISTRY_REPORT — LUMI RETOUCH 2.0 模型资源闭环报告

> 阶段一交付物 · 分支 `feature/lumi-2.0-redesign` · 校验入口：`src-tauri/src/ai_engine/model_registry/manager.rs`

## 一、生产模型完整清单（8 项实测校验通过）

| ID | 模型名称 | 版本 | 文件名 | 实测字节数 | SHA256 | 许可证 | 格式 | 推理后端 | 生产调用位置 | 打包方式 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `skin-retouch-generator` | Skin Retouch Generator (`cv_unet_skin_retouching`) | `1.0.0` | `retouch_generator.onnx` | 53,567,920 | `84eecf2a3b46e58c02820c7ae5d90aa45c95435d7342636451e7da17004d4a4e` | Apache-2.0 | ONNX | ORT (CoreML/DirectML/CPU) | `src-tauri/src/ai_engine/retouch/skin_onnx.rs` | Builtin (`tauri.conf.json`) |
| `skin-parse-mediapipe-selfie-multiclass-256` | MediaPipe Selfie Multiclass 256×256 | `256x256` | `selfie_multiclass_256x256.onnx` | 16,453,400 | `485774fe148451ca3f6c53626654b9a5ea34d291fa07ddac53725aa35ec07587` | Apache-2.0 | ONNX | ORT (CoreML/DirectML/CPU) | `src-tauri/src/ai_engine/skin_segmentation/onnx.rs` | Builtin (`tauri.conf.json`) |
| `blemish-local-detection` | Blemish Local Detection | `1.0.0` | `local_detection.onnx` | 72,134,598 | `9436fafa0b5d8e476c32dedd2b9279b453e0c386b854e5063d3ce4193001256d` | Apache-2.0 | ONNX | ORT (CoreML/DirectML/CPU) | `src-tauri/src/ai_engine/retouch/blemish_onnx.rs` | Builtin (`tauri.conf.json`) |
| `blemish-local-inpainting` | Blemish Local Inpainting | `1.0.0` | `local_inpainting.onnx` | 144,272,586 | `07b2c727efa6faa204db20312e15a1c40d09aec091ca53ea87b303cd94bf9684` | Apache-2.0 | ONNX | ORT (CoreML/DirectML/CPU) | `src-tauri/src/ai_engine/retouch/blemish_onnx.rs` | Builtin (`tauri.conf.json`) |
| `face-parsing-bisenet-19` | BiSeNet CelebAMask-HQ 19-Class Face Parser | `1.0.0` | `faceparser.onnx` | 53,201,152 | `345f7ced4e64f7fe68a913ad717e23d971b37cb68b41f6b9a0b7124bac0740ee` | CelebAMask-HQ (Research/Local) | ONNX | ORT (CoreML/DirectML/CPU) | `src-tauri/src/ai_engine/perception/face_parsing.rs` | Optional (随包资源校验) |
| `face-detect-yunet-2023mar` | YuNet Face Detection 2023mar | `2023mar` | `face_detection_yunet_2023mar.onnx` | 232,589 | `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4` | MIT | ONNX | `tract-onnx` (CPU) | `src-tauri/src/ai/face.rs` | Builtin (`tauri.conf.json`) |
| `mediapipe-face-landmarker` | MediaPipe Face Landmarker (478 pts) | `v2-with-blendshapes` | `face_landmarker.task` | 3,758,596 | `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff` | Apache-2.0 | MediaPipe Task | `perception_worker` (TFLite) | `perception_worker/runtime.py` | Builtin (`tauri.conf.json`) |
| `mediapipe-pose-landmarker-full` | MediaPipe Pose Landmarker Full (33 pts) | `full-v1` | `pose_landmarker_full.task` | 9,398,198 | `5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1` | Apache-2.0 | MediaPipe Task | `perception_worker` (TFLite) | `perception_worker/runtime.py` | Builtin (`tauri.conf.json`) |

## 二、自动化校验结果

运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib model_registry::manager::tests`：
- `all_eight_managed_models_verify_sha256_and_size_on_disk ... ok`
- `total_models_and_runtime_footprint_is_under_3gb ... ok`
- `download_handle_supports_cancellation ... ok`
