# LUMI RETOUCH 开源组件与模型许可台账（OPEN SOURCE COMPONENTS）

> 对应任务书 §7。本文件是**人可读的准入登记 + 源码来源管理**，机器可读版本为
> `src-tauri/src/ai_engine/model_registry/builtin.rs` 中的 `ModelSpec` 常量（两者必须同步，
> 不一致时以代码为准并立即修正本文）。
> 更新日期：2026-12-04（S0 上游审计轮）。
> **S0 状态：LUMI 仓库尚未引入任何上游源码或新权重**；上游项目只克隆在本地
> `upstream/`（`/upstream/src`、`/upstream/models`、`/upstream/work` 均已在 `.gitignore` 中，
> 不入版本库、不入安装包）。S1 起每引入一个文件/权重必须在此登记并追加变更记录。

---

## 1. 规则（先读）

1. **许可四字段独立**：`weights`（权重本身）、`training_data`（训练数据）、
   `commercial_use`（商用）、`redistribution`（再分发）。任一缺失必须记为 `Unverified`，
   不得默认成 `Allowed`；不得根据仓库 LICENSE 推断权重可商用。
2. **准入顺序固定**：许可 → 文件存在 → 格式 → 契约 → SHA256 → 解析。
   未通过许可的权重一个字节都不读（连哈希都不算）——实现见
   `src-tauri/src/ai_engine/model_registry/license.rs:181`。
3. **上游修改必须可追踪**：每个引入文件记录「原路径 → LUMI 路径、改了什么、为什么」；
   Apache-2.0 组件必须保留 LICENSE/NOTICE、标注修改。
4. **禁止直接复制 AGPL 代码**：RapidRetouch（AGPL-3.0）本轮**只研究流程思路，不复制任何代码**；
   代码思路不受版权保护，实现必须独立编写并留痕。
5. **不随包不可商用权重**：BiSeNet 19 类分区权重保持「用户自备、不随包、不商用」现状
   （见 §4），不得为任何新功能把它转成随包权重。
6. **S0 只做审计与取证，不把上游代码合入 LUMI 仓库**；合入发生在 S1+，并同步更新本文件。

---

## 2. 上游项目登记（S0 审计结论）

### 2.1 GPUPixel — 美颜 / 磨皮 / 脸型处理

| 项 | 值 |
|---|---|
| 官方仓库 | https://github.com/pixpark/gpupixel |
| 上游 commit | `ef552bf8ce2d0d41fa9b979bfb5c7cf79374ca88`（`VERSION 1.3.0`） |
| 许可证 | **Apache-2.0**（仓库 `LICENSE` 201 行，实测） |
| 用途 | GPU 图像处理框架、磨皮/美白（`BeautyFaceFilter`/`BeautyFaceUnitFilter`）、瘦脸/大眼（`FaceReshapeFilter`）、彩妆（`FaceMakeupFilter`） |
| 真实编译 | ✅ macOS Apple Silicon 编译成功（23.0s）；见 `upstream/work/gpupixel/REPORT.md` §3 |
| 真实运行 | ✅ 官方 demo + 自建离屏 FBO harness 渲染真实照片，磨皮人脸 HF 下降 22–27%，瘦脸 0.15 明显可见；见 §4 |
| 计划引入文件（S4） | `src/filter/*.cc` 中的 bilateral/box_blur/box_high_pass/brightness 等（约 6.5K 行平台无关 C++）+ 内嵌 GLSL；`include/gpupixel/**`；`src/source|sink|utils`；资源 LUT `src/res/*.png` |
| 计划修改 | ① 人脸检测改为用 LUMI/MediaPipe 关键点注入（替换 mars-face-kit，见风险）；② macOS `SetWhite` 的 `/10` 平台特例需在适配层补偿；③ 预览/导出双路径参数映射 |
| 商用结论 | 本体 Apache-2.0 允许闭源商用，须保留版权/许可/修改声明；**但第三方依赖存在硬缺口（见 2.2）** |
| 风险 | OpenGL 在 macOS 自 10.14 起弃用；上下文全局单例；52 处内嵌 shader 需转换（Metal/WGSL 约 3–5 周） |

### 2.2 GPUPixel 的第三方依赖（逐项）

