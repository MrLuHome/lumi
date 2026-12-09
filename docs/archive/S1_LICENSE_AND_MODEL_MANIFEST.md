# S1 许可与模型清单（S1 LICENSE & MODEL MANIFEST）

> 里程碑：S1 感知运行时（`s1-perception-runtime`）· 版本 v1.0 · 生成日期 **2026-12-04**
> 机器可读清单：[`docs/assets/s1_license/s1_license_manifest.json`](assets/s1_license/s1_license_manifest.json)
> 逐项扫描结果：[`docs/assets/s1_license/models.csv`](assets/s1_license/models.csv)
> 离线审计脚本：[`scripts/s1_license_audit.py`](../scripts/s1_license_audit.py)
> 证据索引：[`docs/assets/s1_license/evidence/README.md`](assets/s1_license/evidence/README.md)
> 遥测专项证据：[`docs/assets/s1_license/evidence/mediapipe_telemetry_evidence.md`](assets/s1_license/evidence/mediapipe_telemetry_evidence.md)
> 关联文档：[S1 实现任务书](S1_IMPLEMENTATION_TASK.md) §3 S1.6 / §9 · [模型许可台账](MODEL_LICENSE_REGISTER.md) · [第三方资产清单](../THIRD_PARTY_LICENSES.md) · [上游审计](UPSTREAM_PROJECT_AUDIT.md)

本文是 S1.6 的审计交付物：逐项登记 S1 随包/不随包的模型与运行时资产，给出「能否随应用分发」的结论，并回答两个重点争议问题（文档 CC-BY-4.0 与代码/模型 Apache-2.0 的区分；MediaPipe Tasks 是否向 Google 上报 metrics）。

**审计边界**：本文只对 S1 感知链路的模型、权重、运行时和 sidecar 打包依赖负责；Rust/前端全量依赖许可扫描仍按 `THIRD_PARTY_LICENSES.md` §6 的待办执行（`cargo license` / pnpm，本次未做）。

---

## 0. 结论速览

| # | 对象 | 随 S1 包分发 | 代码许可 | 权重许可 | 可商用 | 结论 |
|---|------|--------------|----------|----------|--------|------|
| 1 | MediaPipe Face Landmarker `.task`（float16/1） | ✅ 是 | Apache-2.0 | Apache-2.0 | ✅ | **可分发**（训练数据披露中等；随包 LICENSE + NOTICE） |
| 2 | MediaPipe Pose Landmarker Full `.task`（float16/1） | ✅ 是 | Apache-2.0 | Apache-2.0 | ✅ | **可分发**（产品仅用于单人全身照；头肩特写 out-of-scope） |
| 3 | Selfie Multiclass 256 `selfie_multiclass_256x256.onnx` | ✅ 是 | Apache-2.0（tf2onnx 转换） | Apache-2.0 | ✅ | **可分发，但训练数据许可未披露**，UI/发布说明必须如实标注；不得说「全链路已清」 |
| 4 | YuNet 2023mar | ❌ S1 删除后不再随包 | MIT | MIT | ✅ | 仅作删除前基线记录；训练数据（WIDER FACE）条款未核 |
| 5 | ONNX Runtime `ort` crate 2.0.0-rc.15 | ✅ 是（编译进二进制） | MIT OR Apache-2.0 | 不适用 | ✅ | **可分发** |
| 6 | ONNX Runtime `libonnxruntime.1.32.0.dylib` | ✅ 是 | MIT | 不适用 | ✅ | **可分发**（随包 `LICENSE` + `ThirdPartyNotices.txt`） |
| 7 | MediaPipe Python 1.2.3 wheel（PyInstaller sidecar） | ✅ 是（依赖打包） | Apache-2.0 | 不适用 | ✅ | **可分发，但含 telemetry**：会上报性能/使用 metrics 到 Google（不含照片）；需隐私告知/必要同意，见 §5 |
| 8 | BiRefNet（ONNX，928MB） | ❌ 否 | MIT（仓库声明） | MIT（仓库声明） | ⚠️ unknown | **不打包、不下载、S1 不宣称可用**；训练数据（DIS5K 等）条款需法务 |
| — | BiSeNet 人脸分区（可选、用户自备） | ❌ 否 | 未核实 | 未核实 | ❌ 否 | **不随包**；训练数据 CelebAMask-HQ 限研究用途（既有口径不变） |

三条硬结论：

1. **能随包分发（证据充分）**：Face/Pose Landmarker 权重、Selfie Multiclass ONNX、ORT crate + dylib、MediaPipe Python wheel（附 telemetry 告知）。权重侧都有官方发布页 + 官方模型卡 Apache-2.0 原文 + 本地 SHA-256 实测。
2. **不能/不得随包**：BiRefNet（928MB + 训练数据条款）、BiSeNet 人脸分区（研究用途）、Pose lite/heavy（S1 不采用，仅下载评估）、YuNet（S1 删除后不再随包）。
3. **必须交法务/人工确认（unknown）**：①MediaPipe Tasks metrics 上报在 PIPL/GDPR 下是否构成个人信息、是否需要单独同意；②Selfie Multiclass 与 YuNet 的训练数据许可链路；③ORT 上游 GitHub 仓库页在 2026-12-04 抓取时 404，上游 commit 无法按仓库锁定（已用 PyPI wheel SHA-256 锁定二进制）；④BiRefNet 训练数据条款。

---

## 1. 方法与证据等级

### 1.1 字段定义

每个对象按 S1.6 要求的字段登记：名称、来源 URL、上游仓库与 commit/tag、版本、SHA-256、文件大小、输入输出、用途、运行时、代码许可证、权重许可证、训练数据许可披露程度、再分发许可、是否可商用、证据。

- 「代码许可证」= 执行该资产的代码（仓库/wheel/crate）的许可。
- 「权重许可证」= 权重文件本身的许可（模型卡/模型仓声明）。
- 「训练数据许可披露程度」只描述**上游公开披露了什么**，不是我们对其合法性的背书；披露不足时统一记 `DISCLOSED_UNVERIFIED`。
- 结论等级：`CLEARED`（证据充分）/ `DISCLOSED_UNVERIFIED`（权重与再分发已确认，训练数据仅披露不足）/ `LEGAL_REVIEW_PENDING`（需法务）/ `EXCLUDED`（不进包）/ `UNKNOWN`。

### 1.2 证据等级（本清单只接受）

1. 官方发布页/官方仓库/官方模型卡原文（附 URL 与抓取日期 2026-12-04）；
2. 随包文件原文（`LICENSE`/`NOTICE`/`CONVERSION.md`）与本地 SHA-256/大小实测；
3. 官方 wheel/crate 内嵌元数据（`dist-info/METADATA`、`Cargo.toml`）。

