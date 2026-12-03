# LUMI RETOUCH · S0 上游项目审计与移植方案（UPSTREAM PROJECT AUDIT）

> 对应任务书 §8 S0、§11 的 8 项交付。审计日期 2026-12-04。
> 取证目录：`upstream/`（`src/` = 上游仓库克隆，`models/` = 权重，`work/` = 每项真实验证产物与报告；均已 gitignore）。
> **S0 未修改 LUMI 任何业务源码/测试，也未合入任何上游代码**；所有结论都来自本机真实编译、真实运行、真实模型推理与真实照片输出。
> 配套文档：`docs/AI_ENGINE_V4_S0_BASELINE_AUDIT.md`（LUMI 现状审计）、`docs/OPEN_SOURCE_COMPONENTS.md`（许可与来源台账）。

---

## 0. 执行摘要（S0 结论）

### 0.1 五个指定上游全部完成「真实获取 → 编译/安装 → 运行 → 模型推理 → 许可核对」

| # | 项目/运行时 | 状态 | 一句话结论 |
|---|---|---|---|
| 1 | **GPUPixel**（美颜/磨皮/瘦脸） | ✅ 编译+运行成功 | macOS Apple Silicon 编译通过（23s），官方 demo 与自建离屏 FBO harness 均跑通真实照片；磨皮人脸高频 −13~27%、瘦脸 0.15 可见。**但其内置人脸检测依赖无 LICENSE 的 mars-face-kit + MNN（阻断项）**，需用 MediaPipe 关键点注入替代后仍可复用全部滤镜与 GLSL 算法 |
| 2 | **MediaPipe**（Face/Pose/Selfie Multiclass） | ✅ 三模型真实推理完成 | 478 点（含虹膜 468–477）+ 52 blendshape + 4×4 矩阵、33 点姿态+world+mask、6 类概率图（逐像素和=1）均真实输出；本机 CPU 下 face 6.24ms / pose full 72.5ms / selfie 157ms。**官方 `.task` 转 ONNX 不可行（实测）→ S2 采用 MediaPipe 原生运行时（先 Python sidecar）** |
| 3 | **BiRefNet**（人物分割） | ✅ 权重+ONNX 导出+推理完成 | MIT 代码与权重；通用版 ONNX 导出成功（927.9MB，PyTorch↔ONNX max\|Δsigmoid\|=9.4e-5）；但 **1024 固定输入在 CPU 稳态中位 15.5–18.7s、峰值 RSS 7.2GB，CoreML EP 不可行（182 分区/7 分钟/4.2GB 临时）**，必须做「降尺度分割 + 边缘细化」策略才能进 LUMI |
| 4 | **Bilateral Skin Smoothing**（磨皮算法） | ✅ 安装+真实运行+指标完成 | Apache-2.0，NumPy 参考实现真实跑通（27/27 上游测试通过）；内部确为 16-bit YCC + 12-bit 定点；1600px 全流程 7.3s；强效档瑕疵 −51.6% 但细纹理 −67%（有塑料风险）；**术语与实现不完全对应（无独立 Texture Recovery/Edge-aware 保护）**，且该实现是对某商业算法的逆向复原，**只移植公开数学结构** |
| 5 | **ONNX Runtime + CoreML EP** | ✅ 真实执行已证实 | CoreML EP 真实参与执行（provider 分配+profile 证据），YuNet 加速 2.52×、Selfie 1.82×；**无法证明使用 Neural Engine（官方明确不保证）**；MLProgram 有编译失败/数值偏差/丢脸风险，生产应固定 NeuralNetwork 格式；Rust `ort 2.0.0-rc.15` 实测可编译、可推理 |

### 0.2 S0 发现的 4 个硬问题（均带证据，未擅自换技术）

1. **GPUPixel 的 mars-face-kit 无许可证**：`third_party/mars-face-kit/` 无任何 LICENSE，加密模型不可审计；MNN 静态链入 803 个符号且仓库未附 LICENSE。→ **决定：不引入 mars-face-kit/MNN**，用 MediaPipe 478 点注入替换检测环节（GPUPixel 滤镜本身不依赖 mars）。
2. **MediaPipe `.task` → ONNX 转换不可行**：tf2onnx 需 TensorFlow；tflite2onnx 仅 face_detector 成功，其余 5 个子模型失败；且 detector 解码/NMS、ROI 裁切、landmark 投影、blendshape 取点、geometry_pipeline_metadata 都需自研重写。→ **决定：S2 用 MediaPipe 官方原生 runtime（sidecar 形态先跑通），不硬转 ONNX**。
3. **BiRefNet 1024 在两种运行时都太慢/不可行**：CPU 稳态中位 15.5–18.7s、峰值 RSS 7.2GB；CoreML EP 182 分区、构建 >7 分钟、临时目录 4.2GB。→ **决定：S3 前先做「降尺度推理 + guided filter 边缘细化 + 可选 lite/量化」方案验证，不允许直接把低分辨率蒙版放大用于变形**（高分辨率细化已实证有效：发丝高频 ×3.5、成本 0.18–0.31s，但收益逐图不同需调参）。
4. **Bilateral Skin Smoothing 是对商业算法的逆向复原**（源码含 “Recovered from the target algorithm”、“Assumed here (NOT modelled)” 注释），且 LICENSE 版权人占位符未填。→ **决定：只移植双边网格/多尺度/16-bit 定点等公开数学结构；不复制其参数标定与逆向推测；LUMI 侧独立实现并保留现有 texture_protect/frequency 自研能力；商用前法务评估**。

### 0.3 结论

- **技术路线可行**：4 个模型/算法均有真实可用的开源实现与本机实测数据，足以支撑 S1–S6。
- **没有任何一项需要「换掉指定技术」**：4 个问题都能在保留指定项目的前提下通过适配/替代性工程决策解决（详见 §9）。
- **S0 验收底线**：不伪造、不空壳、不静默回退；本报告与各项目 REPORT.md 中所有带数字的结论都有日志/图/脚本可复现。

---

## 1. 环境与取证方法

| 项 | 值 |
|---|---|
| 机器 | Apple M4（10 核 CPU）、16GB 统一内存、macOS 27.2.1（26B131） |
| 工具链 | Xcode Command Line Tools 26.2、clang 21.0.0、Rust 1.95.0、CMake 4.5.1、Node 22.15.0、pnpm 11.0.9 |
| Python 环境 A | `upstream/.venv`：Python 3.11.15、numpy 2.4.6、mediapipe 1.2.3、onnxruntime 1.32.0、onnx 1.23.2、opencv 5.1.0.95、cmake 4.5.1 |
| Python 环境 B | `upstream/.venv-torch`：Python 3.11.15、torch 2.15.0、torchvision 0.29.2、timm 1.0.31、kornia 0.9.2、onnx/onnxruntime、scipy、einops（仅 BiRefNet 导出/对比用） |
| 网络 | 本机代理 `http://127.0.0.1:7890`（HuggingFace / storage.googleapis.com 需要；github 直连可用）；**未上传任何照片/数据到云端** |
| 真实照片 | `test-assets/skin-v3/real/` 16 张 Wikimedia 真实人像（SOURCES.md 登记许可：CC0/PD/CC-BY/CC-BY-SA）+ `test-assets/ai-suite/` 7 张（人像/人体/街景/室内）；`beauty-validation/` 隐私照片未用于对外证据 |
| 方法 | 每个上游独立任务：拉取→记 SHA→验 LICENSE→编译/安装→跑官方示例→定位真实核心源码→下载并校验权重→写可复跑脚本→在 LUMI 真实照片上运行→量化指标→产出 REPORT.md + 日志 + 图 |

