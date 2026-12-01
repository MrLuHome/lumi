# 阶段 1 · 施工前审计：本地模型与许可登记

> 审计对象：`/Users/lu/Documents/lumi人像`（HEAD `7e792a3`，Rust + Tauri + React，macOS / Apple Silicon）
> 审计性质：**只读**，不改代码；本文件是本轮唯一新增文件。
> 关联文档：`docs/audit/stage1/engines.md`、`docs/audit/stage1/frontend.md`、`docs/audit/stage1/color_history.md`、`docs/MODEL_LICENSE_REGISTER.md`（人读台账）、`docs/AI_ENGINE_V2_AUDIT.md`、`docs/AI_ENGINE_V2_PHASE_A_REPORT.md`、`docs/SKIN_ENGINE_V3_PERFORMANCE.md`。
> 性能口径：**不重跑基准**，全部引用上述文档中已实测数据；新增模型耗时/内存为「量级估算」，明确标注「估算」，施工前必须用 PoC 校准。
> 许可口径：代码许可 ≠ 权重许可 ≠ 训练数据许可，三者独立登记。查不到的字段一律写「待核验」，**不因 README 自称 MIT 而认定权重可商用**。AGPL / 非商业 / 研究限定模型一律标注「不可默认引入」。

---

## 0. 结论摘要（给非模型读者）

1. **现状**：仓库里只有 **2 个本地模型**（YuNet 人脸检测 232,589 B；MediaPipe Selfie Multiclass 皮肤解析 16,453,400 B），均随安装包分发（Builtin）、均有 SHA256 校验与许可闸门。与旧审计 `docs/AI_ENGINE_V2_AUDIT.md:84`（「模型数量：2 个」）一致。
2. **运行时**：只有 **CPU 单后端**（tract-onnx 0.23.10，纯 Rust）；无 onnxruntime/ort、无 Intel/Apple Accelerate/Metal EP；GPU 后端是 stub，`available: false`（`src-tauri/src/ai_engine/inference/gpu_stub.rs:44`）。
3. **14 项功能里，真正必须「新增模型」的只有 5～6 项**：去路人/祛纹身/去胡渣/消除穿帮（修复类）、换天空（天空分割）、可选补光（relight）。其余 8 项（磨皮、智能调色、局部调色、追色 2.0、滤镜预设、批量、前后对比、牙齿美白）**不需要新模型**，用现有 6 类皮肤分割 + 几何/色彩算法即可。
4. **干净可商用随包的候选模型极少**：MODNet（Apache-2.0，代码+模型+Demo 明示）与 OpenCV Zoo 的 LaMa ONNX（目录声明 Apache-2.0）是仅有的两个「权重许可明确」的候选；但 LaMa/MI-GAN 训练数据为 Places2（学术研究限定），MODNet 训练数据许可**待核验**。人脸解析类（CelebAMask-HQ）、RMBG、InsightFace 全部**不可商用/不可随包**。
5. **三大阻塞**（详见 §8）：① 注册表契约只支持「单输入 + F32 + NCHW + 固定 shape」，修复类模型全是双输入；② 许可风险集中在训练数据，且现有闸门把训练数据 Unverified 也判为「Builtin 拒绝」，与商务口径需拍板；③ 无模型下载/分发基建 + 无 GPU，CPU 上 LaMa 512² / SAM / BiRefNet / IC-Light 均不可交互。

---

## 1. 现有本地模型登记（已随包分发，Builtin）

### 1.1 登记表

| # | 模型 | 文件 | 体积 (B) | SHA256 | 代码许可 | 权重许可 | 商用 | 再分发 | 训练数据 | 闸门状态 |
|---|------|------|---------|--------|----------|----------|------|--------|----------|----------|
| 1 | YuNet 2023mar 人脸检测 | `src-tauri/resources/models/yunet/face_detection_yunet_2023mar.onnx` | 232,589 | `8f2383e4…52fa4` | MIT | MIT（官方库明示） | Allowed | Allowed | **待核验**（WIDER FACE 数据集条款） | Builtin 通过；training_data=Unverified |
| 2 | Selfie Multiclass 256² 皮肤解析 | `src-tauri/resources/models/skin/selfie_multiclass_256x256.onnx` | 16,453,400 | `485774fe…7587` | Apache-2.0（MediaPipe 代码） | Apache-2.0（模型卡+随包 LICENSE） | Allowed | Allowed | **待核验**（官方仅写 trained on thousands of samples） | Builtin 通过；training_data=Unverified |

证据：
- 登记常量：`src-tauri/src/ai_engine/model_registry/builtin.rs:23-36`（skin 全部常量）、`:45-60`（yunet 全部常量）、`:143-150` / `:203-210`（四字段许可）、`:242`（`SKIN_MODELS` 1 条）、`:246`（`SEGMENTATION_MODELS = &[]`，刻意空）、`:302-320`（测试锁定 2 条与空清单）。
- 原始权重来源：skin 来自官方 TFLite `https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_multiclass_256x256/float32/1/selfie_multiclass_256x256.tflite`（16,371,837 B，SHA256 `c6748b12…e0e0`），现成 ONNX 由三方 `16sakuraa/PortraitColorLab` 转换；我方将「自转复现」列为待办。见 `src-tauri/resources/models/skin/CONVERSION.md:5,12,14`。
- YuNet 权重：`https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet`（官方页 quote 已写入 evidence）。
- 人读台账：`docs/MODEL_LICENSE_REGISTER.md` 已登记同两条，含溯源 URL 与「训练数据未核实」说明。
- 类别语义：skin 输出 6 类 `0 background / 1 hair / 2 body-skin / 3 face-skin / 4 clothes / 5 others`，后处理需自行沿 axis=1 softmax（`CONVERSION.md:24-26`）。
- 体积实测：`wc -c src-tauri/resources/models/yunet/*.onnx = 232,589`；`…/skin/*.onnx = 16,453,400`；合计 16,685,989 B ≈ 15.9 MiB。当前打包产物：dmg 59 MB，`.app` 33 MB（模型约占一半）。