不接受：第三方博客、镜像站声明、README 转述当授权。所有 URL 抓取日期统一记为 **2026-12-04**（经代理 `http://127.0.0.1:7890`，仅许可资料；照片/模型未上传）。`web_search` 工具本次不可用（HTTP 402），全部证据以 `curl` 直取官方 URL 为准。

### 1.3 本地实测基线

| 检查项 | 命令 | 结果 |
|--------|------|------|
| 上游模型 SHA-256 | `shasum -a 256 upstream/models/*.task upstream/models/selfie_*.tflite` | 见 §2 各表（与 GCS 下载一致） |
| 随包资源 SHA-256/大小 | `python3 scripts/s1_license_audit.py` | 输出 `docs/assets/s1_license/models.csv`，逐项 OK/阻断 |
| ORT dylib 依赖 | `otool -L src-tauri/resources/models/onnxruntime/libonnxruntime.1.32.0.dylib` | 仅 Apple 系统框架/库（无第三方可再分发 dylib） |
| wheel telemetry | `strings libmediapipe.dylib` + `xcrun llvm-objdump` | 见 §5 与专项证据 |

---

## 2. 逐项登记

### 2.1 MediaPipe Face Landmarker `.task`（float16/1）

| 字段 | 值 |
|------|-----|
| 名称 | MediaPipe Face Landmarker（`face_landmarker.task`） |
| 来源 URL | `https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task`（官方 GCS，2026-12-04 HTTP 200） |
| 上游仓库与 commit/tag | 代码：`https://github.com/google-ai-edge/mediapipe`，master `pushed_at=2026-12-02T23:14:36Z`，`license.spdx_id=Apache-2.0`；权重：HF `litert-community/MediaPipe-FaceLandmarker@cfb66f449dc5cb9f8dada3d52174d4cdae1c9ef1`（2026-11-19T20:33:29Z） |
| 版本 | `float16/1`（GCS 路径版本号）；`.task` 内聚合 4 个子资产：`face_detector.tflite` 229,746 B（BlazeFace short-range）、`face_landmarks_detector.tflite` 2,553,590 B（FaceMesh V2）、`face_blendshapes.tflite` 955,312 B（Blendshape V2）、`geometry_pipeline_metadata_landmarks.binarypb` 19,376 B |
| SHA-256 | `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff`（上游 `upstream/models/face_landmarker.task` 实测；与 GCS 字节一致） |
| 文件大小 | 3,758,596 B |
| 输入输出 | 输入：RGB 图像（内部 FaceDetector 128×128 + FaceMesh 256×256 ROI）；输出：478 个 3D 关键点（x,y,z 归一化）+ 可选 52 个 blendshape 分数 |
| 用途 | S1 人脸关键点感知（`perception_worker` 主路径之一） |
| 运行时 | MediaPipe Python 1.2.3 `mediapipe.tasks.python.vision.FaceLandmarker`（CPU；XNNPACK delegate），运行在 PyInstaller sidecar 内 |
| 代码许可证 | Apache-2.0（repo LICENSE 12,331 B 全文） |
| 权重许可证 | Apache-2.0（HF 模型卡 frontmatter `license: apache-2.0`；官方模型卡 PDF `LICENSED UNDER Apache License, Version 2.0`） |
| 训练数据许可披露程度 | **中**：模型卡披露「Google 自采、多款前后置手机相机、真实光照/噪声/运动条件（AR 采集）」，含 17 个地理子区域与性别/肤色公平性评估；**未命名第三方数据集、未声明数据集许可**（自采数据不存在第三方授权问题，但需法务确认采集同意链路） |
| 再分发许可 | **允许**（Apache-2.0 §4：随包 Apache-2.0 全文 + 保留版权/许可/NOTICE；`.task` 内子模型与卡片同为 Apache-2.0） |
| 是否可商用 | **是**（Apache-2.0 无商用限制） |
| 证据 | `upstream/work/mediapipe/REPORT.md` §7；`upstream/work/mediapipe/out/model_inventory.json`；`docs/assets/s1_license/evidence/hf_api_MediaPipe-FaceLandmarker.json`；`docs/assets/s1_license/evidence/face_mesh_v2.txt`、`blazeface_short_range.txt`、`blendshape_v2.txt`；GFM 模型卡 URL 见证据索引 |

### 2.2 MediaPipe Pose Landmarker Full `.task`（float16/1）

| 字段 | 值 |
|------|-----|
| 名称 | MediaPipe Pose Landmarker Full（`pose_landmarker_full.task`） |
| 来源 URL | `https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_full/float16/1/pose_landmarker_full.task`（HTTP 200） |
| 上游仓库与 commit/tag | 代码同 §2.1；权重：HF `litert-community/MediaPipe-PoseLandmarker-Full@e356612f3ba14ec42a14f14d0d7d0a14d450de59` |
| 版本 | `float16/1`；`.task` 内含 `pose_detector.tflite` 2,959,046 B（BlazePose GHUM 3D detector）+ `pose_landmarks_detector.tflite` 6,438,874 B |
| SHA-256 | `5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1` |
| 文件大小 | 9,398,198 B |
| 输入输出 | 输入：RGB 图像（PoseDetector 224×224 + PoseLandmarks 256×256 ROI）；输出：33 个 3D 关键点（x,y,z,visibility,presence，共 195 floats）+ 33 个 world 坐标 + 256×256 分割 mask |
| 用途 | S1 全身姿态感知；**产品口径：仅单人全身照**，头肩/自拍特写 out-of-scope（S0 实测坐标跑出画外 y=4.26），多人不可靠 |
| 运行时 | MediaPipe Python 1.2.3 `PoseLandmarker`（CPU / XNNPACK） |
| 代码许可证 | Apache-2.0 |
| 权重许可证 | Apache-2.0（HF 卡 frontmatter + 官方模型卡原文） |
| 训练数据许可披露程度 | **中**：模型卡披露自采手机后置相机数据集、14 个区域公平性评估；未命名第三方数据集/未声明数据集许可 |
| 再分发许可 | **允许**（Apache-2.0 §4） |
| 是否可商用 | **是** |
| 证据 | `docs/assets/s1_license/evidence/hf_api_MediaPipe-PoseLandmarker-Full.json`、`blazepose_ghum3d.txt`；`upstream/work/mediapipe/REPORT.md` §5（out-of-scope 实测） |

> 说明：S1 只采用 Full 版；Lite（5,777,746 B，SHA256 `59929e1d1ee95287735ddd833b19cf4ac46d29bc7afddbbf6753c459690d574a`）与 Heavy（30,664,242 B，SHA256 `64437af838a65d18e5ba7a0d39b465540069bc8aae8308de3e318aad31fcbc7b`）仅为 S0 评估副本，**不随包**，不在 `tauri.conf.json` 引用。

### 2.3 Selfie Multiclass 256×256 皮肤语义分割（ONNX）

