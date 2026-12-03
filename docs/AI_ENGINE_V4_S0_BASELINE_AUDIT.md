# LUMI RETOUCH · AI 引擎 V4 S0 基线审计

> 审计基线：仓库 HEAD `182b0e2`（S0 开始前的工程状态）
> 审计方式：只读代码 + 现有文档交叉核对；事实均带 `文件:行号`。
> 配套证据：`upstream/work/lumi-audit/REPORT.md`（573 行，本轮 S0 并行任务 task-4 产物）。
> 旧 `docs/` 中的性能数字一律视为 **HISTORICAL（旧引擎数据）**，不能当本引擎基线使用。

---

## 0. 结论摘要

1. **工程主体健康、可扩展**：全链路只有一种像素格式 `Image16 = ImageBuffer<Rgba<u16>, Vec<u16>>`（`src-tauri/src/image_engine/buffer.rs:10`），只有一条渲染主链 `pipeline::render_with_report`（`src-tauri/src/image_engine/pipeline.rs:125`），预览与导出共用同一函数、只差输入尺寸（`pipeline.rs:102-104`）。本轮移植必须保住这两条护栏。
2. **感知抽象已就位、缺的是模型**：`FaceProvider` trait（`src-tauri/src/face_intelligence/provider.rs:128`）、`FaceFrame.dense` / `level3` 占位字段（`src-tauri/src/face_intelligence/face_frame.rs:20-38`）、`DenseFace` / `FaceMesh` 类型、`model_registry` 的 6 类任务枚举（`src-tauri/src/ai_engine/model_registry/spec.rs:18`，含 `FaceLandmark` / `BodyPose` / `SubjectSegment`）都已存在；但 478 点人脸、33 点姿态、BiRefNet 人物分割全部缺失或禁用。
3. **现有 MediaPipe Selfie Multiclass 是真实推理**（`src-tauri/resources/models/skin/selfie_multiclass_256x256.onnx`，tract-onnx CPU，`src-tauri/src/ai_engine/skin_segmentation/onnx.rs:156`），但它是自拍 6 类粗分割；代码注释自己写明了诚实边界：「不是整图语义分割」「不得声称这是 BiRefNet 级抠图」（`onnx.rs:254-258`）。
4. **ONNX Runtime 完全不存在**：唯一推理后端是 `tract-onnx 0.23`（CPU，`src-tauri/Cargo.toml`）；`ai_engine/inference/gpu_stub.rs:24-27` 只是占位。ORT + CoreML 是全新基建（S0 runtime 任务已并行验证，见 `upstream/work/runtime/REPORT.md`）。
5. **现有 GPU 引擎是真实 wgpu 实现，但从未进入渲染路径**：`gpu/mod.rs` 的 `exposure_with_fallback` / `curve_with_fallback` 只被自身测试调用（`src-tauri/src/gpu/mod.rs:298,303`），pipeline/retouch 零引用（`docs/AI_ENGINE_V2_AUDIT.md:158` 同结论）。GPUPixel 的接入是「新建 GPU 处理链并接进管线」，不是复用现有链路。
6. **旧算法无继续调参价值；按 2026-12-04 淘汰令，新引擎同阶段接管后直接删除旧实现**：旧文档已记录祛痘只修 26–30px、瘦脸位移 3.6–4.9% 且被质量门腰斩、`over_smooth_risk` 恒 0、高频抹掉 50%（`docs/AI_ENGINE_V2_AUDIT.md:140-180`）。旧模块的 ROI / 蒙版 / 进度 / 报告 / 参数**契约**是资产（保留），旧**算法实现**不再保留 fallback/feature flag：每个 S 阶段「接管正式入口 + 同批删除旧实现」，git tag 作回滚依据。执行台账见 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md`。
7. **不可破坏能力**：色彩管理（ICC / CMYK / 软打样）、EXIF 方向与 16-bit 导出、预览/导出一致性测试、`MaskBuffer` 蒙版基础设施、`.lumi` 项目兼容（PROJECT_VERSION=3）、非破坏编辑 / undo。详见 §4。
8. **最大风险不在算法**：① 16GB × 40MP 显存/内存峰值；② GPUPixel 是 OpenGL/GLSL，macOS 上必须决定「CGL 离屏」还是「WGSL 重写」；③ 新增 C++ / ORT 后的构建、签名、公证与分发。详见 §6。

---

## 1. 架构与调用链

### 1.1 分层

```
src/ (React 19 + TS)
  App.tsx                        工作区壳、导入/导出/项目恢复
  state/editorStore.ts           照片/参数/渲染缓存/撤销
  state/params.ts                前端参数真源（与 Rust 结构镜像）
  hooks/usePreviewRenderer.ts    预览调度（70ms 防抖 / 1200→3200 双档）
  lib/backend.ts                 唯一 Tauri invoke 边界
        │ invoke("render_preview" | "export_image" | "detect_faces" | ...)
        ▼