| 依赖 | 位置 | 许可证（证据） | 结论 |
|---|---|---|---|
| mars-face-kit v0.0.2（人脸检测/landmark，含 `.a` 与加密模型） | `third_party/mars-face-kit/` | **⚠️ 无任何 LICENSE 文件**；头文件仅作者署名；加密模型不可审计 | **阻断项**：默认保留所有权利，随包/再分发需 PixPark 书面授权。**S4 决定：不引入**，改用 MediaPipe Face Landmarker 关键点注入 |
| MNN 2.3.0（mars 的推理后端） | `third_party/mnn/` | 上游 Apache-2.0（`MNNDefine.h` 版权头）；**仓库未附 LICENSE**；framework 静态链入 803 个 MNN 符号 | 若引入须补 LICENSE/NOTICE；当前路线**不引入** |
| glfw | `third_party/glfw/` | zlib | 仅 demos 用，不随包 |
| imgui | `third_party/imgui/` | MIT | 仅 demos 用，不随包 |
| libyuv | `third_party/libyuv/` | BSD-3-Clause | 可按需引入，保留声明 |
| ghc::filesystem | `third_party/ghc/` | MIT | 可按需引入，保留声明 |
| stb_image | `third_party/stb/` | Public Domain / MIT 双许可 | 可按需引入，保留声明 |
| glad（GL loader，如保留 OpenGL 路径） | `third_party/glad/` | glad 上游 MIT，仓库未附 LICENSE | 保留路径时补 MIT 声明 |
| GLSL 来源 | `src/filter/*.cc` 内嵌字符串 | 结构与 GPUImage（Apache-2.0）一致 | 保留出处声明 |

### 2.3 MediaPipe — Face Landmarker / Pose Landmarker / Selfie Multiclass

| 项 | 值 |
|---|---|
| 官方仓库 | https://github.com/google-ai-edge/mediapipe |
| 上游 commit | `d82af658d4f449242a74972bf8e968e8162570ba` |
| 许可证 | **Apache-2.0**（仓库 `LICENSE` 218 行，实测） |
| 运行时 | Python wheel `mediapipe 1.2.3`（`mediapipe.tasks.python.vision`）用于 S0 真实验证；**随 LUMI 分发的形态待 S2 决策**（原生 C++ Tasks via FFI / 官方 `.task` 转 ONNX / 既有 tract 或 ORT） |
| 用途 | 478 点 3D 人脸关键点 + blendshapes + 变换矩阵；33 点人体姿态 + 世界坐标 + 可选分割掩膜；6 类人物语义分割（皮肤/头发/身体/衣服/背景/其它） |
| 真实推理 | ✅ 三模型均在 24/6 张真实照片上跑通（`upstream/work/mediapipe/REPORT.md`，S0 证据） |
| 权重许可 | Apache-2.0（仓库/模型/wheel 一致；HF litert-community 模型卡同声明）；文档 CC-BY-4.0。训练数据披露厚薄不一：BlazeFace/Pose 充分（已记录脸框≥画面边 20%、>2m/侧转 out-of-scope；Pose 要求单人全身+25% 边距），Blendshape/Selfie-Seg 较薄 → **S2 前核实并登记** |
| 重要事实 | `.task` 文件是 **zip 包**（内含 2–3 个 `.tflite` + `geometry_pipeline_metadata_*.binarypb`），不是单个 tflite；见 `upstream/work/mediapipe/out/model_inventory.json`。**ONNX 转换实测不可行**（S0）：tf2onnx 需 TensorFlow；tflite2onnx 仅 face_detector 成功，其余子模型失败 → S2 用官方原生 runtime（Python sidecar 先行），ONNX 仅长期备选 |
| 合规注意 | MediaPipe Tasks 官方 README 说明会上报性能 metrics，需在 sidecar 中关闭或披露；镜像源需去自有 CDN |

### 2.4 BiRefNet — 高质量人物分割

| 项 | 值 |
|---|---|
| 官方仓库 | https://github.com/ZhengPeng7/BiRefNet |
| 上游 commit | `847fd9c325820b8b1649306d9f5afe0daf937f39` |
| 代码许可证 | **MIT**（`LICENSE`，Copyright (c) 2024 ZhengPeng） |
| 权重 | 官方 HF `ZhengPeng7/BiRefNet`（通用）、`ZhengPeng7/BiRefNet-portrait`、`BiRefNet_lite`；**MIT**（模型卡声明，S0 已核对） |
| 权重 sha256（HF LFS oid 实测） | general `9ab37426bf4de0567af6b5d21b16151357149139362e6e8992021b8ce356a154`（444,473,596B，fp16 存储，Swin-L ~220.7M）；portrait `4a4eb3a5469b75f0cccaec6772c22fc30e6c12ed429c2c0ba71b43e3d8d97182`（884,878,856B，fp32）；lite `4417d89795250e698c3cb0ae8df15743810065f646f48a694fdfa7ca052d0815`（177,634,392B，Swin-Tiny 系，权重不能载入通用结构） |
| 训练数据/权利链 | general 训练数据 **DIS5K**：官方条款仅限非商业研究/教育，禁止商用与再分发 → 商用发行前必须法务确认「权重是否构成数据集衍生品」并在随包文档披露；portrait = P3M-10k（MIT）+ TR-humans（Apache-2.0）；lite 未核实 |
| 计划变体 | 通用版 1024（ONNX 导出成功）；portrait/lite 仅作评估（S0 未导出 ONNX，fp16/量化未验证） |
| ONNX 产物 | `BiRefNet-general-1024.onnx`，927,880,460 B，SHA256 `39d207ac2b50c7f13533683054233436019325c8f97f74fa49e6e77070b01187`（S0 task-5 导出，opset17、固定 1024、legacy exporter） |
| PyTorch-ONNX 一致性 | max\|Δsigmoid\| = 9.4e-05，mean\|Δ\| = 3.3e-08（同图对比，task-5） |
| 商用结论 | 代码与权重均 MIT，允许商用/再分发；**须保留 MIT 声明与来源**；训练数据（DIS5K 等）条款在 S3 前登记 |
| 运行时风险 | CoreML EP 对 1024 模型分区 182 块、构建 >7 分钟、临时目录 4.2GB；CPU 首帧 69s（S0 runtime 实测）→ S3 必须先解决性能（lite/降分辨率/专用优化），不能直接进交互路径 |