| 字段 | 值 |
|------|-----|
| 名称 | Selfie Multiclass 256×256 皮肤语义分割（`selfie_multiclass_256x256.onnx`） |
| 来源 URL | 训练权重原始来源：`https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_multiclass_256x256/float32/1/selfie_multiclass_256x256.tflite`；ONNX 为第三方转换产物：`https://github.com/16sakuraa/PortraitColorLab`（`web/models/selfie_multiclass_256x256.onnx`） |
| 上游仓库与 commit/tag | 权重上游：HF `litert-community/MediaPipe-ImageSegmenter-Selfie-Multiclass@c7b7e9e0f1e73c10a12114379077b5257e60c25c`；转换工具：tf2onnx 1.16.1（`https://github.com/onnx/tf2onnx`，Apache-2.0）。**注意：PortraitColorLab 的转换提交未记录 commit，属于可追溯性缺口** |
| 版本 | 官方 TFLite `float32/1` → tf2onnx 1.16.1 / opset 13 / NCHW 转换（3 个 Resize 坐标模式改为 `asymmetric`，误差 ≤0.0001 为第三方声明，我方未独立复现） |
| SHA-256 | ONNX：`485774fe148451ca3f6c53626654b9a5ea34d291fa07ddac53725aa35ec07587`；官方 TFLite：`c6748b1253a99067ef71f7e26ca71096cd449baefa8f101900ea23016507e0e0` |
| 文件大小 | ONNX 16,453,400 B；官方 TFLite 16,371,837 B |
| 输入输出 | 输入 `[1,3,256,256]` F32 NCHW RGB∈[-1,1]（`(x/127.5)-1`）；输出 `[1,6,256,256]` logits（0 背景/1 头发/2 身体皮肤/3 面部皮肤/4 衣服/5 其他），需沿 axis=1 softmax |
| 用途 | S1 皮肤语义分割（skin-mask 主路径） |
| 运行时 | ONNX Runtime 1.32.0（Rust `ort 2.0.0-rc.15`，load-dynamic，macOS CoreML/CPU EP） |
| 代码许可证 | Apache-2.0（转换工具 tf2onnx 亦 Apache-2.0；ONNX 产物为 Apache-2.0 权重的衍生作品，兼容） |
| 权重许可证 | Apache-2.0（官方模型卡 PDF 原文 `LICENSED UNDER Apache License, Version 2.0`；HF 卡 frontmatter） |
| 训练数据许可披露程度 | **低**：模型卡只写 “trained on thousands of samples with diverse identities”，**未命名数据集、未声明许可**（评估集 918 图/1902 实例仅用于公平性） |
| 再分发许可 | **允许**（Apache-2.0 §4；随包 `LICENSE` 11,357 B 全文 + `CONVERSION.md`） |
| 是否可商用 | **是**（Apache-2.0）；但训练数据链路未清，对外披露必须保留 `训练数据 Unverified` 状态 |
| 证据 | `src-tauri/resources/models/skin/LICENSE`、`CONVERSION.md`；官方模型卡 PDF（`https://storage.googleapis.com/mediapipe-assets/Model%20Card%20Multiclass%20Segmentation.pdf`，1,378,158 B，2026-12-04 HTTP 200）；`docs/assets/s1_license/evidence/multiclass_segmentation.txt`；`docs/MODEL_LICENSE_REGISTER.md` §2.2 |

**转换工具许可证**：tf2onnx 1.16.1 = Apache-2.0（LICENSE 11,358 B 全文，2026-12-04 抓取）；onnx Python 包 1.23.2 = Apache-2.0。两者仅转换期使用，**不进入安装包**。

### 2.4 YuNet 2023mar（删除前基线，不随 S1 包）

| 字段 | 值 |
|------|-----|
| 名称 | YuNet 2023mar 人脸检测（`face_detection_yunet_2023mar.onnx`） |
| 来源 URL | `https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet`（镜像 `https://huggingface.co/opencv/face_detection_yunet`） |
| 上游仓库与 commit/tag | `opencv/opencv_zoo` main（S0 抓取未锁定 commit —— 可追溯性缺口）；权重仓 `https://github.com/ShiqiYu/libfacedetection.train` LICENSE 未核对 |
| 版本 | `2023mar` |
| SHA-256 | `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4` |
| 文件大小 | 232,589 B |
| 输入输出 | 输入 `[1,3,640,640]` F32 BGR 0..255；输出 12 head（cls/obj/bbox/kps × stride 8/16/32） |
| 用途 | S0/S1 前基线人脸检测；**S1 删除后不再随包**，本行仅保留用于回滚与台账连续性 |
| 运行时 | tract-onnx 0.23.x（S0）；S1 起不再加载 |
| 代码许可证 | MIT（opencv_zoo 本目录 README 原文 + 随包 `LICENSE`，Copyright (c) 2020 Shiqi Yu） |
| 权重许可证 | MIT（同上） |
| 训练数据许可披露程度 | **未披露**：需人工核对 WIDER FACE 数据集条款；上游 README 未声明 |
| 再分发许可 | 允许（MIT）；但 S1 起**不随包** |
| 是否可商用 | 是（MIT） |
| 证据 | `docs/MODEL_LICENSE_REGISTER.md` §2.1；`src-tauri/resources/models/yunet/LICENSE` |

**删除口径**：S1 完成后 `src-tauri/resources/models/yunet/` 与 `tauri.conf.json` 中的 yunet resources 必须移除；审计脚本对「仍在随包目录」的行为告警 `PRESENT_REMOVAL_PENDING`，不阻断，但发布前必须清零。

### 2.5 ONNX Runtime（Rust crate + 随包 dylib）

#### 2.5.1 `libonnxruntime.1.32.0.dylib`