src-tauri/src/commands/          22 个命令模块（薄适配层）
        ▼
src-tauri/src/image_engine/      管线 / 参数 / 解码 / 导出 / 项目 / 预览 / 历史
src-tauri/src/ai_engine/         perception / skin_segmentation / retouch / body /
                                 face_reshape / segmentation / model_registry / inference
src-tauri/src/face_intelligence/ FaceProvider 抽象（YuNet / Apple Vision / ONNX 占位）
src-tauri/src/color_management/  lcms2 色彩引擎
src-tauri/src/gpu/               wgpu 30 曝光/曲线算子（未接入管线）
```

### 1.2 真实调用链（打开 → 预览 → 导出）

```
[导入]
App.tsx:158 handleImport → lib/backend.ts:73 pickImages → commands/library.rs:79 pick_images
→ backend.ts:78 loadImages → commands/library.rs:98 load_images
  → state.rs:68 ImageCache::load → decoder.rs:67 decode
      · EXIF 方向（decoder.rs:99-105）
      · ICC 内嵌 → sRGB（decoder.rs:126-135，color_management/transform.rs:41）
      · 像素上限 1.2 亿（buffer.rs:75-83）
  → preview.rs:19 build_preview(1800)

[人脸检测]
analysis.ts:25 / App.tsx:353 → backend.ts:295 detect_faces → commands/faces.rs:53
  → ai/face.rs:189 FaceEngine::detect（tract-onnx YuNet）
  → ai/postprocess.rs:89 nms / :121 decode_all
  → state.rs:183 FaceRepository::store（5 点归一化坐标 + 稳定 uuid，渲染阶段不重复检测）

[参数编辑 → 预览]
usePreviewRenderer.ts:104 setTimeout(70ms)
  → commands/render.rs:186 render_preview（取消旧任务 :29-48 / RenderCache 命中）
      → cache.load → base = max_edge>1800 ? full : preview
      → pipeline::render_with_report（render.rs:247）
          → params.clamped()；params.is_neutral 直返原图（pipeline.rs:136）
          → 修复 → 人物蒙版（pipeline.rs:182-206）→ 皮肤分割 0.24（:305）→ 塑形 0.52
          → 补光 0.51 / 调色 0.60 / 导出前伪影扫描
      → 返回（Image16, PipelineReport）

[导出]
commands/render.rs:332 export_image → 原分辨率重渲染
  → artifact::scan_scaled_with_displacement（artifact.rs:118）1800px 等效口径复扫（render.rs:419）
  → color_management::to_output 回嵌 ICC（export.rs:132-160）→ 原子写出（export.rs:123-191）