### 1.2 登记但**未随包、已禁用**的调研目录（不是加载源）

`src-tauri/src/ai_engine/segmentation/model.rs:34-64` 的 `CATALOG` 仅用于「模型中心」状态展示，**刻意不被 builtin 登记表引用**（`:7` 注释），`verified_models()` 恒为空（`:73-74`）：

| id | 名称 | 登记许可原文 | 状态 |
|----|------|--------------|------|
| birefnet | BiRefNet | 「MIT（代码）；具体 ONNX 权重来源与再分发条件未核实」 | Disabled |
| sam2 | SAM 2 | 「Apache-2.0（代码与检查点）」 | Disabled（缺 PyTorch 运行时） |
| mediapipe-pose | MediaPipe Pose | 「Apache-2.0」 | Disabled |
| rvm | RVM 视频抠像 | **GPL-3.0** | Disabled（不适合商业发行） |

### 1.3 模型加载与失败处理链路

| 环节 | 实现 | 证据 |
|------|------|------|
| 许可闸门（先于一切文件 I/O） | 四字段独立判定；缺失=Unverified 绝不默认 Allowed；**Builtin 要求 weights+commercial 必须 Allowed、redistribution 不得 NotAllowed，任一 Unverified 即拒绝**；UserImported 只拦 NotAllowed | `src-tauri/src/ai_engine/model_registry/license.rs:3-6`（三条铁律）、`:175-196`（gate）、`:214-222`（license_state） |
| 校验链顺序 | 许可 → 存在性 → 体积/格式头 → 契约 → SHA256 → 解析；许可未过时一个字节都不读 | `src-tauri/src/ai_engine/model_registry/verify.rs:37,146` |
| 契约检查 | 实际契约必须**恰好 1 个输入张量**、输出 head 数量/shape 与登记一致、`0` 作通配符 | `src-tauri/src/ai_engine/inference/cpu_tract.rs:63-98,100-109` |
| 张量类型 | **只接受 F32、仅 NCHW**；通道顺序 BGR/RGB；值域 0..1 / -1..1 / 0..255 / ImageNet | `src-tauri/src/ai_engine/inference/tensor.rs:20-26,36-42,52-58,69-81` |
| 任务枚举 | 只有 FaceDetect/FaceLandmark/SkinParse/FaceParse/SubjectSegment/BodyPose，**无 Inpaint/Matting/Sky/Relight/Teeth**；`is_default_pipeline_capable()` 仅 FaceDetect | `src-tauri/src/ai_engine/model_registry/spec.rs:18-25,42-44` |
| 格式/来源 | 只接受单文件 ONNX；Builtin / UserImported 两种来源 | `spec.rs:50-52,73-78` |
| 后端 | 只有 CPU 真实实现；GPU 仅保留 trait 形状，不接 wgpu、不替换 tract | `src-tauri/src/ai_engine/inference/backend.rs:3-5`；`gpu_stub.rs:26-32,44`（reason 原文：「GPU 推理已预留接口但未启用：缺少 tract GPU 后端在 640×640 人脸检测上的 benchmark 依据」）；`inference/mod.rs:15-29` |
| 超时 | `RunOptions.timeout` 在推理返回**之后**才被检查；tract 0.23 不暴露中断钩子（无法硬杀算子）——长耗时新模型会「超时但仍在算」，UI 需异步化 | 前次审计结论（`docs/AI_ENGINE_V2_AUDIT.md` §7.6 附近，及 `cpu_tract.rs` 现有 run 路径） |
| 下载器 | **不存在**：`model_registry/` 下无 HTTP 客户端/缓存目录/断点续传代码；`weights_url` 仅作溯源展示。新增模型只能「随包」或「用户手动导入 manifest.json（Model Hub）」 | `grep download/reqwest/ureq/http` 于 `src-tauri/src/ai_engine/model_registry/` 仅命中 `builtin.rs` 溯源 URL；`spec.rs:73-78` |

### 1.4 推理运行时现状（Cargo 实证）

| 依赖 | 声明 | 实际版本 | 说明 |
|------|------|----------|------|
| tract-onnx | `"0.23"`（`src-tauri/Cargo.toml:31`） | 0.23.10（`Cargo.lock`） | 纯 Rust CPU 推理；features `default=["transformers"]`；crate 许可 MIT OR Apache-2.0 |
| wgpu | `"30.0.2"`（`Cargo.toml:35`） | 30.0.2 | 仅用于**图像算子**（曲线/曝光/缩放等 `crate::gpu::ComputeEngine`），**不用于神经网络** |
| rayon | `"1.10"`（`:29`） | 1.10 | 并行像素/块处理 |
| lcms2 | `"6.3.0", features=["static"]`（`:34`） | 6.3.0 | 色彩管理 |
| libraw_rs_vendor | optional（`:33`），feature `raw`（`:20`） | 1.0.0 | RAW 解码 |
| **ort / onnxruntime** | **无** | — | 全仓库无 ort、无 onnxruntime 依赖 |
| **tract-tflite** | **无** | — | MediaPipe 官方只发 TFLite；若接入 Face Landmarker 需新增此依赖或转换 |