| 字段 | 值 |
|------|-----|
| 名称 | ONNX Runtime 动态库（macOS arm64） |
| 来源 URL | `https://pypi.org/project/onnxruntime/1.32.0/`（wheel `onnxruntime-1.32.0-cp311-cp311-macosx_14_0_arm64.whl`，22,506,162 B，SHA256 `366b9e53d07812cc5c92822cecf7563b76a8a0f32ba3bb8dd232a206ac3bcb6c`） |
| 上游仓库与 commit/tag | 代码仓库 `https://github.com/microsoft/onnxruntime`；**2026-12-04 抓取时仓库页与 GitHub API 均返回 HTTP 404**（见 §3 unknown 项），故无法按仓库 commit 锁定；改用 PyPI 1.32.0 wheel SHA-256 锁定二进制 |
| 版本 | 1.32.0（`install_name=@rpath/libonnxruntime.1.dylib`，`current_version 1.32.0`；ORT C API version 31） |
| SHA-256 | `fa585fabbea65b823b9a8f7e27d46aee3989d1be7e36b528203d3a1fd613aae7` |
| 文件大小 | 35,272,344 B |
| 输入输出 | 运行时动态库（无模型输入输出契约）；通过 C API 供 `ort` crate 加载 |
| 用途 | S1 统一 ONNX 推理运行时（Selfie Multiclass 等） |
| 运行时 | macOS 系统依赖（`otool -L` 实测）：CoreML.framework、CoreFoundation、CFNetwork、Network、SystemConfiguration、Foundation、libsqlite3、libz、libiconv、libc++、libSystem、libobjc、libobjc.A；均为 Apple 系统库/框架，**不额外再分发第三方 dylib** |
| 代码许可证 | MIT（wheel `METADATA`：`License: MIT License` + classifier `License :: OSI Approved :: MIT License`；随包 `LICENSE` 1,073 B 全文） |
| 权重许可证 | 不适用（运行时二进制，无权重） |
| 训练数据许可披露程度 | 不适用 |
| 再分发许可 | **允许**（MIT；随包 `LICENSE` + `ThirdPartyNotices.txt` 334,795 B/6,325 行/71 个组件块，涵盖 coremltools BSD-3、protobuf、onnx、Eigen、XNNPACK、ggml、openssl 等聚合声明） |
| 是否可商用 | **是**（MIT） |
| 证据 | `src-tauri/resources/models/onnxruntime/LICENSE`、`ThirdPartyNotices.txt`；`docs/assets/s1_license/evidence/onnxruntime_1.32.0_pypi.json`；`upstream/work/runtime/REPORT.md` |

#### 2.5.2 Rust crate `ort` / `ort-sys`

| 字段 | 值 |
|------|-----|
| 名称 | `ort`（Rust ONNX Runtime 绑定）+ `ort-sys` |
| 来源 URL | `https://crates.io/crates/ort/2.0.0-rc.15` |
| 上游仓库与 commit/tag | `https://github.com/pykeio/ort`（crates.io 发布包 2.0.0-rc.15；本地 registry 源码 `upstream/work/runtime/.cargo/registry/src/index.crates.io-*/ort-2.0.0-rc.15`） |
| 版本 | `ort 2.0.0-rc.15` / `ort-sys 2.0.0-rc.15`；启用 features：`std`、`load-dynamic`、`coreml`（仅 macOS 目标）；`Cargo.toml` 锁定 `=2.0.0-rc.15` |
| SHA-256 | 不适用（crates.io checksum：ort `37c87aa7…`，见 `Cargo.lock`） |
| 文件大小 | 不适用（编译进二进制） |
| 输入输出 | 编译期链接；运行期 `load-dynamic` 加载 dylib（搜索顺序：`ORT_DYLIB_PATH` → `@executable_path/../Frameworks` → 同目录） |
| 用途 | Rust 侧调用 ONNX Runtime |
| 运行时 | `cargo` 依赖；传递依赖实测：`libloading 0.9.1`（ISC）、`ndarray`（MIT/Apache-2.0）、`smallvec 1.16.6`（MIT/Apache-2.0）、`tracing`（MIT） |
| 代码许可证 | **MIT OR Apache-2.0**（crate 内 `LICENSE-MIT` + `LICENSE-APACHE` 双文件） |
| 权重许可证 | 不适用 |
| 训练数据许可披露程度 | 不适用 |
| 再分发许可 | **允许**（MIT 或 Apache-2.0 任选其一满足） |
| 是否可商用 | **是** |
| 证据 | `src-tauri/Cargo.toml`（ort 依赖）、`src-tauri/Cargo.lock`（ort/ort-sys/libloading/smallvec/ndarray/tracing 条目）、crate 内 LICENSE 双文件；`upstream/work/runtime/REPORT.md` |

> **coreml 传递依赖澄清**：`coreml` feature 不引入额外 crate；CoreML Execution Provider 实现在 dylib 内，通过 Apple `CoreML.framework` 调用（系统框架，非再分发库，苹果平台条款覆盖）。Rust 侧无第三方原生库。

### 2.6 MediaPipe Python 1.2.3 wheel 与 PyInstaller 打包依赖

**产物状态（2026-12-04 更新，已构建）**：`models/mediapipe/*.task` 与 `src-tauri/resources/perception_worker/` 均已落盘。worker 由 `scripts/build_perception_worker.sh` 生成（PyInstaller onedir，147 MB），并自动把 8 项随包许可文本汇总到 `perception_worker/licenses/`（入口 `THIRD_PARTY_NOTICES.md`）。下表「实际打包」列已按最终产物逐项扫描更新：脚本按 `worker.dependencies[].detect_patterns` 探测，检出即登记、未检出标 `not-detected` 并记录原因；构建脚本每次 build/`--verify` 都会重新生成许可汇总，产物变更后必须重跑审计。

#### 2.6.1 MediaPipe wheel 本体

| 字段 | 值 |
|------|-----|
| 名称 | MediaPipe Python wheel（含 `tasks` 与 `libmediapipe.dylib`） |
| 来源 URL | `https://pypi.org/project/mediapipe/1.2.3/`；wheel `mediapipe-1.2.3-py3-none-macosx_11_0_arm64.whl`（38,679,054 B，SHA256 `077ef409d79ef274b076d47a744018af5f7487c09a1d237e9d2f707d33e39867`） |
| 上游仓库与 commit/tag | `https://github.com/google-ai-edge/mediapipe` master（`pushed_at=2026-12-02T23:14:36Z`，`license.spdx_id=Apache-2.0`）；wheel 为 Google 官方 PyPI 发布 |
| 版本 | 1.2.3 |
| SHA-256 | wheel：`077ef409d79ef274b076d47a744018af5f7487c09a1d237e9d2f707d33e39867`；wheel 内 `mediapipe/tasks/c/libmediapipe.dylib` 114,384,144 B |
| 文件大小 | wheel 38,679,054 B |
| 输入输出 | Python 包（Tasks API：FaceLandmarker/PoseLandmarker 等） |
| 用途 | S1 人脸/姿态 Tasks 运行时（PyInstaller sidecar） |
| 运行时 | CPython 3.11 + PyInstaller sidecar；XNNPACK CPU delegate |
| 代码许可证 | **Apache-2.0**（wheel 内 `licenses/LICENSE` 全文 + `licenses/NOTICE` 2,497,525 B） |
| 权重许可证 | 不适用（运行时包；模型权重单列 §2.1/§2.2） |
| 训练数据许可披露程度 | 不适用 |
| 再分发许可 | **允许**（Apache-2.0；随包须附 LICENSE + NOTICE） |
| 是否可商用 | **是** |
| **Telemetry** | ⚠️ **会上报性能/使用 metrics 到 Google（不含照片/视频输入）**；详见 §5 与专项证据 |
| 证据 | `docs/assets/s1_license/evidence/mediapipe_1.2.3_pypi.json`、`mediapipe_telemetry_evidence.md` |

#### 2.6.2 PyInstaller 实际打包依赖（逐项许可，2026-12-04 产物实测）