```

---

## 2. 现有模型与运行时

### 2.1 随包模型（`src-tauri/tauri.conf.json:49-56` 打包清单）

| 模型 | 文件 | 体积 | SHA256 | 许可 | 现状 |
|---|---|---|---|---|---|
| YuNet 2023mar | `src-tauri/resources/models/yunet/face_detection_yunet_2023mar.onnx` | 232,589 B | `8f2383e4…552fa4` | MIT，训练数据条款 Unverified | 真实使用：5 点检测 |
| MediaPipe Selfie Multiclass 256 | `src-tauri/resources/models/skin/selfie_multiclass_256x256.onnx` | 16,453,400 B | `485774fe…07587` | Apache-2.0，训练数据条款 Unverified | 真实使用：6 类逐像素 logits |
| Selfie 官方 tflite（仅登记来源） | 不随包 | 16,371,837 B | `c6748b12…07e0e0` | Apache-2.0 | 由 tf2onnx 1.16.1 / opset13 转换 |
| BiSeNet 19 类 | `resources/models/face_parser/faceparser.onnx` | 53,201,152 B | `345f7ced…0740ee` | **不可随包商用**，用户自备 | 可选增强，缺失自动降级 |

> 新增随包权重必须同时改 `tauri.conf.json` 的 resources 与 `model_registry/builtin.rs`，否则打包后 `locate()` 永远返回 None（`builtin.rs` 头部注释 R8 风险）。

### 2.2 注册与校验链

`ModelSpec`（`model_registry/spec.rs:124`）→ `snapshot()`（`model_registry/mod.rs:189`）→ `check_at`（体积/SHA256/格式，`verify.rs:37`）→ `license::gate`（三字段权重/训练数据/商用闸门，`license.rs:181`）→ `locate`（`locate.rs:21`）。
`ModelTask` 6 类（`spec.rs:18`）；`ModelFormat` 目前只有 `Onnx`（`spec.rs:50`）——MediaPipe 的 `.task` / `.tflite` 原生格式与新模型格式需要扩展或统一转 ONNX（S1/S2 决策项）。

### 2.3 推理后端

- 唯一后端：`tract-onnx 0.23` CPU（`ai_engine/inference/cpu_tract.rs:210`），统一张量 IO（`tensor.rs:127/:271`）与 11 类 `InferenceError`（`error.rs:33`）。
- `gpu_stub.rs:24-27`：GPU 推理**不存在**，只是占位（注释明确 `crate::gpu::ComputeEngine` 是图像算子）。
- 当前没有任何 ORT / CoreML 代码或依赖。

### 2.4 感知能力真/假/缺

| 能力 | 现状 | 证据 |
|---|---|---|
| 5 点人脸检测 | ✅ 真实（YuNet） | `ai/face.rs:189` |
| 6 类皮肤/头发/衣服分割 | ✅ 真实（Selfie ONNX，ROI + 整图两种用法） | `skin_segmentation/onnx.rs:156`、`perception/full_parsing.rs:252` |
| 人脸 19 类分区 | △ 可选（BiSeNet 用户自备） | `perception/face_parsing.rs:94-127` |
| 478 点 / iris / blendshapes | ❌ 无权重、无 Provider | `face_reshape/landmarker.rs:136`、`face_intelligence/providers/onnx.rs:347` |
| 33 点姿态 | ❌ 无 | `body/pose.rs:27` |
| 人物/前景 alpha（BiRefNet 级） | ❌ 无；整图人物用自拍模型近似 | `segmentation/mod.rs:157-200` |
| 天空 / 牙齿 / 通用物体分割 | ❌ 无（禁止 HSV/椭圆冒充） | `segmentation/engine.rs:116-153` |

---

## 3. 旧算法清单与处置

> 本表为 S0 初版盘点；「处置」列已按 2026-12-04《旧技术淘汰要求》升级：**不再保留任何旧算法 fallback / feature flag，新引擎在指定阶段接管正式入口时同批删除旧实现**（含旧测试断言）。逐项行号、行数、删除前置条件见 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md` §2.2。