### 1.5 现有模型性能基线（引用实测，未重跑）

来源 `docs/SKIN_ENGINE_V3_PERFORMANCE.md`（release / Apple Silicon / 16GB）：

| 场景 | 检测耗时 | 磨皮/渲染耗时 | 备注 |
|------|----------|---------------|------|
| 1600×1067（1.7MP，预览） | 62 ms | 16 ms | 全链 ~80 ms 量级，交互可接受 |
| 3200×2134（6.8MP） | 81 ms | 63 ms | — |
| 4243×2830（12MP） | 107 ms | 108 ms | 全链 ~215 ms（`:31`） |
| 蒙版构建 1600px | 217 ms（首次含冷启动）/ 60–70 ms（后续） | — | `:37,43-44` |
| 磨皮引擎 | — | 0.44–0.54 µs/ROI 像素（release） | `:49` |
| 峰值内存 | — | ≈66 B/ROI 像素（引擎缓冲，`:60`）；24MP+40MP 测试进程峰值 RSS **3.24 GB**（`:65`，保守上限） | — |

旧 debug 基线（`docs/AI_ENGINE_V2_AUDIT.md` §7.6）：皮肤 ONNX 冷 3467 ms / 热 1878 ms、YuNet 1575 ms（debug），说明 **debug 下 30× 膨胀**；新增模型 PoC 必须在 release 下测。
吞吐标度：由 YuNet 640²≈62 ms（≈0.3 GFLOP 级）与 skin 256²≈72 ms 反推，本机 tract CPU 有效吞吐约 **5–8 GFLOP/s**，下文耗时估算以此标度。

---

## 2. 14 项功能 → 模型能力映射

标注：✅ 需要新模型；⭕ 可选模型；❌ 不需要新模型（现有模型/纯算法）。「现有可复用」= 已随包的 YuNet + Selfie Multiclass。

| # | 功能 | 所需能力 | 需要新模型？ | 候选模型 | 现有可复用 |
|---|------|----------|--------------|----------|------------|
| 1 | AI 去路人 | 人物/物体分割（或手绘选区）+ 图像修复 + 边缘融合 | ✅ 修复模型（+可选检测） | LaMa / MI-GAN / ZITS | 皮肤分割可给「人物主体」粗蒙版（不够），需手绘/检测 |
| 2 | AI 祛纹身 | 皮肤区域 + 纹身局部选区 + 纹理重建 | ✅ 修复模型 | LaMa / MI-GAN（局部 512 ROI） | Selfie 皮肤蒙版可直接复用 |
| 3 | AI 去胡渣 | 面部区域定位 + 胡渣识别 + 纹理修复 | ✅（修复）+⭕（识别） | LaMa 局部修复；识别可用启发式 | YuNet 框 + 皮肤蒙版 + 频域判断 |
| 4 | AI 消除穿帮 | 通用物体分割 + 修复 | ✅ 修复（+可选 open-vocab 检测） | LaMa / MI-GAN；GroundingDINO（重） | 手绘选区最稳 |
| 5 | AI 补光 | 光照重绘（自然/戏剧/柔光/逆光） | ⭕ 可选（默认不用） | IC-Light（diffusion，不可行）/ 经典 LUT+曲线 | 经典算法可覆盖 80% |
| 6 | 换天空 | 天空分割（+环境光融合） | ✅ 天空分割 | 见 §3.4（无干净许可候选） | 无 |
| 7 | 中性灰磨皮 | 光影分离 + 纹理保护 | ❌ 纯算法 | — | 已有磨皮引擎（`docs/SKIN_ENGINE_V3_PERFORMANCE.md`） |
| 8 | 智能调色 | 影调/色彩参数映射 | ❌ 纯算法 | — | 现有曲线/HSL 算子 |
| 9 | 局部调色 | 画笔/线性/径向/主体/背景蒙版 | ❌ 纯算法（主体/背景可复用分割） | — | Selfie 6 类分割可做「主体/背景」 |
| 10 | AI 追色 2.0 | LAB 色彩匹配 + 光影迁移 | ❌ 纯算法（Reinhard/3D LUT） | — | 现有色彩栈 |
| 11 | 滤镜预设 | LUT + 参数保存 | ❌ 纯算法 | — | 现有 lcms2/曲线 |
| 12 | 批量处理 | 任务队列/并行 | ❌ 纯工程 | — | — |
| 13 | 前后对比 | 渲染缓存 | ❌ 纯工程 | — | — |
| 14 | 牙齿美白 | 牙齿定位 + 局部美白 + 牙龈嘴唇保护 | ❌ 无可用预训练；用几何+色彩启发式（可选 landmark 增强） | MediaPipe Face Landmarker（⭕ 可选） | YuNet 5 点 + 嘴部多边形 + 高亮低饱和判据 |

> 结论：**模型缺口 = 修复类 2～3 个 + 天空 1 个 +（可选）landmark 1 个**，而不是 14 个模型。这个结论直接决定了下文体积预算与排期。

---

## 3. 候选模型登记（逐项）

> 约定：体积为官方发布文件实测/模型卡声明；「CPU 耗时」为 16GB Apple Silicon 上 release/tract CPU 的**量级估算**（非实测，PoC 校准）；「结论」四档：**可随包 / 仅按需 / 不可引入 / 待核验**。
> ⚠️ 权重许可与代码许可不同者单独注明。

### 3.1 图像修复 / Inpainting（去路人、祛纹身、去胡渣、穿帮）