**上游 commit SHA（全部实测，克隆后 `git rev-parse HEAD`）**

| 项目 | 仓库 | commit SHA | 版本/标签 |
|---|---|---|---|
| GPUPixel | https://github.com/pixpark/gpupixel | `ef552bf8ce2d0d41fa9b979bfb5c7cf79374ca88` | VERSION 1.3.0 |
| MediaPipe | https://github.com/google-ai-edge/mediapipe | `d82af658d4f449242a74972bf8e968e8162570ba` | —（Python wheel 1.2.3） |
| BiRefNet | https://github.com/ZhengPeng7/BiRefNet | `847fd9c325820b8b1649306d9f5afe0daf937f39` | — |
| Bilateral Skin Smoothing | https://github.com/drliuhuan/bilateral-skin-smoothing | `5e113162a3abb2cee2316a13d55582f9b39886a4` | v0.1.0 |
| ONNX Runtime（Python wheel） | — | 1.32.0 | dylib SHA256 见 §3.5 |
| ort crate | crates.io `ort` | 2.0.0-rc.15 | `features = ["std","load-dynamic","coreml"]` |

---

## 2. 当前 LUMI 代码审计（摘要；全文见 `docs/AI_ENGINE_V4_S0_BASELINE_AUDIT.md`）

### 2.1 架构与调用链（已核实）

- 单一像素格式：`Image16 = ImageBuffer<Rgba<u16>, Vec<u16>>`（`src-tauri/src/image_engine/buffer.rs:10`）。
- 单一渲染主链：`render_with_report`（`image_engine/pipeline.rs:125`），预览（`commands/render.rs:186`）与导出（`commands/export.rs:332`）共用；这就是「预览/导出一致性」的护栏。
- 管线阶段与旧算法位置：人物蒙版 `pipeline.rs:182-206`、皮肤分割权重 0.24（`:305`）、补光 0.51、塑形 0.52、调色 0.60、`apply_face_retouch`（`:662`）。
- 感知抽象已存在：`FaceProvider`（`face_intelligence/provider.rs:128`）、`FaceFrame.dense/level3`（`face_intelligence/face_frame.rs:20-38`）、`DenseFace`（`face_intelligence/types.rs:180`）、`FaceMesh`（`:266`）；`ModelTask` 6 类（`model_registry/spec.rs:18`）、登记链 `builtin.rs → snapshot(mod.rs:189) → verify.rs:37 → license.rs:181 → locate.rs:21`；新增权重必须同步 `tauri.conf.json:49-56` 的 resources，否则打包后加载失败（R8）。

### 2.2 与任务书要求的差距

| 任务书要求 | 现状 | 结论 |
|---|---|---|
| 478 点人脸关键点（真模型） | 关闭状态（`face_reshape/landmarker.rs:136`、`providers/onnx.rs:347`） | S1 新增 |
| 33 点人体姿态（真模型） | 关闭状态（`body/pose.rs:27`） | S1 新增 |
| BiRefNet 人物分割 | 目录存在但禁用（`segmentation/model.rs:36-75`、`inference.rs:11-35`） | S1 新增 |
| 6 类 Selfie Multiclass | **已是真实推理**（`skin_segmentation/onnx.rs:156`） | 复用，升级为多类别蒙版融合 |
| 统一模型运行时（ORT+CoreML） | 不存在（仅 tract-onnx 0.23 CPU） | S1 新增 |
| GPU 处理 | wgpu 30 有实现但 `exposure_with_fallback`/`curve_with_fallback` 无业务调用（`gpu/mod.rs:169/:185`），GPU 从未进渲染路径 | S2/S3 接入 |
| 旧磨皮/瘦脸/瘦身 | 自研算法质量不合格（1700 行 bilateral_grid、skin_engine 等；旧审计：祛痘只修 26–30px、瘦脸 3.6–4.9% 被质量门腰斩、高频抹掉 50%） | S3–S5 替换 |

### 2.3 不可破坏能力（S1+ 必须过回归）

16-bit RGBA、ICC 色彩链（`decoder.rs:126-135`、`color_management/transform.rs:41`、`export.rs:132-160`）、EXIF/原子写导出、`render_consistency` 与 `core_preview_export_consistency` 测试、`MaskBuffer`（30+ 算子）、`Mask`/`SkinMask` 容器、`EditParams`（`params.rs:1257`）+ `PROJECT_VERSION=3`、undo/changeset、取消/进度、内存护栏、许可闸门（`tests/model_license_guard.rs`）。

---

## 3. 上游项目逐一审计

### 3.1 GPUPixel（美颜/磨皮/瘦脸）

| 项 | 结果 |
|---|---|
| 获取 | `git clone` + `git rev-parse HEAD` = `ef552bf8…74ca88`（v1.3.0） |
| 编译 | ✅ **成功**。官方 `script/build_macos.sh` 需补 `-DCMAKE_OSX_SYSROOT_INT="$(xcrun --sdk macosx --show-sdk-path)"`（CLT-only 无完整 Xcode 时 `cmake/ios.toolchain.cmake:649` 报错）；配置 4.6s / 构建 23.0s / exit 0；产物 `out/lib/gpupixel.framework`(6.0MB) + 桌面 demo(1.3MB)。原生 CMake 在 arm64 失败：`src/CMakeLists.txt` 对 `"arm"` 追加 `-mfpu=neon`，arm64 报 8 处 unsupported option '-mfpu='（未改上游） |
| 官方示例 | ✅ GUI demo 真实启动并截图（`upstream/work/gpupixel/out/demo_window_cropped.png`，1540×952） |
| 真实滤镜运行 | ✅ 自写 ObjC++ 离屏 FBO harness（`upstream/work/gpupixel/harness/`）在 4 张真实照片上跑通；pass-through vs 原图逐像素 diff = 0.0；磨皮人脸高频（hf_sigma3）：rainer **−27.1%**、african −13.2%；瘦脸 0.15 档轮廓位移可见（`out/*_compare.png`） |
| 性能（GL，M4） | 1080p：beauty 3.27ms / beauty+both 3.85ms；4K：8.23ms / 10.57ms；峰值 RSS 108MB/222MB；冷启动资源加载 640–680ms（建议启动预热） |
| 源码映射（真实行号） | 磨皮：`src/filter/bilateral_filter.cc:210/:233/:283/:293` + GLSL `:13/:34/:122`（GAUSSIAN_SAMPLES=9，texelSpacingMultiplier 默认 4.0，distanceNormalizationFactor 默认 8.0）；对外 `beauty_face_filter.cc:16/:26/:48/:52/:75/:83`；LUT 美颜 `beauty_face_unit_filter.cc:292/:302/:317`（4 张 LUT）；瘦脸 `face_reshape_filter.cc:214/:224/:247/:257/:274/:279`（9 组控制点 + 大眼 2 组，curveWarp 反采样）；彩妆 `face_makeup_filter.cc:168/:178/:207/:224/:299`；上下文 `gpupixel_context.cc:55/:78/:103-121/:164/:189/:305`；取回 `sink_raw_data.cc:134/:138/:145` |
| 许可 | 主体 Apache-2.0（LICENSE 201 行）。**第三方阻断项**：`third_party/mars-face-kit/` 无任何 LICENSE（默认保留所有权利，加密模型不可审计）；MNN 2.3.0 上游 Apache-2.0 但仓库未附 LICENSE，framework 静态链入 803 个 MNN 符号；glfw zlib、imgui MIT、libyuv BSD-3、ghc MIT、stb PD/MIT、glad 上游 MIT 但仓库无 LICENSE；GLSL 源自 GPUImage（Apache-2.0） |
| 可复用/需重写 | 可复用平台无关 C++：`include/gpupixel/**`、`src/filter/*.cc`（48 文件 6422 行）、`source/sink/utils`、资源 LUT；`face_detector.cc` 73 行需改为关键点注入；**必须重写** GL 上下文/渲染核心约 1.9K 行 + 53 处内嵌 shader（若走 Metal/wgpu） |
| 对 LUMI 的决策 | S2 先走方案 A：C++ 静态库 + macOS CGL 离屏 FBO + C ABI（约 1–2 周 PoC），并行评估方案 B（Metal/wgpu 重写 3–5 周）。**人脸检测用 MediaPipe 478 点注入替换 mars**，MNN 随之不引入 |