### 2.5 Bilateral Skin Smoothing — 专业磨皮算法

| 项 | 值 |
|---|---|
| 官方仓库 | https://github.com/drliuhuan/bilateral-skin-smoothing |
| 上游 commit | `5e113162a3abb2cee2316a13d55582f9b39886a4`（tag `v0.1.0`） |
| 许可证 | **Apache-2.0**（`LICENSE` 202 行，实测） |
| 用途 | Multi-scale Bilateral Grid 磨皮：splat / separable blur / normalize / slice、细/中/大细节层、边缘感知细节保护、软阈值、锐化/柔化、纹理回补；内部 16-bit YCC 定点 |
| 真实运行 | ✅ Python 参考实现在真实人像跑通（NumPy，1600px 端到端 7.27s、12MP 55.2s，见 `upstream/work/bilateral/REPORT.md`）；上游测试 27/27 通过 |
| 权利风险 | LICENSE 版权行仍为占位符 `Copyright [yyyy] [name of copyright owner]`（LICENSE:196，未填）；无 NOTICE；作者署名仅 pyproject `drliuhuan`；Alpha 成熟度。源码含 “Recovered from the target algorithm”/“Assumed here (NOT modelled)” → **对某商业算法逆向复原**，独立实现声明不解除知识产权风险。**只移植公开数学结构（Paris & Durand 2009 bilateral grid 等），不复制参数标定/逆向推测**；商用前法务评估 |
| 计划移植 | Rust（`src-tauri/src/ai_engine/retouch/bilateral_grid.rs` 扩展 + 新增 `ycc16.rs`/`skin_mask_refine.rs`；仓库无 `beauty/` 目录）；SIMD/rayon/wgpu 加速；磨皮蒙版改用 MediaPipe 多类分割（U2Netp 仅作对照，不随包） |
| 商用结论 | Apache-2.0 可闭源商用；须保留 LICENSE 与修改声明；上述权利风险需法务确认 |

### 2.6 ONNX Runtime + CoreML Execution Provider（统一运行时）

| 项 | 值 |
|---|---|
| 官方文档 | https://onnxruntime.ai/docs/execution-providers/CoreML-ExecutionProvider.html |
| 版本 | Python wheel `onnxruntime 1.32.0`（MIT，dist-info 原文已核对）；dylib `libonnxruntime.1.32.0.dylib` 35,272,344 B，SHA256 `fa585fabbea65b823b9a8f7e27d46aee3989d1be7e36b528203d3a1fd613aae7` |
| Rust 绑定 | `ort 2.0.0-rc.15`（MIT OR Apache-2.0），`features=["std","load-dynamic","coreml"]`，S0 已编译并真实推理成功 |
| 已验证事实 | CoreML EP 真实执行（`GetCapability 1/106/106` → placement CoreML → profile `args.provider=CoreMLExecutionProvider`）；selfie 出现 9 个 CoreML 分区 + 10 节点回退 CPU；**无法证明使用 Neural Engine**（官方原文：设置 ANE 选项不保证整个模型只用 ANE） |
| 生产建议 | CoreML EP 用 `ModelFormat=NeuralNetwork` + 固定输入形状；**禁用** MLProgram（selfie 编译失败、yunet 数值 max\|Δ\|=0.227、真实图丢脸）与动态形状（跨进程 error -1）；CPU EP 保留为 fallback |
| 分发要求 | 随包 vendored dylib + 签名/公证；或静态链接（待 S1 决策） |

---

## 3. 模型权重登记（S0 已获取并校验）