| 模型 | 代码许可 | 权重许可 | 训练数据 | 来源 URL | 体积 | 输入 | CPU 耗时（估算） | 峰值内存（估算） | 结论 |
|------|----------|----------|----------|----------|------|------|------------------|------------------|------|
| **LaMa**（OpenCV Zoo 打包版） | Apache-2.0 | **Apache-2.0**（OpenCV Zoo 目录 README 明示「All files in this directory are licensed under Apache License」+ 目录内 LICENSE 全文） | Places2（**学术/教育研究限定**） | `https://huggingface.co/opencv/inpainting_lama`（文件 `inpainting_lama_2025jan.onnx`，88 MB）；上游代码 `https://github.com/advimman/lama`；ONNX 溯源 `https://huggingface.co/Carve/LaMa-ONNX` | 88 MB（dtype 待核验；Carve 原版 fp32 198 MB） | 512×512 固定；官方 demo `lama.infer(image, mask)`，**双输入** | 512² 单次 **1.5–3 s**（估算） | 1.5–2.5 GB（估算） | **可随包（需法务对 Places2 训练数据表态）**；技术前提取决于双输入改造 + fp32 校验 |
| **MI-GAN**（512 Places2） | MIT | **MIT**（仓库内 `LICENSE-WEIGHTS` 明示 MIT；官方 README 提供 ONNX pipeline 导出脚本） | Places2（学术研究限定） | `https://github.com/Picsart-AI-Research/MI-GAN`；官方预转 ONNX：`https://huggingface.co/andraniksargsyan/migan/resolve/main/migan_pipeline_v2.onnx` | 26 MB（第三方 ONNX）/ 官方 pt 若干 | 官方 ONNX pipeline：`image`(uint8 RGB) + `mask`(uint8 gray)，**双输入**；512² | 512² **0.8–2 s**（估算） | 0.6–1.2 GB（估算） | **最推荐的修复候选**（唯一「权重许可 MIT + 官方导出脚本」）；同样受 Places2 与双输入约束 |
| ZITS（ZITS_inpainting） | Apache-2.0 | 待核验（权重随仓库发布） | 待核验 | `https://github.com/DQiaole/ZITS_inpainting` | 待核验 | 图像 + 边缘/结构 + 掩码（**多输入**） | 秒级 | — | **待核验**（多输入/许可未明，非首选） |
| MAT | Other → **CC BY-NC 4.0** | 同上（NC） | 待核验 | `https://github.com/fenglinglwb/MAT` | — | 多输入 | — | — | **不可引入**（非商业） |

### 3.2 人物 / 主体 / 背景分割（去路人主体、换天空人体、局部调色主体）

| 模型 | 代码许可 | 权重许可 | 训练数据 | 体积 | 输入 | CPU 耗时（估算） | 结论 |
|------|----------|----------|----------|------|------|------------------|------|
| **MODNet**（人像抠图） | Apache-2.0 | **Apache-2.0**（README：「The code, models, and demos … are released under the Apache License 2.0」） | PPM-100 等（**待核验**） | 24 MB fp32（`Xenova/modnet`）/ 12 MB fp16 / 6 MB int8 | 512² RGB，单输入 | 512² **0.3–0.8 s** | **可随包候选**（唯一「代码+模型+Demo 一起明示 Apache-2.0」的抠图模型；量化版因 F32-only 契约不可用） |
| **BiRefNet**（二分图像分割） | MIT | MIT（HF 模型卡 license: mit；仓库 LICENSE） | DIS5K（**学术数据集，条款待核验**） | 423 MB fp32（`ZhengPeng7/BiRefNet`）/ **169 MB lite** / HR 423 MB | 1024²，单输入 | full **10–20 s**；lite **4–8 s**（估算，超交互阈值） | **仅按需/不可交互**；训练数据待核验 |
| IS-Net / DIS | Apache-2.0 | Apache-2.0（仓库 LICENSE；DIS v1 学术版） | DIS5K（待核验） | 约 176 MB | 1024² | 2–5 s（估算） | **待核验**（v2 未发布、学术版） |
| U²-Net | Apache-2.0 | 随仓库发布（许可待核验） | DUTS（**待核验**，DUTS 常为研究限定） | 176 MB（`u2net`）/ 4.7 MB（`u2netp`） | 320² | 0.2–0.6 s（估算） | **待核验** |
| RMBG-1.4 | 库 MIT / 权重自定义 | **自定义非商用**（bria-rmbg-1.4） | 待核验 | 168 MB pth / 167 MB ONNX / 84 MB fp16 / 42 MB int8 | 1024² | — | **不可引入**（权重非商用） |
| RMBG-2.0 | 同 | **自定义（gated，需同意条款）** | 待核验 | 976 MB fp32 / 349 MB int8 | 1024² | — | **不可引入**（非商用/受限） |
| SAM（v1, vit_b） | Apache-2.0 | Apache-2.0（HF 模型卡 `facebook/sam-vit-base`） | SA-1B（**待核验**） | 357 MB | 1024² + prompts | **150–250 s**（估算，编码器约 1.2 TFLOP） | **不可交互**；仅「按需点选」也不划算 |
| SAM 2（tiny） | Apache-2.0 | Apache-2.0（HF `facebook/sam2.1-hiera-tiny`） | SA-V（待核验） | 148 MB | 1024² + prompts | 数十秒级（估算） | **不可交互** |
| MediaPipe Selfie Multiclass | Apache-2.0 | Apache-2.0 | 待核验（已登记） | **已在包内 16.5 MB** | 256² | 72 ms（实测） | **已用**：可给 6 类（皮肤/头发/衣服/背景）→ 可复用为「主体/背景」粗蒙版 |

### 3.3 人脸关键点 / 人脸解析（牙齿、胡渣、纹身 ROI 精准化）