### 3.2 MediaPipe（Face Landmarker / Pose Landmarker / Selfie Multiclass）

| 项 | 结果 |
|---|---|
| 获取/安装 | MediaPipe 仓库 SHA `d82af658…70ba`；实际运行用官方 Python wheel `mediapipe 1.2.3`（`mediapipe.tasks.python.vision`），三模型全部跑通 |
| 权重 | `face_landmarker.task` 3,758,596B sha `64184e22…9ff`（float16/1）；`pose_landmarker_full.task` 9,398,198B sha `5134a3aa…1b1`；`pose_landmarker_lite.task` 5,777,746B sha `59929e1d…4a`；`pose_landmarker_heavy.task` 30,664,242B sha `64437af8…`（可选，不建议打包）；`selfie_multiclass_256x256.tflite` 16,371,837B sha `c6748b12…e0`。均来自官方 `https://storage.googleapis.com/mediapipe-models/...`；`.task` 是 zip（2–3 个 tflite + geometry_pipeline_metadata.binarypb），不是单模型 |
| Face 真实结果 | 24 张图：14/24 检出、14 张脸（真人像 12/16=75%）；每脸 **478 点**（含虹膜 468–477 共 10 点）+ **52 blendshape** + 4×4 变换矩阵；`num_faces=4` 生效（合成拼贴验证 4 脸/6 脸）；漏检 10 张为特写/真侧脸/无脸场景，0 脸图全分辨率+conf0.3 重试仍 0（诚实降级，不编造） |
| Pose 真实结果 | 6 张图：5/6 检出；33 点 + 33 world + mask（输入分辨率）；**full median 72.5ms**、lite 47.0ms、heavy 142.0ms；头肩特写 out-of-scope（坐标可跑出画面 y=4.26），全身照骨架正确；多人 `num_poses=4` 实测仍只 1 人；背面/远景 visibility 0.05–0.13 → 门控可跳过 |
| Selfie 多类 | 6 图：**6 张置信度图非二分类**，逐像素和=1.000000、category∈0..5；标签 `[background,hair,body-skin,face-skin,clothes,others]`；自拍分区合理，远景全身失效（人物仅 5% 像素） |
| 性能（1920 长边，CPU） | face **6.24ms**、seg **157ms**、face+pose(full)+seg 端到端 **236ms**；init 首次 face 906ms（需启动预热）；4K 直接喂 face 14.57ms（比先缩放更快） |
| GPU delegate | macOS 上 3 通道 SRGB 必失败（“Only 4-channel texture input formats”），改 4 通道 SRGBA 可用（GL 2.1/Metal）但 face/pose 更慢（5.4/31ms、20/32ms），seg 60.9 vs CPU 144.6 但波动；CPU/GPU 非逐位一致（face maxΔ 0.042，seg 一致率 0.988）→ **S2 默认 CPU** |
| 关键点映射（对 S4/S5 至关重要） | **不是 dlib 顺序**：实测 0=上唇中点、11–16=下唇/下巴上部。下颌线/脸宽须用官方 FACE_OVAL：`152 下巴 → 148,176,149,150,136,172,58,132,93,234`（右）与 `377,400,378,379,365,397,288,361,323,454`（左）；234/454 为脸宽基准；眼 33/7/163/144/145/153/154/155/133 + 虹膜 468–472（右）、263/249/390/373/374/380/381/382/362 + 473–477（左）；眉 46,52,53,55,63,65,66,70,105,107 / 276…336；唇 61,146,91,181,84,17,314,405,321,375,291,409,270,269,267,0,37,39,40,185。Pose 33 点：肩 11/12、肘 13/14、腕 15/16、髋 23/24、膝 25/26、踝 27/28；区域映射与 visibility 门控（≥0.7 全效、0.5–0.7 减半、<0.5 跳过）见 task-2 报告 §9 |
| ONNX 转换 | ❌ **实测不可行**：tf2onnx 需 TensorFlow；tflite2onnx 仅 face_detector 成功（425,659B，但输出 NCHW 需手工转置），其余 5 个子模型失败（DENSIFY/SUM 不支持、IndexError）。且 .task 内含的 detector 解码/NMS/ROI 裁切/landmark 投影/blendshape 取点/geometry_pipeline_metadata 都必须重写，精度无保证 |
| 许可 | 仓库/模型/pip wheel 均 Apache-2.0；文档 CC-BY-4.0；训练数据披露厚薄不一（BlazeFace/Pose 充分并已记录 out-of-scope 条件；Blendshape/Selfie-Seg 较薄 → 商用前核实）。注意 MediaPipe Tasks 会上报性能 metrics（官方 README），合规需处理 |
| 对 LUMI 的决策 | S2 采用 **MediaPipe 官方原生 runtime（先 Python sidecar 打通：Tauri ↔ 本地 IPC ↔ sidecar，返回归一化点+置信度+mask RLE/PNG）**；打包 face+pose full+seg 约 29.4MB；sidecar 生产形态（pyinstaller/嵌入式 Python/C++ Bazel）在 S2 评估，ONNX 仅长期备选 |

### 3.3 BiRefNet（高质量人物分割）