| 模型 | 用途 | 文件 | 体积 | SHA256 | 许可 | 训练数据/商用 |
|---|---|---|---|---|---|---|
| MediaPipe Face Landmarker | 478 点 + blendshapes + 变换矩阵 | `upstream/models/face_landmarker.task`（zip: detector + landmarks + blendshapes + metadata） | 3,758,596 B | `64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff` | Apache-2.0 | 训练数据 Unverified，商用待核实 |
| MediaPipe Pose Landmarker (full) | 33 点 + world + mask | `upstream/models/pose_landmarker_full.task` | 9,398,198 B | `5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1` | Apache-2.0 | 同上 |
| MediaPipe Pose Landmarker (lite) | 速度对比 | `upstream/models/pose_landmarker_lite.task` | 5,777,746 B | `59929e1d1ee95287735ddd833b19cf4ac46d29bc7afddbbf6753c459690d574a` | Apache-2.0 | 同上 |
| MediaPipe Selfie Multiclass 256 | 6 类语义分割 | `upstream/models/selfie_multiclass_256x256.tflite`（仓库已有 ONNX 转换版） | 16,371,837 B | `c6748b1253a99067ef71f7e26ca71096cd449baefa8f101900ea23016507e0e0` | Apache-2.0 | 训练数据 Unverified |
| BiRefNet（general） | 人物/前景 alpha | `BiRefNet-general-1024.onnx`（由官方 safetensors 导出） | 927,880,460 B | `39d207ac2b50c7f13533683054233436019325c8f97f74fa49e6e77070b01187` | MIT | MIT 权重；训练数据 DIS5K 等条款待登记 |
| U2Netp（可选，BSS 蒙版） | 皮肤/前景辅助蒙版 | `upstream/models/u2netp.onnx` | 4,574,861 B | `309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8` | Apache-2.0（原项目声明） | 待 S5 前核实 |

官方下载 URL（S0 实测可复现，均经本机代理）：
- Face Landmarker: `https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task`
- Pose Landmarker full: `https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_full/float16/1/pose_landmarker_full.task`
- Pose Landmarker lite: `https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_lite/float16/1/pose_landmarker_lite.task`
- Selfie Multiclass: `https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_multiclass_256x256/float32/1/selfie_multiclass_256x256.tflite`
- BiRefNet 权重: HuggingFace `ZhengPeng7/BiRefNet`（S0 下载记录见 `upstream/work/birefnet/` 与 S0 审计报告）

> 以上文件 S0 阶段只存在于本地 `upstream/models/`（已 gitignore），**未随包、未进仓库**。
> 进入安装包必须重新走 §1 准入链 + 修改 `tauri.conf.json` resources + `builtin.rs` 登记 +
> `THIRD_PARTY_LICENSES.md` 条目 + `tests/model_license_guard.rs` 通过。

---

## 4. 现有随包权重（不可破坏）

| 模型 | 路径 | 许可 | 现状 |
|---|---|---|---|
| YuNet 2023mar | `src-tauri/resources/models/yunet/` | MIT（训练数据 Unverified） | 随包，5 点检测 |
| MediaPipe Selfie Multiclass（ONNX 转换版） | `src-tauri/resources/models/skin/` | Apache-2.0（训练数据 Unverified） | 随包，6 类分割 |
| BiSeNet 19 类人脸分区 | 用户自备，不随包 | **不可商用/不可随包** | 可选增强，缺失自动降级 |

---

## 5. 明确排除项

| 项目 | 原因 |
|---|---|
| RapidRetouch（AGPL-3.0） | 不复制任何代码；只允许研究流程思路，独立实现并留痕 |
| mars-face-kit（GPUPixel 内置检测） | 无 LICENSE，加密模型，商用需授权 → **不引入**，改用 MediaPipe 关键点注入 |
| MNN framework（若走非 mars 路线） | 仅在有明确收益时引入，需补 Apache-2.0 LICENSE/NOTICE |
| 商业美颜 SDK（Facebetter 等） | 与本项目「本地运行、开源技术」目标不符，不采用 |

---

## 6. S1+ 变更记录（每引入一个文件/权重追加一行）

| 日期 | 阶段 | 动作 | 文件/权重 | 上游来源(commit) | 许可 | 修改说明 |
|---|---|---|---|---|---|---|
| 2026-12-04 | S0 | 仅本地取证，未合入 | — | 见 §2 | — | S0 不修改 LUMI 仓库业务代码 |

---

## 7. 存储策略（用户明确要求：做完一项就清）

- `upstream/` 全部为本地取证目录（已 gitignore）：S0 结束后删除 `.venv-torch`、
  不再需要的权重/中间产物/构建目录；只保留可复现的日志、报告、SHA256 与少量关键对比图。
- LUMI 仓库只保留源码、文档、测试与必要资源；`src-tauri/target` 构建缓存随时可清
  （S0 已清理 34GB debug 缓存）。
- 每个阶段结束前执行一次 `du -sh` 审计，大文件进入本文件或 S0 报告记录后再删除。