| 模型 | 代码许可 | 权重许可 | 训练数据 | 体积 | 输入 | CPU 耗时（估算） | 结论 |
|------|----------|----------|----------|------|------|------------------|------|
| **MediaPipe Face Landmarker**（468 点） | Apache-2.0（MediaPipe） | **待核验**（官方 .task 包未单独声明权重许可；模型卡需核验） | 待核验 | **3,758,596 B**（GCS HEAD 实测） | TFLite `.task`（非 ONNX，需 tract-tflite 或转 ONNX） | 0.1–0.3 s（估算） | **待核验 + 工程前置**：升级牙齿/胡渣 MVP 的「可选增强」，不作为阻塞 |
| BiSeNet Face Parsing（CelebAMask-HQ 19 类） | 多为 MIT | 待核验 | **CelebAMask-HQ：非商业研究专用，且禁止分发衍生数据** | 50–324 MB | 512² | 0.2–0.5 s | **不可引入**（数据条款） |
| InsightFace（106 点等） | MIT（库） | **全模型非商业研究专用**（model_zoo README 原文） | 待核验 | 数十 MB | 多 | 0.1–0.3 s | **不可引入** |

### 3.4 天空分割（换天空）

| 候选 | 代码许可 | 权重许可 | 训练数据 | 体积 | CPU 耗时（估算） | 结论 |
|------|----------|----------|----------|------|------------------|------|
| `bukuroo/SkySeg-ONNX` | 仓库无代码 | HF 卡 `license: mit` | **第三方转换，权重来源/训练数据未披露** | 167 MB | 0.2–0.5 s（估算） | **待核验**（体积大、provenance 不明，不可默认随包） |
| SkyAR | **无 LICENSE（404）** | 无声明 | — | — | — | **不可引入** |
| SegFormer-B0（ADE20K，含 sky 类） | Apache-2.0（代码） | **NVIDIA 自定义许可**（「NVIDIA Source Code License for SegFormer」，全文商业条款待核验） | ADE20K（**待核验**） | 14 MB | 0.3–0.6 s（估算） | **待核验/倾向不可默认**（许可非标准） |
| 自研小模型（U-Net/DeepLabV3 MobileNetV3，自采/授权天空数据） | 自研 | 自研 | 自建（需授权素材） | 10–40 MB | 0.1–0.3 s | **推荐长期方案**，但需数据与训练成本，Phase 2 之后 |

> 天空是 14 项里唯一「**没有干净开源候选**」的能力：主流方案要么 provenance 不明（SkySeg 转换版）、要么许可非标准（NVIDIA SegFormer）、要么无许可证（SkyAR）。建议：MVP 用「用户手动天空+边缘羽化」，AI 天空蒙版列为 Phase 2 立项；或采购商用天空分割授权。

### 3.5 补光 / 重绘（相对保守，默认不接）

| 候选 | 代码许可 | 权重许可 | 体积 | CPU 可行性 | 结论 |
|------|----------|----------|------|------------|------|
| IC-Light | Apache-2.0 | **CreativeML OpenRAIL-M**（允许商用但附使用限制条款，需逐条核验） | 3 × 1639 MB（safetensors） | diffusion，CPU 20–60 s/张，**不可交互** | **不可默认引入**（体积+CPU）；如要，走「按需下载 + 后台任务」 |
| LBM_relighting（jasperai） | 待核验 | 待核验 | 待核验 | 待核验 | **待核验**（非主流，下载量低） |
| 经典补光（曲线/LUT/局部混合） | — | — | 0 | O(ms) | **推荐默认**（覆盖自然/戏剧/柔光/逆光四种模式） |

### 3.6 检测（可选：去路人的「人」自动定位）

| 候选 | 代码许可 | 权重许可 | 体积 | CPU | 结论 |
|------|----------|----------|------|-----|------|
| GroundingDINO（tiny） | Apache-2.0 | Apache-2.0（HF 卡 `IDEA-Research/grounding-dino-tiny`） | 657 MB | 5–15 s；deformable attention/BERT 在 tract 上 **PoC 风险高**，且官方导出为多输入 | **不可交互**；仅研究/离线 |
| Ultralytics YOLO（v8 等） | **AGPL-3.0** | AGPL | 数十 MB | 快 | **不可引入**（AGPL 与闭源商用冲突） |
| 现有 YuNet | MIT | MIT | 0.2 MB | 62 ms | 只能检测人脸，**不能当人体检测用** |
| 交互式画笔选区（无模型） | — | — | 0 | O(ms) | **推荐首版方案**：用户涂选区 → LaMa/MI-GAN 修复 |

---

## 4. 许可结论汇总

| 结论档 | 模型 | 依据 |
|--------|------|------|
| **可随包（权重许可明确、商用/再分发允许）** | MODNet（24 MB）、OpenCV Zoo LaMa（88 MB，dtype 待核验） | Apache-2.0 明示；但**两者训练数据均待核验/学术限定，需法务口径** |
| **可随包但工程改造后** | MI-GAN（MIT 权重，官方 ONNX 导出脚本；双输入） | MIT 权重 `LICENSE-WEIGHTS` 明示 |
| **仅按需（体积/许可/性能不适合默认）** | BiRefNet-lite、U²-Net、IS-Net、SAM/SAM2、GroundingDINO、IC-Light、SkySeg | 体积大/许可待核验/CPU 不可交互 |
| **不可引入** | RMBG-1.4/2.0（非商用）、InsightFace（非商用）、CelebAMask-HQ 系人脸解析（非商业+禁分发衍生）、MAT（CC BY-NC）、SkyAR（无许可）、Ultralytics YOLO（AGPL）、RVM（GPL-3.0） | 见各表 |
| **待核验（默认不作为默认启用）** | MediaPipe Face Landmarker 权重、ZITS 权重、DUTS/Places2/SA-1B/DIS5K/ADE20K 数据集条款、SkySeg 权重来源、LBM_relighting | 字段不明确 |