| 项 | 结果 |
|---|---|
| 获取 | 仓库 SHA `847fd9c3…7f39`，MIT（LICENSE 21 行，Copyright (c) 2024 ZhengPeng） |
| 权重（HF 官方，MIT） | general `BiRefNet-general-model.safetensors` 444,473,596B sha `9ab37426…6154`（fp16 存储，Swin-L ~220.7M 参数）；portrait 884,878,856B sha `4a4eb3a5…7182`（fp32）；lite 177,634,392B sha `4417d897…0815`。三者 sha256 均与 HF LFS oid 逐一比对通过，general/portrait 可 0 missing/0 unexpected 载入上游结构 |
| ONNX 导出 | ✅ 官方 notebook 流程复刻：opset 17、**legacy exporter（dynamo=False）**、固定 `[1,3,1024,1024]`、输出 raw logits `[1,1,1024,1024]`、关闭 constant folding、`torch.set_num_threads(4)`、62.7s；deform conv 展开为 GatherND 等原生算子；`onnx.checker` 通过。产物 **`BiRefNet-general-1024.onnx` 927,880,460B sha `39d207ac…0187`** |
| PyTorch↔ONNX | max\|Δsigmoid\| = **9.4e-05**，mean = 3.3e-08（远小于 1/255，数值等价） |
| 真实推理 | general：6 张真实人像 + 2 张负样本（body_standing 仅 parity、tattoo_back 未单独推理，如实记录）（无人物）全部输出合理 alpha（负样本前景占比 0.019/0.068，远低于人像 0.51–0.83）；100% 发丝局部图与绿幕/白底叠加已保存 |
| 性能 | ORT CPU（1024 固定输入，4 线程）：会话加载 3.72s；首帧 15.78–27.04s；**稳态中位 15.46–18.67s**（6 张真实人像；beer 76.96s 为同期内存挤压离群，已标注）；峰值 RSS **7.20GB**；节点 100% CPU（82,920）。CoreML EP（由 task-6 runtime 实测）：**不可行**（GetCapability 仅认领 1989/3872 节点 → 182 分区；构建 >7 分钟只生成 145/182 个模型；临时目录 4.2GB，按磁盘告警中止，已清理） |
| 高分辨率策略（关键交付） | 三种：A=1024 mask 双线性直接放大（**禁止用于最终变形**）；B=以原图为引导 guided filter 边缘细化（radius=max(6,min(32,round(2.5×放大倍数)))、eps=1e-4，工作分辨率上限 4096）；伪参考=原图原生 1024 裁切推理。**真实量化（beer 3000²、lowlight 1920×2889）**：全图 IoU A vs B 0.998/0.9994；发丝带 Laplacian std A 0.00418→B 0.01473、0.00299→0.01242（A 抹平高频）；A 的 0.1→0.9 过渡带宽中位 7–9px、p95 43–77px（放大 2.8–2.9×）；B 成本仅 0.18–0.31s/图。对 native 裁切伪参考边界距离 beer 1.22→0.75px，但 lowlight 上 B 略差 → **收益逐图不同，S1 需调参**。**S1 强约束：蒙版必须经 B 或原生裁切细化后才能进变形** |
| 许可风险 | 代码+权重 MIT，可商用/再分发（保留 MIT 声明与来源）。**训练数据**：general 用 DIS5K（官方条款仅限非商业研究/教育，禁止商用与再分发——是上游权利链风险）；portrait 用 P3M-10k（MIT）+ TR-humans（Apache-2.0）。建议商用发行前法务确认「模型权重是否构成数据集衍生品」并在随包文档如实披露 |
| 体积/随包 | general ONNX + 校验清单约 0.95–0.99GB；HTTP 首装成本高。建议**首次使用时下载 + SHA256 校验**（不默认随包），用户可在设置中预下载 |
| 对 LUMI 的决策 | S1 用 general-1024 ONNX 打通；S3 前完成「512–768 推理 + guided refine」性能验证或 lite 变体导出，达标后才进交互链路；**绝不用低分辨率蒙版直接放大变形** |

### 3.4 Bilateral Skin Smoothing（专业磨皮算法）

| 项 | 结果 |
|---|---|
| 获取/安装 | 仓库 SHA `5e113162…86a4`（v0.1.0，Alpha 成熟度），Apache-2.0（LICENSE 202 行标准全文，**版权人占位符 `[yyyy] [name of copyright owner]` 未填**，无 NOTICE）；`pip install -e .` 成功，上游单测 27/27 通过 |
| 真实运行 | 5 张真实人像 × 自然30/标准55/强效80（masked）+ 无蒙版对照 + 16-bit 路径，全部真实输出；U2Netp 权重下载并 SHA256 校验 `309c8469…ddd8`（Apache-2.0，4,574,861B） |
| 算法真相（逐项对照，行号已核） | Multi-scale Bilateral Grid ✅ `bilateral_grid_pyramid` `skin_smoothing.py:1372-1447`；Splat ✅ `_grid_splat` `:1221-1263`；Separable Blur ✅ `blur121` `:1182-1198`；Normalize ✅ `_grid_blur_normalise` `:1265-1275`；Slice ✅ `_grid_slice` `:1277-1323`；Fine/Medium/Large Detail Layer ✅ `detail_decompose` `:704-725`（**默认 grid 路径仅计算不参与合成**）；Soft Threshold ✅ `threshold_gain` `:774-803`（**默认 grid 路径不调用**）；Sharpen/Soften ✅ `:1450-1520`；**Texture Recovery ❌ 无同名函数/独立阶段**；**Edge-aware Detail Protection ❌ 无独立实现** |
| 16-bit 精度 | 内部 packed 16-bit YCC + 12-bit 定点（`ycc_pack/unpack` `:1132-1179`、`lerp12` `:1201-1212`）；YCC 往返最大误差 **4/65535**（p99.9=3）；16-bit PNG 往返 ≤0.5/65535；确为真 16-bit 中间精度（像素域 16-bit + 几何/滤波权重 float） |
| 效果（真实指标） | 侧脸痘印强效：瑕疵频段 −51.6%、暗斑深度 −45.4%，但 0.8–2px 细纹理 −67.3%、拉普拉斯 −91.0%；正常皮肤皱纹强效：lap_var −96.6%、细纹理 −70.9%；深肤色 blemish 仅 −18.4%；**retention_index 0.40–0.98（多数 <1）→ 细纹理比瑕疵先被抹掉，有塑料感风险** |
| 蒙版问题（移植必须修） | U2Net×肤色蒙版在 7 张中 2 张接近失效（逆光近景 mean 0.077、极近景 0.041）；痘印高光处蒙版有孔洞（额头 crop 仅 9.1% 面积 >0.6，导致「最需要磨的地方磨得最少」）；**唇/舌被当皮肤全额平滑**（唇部 mask 1.00、高频 −76%）；眼周/睫毛被平滑（eye mask 0.83–0.92，高频 −71~−77%）；蒙版路径比无蒙版弱（最终 `blend_masked` 又乘一次 mask，等效强度=slider×mask） |
| 性能（NumPy 参考） | 1600×1200（4 层 masked）端到端 **7.27s**（mask 1.19s + smooth 6.08s），峰值 RSS 1.33GB；4000×3000（12MP）**55.2s**（冷态约 31s），峰值 RSS 3.86GB（已进入 16GB 机器换页区）；瓶颈：slice 三线性 gather（8 次 2.70s）、每层全分辨率 upsample/lerp/clip/blend |
| Rust 移植路线 | A 在现有 `retouch/bilateral_grid.rs`（已有 1674 行 f32 实现）扩展 16-bit 定点链路 + 两 pass 驱动，rayon：1600px 预期 0.5–1.0s，3–5 人日；B 加 SIMD：0.2–0.4s，+5–8 人日；C wgpu compute：40–100ms，+10–15 人日。定点舍入（lerp12/>>12/向零截断）建议 CPU 或 u32 shader 保精度 |
| 许可/法务 | Apache-2.0 可闭源商用（保留 LICENSE、标注修改）；但源码含 “Recovered from the target algorithm” / “Assumed here (NOT modelled)” → 对某商业算法的逆向复原，独立实现声明不解除算法层面风险。**只移植公开数学结构（Paris & Durand 2009 bilateral grid 等），不复制参数标定/逆向推测**；商用前法务评估 |
| 对 LUMI 的决策 | S3 在 `retouch/bilateral_grid.rs` 基础上移植核心（不新建 `beauty/` 目录，见 §6）；蒙版替换为 MediaPipe 皮肤分割 + 眼/唇/舌排除 + 痘印孔洞填补；mask 只乘一次；保留 LUMI 现有 texture_protect/frequency 自研能力 |

### 3.5 ONNX Runtime + CoreML Execution Provider

