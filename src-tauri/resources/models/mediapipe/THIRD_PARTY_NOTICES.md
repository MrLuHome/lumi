# 第三方许可与声明 — MediaPipe 模型资源

本目录 `face_landmarker.task`、`pose_landmarker_full.task` 随 LUMI RETOUCH 应用分发，
二者均为 Google MediaPipe 官方发布的模型包，许可证为 **Apache License, Version 2.0**。
同目录 `LICENSE` 为 Apache-2.0 许可全文。

## 版权归属

- MediaPipe Tasks 模型与格式：Copyright 2023-2026 Google LLC。
- 模型卡与任务文档（非代码，CC-BY-4.0）见 https://developers.google.com/edge/mediapipe/solutions/vision

## 模型包与内嵌子模型

| 模型包 | SHA-256 | 体积 (B) | 内嵌子模型 |
| --- | --- | --- | --- |
| `face_landmarker.task`（Face Landmarker float16/1） | `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff` | 3758596 | BlazeFace short-range `face_detector.tflite`；FaceMesh V2 `face_landmarks_detector.tflite`；Blendshape V2 `face_blendshapes.tflite`；geometry metadata |
| `pose_landmarker_full.task`（Pose Landmarker Full float16/1） | `5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1` | 9398198 | BlazePose GHUM 3D detector + landmarks（33 关键点 + world 坐标 + 分割 mask） |

上游下载源：
- https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task
- https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_full/float16/1/pose_landmarker_full.task

模型卡：https://huggingface.co/litert-community/MediaPipe-FaceLandmarker 、
https://huggingface.co/litert-community/MediaPipe-PoseLandmarker-Full （frontmatter `license: apache-2.0`）。

## 运行方式

由 `resources/perception_worker/` 下的感知 sidecar 使用 MediaPipe Python 1.2.3（Apache-2.0）执行。
该 sidecar 及其 Python 依赖的完整许可清单见应用内 `docs/S1_LICENSE_AND_MODEL_MANIFEST.md`
发布所附许可页（或随包 `perception_worker/` 许可目录，若包含）。

## 隐私说明（MediaPipe Tasks）

MediaPipe Tasks 在设备端处理输入照片/视频，**不会把输入数据上传到 Google**。
但 Tasks API 会向 Google 上报 API 的性能与使用统计（metrics，不含输入画面）；
官方未提供关闭开关。集成方需在隐私政策中披露，并依法取得用户同意。
官方原文见 MediaPipe Python wheel 内 `mediapipe-1.2.3.dist-info/licenses/NOTICE` 首段，
及 https://developers.google.com/edge/mediapipe/solutions/tasks#mediapipe_tasks_privacy_notice 。

## 其它

Apache-2.0 许可全文见同目录 `LICENSE`；本文件不改变上述许可条款。