| # | 模块 | 文件:行号 | 现做什么 | 任务书替代者 | 处置（升级后） |
|---|---|---|---|---|---|
| 1 | 磨皮主引擎 | `retouch/skin_engine.rs:57` | 自研频率分离 + 引导滤波 + 纹理保护 + 下采样双边网格 | Bilateral Skin Smoothing | S3 同入口换内核，旧文件删除 |
| 2 | 自研双边网格 | `retouch/bilateral_grid.rs:117` | 手写 splat/blur/slice（实验性质） | BSS multi-scale grid | S3 随 #1 删除 |
| 3 | 旧引导平滑 | `retouch/smoothing.rs:13` | 早期 guided filter（已被 #1 取代） | 同上 | ✅ 死代码本轮已删（−158 行）；剩余 `line_smoothing` 随 S4 删除 |
| 4 | 祛斑 | `retouch/blemish.rs:82` | 阈值 + 邻域修复（只修 26–30px） | 6 类/19 类分区 + 新皮肤概率图驱动重写 | S3 重写后删除旧实现 |
| 5 | 肤色/匀肤 | `retouch/tone.rs:14`、`neutral_gray.rs` | LAB 均值牵引 + 限幅 | GPUPixel 美颜 + 新蒙版 | S2 接管后删除 |
| 6 | 牙齿美白 | `retouch/teeth.rs:257` | 几何带 + 门限 | 478 点唇部 polygon | S4 接管后删除 |
| 7 | 眼周 | `retouch/eyes.rs:18` | 几何椭圆 | 478 点眼部轮廓 | S4 接管后删除 |
| 8 | 频率分离 | `retouch/frequency.rs:20,76,131,190` | split/even/recombine | BSS 细节层 | S3 后仅留新代码引用，其余删除 |
| 9 | 瘦脸 | `face_reshape/mod.rs:195`、`landmarker.rs:83`、`face_mesh.rs:196`、`warp.rs:27` | YuNet 5 点 + 几何模板 + 三角网格 warp | 478 点 | S4 接管后删除旧 5 点/模板/warp |
| 10 | 瘦身 | `body/mod.rs:91`、`body/ai_slim.rs:26`、`body/one_click.rs:54` | 手绘蒙版 + 轮廓行分析 + 网格 warp | BiRefNet alpha + Pose 33 点 | S5 接管后删除旧分析/一键 |
| 11 | 姿态 | `body/pose.rs:27` | 常量禁用 | Pose Landmarker | S1 替换并删除 Disabled 占位 |
| 12 | 稠密关键点 | `face_reshape/landmarker.rs:136`、`face_intelligence/providers/onnx.rs:36` | 禁用/无权重 | Face Landmarker | S1 新增 Provider 并删除伪实现 |
| 13 | 人物分割 | `segmentation/inference.rs:11-35`、`segmentation/model.rs:36-75` | 无权重，手绘 / 自拍近似 | BiRefNet | S1 接管 `build_auto_subject_mask` 后删除占位 |
| 14 | 人脸分区 | `perception/face_parsing.rs`、`skin_segmentation/mod.rs:85/:112` | BiSeNet 可选 | Selfie 6 类 / 新分割 | S1 重写概率融合后删除旧 tract 路径 |
| 15 | 一键配方 | `retouch/quality_gate.rs`、`retouch/adaptive.rs`、`commands/analysis.rs:65` | 旧三档配方 | 新参数体系 | S6 删除旧配方值，保留报告结构 |
| 16 | 旧 GPU | `src-tauri/src/gpu/*` | wgpu 曝光/曲线（未接管线） | GPUPixel | S2 决策：采用则改造进管线，否则删除（不留 dead code） |

---

## 4. 不可破坏能力（重构禁区）

| 能力 | 证据位置 |
|---|---|
| 16-bit RGBA 单一像素模型 | `image_engine/buffer.rs:1-12` |
| ICC 输入/输出、CMYK、软打样 | `decoder.rs:126-135`、`color_management/transform.rs:29,41,64`、`export.rs:132-160` |
| EXIF 方向、16-bit 导出、原子写、拒绝覆盖原图 | `decoder.rs:95-120`、`export.rs:123-191` |
| 预览/导出同管线 + 一致性护栏 | `pipeline.rs:125`、`tests/core_preview_export_consistency.rs`、`tests/render_consistency.rs` |
| 蒙版基础设施 | `ai_engine/mask/mod.rs:23`（`MaskBuffer` 30+ 算子）、`perception/mask.rs:16` |
| 参数系统 + 旧项目兼容 | `image_engine/params.rs:1257`（`EditParams`，`extra: BTreeMap` flatten）、`project.rs:14`（PROJECT_VERSION=3） |
| 非破坏编辑 / undo / changeset / 自动保存 | `image_engine/history.rs`、`changeset.rs`、`commands/project.rs:146/:212` |
| 取消/进度语义 | `image_engine/cancel.rs`、`pipeline.rs:36-58` |
| 内存/尺寸护栏 | `buffer.rs:75-83`、`memory.rs:11-29` |
| 模型许可闸门 | `model_registry/license.rs:181`、`tests/model_license_guard.rs` |

---

## 5. 集成缝位（新模块接在哪）