> 与现有闸门的一致性：按 `license.rs:175-196`，训练数据 Unverified 的模型**不能以 Builtin 随包**（会判 LicenseRejected）。因此若要把 LaMa/MODNet 随包，必须同时拍板「训练数据 Unverified 但如实披露」的口径，或改为 UserImported/按需下载。这是商业决策，不是工程决策。

---

## 5. 体积 / 内存 / 耗时预算

### 5.1 单模型估算（Apple Silicon 16GB，release/tract CPU，**估算值待 PoC**）

| 模型 | 权重体积 | 单次 CPU 耗时 | 峰值内存 | 是否需 GPU 才可用 | 备注 |
|------|----------|---------------|----------|-------------------|------|
| 现有 YuNet | 0.2 MB | 62 ms @1600px | <100 MB | 否 | 实测 |
| 现有 Selfie Multiclass | 16.5 MB | 72 ms @256² | <300 MB | 否 | 实测 |
| LaMa 512²(fp32) | 88–198 MB | **1.5–3 s** | 1.5–2.5 GB | 否（但交互需异步） | 固定 512²，需 ROI 裁剪/拼接 |
| MI-GAN 512² | 26 MB | 0.8–2 s | 0.6–1.2 GB | 否 | 同上 |
| MODNet 512² | 24 MB | 0.3–0.8 s | 0.3–0.6 GB | 否 | 可交互 |
| BiRefNet-lite 1024² | 169 MB | 4–8 s | 2–4 GB | 否但不可交互 | 按需 |
| BiRefNet full 1024² | 423 MB | 10–20 s | 4–8 GB | 是（16GB 边缘） | 不推荐 |
| U²-Net 320² | 176 MB | 0.2–0.6 s | <500 MB | 否 | 待核验 |
| SAM vit_b 1024² | 357 MB | 150–250 s | >4 GB | **必须 GPU** | 不可行 |
| Face Landmarker | 3.8 MB | 0.1–0.3 s | <200 MB | 否 | 需 tflite 路径 |
| 天空分割（SkySeg 167MB）/ SegFormer-b0 14MB | 167 MB / 14 MB | 0.2–0.6 s | 0.3–0.8 GB | 否 | 许可待核验 |
| IC-Light 512² | 4.9 GB（3×1.6GB） | 20–60 s | 6–12 GB | 是 | 不可默认 |

### 5.2 安装包体积预算

当前基线：dmg **59 MB**，`.app` **33 MB**，其中模型 **15.9 MiB**。

| 方案 | 随包新增 | 估算 dmg | 评价 |
|------|----------|----------|------|
| A. 只随包 MODNet(24MB) + LaMa(88MB，经双输入改造) | +112 MB | **≈170 MB** | 可接受（同量级商业修图 App 100–300MB）；需先解决契约与许可口径 |
| B. A + 天空自研小模型(20–40MB) | +140 MB | **≈200 MB** | 上限建议值 |
| C. 把 BiRefNet-lite/SkySeg/SAM 一起随包 | +400 MB～GB | 500 MB+ | **不建议**（更新包/首启体验/公证传输都变差） |

**建议**：主安装包只随包 **≤120 MB 新模型**（MODNet + LaMa），其余全部走「按需下载」；FFHQ/人像数据类模型（RMBG/IC-Light）永不随包。

### 5.3 「按需下载」建议（当前无基建，需新建）

必须补齐的能力（按优先级）：
1. **模型清单签名**（内嵌公钥签名 JSON manifest：id/version/sha256/size/license/URL）——防止 CDN 被篡改；
2. **下载器**：HTTPS + 断点续传 + 进度 + 磁盘余量检查 + 失败重试 + 取消；下载后 SHA256 必须与 manifest 一致才落盘；
3. **缓存目录**：`~/Library/Application Support/…/models/<id>/<version>/`，LRU 清理，配额可配；
4. **许可展示**：下载前弹「模型许可 + 训练数据待核验」说明（与现有 Builtin 的 disclosure 口径一致）；
5. **离谱场景**：离线/限速/CDN 失败时的降级 UX（「该功能需下载模型，是否现在下载」）；
6. 下载模型只能登记为 **UserImported 语义**（或新增 `Downloaded` 来源枚举），不得绕过许可闸门。

---

## 6. 引入建议（分阶段）

**Phase 1 必做（可立即动工）**
- 契约/注册表扩展：多输入、ModelTask 增加 Inpaint/Matting/Sky/Relight/Teeth；F32-only 与量化支持策略（先加 F32 单输入+多输入两档）。
- 修复能力 MVP：手绘选区 + LaMa（OpenCV Zoo 88MB）或 MI-GAN（26MB，官方导出脚本）→ ROI 512² 裁剪/拼接 + 边缘羽化。**先做 26MB MI-GAN 的 PoC**（体积小、权重许可最干净）。
- 祛纹身/去胡渣/穿帮复用同一修复管线（ROI 由皮肤蒙版/YuNet/手绘给出）。
- 换天空 MVP：用户手动天空图 + 现有 6 类分割做「人像/背景」粗略分层 + 边缘羽化；AI 天空蒙版留 Phase 2。
- 牙齿美白：不接模型，YuNet 5 点 + 嘴部启发式；MediaPipe Face Landmarker 作为可选增强（待核验+工程前置）。