探测依据：`python3 scripts/s1_license_audit.py --strict`（2026-12-04 产物快照：27 条目 / 13 正常 / **0 阻断** / 3 警告；警告为 YuNet 待删、可选 face_parser、selfie 训练数据披露，均与 sidecar 无关）。「检出」列来自产物扫描；许可文本逐项由构建脚本从 venv `dist-info` 复制到 `perception_worker/licenses/`。

| 依赖 | 版本（产物/venv） | 许可证 | 可商用 | 再分发义务 | 实际打包（产物扫描） |
|------|-------------------|--------|--------|------------|----------------------|
| CPython 运行时 | 3.11.15 | PSF-2.0 | 是 | 随包 PSF 许可全文；python-build-standalone 静态链接组件的声明以其发行版 LICENSE 为准 | ✅ 检出（`libpython3.11.dylib` 16 MB、`base_library.zip`）→ `licenses/python/LICENSE.txt` |
| mediapipe | 1.2.3 | Apache-2.0 | 是 | LICENSE + 2.5 MB NOTICE（含第三方组件声明） | ✅ 检出（`mediapipe/` 111 MB）→ `licenses/mediapipe/{LICENSE,NOTICE}` |
| numpy | 2.4.6 | BSD-3-Clause | 是 | 版权声明 + 许可全文（含内置子组件许可） | ✅ 检出（`numpy/` 6.4 MB）→ `licenses/numpy/`（含 14 个子组件许可） |
| protobuf | 7.36.2 | BSD-3-Clause | 是 | LICENSE | ✅ 检出（`google/`）→ `licenses/protobuf/LICENSE` |
| PyYAML | 6.0.4 | MIT | 是 | LICENSE | ✅ 检出（`yaml/` + `_yaml.cpython-311-darwin.so`）→ `licenses/pyyaml/LICENSE` |
| certifi | 2026.11.20 | MPL-2.0 | 是 | 保留许可全文（文件级 copyleft） | ✅ 检出（`certifi/`）→ `licenses/certifi/LICENSE` |
| charset-normalizer | 3.5.3 | MIT | 是 | LICENSE | ✅ 检出（`charset_normalizer/` + 两个 `.so`）→ `licenses/charset_normalizer/LICENSE` |
| PyInstaller bootloader | 6.16.0 | GPL-2.0-or-later **WITH Bootloader Exception** | 是（Exception 明确允许嵌入并分发组合产物） | 随包保留 COPYING 全文 | ✅ 编入可执行文件（`_internal` 无独立模块，故不计入依赖扫描）→ `licenses/pyinstaller/COPYING.txt` |
| opencv-contrib-python-headless | 5.1.0.95（未打包） | Apache-2.0 | — | — | ❌ 未收集：worker 管线不 import cv2，构建脚本 `--exclude-module cv2` |
| absl-py | 2.5.1（未打包） | Apache-2.0 | — | — | ❌ 未收集：worker 不 import absl |
| flatbuffers | 25.12.19（未打包） | Apache-2.0 | — | — | ❌ 未收集：MediaPipe Python 内部已编译进 `libmediapipe` |
| matplotlib | 3.11.2（未打包） | PSF-based | — | — | ❌ 未收集：`--exclude-module matplotlib` |
| pillow | 13.0.0（未打包） | HPND | — | — | ❌ 未收集：worker 只接收 raw RGBA，不 import PIL |
| sounddevice | 0.5.6（未打包） | MIT | — | — | ❌ 未收集：`--exclude-module sounddevice`（mediapipe 可选依赖） |
| onnx / onnxruntime | 未打包 | — | — | — | ❌ 未收集：S1.2 worker 只走 MediaPipe，不加载 ORT 模型 |
| jax / jaxlib | 未安装 | — | — | — | ❌ 未打包（mediapipe 1.2.3 无 jax 硬依赖） |

**产物内许可文本已随包**：`src-tauri/resources/perception_worker/licenses/` 共 45 个许可/说明文件（8 个包汇总 + 原始 dist-info 副本），入口 `licenses/THIRD_PARTY_NOTICES.md`。审计脚本 `--strict` 通过（退出码 0）。该目录由构建脚本自动生成，已纳入 `tauri.conf.json` 的 `resources/perception_worker/*` 随包；产物重新构建后许可文本会随产物更新。

> 许可文本随包要求：sidecar 产物内应有 `licenses/`（或等价目录）收纳上述依赖的许可全文与 NOTICE；若构建脚本未收集，发布前由本清单 §7 的检查项补入。**这是发布前必须清零的待办**，自动脚本只能告警不能代替补文本。

### 2.7 BiRefNet（不打包、S1 不宣称可用）

| 字段 | 值 |
|------|-----|
| 名称 | BiRefNet 抠图（`BiRefNet-general-1024.onnx`） |
| 来源 URL | `https://huggingface.co/ZhengPeng7/BiRefNet` |
| 上游仓库与 commit/tag | `https://github.com/ZhengPeng7/BiRefNet`（未锁定 commit，仅 S0 评估副本） |
| 版本 | general-1024（ONNX） |
| SHA-256 | `39d207ac2b50c7f13533683054233436019325c8f97f74fa49e6e77070b01187` |
| 文件大小 | 927,880,460 B |
| 输入输出 | 输入 RGB 图像；输出单通道 alpha matte |
| 用途 | S0 评估过、**S1 不采用**：928MB、15.5–18.7s、7.2GB RSS；不打包、不默认下载、不宣称可用 |
| 运行时 | 不适用（不随包） |
| 代码许可证 | MIT（仓库声明） |
| 权重许可证 | MIT（仓库声明） |
| 训练数据许可披露程度 | **未核实**：DIS5K 等多训练集条款需法务；权重是否覆盖全部训练集授权未知 |
| 再分发许可 | 否（不随包分发） |
| 是否可商用 | **unknown**（训练数据条款未清） |
| 证据 | `upstream/work/mediapipe/REPORT.md`、`docs/UPSTREAM_PROJECT_AUDIT.md` |

### 2.8 非随包的可选模型：BiSeNet 人脸分区（维持既有口径）

`src-tauri/resources/models/face_parser/faceparser.onnx`（53,201,152 B，SHA256 `345f7ced4e64f7fe68a913ad717e23d971b37cb68b41f6b9a0b7124bac0740ee`）为**用户自备、可选增强**：权重许可未核实、训练数据 CelebAMask-HQ 原许可限研究用途，**不随版本库、不随安装包**。S1 不改变该口径。审计脚本对「本地存在但不随包」标记 `PRESENT_ALLOWED`（告警级），并提示确认 `tauri.conf.json` 未引用。

---

## 3. 分发结论表与法务清单

### 3.1 可随包分发（证据充分）