| 项 | 结果 |
|---|---|
| 环境 | `onnxruntime 1.32.0`（Python，MIT）；EP 列表 `['CoreMLExecutionProvider','AzureExecutionProvider','CPUExecutionProvider']`；dylib `libonnxruntime.1.32.0.dylib` 35,272,344B sha `fa585fab…aae7`，otool 链 CoreML.framework |
| CoreML 真实执行证据（L1–L3） | verbose 日志 `GetCapability 1/106/106` → `placement CoreML 1` → profile JSON Node `args.provider=CoreMLExecutionProvider`、kernel 11.5ms；Selfie 出现 **9 个 CoreML 分区 + 10 节点回退 CPU**，日志原文 “Some nodes were not assigned to the preferred execution providers…”；MLComputeUnits=CPUOnly 与 CPU EP 输出 max_abs_diff≈4.8e-6；ALL/CPUAndGPU 与 CPU 差异 max_abs_diff≈3.79（证明非纯 CPU 计算） |
| **不能宣称的** | **无法证明使用了 Neural Engine**。官方原文：enabling the ANE option does not guarantee the entire model to be executed using ANE only；MLComputeUnits 只是 hint，分区落点不可观测。报告已按事实写明 |
| 性能（同进程交替，中位数；测量时机器 loadavg 12–170，已记录） | YuNet：CPU 6.58ms → CoreML NeuralNetwork **2.58ms（2.52×）**；Selfie：44.7 → **24.6ms（1.82×）**；FaceParser：MLProgram **5.84×**；YuNet 用 MLProgram 0.93×（无收益）；CoreML 加载时间普遍更高（0.5–1.5s+，首帧编译数秒） |
| 风险/禁用项 | **MLProgram**：Selfie 编译失败（`Required param 'pad' is missing`）；YuNet 数值 max\|Δ\|=0.227、真实图 passerby 丢 5/16 张脸 → **禁用**；**动态形状**：跨进程不稳定（error -1）→ 固定输入形状；生产建议 NeuralNetwork + 固定 shape |
| BiRefNet 在 CoreML | 不可行：182 分区、>7 分钟、临时 4.2GB（见 §3.3） |
| Rust 侧 | `ort 2.0.0-rc.15`（`features=["std","load-dynamic","coreml"]`）编译通过并真实推理：`ORT_DYLIB_PATH` 指向 venv dylib；yunet 在 probe 条件下 CPU median 34.22ms / CoreML NN 5.36ms；二进制仅链 libSystem、ad-hoc 签名 → 分发需 vendored dylib + 签名/公证 |
| 许可 | Python 包/ORT 本体 MIT；ort crate MIT OR Apache-2.0；YuNet MIT；Selfie Apache-2.0；BiRefNet MIT；FaceParser 许可未清（仅本地探针，不入分发） |
| 对 LUMI 的决策 | S1 新建统一 `runtime/` 模块：ModelManager（只加载一次/版本+SHA256/许可闸门/推理缓存/明确错误）、CoreML EP 策略（NeuralNetwork+固定 shape，CPU 回退）、MediaPipe 保留原生 runtime；实际后端与耗时写入 trace，禁止「设置成功即宣称 NPU」 |

---

## 4. 模型真实推理与性能汇总（本机 Apple M4 / 16GB）

| 能力 | 模型/实现 | 输入 | 真实输出 | 本机耗时（中位） |
|---|---|---|---|---|
| 478 人脸关键点 | MediaPipe Face Landmarker（官方 task） | 1920 长边 RGB | 14/24 图检出；478 点+52 blendshape+4×4；max 4 脸 | **6.24ms**（4K 直喂 14.57ms） |
| 33 点人体姿态 | MediaPipe Pose Landmarker full | 1920 | 5/6 检出；33+33world+mask | **72.5ms**（lite 47.0 / heavy 142.0） |
| 6 类人物分割 | MediaPipe Selfie Multiclass 256 | 全分辨率回填 | 6 类概率图，和=1.000000 | **157ms** |
| 人物 Alpha | BiRefNet general 1024 ONNX（ORT CPU） | 1024×1024 | 真实 alpha（发丝/边缘已验证） | 首帧 15.8–27s；稳态中位 **15.5–18.7s**、RSS 7.2GB ❌ 不可交互 |
| 磨皮（参考算法） | Bilateral Skin Smoothing NumPy | 1600×1200（4 层，masked） | 真实磨皮输出 + 指标 | **7.27s**；12MP 55.2s ❌ 需 Rust 重写（预期 0.5–1s） |
| GPU 滤镜 | GPUPixel OpenGL（真实渲染） | 1080p / 4K 真实照片 | 磨皮/瘦脸真实输出 | 1080p 3.85ms / 4K 10.57ms ✅ |
| 人脸检测（旧引擎基线） | YuNet 随包（对照） | 1600 | 真实 5 点 | 62ms（旧审计数据）；ORT CoreML NN 2.58ms |
| 统一运行时加速 | ORT CoreML EP | yunet/selfie | 真实 EP 分配+profile | **2.52× / 1.82×**（不是 NPU 证明） |

> 说明：MediaPipe/自研脚本耗时在共享高负载机器上测得（load 8–170），S2 需在干净环境复测；以上只作为「真实运行过」与量级参考，不作为最终性能承诺。

---

## 5. 许可证审查结论（逐项；完整台账见 `docs/OPEN_SOURCE_COMPONENTS.md`）

| 对象 | 许可 | 商用 | 再分发 | 关键义务/风险 |
|---|---|---|---|---|
| GPUPixel 本体 | Apache-2.0 | ✅ | ✅ | 保留 LICENSE、标注修改、保留 NOTICE（无） |
| GPUPixel 内嵌 GLSL | Apache-2.0（GPUImage 派生） | ✅ | ✅ | 保留出处声明 |
| mars-face-kit | **无 LICENSE（阻断）** | ❌ 需授权 | ❌ | **不引入**，改用 MediaPipe 关键点 |
| MNN 2.3.0 | Apache-2.0（上游）但仓库无 LICENSE | ⚠️ 需补 | ⚠️ | 当前路线不引入 |
| MediaPipe（代码/模型/wheel） | Apache-2.0 | ✅ | ✅ | 附 LICENSE/NOTICE；训练数据条款需 S2 前核实；Tasks 上报 metrics 需处理 |
| BiRefNet 代码+权重 | MIT | ✅ | ✅ | 保留 MIT 声明与来源；**DIS5K 训练数据非商业条款 → 商用前法务确认并披露** |
| Bilateral Skin Smoothing | Apache-2.0 | ✅ | ✅ | LICENSE 版权人占位未填（法务确认权利人 `drliuhuan`）；Alpha 成熟度；逆向复原风险 → 只移植公开数学 |
| U2Netp 权重 | Apache-2.0 | ✅ | ✅ | 建议不随包，改用 MediaPipe 蒙版 |
| ONNX Runtime / ort | MIT / MIT OR Apache-2.0 | ✅ | ✅ | 随包 dylib 需签名/公证 |
| 现有随包 YuNet | MIT（训练数据 Unverified） | ⚠️ | ✅ | 保持现状 |
| 现有随包 Selfie ONNX | Apache-2.0（训练数据 Unverified） | ⚠️ | ✅ | 保持现状 |
| 可选 BiSeNet | **不可商用/不可随包** | ❌ | ❌ | 保持「用户自备」现状，不得转随包 |
| RapidRetouch | AGPL-3.0 | ❌ 闭源场景 | ❌ | **不复制任何代码**，只研究流程思路 |

---

## 6. 移植文件清单（计划；S0 未合入任何上游代码）