**Phase 2**
- MODNet 参与「换天空/主体背景」精细边缘；
- 自研/采购天空分割小模型；
- 下载基建 + 签名 manifest（支撑 BiRefNet-lite / sky / landmark 按需）。

**Phase 3（需 GPU 决策）**
- GPU EP（CoreML/Metal）PoC；没有 benchmark 前不替换 tract（与 `backend.rs:3-5` 的既定口径一致）；
- BiRefNet/SAM/IC-Light 类重模型仅离线/后台批处理，不进交互链路。

---

## 7. 施工前必须补齐的工程前提（非模型本身）

| # | 前提 | 证据/现状 | 影响 |
|---|------|-----------|------|
| 1 | 契约支持多输入 + 量化/半精度 | `cpu_tract.rs:67-73` 硬编码 1 输入；`tensor.rs:20-26` 只收 F32 | 修复类模型全部无法登记 |
| 2 | ModelTask 枚举扩展 | `spec.rs:18-25` 无 Inpaint/Matting/Sky | 前端模型中心无任务语义 |
| 3 | 长耗时推理异步化 + 可取消 | `RunOptions.timeout` 返回后才检查；tract 无中断钩子 | LaMa 1.5–3 s 会卡 UI |
| 4 | 模型下载器 + 签名 manifest | 无任何下载代码 | 无法交付「按需下载」 |
| 5 | `tauri.conf.json` resources 同步 | `src-tauri/tauri.conf.json:50-55` 只列现有 2 模型；漏配则打包后 `locate()` 返回 None（历史风险 R8，见 `builtin.rs` 头注释） | 新增随包模型必须同步，测试需覆盖 |
| 6 | 许可闸门「训练数据 Unverified 是否可随包」的商务口径 | `license.rs:175-196` 当前拒绝 | 决定 LaMa/MODNet 能否随包 |

---

## 8. 三大阻塞项（按严重度）

### 阻塞 1：注册表/推理契约与修复类模型根本不匹配（工程硬阻塞）
- 现状：只接受**单输入、F32、NCHW、固定 shape**（`cpu_tract.rs:63-98`、`tensor.rs:20-26`）。
- 事实：LaMa 官方 ONNX 是 **image+mask 双输入**（OpenCV Zoo demo 调用 `lama.infer(image, mask)`；Carve/LaMa-ONNX 说明固定 512²、opset 17）；MI-GAN 官方 ONNX pipeline 明确「expects image and mask as an input」；ZITS 更多输入。
- 结论：**不扩展契约，任何修复模型都进不来**。需 Phase 1 先改 spec/contract/engine，或由导出脚本把 mask 拼成 4 通道单输入（需重新导出并自测 SHA）。
- 影响：所有 inpainting 功能（14 项中的 1/2/3/4）。

### 阻塞 2：能「干净商用随包」的权重几乎没有，且风险集中在训练数据（商务/法务阻塞）
- Places2 官方：「for academic research and education purposes」→ LaMa/MI-GAN/ZITS/MAT 全部受此约束（权重是 Apache/MIT，但数据不是）。
- CelebAMask-HQ：「available for non-commercial research purposes only」+「不得复制/分发衍生数据」→ 所有人脸解析模型（BiSeNet 系）出局。
- RMBG/InsightFace：权重明确非商用；MAT：CC BY-NC；SkyAR：无许可证；Ultralytics：AGPL；RVM：GPL。
- 现有闸门（`license.rs:175-196`）对 Builtin 要求 weights+commercial Allowed、redistribution 非 NotAllowed，且训练数据 Unverified 也拒绝 → **当前契约下，连 LaMa/MODNet 都无法合法「随包」**。
- 结论：需要法务/产品拍板「训练数据 Unverified + 如实披露」是否可接受（与现有 Selfie Multiclass 同口径），否则只能走「用户自备/按需下载（UserImported 语义）」。**这是 14 项里 4 项修复能力能否上架的前提**。

### 阻塞 3：无 GPU + tract CPU 性能天花板 + 无下载基建（体验/工程阻塞）
- GPU 后端仅 stub（`gpu_stub.rs:44` `available=false`），无 CoreML/Metal EP；tract 0.23 无 GPU 后端。
- CPU 估算：LaMa 512² 1.5–3 s、BiRefNet-lite 4–8 s、SAM vit_b 150–250 s、IC-Light 20–60 s/张；12MP 大图若整图推理（非 ROI）再乘数倍。
- 无下载器：新增模型只能随包（体积↑）或用户手动导入（体验差）。
- 结论：修复类必须「ROI 512² + 后台任务 + 进度/取消」；天空/主体分割控制在 ≤0.5 s；重模型（BiRefNet/SAM/IC-Light）不进交互链路。GPU 决策需要先有 benchmark（与 `backend.rs:3-5` 现状一致）。

### 附：其他风险（非三大）
- 天空分割无干净开源候选（§3.4）→ 需自研/采购。
- 牙齿美白无可商用预训练模型 → 启发式先行。
- MediaPipe Face Landmarker 权重许可待核验 + `.task`(TFLite) 与现有 ONNX/tract 栈不匹配 → 需 tract-tflite 或转换链（旧审计 `docs/AI_ENGINE_V2_PHASE_A_REPORT.md:225-228` 也建议先验证 tract-tflite）。
- 现有 skin 模型 ONNX 为三方转换（`CONVERSION.md:14`），自转复现仍是待办，新模型勿重复此债。

---

## 9. 待核验清单（字段级，施工前清零）