| 对象 | 许可 | 随包义务 | 备注 |
|------|------|----------|------|
| face_landmarker.task | Apache-2.0 | Apache-2.0 全文 + 版权/许可声明（`models/mediapipe/LICENSE`、`THIRD_PARTY_NOTICES.md`） | 训练数据披露中；模型卡 PDF 需在证据包留存 |
| pose_landmarker_full.task | Apache-2.0 | 同上 | 产品限制：仅单人全身 |
| selfie_multiclass_256x256.onnx | Apache-2.0 | `models/skin/LICENSE` + `CONVERSION.md` | 训练数据 Unverified，UI 必须披露 |
| libonnxruntime.1.32.0.dylib | MIT | `models/onnxruntime/LICENSE` + `ThirdPartyNotices.txt` | 仅 Apple 系统框架依赖 |
| ort / ort-sys crate | MIT OR Apache-2.0 | 二进制内保留声明 | 传递依赖均 MIT/Apache/ISC |
| mediapipe wheel + sidecar 依赖 | Apache-2.0 / BSD / MIT / PSF / HPND | sidecar 内 `licenses/` 汇总 + telemetry 告知 | 见 §5 |

### 3.2 不可随应用分发

| 对象 | 原因 | 处置 |
|------|------|------|
| BiRefNet | 928MB、性能不可接受、训练数据（DIS5K 等）条款未清 | 不打包、不下载、不宣称可用；清出 `upstream/models` |
| BiSeNet faceparser | 权重许可未核实、CelebAMask-HQ 限研究用途 | 用户自备、可选、不进安装包（既有口径） |
| Pose Landmarker Lite/Heavy | S1 不采用（仅 S0 评估） | 不随包、不引用 |
| YuNet 2023mar | S1 删除后不再随包 | 删除资源目录与 `tauri.conf.json` 引用；保留台账 |

### 3.3 unknown / 需人工法务（不得默认 Allowed）

| # | 事项 | 现状 | 建议动作 |
|---|------|------|----------|
| 1 | MediaPipe Tasks metrics 上报在 PIPL/GDPR 下的定性 | 官方声明会上报性能/使用 metrics（不含照片）；无关闭 API；本机未完成出网抓包 | 法务判断是否构成个人信息/是否需要单独同意；产品侧隐私告知 + 网络阻断选项；发布前完成抓包复测 |
| 2 | Selfie Multiclass 训练数据许可 | 模型卡仅「thousands of samples」，未命名数据集 | 按 `DISCLOSED_UNVERIFIED` 披露；若要「四字段全 Allowed」需 Google/法务书面确认 |
| 3 | YuNet 训练数据（WIDER FACE） | 上游未声明 | 仅影响回滚基线；S1 删除后不再阻塞发布 |
| 4 | ORT 上游 commit 无法锁定 | GitHub 仓库页/API 2026-12-04 均 404 | 以 PyPI wheel SHA-256 + 本地文件 SHA 锁定；法务可接受「发布物哈希锁定」；后续网络恢复后补 commit |
| 5 | Selfie ONNX 转换链路可追溯性 | PortraitColorLab 转换 commit 未记录；误差 ≤0.0001 为第三方声明 | 我方从官方 TFLite 重跑 tf2onnx 转换并固化脚本/产物 SHA（`CONVERSION.md` 已有待办） |
| 6 | BiRefNet 训练数据 | DIS5K 等条款未核 | 不随包即可不阻塞；若未来启用需法务 |
| 7 | ORT `ThirdPartyNotices.txt` 是否覆盖 dylib 全部内嵌代码 | 官方聚合 71 个组件块，未逐条核对到二进制 | 视为官方提供；法务如需可再做一次二进制成分分析（SCA） |

---

## 4. 重点问题 A：文档 CC-BY-4.0 与代码/模型 Apache-2.0 的区分

**结论**：两者是不同标的，别混用。

| 标的 | 许可 | 依据（2026-12-04 抓取） | 对 LUMI 的含义 |
|------|------|------------------------|----------------|
| 官方**文档**（开发者站点页面、教程、模型卡文字/PDF） | **CC BY 4.0** | `developers.google.com/edge/mediapipe/solutions/{guide,vision/face_landmarker,vision/pose_landmarker,vision/image_segmenter}` 页脚均为 “Creative Commons Attribution 4.0” + `https://creativecommons.org/licenses/by/4.0/`；落盘 `upstream/work/mediapipe/logs/license/s1/{face_landmarker,pose_landmarker,image_segmenter}_doc.html`、`mediapipe_privacy_notice.html` | 转载/引用文档需**署名**并注明 CC BY 4.0；**不适用于**代码与权重。产品里不要大段复制文档文字；引用时署名 “Google MediaPipe, CC BY 4.0” |
| **代码**（MediaPipe repo、wheel、示例代码） | **Apache-2.0** | repo `LICENSE`（12,331 B 全文）、wheel `licenses/LICENSE`、`ai.google.dev` 页脚亦称 “code samples licensed under Apache 2.0” | 随二进制分发代码需附 Apache-2.0 全文、保留版权/NOTICE；允许商用、修改、再分发 |
| **模型权重**（`.task`、TFLite、模型卡 PDF 的许可声明） | **Apache-2.0** | HF 模型仓 frontmatter `license: apache-2.0`；5 份官方模型卡 PDF 原文 `LICENSED UNDER Apache License, Version 2.0` | 权重可随包、可商用；需保留许可与版权声明；不是 CC BY |
| **模型卡 PDF 自身** | 卡内标注 Apache-2.0（非 CC BY） | 5 份 PDF 均含 `LICENSED UNDER … Apache License, Version 2.0`；随 HF 仓分发 | 作为证据随包引用，按 Apache-2.0 保留声明 |

常见误读纠正：
1. 「官方文档是 CC-BY-4.0」⇒ 只约束文档复制/再发布，**不约束** `.task`/`.tflite`/`.onnx` 权重；`docs/UPSTREAM_PROJECT_AUDIT.md` 曾并列写「文档 CC-BY-4.0、代码/模型 Apache-2.0」，本清单明确拆开。
2. 「文档 CC-BY 非商用限制」⇒ CC BY 4.0 本身**允许商用**（需署名、注明改动），但本项目不依赖文档许可分发任何东西。
3. 「模型卡 PDF 是文档 ⇒ CC-BY」⇒ 卡内明确写的是 **Apache-2.0**，以文件内声明为准，不以“它在开发者站点上”推断。

## 5. 重点问题 B：MediaPipe Tasks 运行时是否向 Google 上报 metrics

**结论（可证实）**：**会。** MediaPipe Tasks 运行时会上报「性能与使用情况」的 metrics 到 Google，端点 `https://play.googleapis.com/log`；**不上传**照片/视频/音频等输入数据。官方**没有**公开关闭开关。LUMI 必须做隐私告知、并在必要时（法务要求下）在网络层阻断。

证据链（详细版见 [`mediapipe_telemetry_evidence.md`](assets/s1_license/evidence/mediapipe_telemetry_evidence.md)）：