### 5.1 像素与色彩
- 全部阶段输入输出 `&Image16`（sRGB 16-bit），颜色变换只允许走 `color_management`；不允许引入第二像素格式（mask 走 `MaskBuffer` f32 alpha）。
- GPU 阶段若走 wgpu：沿用 `RgbaF32Image`/storage buffer 或统一 `Rgba16Float`，必须在 CPU 参考实现和 GPU 实现之间做偏差测试（建议 ≤1/255）。

### 5.2 区域/几何容器（不要新造第五套）
| 数据 | 承载 |
|---|---|
| BiRefNet 人物 alpha / Pose mask | `MaskBuffer`（`ai_engine/mask/mod.rs:23`） |
| 单类分割概率（6 类） | `Mask`（`perception/mask.rs:16`）或现有 `Parsing`（`perception/human_parsing.rs:29`） |
| 皮肤蒙版 | `SkinMask`（`skin_segmentation/mod.rs:32-41`） |
| 478 点 | `FaceFrame.dense: Option<DenseFace>`（`face_frame.rs:20-38`）+ `FaceProvider`（`face_intelligence/provider.rs:128`） |
| 33 点姿态 | 新增 `PoseFrame`（见下） |

建议新增（草案，仅接口）：
```rust
pub struct PoseFrame {
    pub landmarks: [NormPoint; 33],
    pub visibility: [f32; 33],
    pub world_landmarks: Option<[[f32; 3]; 33]>,
    pub segmentation: Option<Mask>,
    pub fingerprint: [u8; 32],
}
pub trait PoseProvider: Send + Sync {
    fn id(&self) -> &str;
    fn available(&self) -> bool;
    fn detect(&self, image: &Image16, cancel: &CancelToken) -> AppResult<Option<PoseFrame>>;
}
pub fn face_mesh_from_dense(dense: &DenseFace, geometry: &FaceGeometry,
                            width: u32, height: u32) -> AppResult<FaceMesh>;
```

### 5.3 管线阶段顺序（唯一插入点 `pipeline.rs:125`）
- S2 感知（478/33/6 类）→ 皮肤分割 0.24（`pipeline.rs:305`）之前/并列，结果缓存复用；
- S3 BiRefNet 人物 alpha → 替换人物蒙版 0.02（`pipeline.rs:182-206`）的 `build_auto_subject_mask`（手绘优先保留）；
- S4 GPUPixel 美颜/滤镜 → 塑形 0.52 / 补光 0.51 / 调色 0.60 一带；
- S5 BSS 磨皮 → 替换 `apply_face_retouch` 内核（`pipeline.rs:662`）。
- 新阶段不得读 `RenderTarget` 切换算法，只能通过归一化坐标/尺寸自适应；不得破坏单调进度（`pipeline.rs:36-58`）。

### 5.4 参数系统扩展
1. `params.rs` 新 struct + `EditParams` 字段 + `Default` + `clamped()`（必须 `#[serde(default)]`）；
2. `src/state/params.ts:711` 镜像 + `defaultParams()` + `paramGroups.ts:21/36`;
3. `editorStore.ts:190` `RenderedPreview` 增报告字段；
4. 新命令 → `lib.rs` invoke_handler + `backend.ts`；
5. 结构变化 → `project.rs` 升 `PROJECT_VERSION` + 迁移函数（旧 `.lumi` 必须可开）。

### 5.5 C/C++ 与 Rust 边界（GPUPixel 三条路线）
- **A（S4 先做 PoC）**：`src-tauri/native/gpupixel/` vendor + `gpupixel-capi/` C ABI 静态库，`build.rs` 编 CMake/clang++，`mod ffi` 收敛 unsafe。
- **B（推荐终态）**：GLSL → WGSL，接入 `src-tauri/src/gpu/`，无 C++ 依赖，签名/公证/universal2 风险归零。
- **C（不推荐）**：C++ 接管整图处理，与 Image16/项目体系冲突。
- ORT 建议：`ort` crate 或官方 C API，实现既有 `InferenceBackend`（`inference/backend.rs:142`）。按淘汰令**不保留 `cpu_tract.rs` 回退**：ORT 对同一模型做一次性 A/B 一致后即删除 tract 加载器与依赖（S1），失败必须明确报错。