| # | 待核验项 | 核验方式 | 责任方 |
|---|----------|----------|--------|
| 1 | `inpainting_lama_2025jan.onnx` 的 dtype 与输入签名（是否 fp16、是否双输入、shape 是否固定 512²） | 本地 `onnx` 读取或 tract inspect；若 fp16 需重导出 fp32 | 工程 |
| 2 | Places2 训练数据对「商用发行」的实际限制（LaMa/MI-GAN 商用是否需授权） | 法务读 places2.csail.mit.edu 条款 + 上游 issue/邮件 | 法务 |
| 3 | MODNet 训练数据（PPM-100 等）许可 | 论文/仓库/数据页 | 法务+工程 |
| 4 | MediaPipe Face Landmarker 权重许可（Google 未在 .task 内声明） | 官方 model card（developers.google.com 需可访问） | 法务 |
| 5 | DUTS / SA-1B / DIS5K / ADE20K 数据集条款 | 各数据页 | 法务 |
| 6 | SkySeg-ONNX 上游权重来源与训练数据 | 追溯作者/发布者 | 工程 |
| 7 | NVIDIA SegFormer LICENSE 全文的商用条款 | 读 NVlabs/SegFormer LICENSE 全文 | 法务 |
| 8 | ZITS 权重许可、LBM_relighting 许可 | 仓库/HF 卡 | 工程 |
| 9 | 各修复模型在 M 系列 16GB 上 release 实测耗时/内存 | PoC（本审计不重跑） | 工程 |

---

## 10. 附录：本轮许可核验记录（2026-12-01，本地 macOS，走镜像/代理）

| 来源 | 取得内容 | 结论 |
|------|----------|------|
| `api.github.com/repos/<o>/<r>/license` | advimman/lama=Apache-2.0；Picsart-AI-Research/MI-GAN=MIT；DQiaole/ZITS_inpainting=Apache-2.0；facebookresearch/segment-anything=Apache-2.0；facebookresearch/sam2=Apache-2.0；ZhengPeng7/BiRefNet=MIT；xuebinqin/DIS=Apache-2.0；xuebinqin/U-2-Net=Apache-2.0；ZHKKKe/MODNet=Apache-2.0；fenglinglwb/MAT=Other（内容为 CC BY-NC 4.0）；jiupinjia/SkyAR=无 LICENSE；switchablenorms/CelebAMask-HQ=无 LICENSE；ultralytics/ultralytics=AGPL-3.0；PeterL1n/RobustVideoMatting=GPL-3.0；deepinsight/insightface=MIT（模型条款另见 README） | 见 §3/§4 |
| `ghproxy.net` + raw.githubusercontent.com | MI-GAN `LICENSE-WEIGHTS`=MIT（Copyright (c) 2024 Picsart AI Research (PAIR)）；MODNet README 许可段：「code, models, and demos … Apache License 2.0」；CelebAMask-HQ README：「available for non-commercial research purposes only」+「不得…复制/分发衍生数据」；InsightFace model_zoo：「ALL models are available for non-commercial research purposes only」；OpenCV Zoo `models/inpainting_lama/README.md`：「All files in this directory are licensed under Apache License」+ LICENSE 全文 Apache-2.0；NVlabs/SegFormer LICENSE：「NVIDIA Source Code License for SegFormer」（自定义，条款待读全文） | 见 §3 |
| `hf-mirror.com` API（模型卡 license 字段 + 文件树） | `briaai/RMBG-1.4`=other（gated=false，onnx 167MB/fp16 84MB/量化 42MB）；`briaai/RMBG-2.0`=other（gated=auto，fp32 976MB/int8 349MB）；`ZhengPeng7/BiRefNet`=mit（423MB；lite 169MB）；`Xenova/modnet`=apache-2.0（24/12/6MB）；`facebook/sam-vit-base`=apache-2.0（357MB）；`facebook/sam2.1-hiera-tiny`=apache-2.0（148MB）；`IDEA-Research/grounding-dino-tiny`=apache-2.0（657MB）；`lllyasviel/ic-light`=creativeml-openrail-m（3×1639MB）；`jonathandinu/face-parsing`=非商业（CelebAMask-HQ 派生，324MB）；`Xenova/face-parsing`=未声明（324MB/量化 85MB）；`nvidia/segformer-b0-finetuned-ade-512-512`=other（14MB，指向 NVlabs/SegFormer LICENSE）；`opencv/inpainting_lama`=未声明（88MB）；`Carve/LaMa-ONNX`=apache-2.0（fp32 198MB，固定 512²，opset 17）；`bukuroo/SkySeg-ONNX`=mit（167MB，provenance 不明）；`anyisalin/migan-onnx`=未声明（26MB） | 见 §3 |
| Google Cloud Storage（weights HEAD/元数据） | MediaPipe Face Landmarker `.task` 存在，`Content-Length: 3,758,596`；MediaPipe Selfie Multiclass 官方 TFLite 16,371,837 B（SHA256 `c6748b12…`，已登记）；官方 Places2 站点可访问（「academic research and education purposes」原文） | 见 §1/§3 |
| 不可达（因此未核验） | `huggingface.co` 直连、`raw.githubusercontent.com` 直连、`developers.google.com`（MediaPipe 文档域）、`github.com` 网页；旧会话 `docs/AI_ENGINE_V2_PHASE_A_REPORT.md:208-214` 中 Face Landmarker/BiSeNet/Pose「三待核验」结论本轮**部分被镜像核验覆盖**（BiSeNet 系确认 Data 非商用；Face Landmarker 权重许可仍待核验） | — |

> 未核验 ≠ 可商用；本文件所有「待核验」字段在施工评审时不得默认通过。