1. **随包声明原文**：官方 wheel `mediapipe-1.2.3.dist-info/licenses/NOTICE` 开篇《MediaPipe Tasks Privacy Notice》（Last modified June 5, 2026）明确：“MediaPipe Tasks APIs send metrics about the performance and utilization of the APIs in your app to Google … You are responsible for obtaining informed consent from your app users …”；同时声明输入数据在设备端处理、不发送给 Google。→ 不能把「端侧处理」当成「不联网」。
2. **官方 wheel 二进制**：`libmediapipe.dylib` 含字符串 `https://play.googleapis.com/log`、`tasks/cc/core/logging/google_internal/apple_http_factory/logging_factory.cc`、`http_logging_client.cc`、`util/analytics/log_request.proto`；反汇编 `CreateTasksLogger`（0x32aafec）可见构造 `UrlSessionHttpClient` → `HttpLoggingClient::Create`（疑似 60s flush）→ `TasksStatsProtoLogger`。
3. **OSS 源码 vs 官方 wheel 的差异**：仓库 master `logging/factory/logging_factory.cc` 在 OSS 构建下返回 `TasksDummyLogger`（纯空实现）；官方 wheel 用的是内部统计 logger。**因此「仓库源码是 dummy」不能证明官方 wheel 不上报**——这是本次审计发现的关键差异。
4. **Python 路径已接线**：wheel 内 `base_options.py` 设置 `host_environment = HOST_ENVIRONMENT_PYTHON`；C API 结构体含 `host_environment/app_id`；仓库 `task_runner.cc:103-114` 无条件 `CreateTasksLogger(...)`，并在 session/invocation 上调用 `LogSessionStart/LogSessionEnd/RecordInvocationEnd`。
5. **未证实项（如实记录）**：本次短时 probe（FaceLandmarker 建图 + 1 次 blank 图 detect + close）未抓到有效出网记录（lsof 采样失败），因此**不能证实**「每次调用都实际出网」；`app_id=None`（无应用标识）。→ 结论记为「会采集并上报（官方声明 + 二进制证据），实际触发时机待抓包确认」。

对产品的动作项：
- 隐私政策/首次启动告知：写明「MediaPipe 运行时会向 Google 发送性能与使用统计（不含照片/视频）」；如法务判断构成个人信息，按 PIPL 取得同意/提供关闭选项（官方无关闭 API，只能在网络层阻断）。
- 发布前用 `lsof -i`/`nettop` 或代理抓包在真实修图流程复测，把「实测结论 + 阻断方案」写进发布说明。
- 不得对外宣传「完全离线、无任何网络请求」；可宣传「照片不离开设备」。
- 该风险**不改变**「代码/权重 Apache-2.0 可商用」的结论。

## 6. 与代码/打包清单的差异与待办

| # | 差异/缺口 | 影响 | 责任/动作 |
|---|-----------|------|-----------|
| 1 | ~~产物尚未出现~~ **已解决**：`models/mediapipe/` 与 `perception_worker/` 均已落盘并实扫；`python3 scripts/s1_license_audit.py --strict` = 27 条目 / 0 阻断 / 3 预期警告 | 无（S1.2 验收已过） | 已完成：审计脚本实扫通过；`models/mediapipe/LICENSE` 与 `THIRD_PARTY_NOTICES.md` 已随包 |
| 2 | ~~tauri.conf.json 未加入新资源~~ **已解决**：`bundle.resources` 已加 `models/mediapipe/*`、`models/onnxruntime/*`、`perception_worker/*`（Tauri v2 glob 不接受 0 匹配，用单星号） | 无 | 已完成（S1.2 提交） |
| 3 | `model_registry/builtin.rs` 尚无 MediaPipe/ORT 模型条目 | 许可证闸门/状态页无法展示 | lead：按台账补 `ModelSpec`（许可四字段 + SHA + 训练数据 `Unverified` 披露） |
| 4 | YuNet 资源与 `tauri.conf.json` 引用未删除 | S1 承诺「删除后不再随包」 | lead：S1 收尾删除 `models/yunet/` 与配置引用；本清单保留基线记录 |
| 5 | ~~sidecar 许可文本未汇总~~ **已解决**：`perception_worker/licenses/` 由构建脚本自动生成（8 包 45 文件，入口 `THIRD_PARTY_NOTICES.md`），`--strict` 校验通过 | 无（Apache NOTICE/PSF/BSD 告知义务已覆盖；CPython 静态链接组件仍以 python-build-standalone 发行版声明为准） | 已完成（S1.2 提交） |
| 6 | Selfie ONNX 转换链路可追溯性 | 第三方转换产物无法完全自证 | 我方重跑 tf2onnx 转换并固化 SHA（`CONVERSION.md` 待办） |
| 7 | Rust/前端全量依赖许可未扫 | 发布合规缺口 | 发布前 `cargo license` + pnpm 扫描（既有待办，不在 S1.6 范围） |

## 7. 审计脚本使用说明与本次结果

### 7.1 命令

```bash
# 在仓库根目录（可用项目 venv：upstream/.venv/bin/python 或 python3，脚本仅用标准库）
python3 scripts/s1_license_audit.py                 # 摘要 + 写 CSV
python3 scripts/s1_license_audit.py --strict        # 发布闸门：有阻断项退出码 1
python3 scripts/s1_license_audit.py --quiet         # 只输出 RESULT 行
```

参数：`--manifest`（默认 `docs/assets/s1_license/s1_license_manifest.json`）、`--csv`（默认 `docs/assets/s1_license/models.csv`）、`--models-dir`、`--worker-dir`。

### 7.2 检查能力

- 随包模型：存在性、大小、SHA-256、随包 `LICENSE/NOTICE` 是否齐备；
- 随包目录出现清单外权重（`.onnx/.task/.dylib/...`）→ 阻断；
- `packaged=false` 资产出现在随包目录 → 阻断（YuNet 例外：删除前基线告警）；
- sidecar：按依赖模式逐项探测「已打包/未检出」，检出依赖必须有 SPDX 许可记录，未登记二进制告警，产物内无许可文本告警；
- 全程离线，只读（除 CSV 输出）。

### 7.3 本次运行结果（2026-12-04，产物未完成时快照）

> **状态更新**：该快照已过时。MediaPipe `.task` 落盘后重跑结果为
> **条目 24 · 正常 5 · 阻断 0 · 警告 5**（详见 §10）。


```
条目 24 · 正常 3 · 阻断 2 · 警告 5
阻断：models/mediapipe/face_landmarker.task 缺失（清单要求随包，worker 未产出）
阻断：models/mediapipe/pose_landmarker_full.task 缺失（同上）
警告：selfie onnx 训练数据未披露；YuNet 基线仍在（待删除）；perception_worker 未构建；
      face_parser 本地可选模型存在（不随包）；sidecar 依赖待产物重扫
```

> 结果以最终 `models.csv` 与脚本输出为准；worker 产物落地后必须重跑并清零阻断项，才可宣告 S1.6 完成。