> 任务书的目标目录结构（`ai_engine/beauty/`、`pipeline/` 等）在当前仓库不存在；按任务书「允许根据项目当前结构调整目录」原则，映射到以下真实路径。

| 阶段 | 上游来源（文件/算法） | LUMI 目标文件（新建/修改） | 说明 |
|---|---|---|---|
| S1 | ONNX Runtime + CoreML EP | **新增** `src-tauri/src/ai_engine/runtime/{mod,model_manager,onnx_runtime,coreml_runtime,device_manager,model_integrity}.rs`；**修改** `ai_engine/inference/backend.rs`（实现 InferenceBackend）、`ai_engine/model_registry/builtin.rs`（登记新模型+许可+SHA）、`src-tauri/tauri.conf.json`（resources） | 模型只加载一次、缓存、SHA256/许可闸门、明确错误、CPU 回退；实际后端写入 trace |
| S1 | MediaPipe Face Landmarker | **新增** `ai_engine/perception/face_landmarker.rs`（MediaPipe sidecar 客户端 + FaceProvider 实现 → `FaceFrame.dense`）、`src-tauri/python/mediapipe_sidecar/`（协议+脚本） | 478 点/52 blendshape/coeffs；质量门控（置信度、侧脸、遮挡）；多脸 |
| S1 | MediaPipe Selfie Multiclass | **新增** `ai_engine/perception/selfie_multiclass.rs`；**修改** `ai_engine/skin_segmentation/`（复用现有多类融合） | 6 类概率图 → SkinMask/衣物/头发/背景保护 mask；不把二分类当多类 |
| S1 | BiRefNet general | **新增** `ai_engine/perception/person_segmentation.rs`（ORT session 管理 + 1024 契约 + guided 细化）；**修改** `ai_engine/segmentation/`（启用 MaskProvider） | 降尺度 + guided filter 细化；低置信度/失败明确报错，不静默回退 |
| S1 | MediaPipe Pose Landmarker | **新增** `ai_engine/perception/pose_landmarker.rs`（PoseFrame + PoseProvider trait） | 33 点+world+visibility+可选 mask；visibility 门控 |
| S2 | GPUPixel（滤镜/GLSL/上下文） | **新增** `src-tauri/src/gpupixel_bridge/`（`ffi.rs`、`build.rs`、`vendor/` 过滤后的 C++）；**修改** `image_engine/pipeline.rs` 接入阶段 | C ABI；离屏 FBO；磨皮/美白/LUT/瘦脸；参数映射表；MAC 平台 /10 补偿；预览/导出分辨率适配 |
| S3 | Bilateral Skin Smoothing（公开数学结构） | **新增** `ai_engine/retouch/ycc16.rs`、`ai_engine/retouch/skin_mask_refine.rs`；**修改** `ai_engine/retouch/bilateral_grid.rs`（扩展 16-bit 定点/两 pass/多尺度）、`skin_engine.rs`、`mod.rs` | 16-bit YCC+12-bit 定点；眼/唇/舌排除；痘印孔洞填补；mask 只乘一次；rayon→SIMD→wgpu 三档 |
| S4 | MediaPipe 478 点 + GPUPixel 瘦脸算法 | **新增** `ai_engine/face/{face_geometry,face_slimming,face_protection}.rs`；**修改** `ai_engine/face_reshape/` | 用 FACE_OVAL/脸宽基准；五官保护；侧脸降级；背景不弯；平滑衰减 |
| S5 | BiRefNet + Pose + Selfie Multiclass | **新增** `ai_engine/body/{body_geometry,body_slimming,body_protection,deformation}.rs`；**修改** `ai_engine/body/` | 人物蒙版+姿态+衣物/背景保护；受约束局部形变；边缘连续性检查；低置信度不处理 |
| S6 | 以上全部 | **新增/修改** `ai_engine/pipeline/{retouch_pipeline,preview_pipeline,export_pipeline}.rs`（映射到现有 `image_engine/pipeline.rs` + `ai_engine/retouch/` 编排）、`params.rs`、前端 `params.ts/paramGroups.ts` | 一键精修、自动分析、参数、开关、实时预览、高分辨率导出 |
| S7 | — | 清理旧模块/测试基线/盲测记录 | 旧代码不保留合格性不达标且被替代的算法 |

### 6.1 强制补充：旧技术淘汰与直接替换（2026-12-04 项目方要求）

项目方追加「旧技术直接淘汰、新引擎直接接管正式入口、禁止双引擎共存」的强制要求，本文件此前「保留 fallback / feature flag 一个版本」的建议作废。完整台账见 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md`，滚动记录见 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md`。要点：