### 5.6 模型随包与许可
- 单一真源：`tauri.conf.json:49-56` + `builtin.rs` + `THIRD_PARTY_LICENSES.md` + `tests/model_license_guard.rs`；
- BiRefNet 权重 444MB（通用）/885MB（portrait）/177MB（lite），随包会让 dmg 涨 5–40×；
- 许可闸门三字段（权重/训练数据/商用）缺一必须 `Unverified`，不得默认 Allowed（`license.rs:181`）。

---

## 6. 风险清单

| 风险 | 证据 | 缓解 |
|---|---|---|
| 40MP 全分辨率导出内存 | `docs/AI_ENGINE_V2_ACCEPTANCE_REPORT.md:54`（debug swap 7.7/8GB、38.9MP RSS 3.24GB，`SKIN_ENGINE_V3_PERFORMANCE.md:65`）；release 40MP 未测（`AI_ENGINE_V2_ACCEPTANCE_REPORT.md:385`） | 蒙版/概率图 512–1024px 算后边缘细化上采；分块滤波；S7 补 40MP release 基准 |
| 交互预览卡顿 | `usePreviewRenderer.ts:104`（70ms 防抖）；478 点/BiRefNet 若每次重跑必卡 | 感知结果内容指纹缓存（`perception/cache.rs`、`full_parsing.rs:115`） |
| 旧数字被误当基线 | §2.4 旧数据均为旧引擎 | S1 起用 `cargo test --release` + 真实照片重测 |
| 构建/分发 | `target` 39G；`build.rs` 只编 `.m`；无 CI 公证脚本（未验证） | ORT/C++ 独立 crate；静态链接；S7 出发布清单 |
| 测试迁移 | 86 个集成测试，约 40 个引用旧 API | 每阶段「接管 → 同批删除旧实现/旧断言 → 新增替代验收」；不保留旧行为快照 |
| 预览/导出一致性 | 新阶段若分辨率相关必须声明偏差 | `render_consistency`/`core_preview_export_consistency` 加新阶段版本 |

---

## 7. S1–S7 建议路线（与任务书阶段对齐）

- **S0（本轮）**：上游审计、真实编译/推理、许可、模型 SHA、现状审计、S1 方案。不修改旧引擎。
- **S1**：运行时底座——ORT + CoreML EP（`ai_engine/runtime/`：model_manager / onnx_runtime / coreml_runtime / device_manager / model_integrity）+ 模型治理（版本/SHA256/缓存/失败明确报错）；`ort_backend.rs` 实现既有 `InferenceBackend`；CPU fallback 保留 tract。
- **S2**：感知层——Face Landmarker 478 + Pose 33 + Selfie 6 类（真实模型，置信度输出，多脸/侧脸降级）；接入 `FaceProvider` / `PoseProvider`，填 `FaceFrame.dense`。
- **S3**：BiRefNet 人物 alpha（1024 输入 → 原分辨率边缘细化；禁止直接放大蒙版用于形变）；替换 `build_auto_subject_mask` 数据源，手绘优先保留。
- **S4**：GPUPixel 移植——C ABI PoC（路线 A）拿真实输出做黄金样本，再评估 WGSL 重写（路线 B）；美颜/脸型/滤镜接入管线。
- **S5**：Bilateral Skin Smoothing Rust 移植——`ai_engine/beauty/`（bilateral grid / detail / texture / recombine），替换旧磨皮内核，SkinMask 契约不变；三档强度、16-bit、纹理保护验收。
- **S6**：瘦脸/瘦身二次开发——478 点几何、33 点 + BiRefNet + 6 类共同约束的局部形变，五官/衣物/背景保护。
- **S7**：整合一键精修（自动分析/参数/手动/开关/实时预览/高清导出）、质量盲测、旧模块清理、性能与打包门禁。

> 每个 S 阶段结束门槛：`cargo test` 绿（新阶段有对应测试）+ 真实照片前后对比 + 旧实现已同批删除（git tag 回滚，不保留开关）+ 删除报告落 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md`。
>
> 注：本文件 §7 的 S 阶段编号为 S0 初版草案；**权威阶段划分以 `docs/UPSTREAM_PROJECT_AUDIT.md` §6/§7 与 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md` §3 为准**（S1 运行时+感知层合并，S2 GPUPixel，S3 BSS，S4 瘦脸，S5 瘦身，S6 整合，S7 终验）。