**2026-12-04 产物落地后重跑（S1.2 提交门禁）**：

```
条目 27 · 正常 13 · 阻断 0 · 警告 3
警告：selfie onnx 训练数据未披露（预期，见 §2.3）
警告：YuNet 删除前基线仍在（S1.3 删除，见 §2.4）
警告：face_parser 本地可选模型存在（不随包，见 §2.8）
INFO：sidecar 内检出 45 个许可/说明文件（licenses 汇总 + dist-info 原始副本）
```

`--strict` 退出码 0；sidecar 依赖项全部按产物实测更新（见 §2.6.2）。

## 8. 证据索引与抓取日期

| 证据 | 路径/URL | 抓取日期 |
|------|----------|----------|
| 证据总索引 | `docs/assets/s1_license/evidence/README.md` | 2026-12-04 |
| telemetry 专项 | `docs/assets/s1_license/evidence/mediapipe_telemetry_evidence.md` 及同目录 NOTICE 节选/源码/反汇编说明 | 2026-12-04 |
| HF 模型仓 API（3 个） | `docs/assets/s1_license/evidence/hf_api_MediaPipe-*.json` | 2026-12-04 |
| 官方模型卡 PDF 文本（5 份） | `docs/assets/s1_license/evidence/{blazeface_short_range,face_mesh_v2,blazepose_ghum3d,blendshape_v2,multiclass_segmentation}.txt` | 2026-12-04 |
| PyPI 元数据（mediapipe / onnxruntime） | `docs/assets/s1_license/evidence/*_pypi.json` | 2026-12-04 |
| 官方文档 CC-BY-4.0 页脚 | `upstream/work/mediapipe/logs/license/s1/{face_landmarker,pose_landmarker,image_segmenter}_doc.html` | 2026-12-04 |
| 隐私声明（302 → developers.google.com） | `upstream/work/mediapipe/logs/license/s1/mediapipe_privacy_notice.html` | 2026-12-04 |
| ORT Python 报告 | `upstream/work/runtime/REPORT.md` | 2026-12-04 |
| MediaPipe S0 实测报告 | `upstream/work/mediapipe/REPORT.md` §7 | 2026-12-04 |
| 随包许可文本 | `src-tauri/resources/models/{skin,yunet,onnxruntime}/LICENSE` 等 | 2026-12-04 |

## 9. 更新记录

- **2026-12-04**：创建。登记 S1 的 MediaPipe Face/Pose `.task`、Selfie Multiclass ONNX、YuNet 基线、ORT crate+dylib、MediaPipe Python wheel 与 sidecar 依赖、BiRefNet（排除）；新增机器可读清单与离线审计脚本；拆分文档 CC-BY-4.0 与代码/权重 Apache-2.0；给出 Tasks telemetry 证据链与 unknown 项；列出打包清单/代码登记/YuNet 删除/许可文本汇总等待办。

---

## 10. 复核快照：worker 产出 MediaPipe `.task` 之后（2026-12-04）

> 本节记录 §2.1/§2.2 的“产物未出现”状态在 worker 落盘后的复核结果；
> 若与正文冲突，以本节为准，并在下次全量更新时把结论合并回正文。

**已落盘并复核**

| 资产 | 路径 | 大小 (B) | SHA-256 复核 |
| --- | --- | --- | --- |
| MediaPipe Face Landmarker | `src-tauri/resources/models/mediapipe/face_landmarker.task` | 3,758,596 | `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff` ✅ 与上游一致 |
| MediaPipe Pose Landmarker Full | `src-tauri/resources/models/mediapipe/pose_landmarker_full.task` | 9,398,198 | `5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1` ✅ 与上游一致 |

同时补建随包许可伴随文件（`bundle.resources` 应包含）：

- `src-tauri/resources/models/mediapipe/LICENSE`（Apache-2.0 全文，11,357 B，复制自 `models/skin/LICENSE`）
- `src-tauri/resources/models/mediapipe/THIRD_PARTY_NOTICES.md`（版权归属、子模型、上游 SHA/URL、运行方式、telemetry 隐私说明）

**S1.2 worker 产物复核（2026-12-04）**

| 检查项 | 结果 |
| --- | --- |
| 产物 | `src-tauri/resources/perception_worker/`：147 MB（`_internal` 含 mediapipe 1.2.3 / numpy 2.4.6 / CPython 3.11.15 / libpython 16 MB） |
| BUILD_INFO | `lumi.perception_worker.build_info/1`：worker 1.0.0 / protocol 1 / frozen=true / mediapipe 1.2.3 / pyinstaller 6.16.0；模型 SHA 与 §2.1/§2.2 一致 |
| 许可文本 | `licenses/` 8 个包汇总 + 45 个许可/说明文件；mediapipe Apache NOTICE 2,497,525 B 随包 |
| 复用许可结论 | 模型权重沿用 §2.1/§2.2；sidecar 依赖见 §2.6.2；不新增需要法务判断的未知项 |
| 需法务/隐私确认 | 仅剩 §3.3 原有 unknown + MediaPipe telemetry 披露（§5），与 S1.2 打包本身无关 |

`docs/assets/s1_license/s1_license_manifest.json` 中 `mp-face-landmarker`、`mp-pose-landmarker-full`
的 `check` 已由 `worker` 改为 `exists`，`companion_licenses` 已指向上述两个文件。

**脚本复核结果（2026-12-04）**

```bash
python3 scripts/s1_license_audit.py --strict
# 退出码 0；条目 24；正常 5；阻断 0；警告 5
```

剩余 5 条警告均为预期且已披露：

1. skin 权重训练数据许可未披露（历史条款，发布说明不得称全链路已清）；
2. YuNet 删除前基线仍在随包目录（S1 收尾须删除，且不得再被 `tauri.conf.json` 引用）；
3. `src-tauri/resources/perception_worker/` 尚未构建（worker 并行 PyInstaller 中，见 §2.6 / §6）；
4. 本地可选 `face_parser/faceparser.onnx` 存在（不随包、不入 `tauri.conf.json`）；
5. sidecar 依赖清单待产物出现后重扫补全（§2.6）。

**仍待完成（不改变当前“可随包”结论）**

- `src-tauri/resources/perception_worker/` 产物出现后重跑脚本，并用产物内 `*.dist-info` / `*.dylib`
  实测版本刷新 §2.6 与 `docs/assets/s1_license/models.csv`，同时确认 sidecar 许可伴随文件随包。
- `src-tauri/tauri.conf.json` 增加 `models/mediapipe/*`、`models/onnxruntime/*`、
  `perception_worker/**`，删除 `models/yunet/*`。
- `src-tauri/src/ai_engine/model_registry/builtin.rs` 登记 MediaPipe 两个模型（ID/路径/体积/SHA/四字段）。
- 删除 `src-tauri/resources/models/yunet/`。