| 阶段 | 新引擎接管（正式入口） | 同批删除的旧实现 |
|---|---|---|
| S1 | `commands::faces` / `face_intelligence` provider / `reshape_capability` / 分析阶段 | 伪 provider（`providers/onnx.rs`、`DisabledDenseProvider`、`DisabledPoseProvider`）、旧 tract 加载器（`inference/cpu_tract.rs`、`tensor.rs`、`ai/model.rs` 加载逻辑）、BiRefNet Disabled 占位与旧模型注册（约 1,500 行） |
| S2 | `apply_face_retouch` 美颜段 / `relight` / 预览 | 旧 CPU 美颜（`tone.rs`、`neutral_gray.rs`、`fusion.rs`、`relight.rs`）、未接管线的 `gpu/` 曝光曲线与 `gpu_stub.rs`（约 2,300 行） |
| S3 | `run_skin_retouch` 同入口换内核 | `skin_engine.rs`、`bilateral_grid.rs`、`blemish.rs` 旧实现、`frequency.rs`/`filter.rs` 失效部分（约 3,900 行） |
| S4 | `apply_face_reshape` | 5 点 provider/模板网格/三角 warp（`face_reshape/` 主体）、旧 `eyes.rs`/`teeth.rs` 几何带（约 4,400 行） |
| S5 | `apply_body` | 旧 `body/` 轮廓分析/一键/网格（约 2,700 行） |
| S6 | `analyze_retouch` / preset / 前端参数 | 旧三档配方/质量门/建议、旧前端入口与失效参数（约 1,800 行） |
| S7 | 全链路终验 | 残项清零，出具 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md` 最终版 |

规则：**同一阶段内接管与删除同批完成**；推理失败返回明确错误，禁止回退旧算法；旧 `EditParams` 字段复用并重新解释，不新增并行双字段；git tag 作为唯一回滚依据，产品代码不保留旧实现。S0 已先删除无调用的旧引导磨皮死代码（`retouch/smoothing.rs`：−158 行，`cargo check --lib` EXIT=0）。

---

## 7. 下一阶段（S1）具体修改方案

**目标**：完成「AI 感知层 + 统一模型运行时」，产出真实模型推理结果、可视化、推理耗时，为 S2–S5 提供接口与数据；不破坏现有能力。

### 7.1 运行时（`ai_engine/runtime/`）

1. `model_manager.rs`：`ModelManager` 单例；按 `ModelSpec` 懒加载 + 全局缓存（同一路径只加载一次）；加载前走既有许可闸门（`license.rs:181`）与 SHA256（`verify.rs:37`）；记录 `ModelHandle { spec, session, backend, load_ms, sha256 }`；失败返回带原因的 `AppError`，**禁止静默回退**。
2. `onnx_runtime.rs`：封装 `ort 2.0.0-rc.15`（`load-dynamic` 找 vendored dylib / 系统路径；`coreml` feature 可选 EP）。`SessionOptions`：固定 shape、`intra_op_num_threads=4`、CoreML `ModelFormat=NeuralNetwork`、`MLComputeUnits` 按配置（默认 CPUAndGPU）、`RequireStaticInputShapes`；加载失败或 EP 初始化失败 → 明确降级到 CPU 并返回 `backend_used`（不是静默）。
3. `coreml_runtime.rs`：EP 注册/选项/缓存目录（`ModelCacheDirectory` 默认禁用，只读缓存策略）；记录实际 provider 分配（verbose profile），trace 中写入 `backend` 与 `provider_fallback_nodes`。
4. `device_manager.rs`：设备/内存/磁盘最低要求检查（BiRefNet 928MB、4.2GB 峰值风险）；冷却与并发限制（同一模型串行推理）。
5. `model_integrity.rs`：SHA256 + 尺寸 + 版本登记；下载/校验/解压（.task zip 与 ONNX）；本地文件损坏时明确报错并给出修复命令。

### 7.2 感知层（`ai_engine/perception/`）

1. `face_landmarker.rs`：MediaPipe sidecar 客户端（JSON over stdio/local socket）。请求含图片路径/尺寸/`num_faces`/`min_confidence`；返回 `{faces:[{landmarks:[[x,y,z]…478], blendshapes:52, matrix4x4, score}], model, ms, backend}`。转换为 `DenseFace` 并注入 `FaceFrame.dense`；`FaceMesh` 由 `face_mesh_from_dense` 生成；质量门控：脸数/score/侧脸（矩阵 yaw）/遮挡（blendshape 或关键点方差）→ 低质量 face 只允许低强度（传给后续阶段）。
2. `selfie_multiclass.rs`：6 类概率图 → `SkinMask`（face-skin+body-skin 加权/融合）、hair/clothes/background mask；提供 `MaskBuffer` 富化（抗锯齿/羽化）；远景失效检测（前景像素 <5% 时返回 `LowCoverage`，不冒充有效蒙版）。
3. `person_segmentation.rs`：BiRefNet ORT session；输入 1024 固定；输出 logits→sigmoid→1024 mask；**加 guided filter 细化到原分辨率**（参数 radius=clamp(6..32, 2.5×scale)、eps=1e-4）；支持原生裁切（tile）作为可选高质量模式；失败/低置信度返回明确状态（前景占比异常/全 0/全 1）。
4. `pose_landmarker.rs`：新增 `PoseFrame { landmarks:[NormPoint;33], visibility:[f32;33], world_landmarks:Option<[[f32;3];33]>, segmentation:Option<Mask>, fingerprint:[u8;32] }` 与 `trait PoseProvider`；实现 MediaPipe sidecar 客户端；区域可见度门控（≥0.7/0.5–0.7/<0.5）。

### 7.3 工程与测试

- `Cargo.toml`：新增 `ort = { version = "2.0.0-rc.15", features = ["std","load-dynamic","coreml"] }`；release 仍保持 lto/strip；universal2 与 vendored dylib 的签名脚本。
- `tauri.conf.json` resources：`resources/models/mediapipe/*.task`（如随包，仅 29.4MB）+ 可选 `birefnet` 首用下载清单；`model_registry/builtin.rs` 新增 SHA/许可/版本；`tests/model_license_guard.rs` 覆盖新模型。
- MediaPipe sidecar：`src-tauri/python/mediapipe_sidecar/main.py`（依赖 mediapipe==1.2.3，输出 stable JSON；关闭/隐藏 metrics 上报；启动预热 face landmarker 906ms）；开发期用绝对路径，打包用 resource 相对路径 + 可配置解释器。
- 测试：契约 golden 测试（同一图片输出哈希/关键点容差）、模型缺失去向（必须 Err 且文案明确）、许可证闸门测试、CPU/CoreML 双后端结果对比（容差）、性能基准脚本（`scripts/bench_perception.rs` 或 integration bench）。
- 管线接入：只在 `render_with_report` 的「分析阶段」增加感知结果收集（不改变渲染逻辑），确保现有 86 个集成测试中不引用旧 API 的用例全绿；S1 不接 UI 参数（S6 再做）。

### 7.4 S1 验收（真实照片）

| 项 | 验收 |
|---|---|
| Face Landmarker | 正脸/侧脸/戴眼镜/低光真实照片输出 478 点可视化（overlay PNG）；置信度/质量标记；失败明确返回 |
| Selfie Multiclass | 皮肤/头发/衣服/背景 6 类可视化；蒙版覆盖率与失败检测 |
| BiRefNet | 真实人像 alpha + 发丝 100% 局部图；高分辨率细化前后对比；耗时记录 |
| Pose | 全身照 33 点骨架 overlay；区域 visibility 表；多人照片行为 |
| 运行时 | 加载一次/缓存命中、SHA256 校验、缺失/损坏/许可缺失的错误文案；CPU 回退与 backend 字段 |
| 性能 | 记录 1920/4K 的加载、首帧、稳态；MediaPipe 与 ONNX 两条路径 |

### 7.5 S1 旧代码删除（与接管同批，强制）

S1 不只是「新增感知层」，还必须完成以下删除（调用取证 → 接管验收 → 同批删除，见 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md` §3 S1）：

1. **删除伪实现/占位**：`face_intelligence/providers/onnx.rs`（禁用 provider）、`face_reshape/landmarker.rs:136` `DisabledDenseProvider`、`body/pose.rs:27` `DisabledPoseProvider`、`segmentation/inference.rs:11-35` 与 `segmentation/model.rs:36-75` 的 BiRefNet Disabled 占位；删除对应的「Disabled」测试断言。
2. **删除旧模型加载器与旧后端**：`inference/cpu_tract.rs`（559 行）、`inference/tensor.rs`、`ai/model.rs` 的旧加载逻辑、`Cargo.toml` 的 `tract-onnx` 依赖——前置条件是 ORT 接管 YuNet/Selfie/BiRefNet 后，同图输出 A/B 在容差内（关键点/概率图），一次性对比通过即删，不留 feature flag。
3. **删除旧注册**：`model_registry` 中 BiRefNet Disabled CATALOG、旧 provider 注册、过时模型条目；保留并扩展 `license/verify/snapshot` 基础设施。
4. **不删除（S1 保留）**：`FaceProvider`/`FaceFrame`/`DenseFace` 数据契约、`SkinMask` 契约、手绘蒙版入口（按产品口径，见 §9 决策）、`gpu_stub.rs`（等 S2 GPU 架构定稿）。
5. **失败语义**：sidecar 未启动/模型缺失/校验失败 → `AppError` 明确文案 + 安全停止；不得回退旧 tract/YuNet 路径。

> S1 结束的标志：478/33/6 类/BiRefNet 全部从**正式命令入口**可验证运行，且上列旧文件已从仓库删除、`cargo test` 全绿、`docs/LEGACY_ENGINE_REMOVAL_REPORT.md` 已更新 S1 节。
| 兼容 | `cargo check`/`cargo test`（现有测试全绿）；预览/导出一致性测试通过 |

---

## 8. S0 验收证据索引（可复跑）

| 证据 | 位置 | 说明 |
|---|---|---|
| LUMI 现状审计 | `upstream/work/lumi-audit/REPORT.md`（573 行，事实带 file:line） | 架构/模型/旧算法/缝位/风险 |
| LUMI 基线摘要 | `docs/AI_ENGINE_V4_S0_BASELINE_AUDIT.md` | 人可读摘要 + S1–S7 路线 |
| GPUPixel 编译/运行 | `upstream/work/gpupixel/REPORT.md`（583 行）+ `logs/` + `out/`（demo 截图、4 组对比图、metrics.json） | 编译日志、demo GUI、离屏滤镜真实输出、源码行号映射、许可逐项表 |
| MediaPipe 三模型 | `upstream/work/mediapipe/REPORT.md`（368 行）+ `scripts/` + `out/`（9 张关键缩略图、汇总 JSON）+ `logs/` | 真实推理、关键点/姿态/分割可视化、耗时、GPU delegate、关键点映射表 |
| BiRefNet | `upstream/work/birefnet/REPORT.md` + `logs/` + `out/`（mask/发丝/高分辨率对比）+ `models/birefnet/BiRefNet-general-1024.onnx` | 权重 SHA、ONNX 导出、一致性、CPU/CoreML 实测、高分辨率策略 |
| Bilateral | `upstream/work/bilateral/REPORT.md`（548 行）+ `logs/`（指标/基准/profile/pytest）+ `out/key/` 12 张关键对比 | 逐项术语→源码行号、16-bit 精度、指标、蒙版问题、移植清单 |
| ORT/CoreML | `upstream/work/runtime/REPORT.md`（909 行）+ `results/` + `logs/` + `rust-probe/` | 真实 EP 证据链、性能表、Rust 实测、运行时设计草案 |
| 环境 | `upstream/logs/env-manifest.txt` | 机器/工具链/Python 包版本 |
| 模型校验记录 | 各 REPORT 内 SHA 表 + `upstream/models/*` | 下载 URL、大小、SHA256 |
| 源码 | `upstream/src/{gpupixel,mediapipe,BiRefNet,bilateral-skin-smoothing}` | 本地克隆（gitignore） |
| 复跑命令 | 各 REPORT §复跑命令；例如 `cd upstream/work/bilateral && ../../.venv/bin/python scripts/run_compare.py` | 全部可复跑 |

---

## 9. 风险、阻塞项与待决策（需项目方确认）

1. **【需确认】MediaPipe 随包/运行形态**：S1 用 Python sidecar 打通最稳（与官方 wheel 一致，S0 已实测）。生产分发有三条路线：① pyinstaller onedir（约 60–120MB，签名简单）；② 内嵌精简 Python（体积/维护成本中）；③ MediaPipe C++ Tasks 源码构建（Bazel 依赖大，但无 Python）。建议 S1 先 sidecar，S2 做打包 PoC 后由项目方拍板；ONNX 化在 S0 已证不可行（不推翻指定技术，只是运行时形态选择）。
2. **【需确认】BiRefNet 性能策略**：降尺度（512–768）+ guided 细化 vs lite 变体导出 vs fp16 量化 vs 首次下载后异步预处理。S3 前用真实指标决策；**不会**把 1024 mask 直接放大变形。
3. **【需法务】Bilateral 逆向复原与 DIS5K 训练数据**：均属权利链风险，S3 前给出「公开数学结构移植 + 独立实现」边界清单；商用发行前法务确认。
4. **【需确认】mars-face-kit 替换**：GPUPixel 检测环节改用 MediaPipe 478 点后，磨皮/瘦脸效果需在 S2/S4 用真实照片对照上游 demo 验证（预期更稳，因上游自身 16 张只检出 10 张）。
5. **【工程】16GB 内存/磁盘**：BiRefNet 4.2GB 峰值 + 12MP 磨皮 3.9GB 会触顶；需串行调度、内存护栏（现有 `memory.rs`）、放大前预检、失败明确提示。存储按用户要求「做完一项就清」。
6. **【工程】既有测试**：约 40 个集成测试引用将被替换的旧 API（one_click_regression/skin_v3_*/teeth_* 等），S3–S5 需同步改测试基线，属预期成本。
7. **【工程】MediaPipe Tasks 性能 metrics 上报**：需在 sidecar 中确认关闭或文档披露。
8. **【未验证，如实记录】**：真实近距离多人合影素材缺失（多脸仅用合成拼贴验证）；BiRefNet lite/portrait ONNX 未导出、fp16/量化未测；GPUPixel Metal/wgpu 未实现（仅 OpenGL 验证）；MediaPipe C++ 原生未编译；40MP 新管线未测；Rust 运行时仅 probe 级（yunet）未接 LUMI。

---

## 10. 存储策略与清理记录（用户要求：做完一项就清）

| 时间 | 动作 | 释放 |
|---|---|---|
| 2026-12-04 | 删除 `src-tauri/target/debug`（旧构建缓存） | 34 GB |
| 2026-12-04 | 删除 `docs/assets/`（gitignore 的历史截图） | 564 MB |
| 2026-12-04 | 删除 `upstream/work/gpupixel/out/raw`（40 张 PPM 中间证据，指标/日志已保留） | 308 MB |
| 收尾 | 各 agent 清理中间产物：mediapipe 157MB→3.7MB、bilateral→1.3MB、birefnet→45MB、gpupixel 仅保留关键图（out 154MB，含 4 张对比与 demo 截图）；删除已校验的 portrait/lite/general safetensors | ≈1.51 GB（BiRefNet 权重）+ ~250 MB（其他） |
| 保留 | `upstream/models/birefnet/BiRefNet-general-1024.onnx`（927.9MB，S1 直接使用）+ licenses/；`upstream/src/` 上游克隆（229MB，S2 源码移植用） | — |
| 待清理 | `upstream/.venv-torch`（1.2GB，torch 环境；如 S1 不做 fp16/量化导出可删）、不再需要的上游克隆（SHA 与许可已登记后可删） | 预计 ~1.4 GB |

原则：仓库只保留源码/文档/测试/必要资源；`upstream/` 为本地取证目录（已 gitignore）；报告与 SHA/许可信息是长期交付物，中间大文件按阶段清理。

---

## 附录 A：与任务书验收标准的对照（S0 能证明什么 / 不能证明什么）

| 任务书验收项 | S0 状态 | 说明 |
|---|---|---|
| AI 感知=真实模型推理 | ✅ 已证明 | MediaPipe 三模型 + BiRefNet + ORT 均有真实日志/输出；无伪推理 |
| GPU 有真实后端执行证据 | ✅ 部分 | GPUPixel OpenGL 真实渲染；CoreML EP 真实执行（非 NPU 证明）；wgpu 仍未进管线 |
| 美颜「改善明显不是提亮」 | ⏳ S2/S6 | 上游算法与磨皮链路已验证，尚未接 LUMI 管线 |
| 磨皮「瑕疵减少、纹理真实」 | ⏳ S3 | 参考实现指标已量化（瑕疵 −51.6%、细纹理 −67% → 需改进强度映射/纹理保护） |
| 瘦脸「脸型自然、五官不扭曲」 | ⏳ S4 | 478 点映射与上游算法已就绪 |
| 瘦身「比例自然、背景不弯」 | ⏳ S5 | BiRefNet/Pose/多类分割已就绪；受约束形变待实现 |
| 导出「预览导出一致」 | ⏳ S1 回归 / S6 | 现有护栏存在，新增模块需遵守 |
| 各角度/肤色/姿势/背景/分辨率真实照片 | ✅ 感知层已覆盖多数 | 正脸/侧脸/眼镜/不同肤色/低光/全身/复杂背景/远景均有真实照片证据；近距离多人缺失（如实记录） |

---

*本报告由 S0 审计轮生成；所有上游代码/权重仅存在于本地 `upstream/`（gitignore），S1 起按 §6 清单合入并同步 `docs/OPEN_SOURCE_COMPONENTS.md`。*
