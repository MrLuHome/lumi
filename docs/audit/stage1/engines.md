# 阶段 1 施工前审计：蒙版 / 分割 / 图像修复底座

- 仓库：`/Users/lu/Documents/lumi人像`（Rust + Tauri + React，macOS）
- HEAD：`7e792a35a8c17b77f81c44840331ee89414f7825`（`test(perf): 阶段5 release 实测与取消及时性`）
- 审计性质：只读（本文件为唯一新增文件）；未修改任何代码，未执行 `cargo test`（凡依赖运行时结果处标注「待核验」）
- 方法：`read` 精读 + 全仓 `grep` 取证（含 `inpaint/LaMa/diffusion/poisson/patchmatch/形态学` 等关键词搜索）+ 交叉核对既有文档 `docs/AI_ENGINE_V2_AUDIT.md`（其基准 HEAD 为 `20adf0b`，早于当前 HEAD，部分结论已过时，本文以当前代码为准）
- 证据口径：`路径:行号` 均为当前 HEAD 实际行号；「✅」= 有真实代码路径可证，「⚠️」= 可用但能力受限，「❌」= 不存在，「🕓」= 待核验

---

## 0. 结论摘要（先看这三句）

1. **蒙版层有"零件"、没有"引擎"**：仓库里并存 4 组互不兼容的 alpha 容器（`perception::Mask`、`SkinMask`、`SubjectMask`、`geometry::ProtectionMask`）以及 `Parsing` 的 6 张类概率图；通用运算只有羽化/并集/排除，**没有腐蚀、膨胀、距离变换、连通域、掩膜布尔组合，也没有蒙版自身的质量指标**。皮肤蒙版是唯一的"语义 + 几何双路径"蒙版，其余蒙版都是手绘或保护用途。
2. **分割层真实可用的只有 2 个模型**：YuNet 5 点人脸检测 + MediaPipe Selfie Multiclass 6 类语义分割；且 6 类分割**只在单张人脸 bbox×1.5 的方形裁剪内推理**（`src-tauri/src/ai_engine/skin_segmentation/onnx.rs:198`、`src-tauri/src/ai_engine/perception/human_parsing.rs:115`），因此能力上限是"一张脸的皮肤/头发/衣服/背景概率"，**不是全图分割**；天空、牙齿、物体、人体姿态、Face Parsing、全图人像/人体分割全部缺失。Apple Vision 稠密关键点是真实系统推理，但默认被 LEVEL 3 门控锁定，且只接在塑形（reshape）上，不进美肤管线。
3. **图像修复（inpainting）为零**：无模型、无接口、无参数、无管线阶段、无降级策略；祛痘（`ai_engine/retouch/blemish.rs`）是"皮肤蒙版内的大尺度低通 RGB 基底颜色填充 + 羽化"，不是结构感知/纹理合成的 inpaint，无法承担去路人、祛纹身、去胡渣、消除穿帮这类"大面积 + 有结构"的修复。

---

## 1. 能力总览矩阵

| 能力 | 现状 | 实现/入口 | 关键证据 | 对阶段 2 的影响 |
|---|---|---|---|---|
| 皮肤蒙版生成 | ✅ 双路径（ONNX 语义 + 几何阈值回退） | `skin_segmentation` + `perception` | `skin_segmentation/mod.rs:72` | 只能覆盖"人脸附近"，皮肤以外的目标不支持 |
| 蒙版羽化 | ✅ 3 处实现 | `Mask::feathered` / `finalize_mask` / `refine_alpha` | `perception/mask.rs:155`、`skin_segmentation/mod.rs:273`、`segmentation/refinement.rs:14` | 可直接复用 |
| 蒙版腐蚀/膨胀/形态学 | ❌ | — | 仅 `alpha.rs:81 remap` 阈值重映射可近似收缩/扩张，非形态学 | 修复边缘、去残留、保护带需要自行补 |
| 蒙版布尔/合并 | ⚠️ 只有逐像素 max（union）与 a·(1−b)（exclude） | `perception/mask.rs:213`、`:229` | 要求同几何，无 intersect/subtract 通用实现 | 去路人需要"人物 ∪ 物体 − 保护"多掩膜组合 |
| 蒙版手绘 | ✅ 两套（皮肤 ManualMask、人物 SubjectMask 4 种笔触） | `params.rs:236`、`params.rs:519/554`、`segmentation/manual.rs:62` | 前端 `SubjectMaskPanel.tsx`、`CanvasStage.tsx` | 新工具可直接套 UI/数据模板 |
| 蒙版质量检测 | ❌ 无（只有皮肤覆盖率与 warnings） | `commands/beauty.rs` MaskPreview.skin_ratio | `commands/beauty.rs:158-200` | 修复后残留/糊化需要新建质检 |
| 人脸检测（5 点） | ✅ 真实推理（随包） | `src-tauri/src/ai/face.rs` + YuNet | `resources/models/yunet/…onnx`、`model_registry/builtin.rs:45` | 只能定位人脸，不能定位路人/物体 |
| 6 类语义分割 | ⚠️ 真实推理，但仅单脸 ROI、256×256 | `perception/human_parsing.rs:115` | `onnx.rs:198`（build_crop）、`human_parsing.rs:29` | 不能做全图/多人/多物体分割 |
| 稠密关键点（478/多点） | ⚠️ Apple Vision 真实推理，默认锁定 | `face_intelligence` + LEVEL 3 门控 | `providers/apple_vision.rs:86-137`、`quality.rs:433-460` | 与阶段 2 目标关联弱，仅塑形使用 |
| Face Parsing / 人脸 matting | ❌ | — | `perception/mod.rs:9-14` 能力表、`capability.rs:45-59` 默认 false | 去胡渣（唇周/下颌）缺少精细人脸语义 |
| 全图人像/人体分割 | ❌（AI 分割接口存在但禁用，实际只有手绘） | `segmentation/mod.rs:117` | 原因文案见 `segmentation/mod.rs:117` 内 | **去路人的第一缺口** |
| 背景/天空/牙齿/物体分割 | ❌（`background` 只做背景替换，不做分割） | `background/mod.rs:31` | 全仓 grep `sky/teeth/天空/牙齿` 仅命中保护注释（`face_reshape/face_mesh.rs:163`） | 天空、牙齿、物体都需要新模型 |
| 人体姿态 | ❌（禁用占位） | `body/pose.rs:27` | 轮廓来自逐行扫描 `body/landmarks.rs:1-5` | 无法用姿态定位手/手臂/腿部穿帮 |
| Inpainting / 局部修复 | ❌ | — | 全仓无 inpaint/LaMa/diffusion/poisson/patchmatch 实现；`docs/AI_ENGINE_V2_AUDIT.md:128` 亦记为未实现 | **阶段 2 的核心新建能力** |
| Inpaint 接口/降级/缓存 | ❌ | — | 无统一降级策略（只有皮肤 ONNX→几何回退这一例） | 需先定义 |
| 局部操作框架 | ⚠️ 存在"位移场 + 保护蒙版"框架，非像素补洞 | `face_reshape/geometry` | `geometry/types.rs:114`、`geometry/merge.rs:31`、`geometry/protection.rs:121` | 可借鉴保护/合成思路，不能直接复用于 inpaint |
| GPU 渲染/推理 | ❌ 未接入（wgpu 仅状态与 benchmark） | `gpu/mod.rs:45` | 管线/推理无 GPU 调用；`inference/gpu_stub.rs:33` | 阶段 2 只能先按 CPU 设计 |
| 管线扩展点 | ⚠️ 线性手工接线，无阶段注册机制 | `image_engine/pipeline.rs:103` | 新增阶段需改多处（见 §5.2/§5.5） | 施工前先明确插点与参数契约 |

---

## 2. 蒙版能力

### 2.1 四组数据结构对照

| 类型 | 位置 | 坐标/尺寸 | 已有运算 | 序列化 | 主要消费方 |
|---|---|---|---|---|---|
| `Mask`（唯一偏通用） | `src-tauri/src/ai_engine/perception/mask.rs:16` | 全图坐标 + ROI（`x0,y0,width,height`），`alpha: Vec<f32>` | `empty/full/from_alpha/at/at_local/iter/active_pixels/mean_alpha/coverage/scaled/clamped/feathered/union/exclude/to_full/from_full`（`:27-292`） | 无 | `Parsing` 6 类图、`ProtectionMask::from_alpha` |
| `SkinMask`（皮肤专用） | `src-tauri/src/ai_engine/skin_segmentation/mod.rs:24` | 人脸包围盒局部坐标 + `alpha: Vec<f32>` | 仅 `at`（:34）、`iter`（:47）、`active_pixels`（:55）、`mean_alpha`（:59） | 无 | 美肤链、`blemish`、`skin_engine`、`lip_exclusion`、`preview_skin_mask` |
| `SubjectMask`（人物手绘） | `src-tauri/src/ai_engine/segmentation/mod.rs:23` | 全图 alpha + `source/model_version/confidence` | `empty/coverage/edge_ratio/is_empty/inverted/sample/to_image16`（:32-85） | 无（由 `SubjectMaskParams` 参数重建） | 背景替换、身材调整、合成 |
| `ProtectionMask`（保护层） | `src-tauri/src/geometry/protection.rs:16` | 全图 alpha，1=可动、0=锁定 | `full_allow/full_block/from_alpha/is_empty/at/intersect`；层合成 `compose_protection`（:121）、`apply_to_delta`（:142）、`mask_from_blocked_rects`（:150） | 无 | 几何变形、身材保护 |
| `Parsing`（6 张类图） | `src-tauri/src/ai_engine/perception/human_parsing.rs:29` | 6 个 `Mask` + `confidence` | `skin()`（:59，p2+p3）、`non_skin_protection()`（:72）、`coverage_report()`（:85，仅测试参考） | 进程内缓存 | 皮肤蒙版、身材保护（`body/protection.rs:89-103`） |

**判定：不存在通用 Mask Engine。** 证据：
- 三套 alpha 容器无互转函数（全仓 grep 无 `impl From<SkinMask>/From<SubjectMask>/Mask::from(…)`；`persistence.rs` 只序列化参数不序列化蒙版）。
- `Mask` 有 `union/exclude/feathered`，但 `SkinMask`/`SubjectMask` 不继承这些运算；`SkinMask` 连 `to_full` 都没有。
- 通用层**没有**腐蚀/膨胀/距离变换/连通域/掩膜交集/形态学开闭；`segmentation/alpha.rs:81 remap` 只是把 0..1 值重映射（配合 `box_blur` 可近似收缩/扩张，但不是形态学）。
- 蒙版质量指标不存在；`human_parsing.rs:85 coverage_report` 仅自测用，`commands/beauty.rs` 只回传 `skin_ratio`。

### 2.2 蒙版生成：皮肤蒙版（唯一"语义 + 几何"双路径）

- 入口 `build_skin_mask(image, &FaceFrame, &ManualMask)`：`src-tauri/src/ai_engine/skin_segmentation/mod.rs:72`。
- 模型可用（`onnx::load().is_some()`）→ `perception::parse_cached`（:80）→ `skin_mask_from_parsing`（:95）；失败或模型不可用 → `build_mask_from_geometry`（:125）。
- `parse_cached`（`perception/mod.rs:32`）是唯一感知入口，命中缓存不重跑 ONNX。
- 几何路径（:181 `geometry_alpha`）：5 点关键点建脸坐标系 → 面部椭圆 `(u/0.92)² + (v/1.58)² ≤ 1` → 颈部带 `v∈(1.28, 2.35)` 权重 0.55 → 五官保护椭圆（眼/眉/嘴/鼻）→ YCbCr 肤色似然降权 → 高光削减（≤0.5）。
- ROI：`face_bbox`（:146）以 `eye_distance` 为尺度，`from_local(-0.98,-1.62)~(0.98,2.35)`，margin = d×0.35。
- 融合：`onnx::fuse_alpha`（`onnx.rs:443`）→ `finalize_mask`（:273）。
- `finalize_mask` 做的事：自动羽化半径 `clamp(d×0.020, 1, 24)` px（box blur，O(w·h) 可分离）→ 手绘笔触叠加/擦除 → invert → 软清除（α≤0.05→0；0.05..0.16 smoothstep）→ ROI 边界 2px ramp，避免硬边。
- 五官保护：`feature_protection`（:382，pub，供 `blemish`/`lip_exclusion` 复用）。
- 多脸归属：`apply_ownership`（:556）把重叠皮肤蒙版按最近脸中心分配。
- 可视化：`visualization`（:596），`commands/beauty.rs:preview_skin_mask` 用同一构建函数生成叠加图。

**6 类语义解析的推理几何（关键限制）**：`onnx.rs:198 build_crop` 取人脸 bbox 较长边 ×1.5 的方形裁剪 → 三角插值缩放到 256×256 → `run_segmentation`（:234）输入 `[1,3,256,256]` RGB `[-1,1]`；`softmax_classes`（:374）按 NCHW 索引 6×256×256；`class_alpha_roi` 映射回 ROI。`human_parsing.rs:115 parse` 只接受**单个 `FaceGeometry`**，因此：
- 画面中**第二个人/路人**无法解析；
- 无法全图背景/天空/物体分割；
- 语义类别为 `background/hair/body_skin/face_skin/clothes/others`（`onnx.rs:37-43`），**不是** Face Parsing（分不出眼睑/睫毛/唇纹，`human_parsing.rs:13-19` 与 `retouch/lip_exclusion.rs:9` 均有说明）。

### 2.3 蒙版羽化/收缩扩张的现有实现（可复用）

| 函数 | 位置 | 行为 |
|---|---|---|
| `Mask::feathered(radius)` | `perception/mask.rs:155` | 可分离双向 box 平滑，近似高斯；O(w·h)，不依赖 image crate |
| `alpha::box_blur(values,w,h,radius,passes)` | `segmentation/alpha.rs:26` | 可分离（水平+垂直）滑动窗口，执行 `passes` 次近似高斯；输入非法时直接复制 |
| `refine_alpha` | `segmentation/refinement.rs:14` | 平滑 → 阈值 remap 收缩/扩张（`expand/100×0.42`）→ 羽化，手动人物蒙版的"边缘精修" |
| `decontaminate_foreground` | `segmentation/refinement.rs:46` | 半透明边缘解 `观测 = a·F + (1−a)·B`，去背景色污染 |
| `apply_hair_detail` | `segmentation/hair.rs:11` | 发丝半透明保护 |
| `SkinMask` 内部 box blur | `skin_segmentation/mod.rs:273 finalize_mask` 内调用 | 自动羽化 |

### 2.4 手绘蒙版现状

- 皮肤手绘：`ManualMask`（`params.rs:236`，`enabled/invert/feather=40/strength=100/strokes`）+ `MaskStroke`（`params.rs:219`，`erase/radius=0.03/points`），在 `finalize_mask` 内按"加/擦"叠加，支持笔触 feather 与 strength。
- 人物手绘：`SubjectMaskParams`（`params.rs:554`，含 `feather/expand/smooth=15/hair_protect/decontaminate/strokes`）+ `SubjectMaskStroke`（`:531`）+ 4 种笔触 `Paint/Erase/Foreground/Background`（`:519`）；光栅化在 `segmentation/manual.rs:62`（胶囊距离场），再走 `refine_alpha`/`apply_hair_detail`。
- 前端已具备完整笔刷交互：`src/components/SubjectMaskPanel.tsx:4`（4 种笔触）、`src/components/CanvasStage.tsx`（指针绘制、蒙版叠加预览、`previewSubjectMask` 调用）、`src/state/editorStore.ts:566-580`（蒙版视图/开关/预览状态）。
- 定点修复交互已存在：`CanvasStage.tsx:257-268`（`brushMode === "repair"` 点击落点）、`BeautyPanel.tsx:456-497`（"修复"笔刷开关、撤销、清空、修复点计数）、`editorStore.ts:2033`（`repairPoints` 追加，上限 200）。

结论：阶段 2 若要"点选/涂抹目标 → 局部修复"，**UI 与参数框架可以复用 `SubjectMaskPanel` 与 `brushMode=repair`，不需要从零做交互**；缺的是后端算子与质量闭环。

---

## 3. 分割能力

### 3.1 语义识别矩阵

| 语义 | 是否真实推理 | 实现 | 作用域 | 消费方 | 证据 |
|---|---|---|---|---|---|
| 人脸检测 + 5 关键点 | ✅ YuNet 2023mar（tract CPU） | `ai/face.rs`、`ai/postprocess.rs` | 全图多脸 | 全部管线 | 权重 `resources/models/yunet/face_detection_yunet_2023mar.onnx`（232,589 B）；注册 `model_registry/builtin.rs:45-62` |
| 6 类人像语义（背景/头发/身体皮肤/面部皮肤/衣服/其他） | ✅ MediaPipe Selfie Multiclass 256（tract CPU） | `perception/human_parsing.rs:115`、`skin_segmentation/onnx.rs` | **单脸 bbox×1.5 方形裁剪、256×256** | 皮肤蒙版、身材保护 | 权重 `resources/models/skin/selfie_multiclass_256x256.onnx`（16,453,400 B）；`builtin.rs:23`、`onnx.rs:198/308` |
| 稠密关键点（Apple Vision） | ✅ 系统框架推理（macOS） | `face_intelligence/providers/apple_vision.rs` + `vision_bridge.m` | 单脸，macOS 实机 | 塑形控制网格（默认锁定） | `apple_vision.rs:86-137`、`build.rs:15-47`（clang 编译 `vision_bridge.m` 并链接 Vision/Foundation/CoreGraphics/CoreFoundation/objc） |
| 稠密关键点（用户导入 ONNX 68 点） | ✅ 隔离子进程推理 | `face_intelligence/model_hub` | 单脸 | 塑形 | `model_hub/manifest.rs:12-22`、`model_hub/probe.rs:17-26` |
| Face Parsing（眼睑/睫毛/唇） | ❌ | — | — | — | `perception/mod.rs:9-14` 能力表；`capability.rs:45-59` |
| 全图人像/人体分割 | ❌（接口+禁用原因） | `segmentation/mod.rs:117` | — | 人物蒙版只能手绘 | `segmentation/inference.rs:12`（AiMaskProvider 恒不可用） |
| 背景语义分割 | ❌ | — | — | `background` 只做替换 | `background/mod.rs:31` |
| 天空/牙齿/物体 | ❌ | — | — | — | 全仓 grep 无实现；仅牙齿保护注释 `face_reshape/face_mesh.rs:163` |
| 人体姿态/关键点 | ❌（禁用占位） | `body/pose.rs:27` | — | 身材靠轮廓扫描 | `body/landmarks.rs:1-5` |
| 自动换脸/身份 embedding | ❌（有 UUID 稳定标识，非 embedding） | `face_frame.rs` 注释 | — | — | `ai_engine/face_frame.rs` `new_face_uuid` 注释说明不是 embedding |

### 3.2 模型清单与加载路径

- 随包权重（仓库内仅 2 个，共约 16.7 MB）：
  - `src-tauri/resources/models/skin/selfie_multiclass_256x256.onnx`：16,453,400 B，Apache-2.0，输入 `[1,3,256,256]` RGB `[-1,1]`，输出 `Identity [1,6,256,256]` logits；来源 MediaPipe `selfie_multiclass_256x256` tflite 转换（`model_registry/builtin.rs:23`、`:180-200`，附 `CONVERSION.md`/`LICENSE`）。
  - `src-tauri/resources/models/yunet/face_detection_yunet_2023mar.onnx`：232,589 B，MIT，输入 `[1,3,640,640]` BGR `0..255`，sha256 `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`（`builtin.rs:45-74`）。
- 注册表：`ai_engine/model_registry/`（`builtin.rs`、`spec.rs:124 ModelSpec`、`locate.rs`、`verify.rs`、`license.rs`、`state.rs`）；皮肤注册表 `skin_segmentation/model.rs:33` 的 `REGISTERED_SKIN_MODELS: &[]` 为空，实际以 `model_registry` 为准（`model.rs:54-58` 注释：R11 起转发，唯一权威来源）。
- 加载链（新模型接入模板）：`skin_segmentation/onnx.rs:84 load` → `:108 load_from_spec`（许可门禁 → 存在性/体积 → SHA256 → 契约检查 → 优化/编译）→ `:148` `CpuTractBackend::new().load(...)`；`LAST_FAILURE`（:55）把失败原因透传给 UI。**可整套复制用于新模型。**
- 感知缓存：`perception/cache.rs`（`PerceptionKey`、`DEFAULT_BUDGET_BYTES = 64 MiB` :37、`fingerprint` :49、`global()` :200），按图像指纹复用 `Parsing`；缓存命中时不再跑 ONNX。
- 用户模型导入：`face_intelligence/model_hub` 只支持 **FaceLandmark** 任务（68 点契约、隔离子进程 `--face-model-probe/--face-model-infer`、20s/10s 超时、最大边 1024、元素上限 3×1024×1024、内存 1.5 GiB、CPU 10s），**不是通用 ONNX 推理通道**（`manifest.rs:12-22`、`probe.rs:17-26`）。

### 3.3 真实推理 / 几何兜底 / 死代码

| 分类 | 模块 | 说明 |
|---|---|---|
| 真实推理（CPU tract） | YuNet 检测、6 类皮肤解析 | 管线实际使用 |
| 真实推理（系统框架） | Apple Vision 稠密关键点 | 默认被门控锁定（见 3.4） |
| 真实推理（隔离子进程） | 用户导入 68 点 ONNX | 仅 FaceLandmark |
| 几何/阈值兜底 | `build_mask_from_geometry`、`body/landmarks.rs` 轮廓扫描、`geometry_alpha` 的 YCbCr 似然 | 模型失败或语义不可用时的降级 |
| 禁用占位（能力上报但不可用） | `segmentation/inference.rs:12 AiMaskProvider`、`body/pose.rs:27 DisabledPoseProvider` | 按"接口 + 禁用原因"交付，非死代码但无功能 |
| 死代码/仅测试 | `skin_segmentation/onnx.rs:156 infer`（无调用者）、`retouch/blemish.rs:140 diagnose_blemishes`（无调用者）、`segmentation/cache.rs:13 MaskCache`（无外部调用者）、`human_parsing.rs:85 coverage_report`（仅测试） | 审计结论/新施工时不要误当作"已有能力" |

### 3.4 Apple Vision 稠密关键点：真实但默认锁定

- Provider 注册：`face_intelligence/registry.rs:148-153`（Yunet + macOS 上 Apple Vision + 用户 ONNX）；默认 active = yunet（`:168`）。
- 能力证据：`apple_vision.rs:88-137` 声明 `dense_landmarks/eye/eyelid/nose/lip = true`；其中 `face_detection` 为 **Verified**，其余 5 项为 **Declared**（"等待重复稳定性与结构实测"）。
- 门控：`capability.rs:84 verified_only()` 只接受 `EvidenceLevel::Verified`；`level3_gate`（`quality.rs:433-460`）在 dense 证据未 Verified（`:447`）或缺少稳定性实测（`:460`）时直接 `Level3Gate::locked`。解锁路径：`commands/face_intelligence.rs:204 probe_face_quality` → 稳定性实测写入 `verifications` → `registry.rs:620 apply_verification` 升级证据 → 重新分析。
- 已接线：`commands/face_intelligence.rs:128-195 analyze_photo_faces` 在 `gate.any_enabled()` 时才 `dense::assemble_dense` 并写入 `FaceFrame.dense`；`face_reshape/mod.rs:257` 仅在 `level3_unlocked` 时把 dense 传入 `face_mesh::build_cached`，`face_mesh.rs:164-200 push_dense_points` 把区域按语义映射到控制网格（脸缘 ring3、眼/鼻 ring2、外唇 ring2，内唇/鼻梁/眉为 Fixed 保护点）。
- 结论：**稠密关键点已真实接入塑形，但默认锁定，且不参与皮肤/美肤管线**（美肤仍只用 5 点 `FaceGeometry`）。`tests/face_intelligence.rs:72 apple_vision_returns_real_dense_regions` 存在且非 ignored，本位未执行，实际通过与否 🕓 待核验。

---

## 4. 图像修复（Inpainting）

### 4.1 现状：能力为零

| 项 | 状态 | 证据 |
|---|---|---|
| inpaint 模型（LaMa/扩散/GAN） | ❌ | 全仓无相关实现；`Cargo.toml` 仅 `tract-onnx`（`:31`），无 `ort/candle/burn/diffusion`；`resources/models/` 无 inpaint 权重 |
| inpaint 接口/参数/命令 | ❌ | `EditParams`（`params.rs:870`）无相关字段；`pipeline.rs:103-320` 无相关阶段；命令注册表无相关命令 |
| 统一降级机制 | ❌ | 唯一成体系降级样例是皮肤 ONNX→几何回退（`skin_segmentation/mod.rs:72-92`）；另有零散的 `BackgroundReport.degraded`（`background/mod.rs:23`）与 `body` 的 degraded/fallback_note（`body/mod.rs:197/238`） |
| 文档已有规划 | 仅建议 | `docs/AI_ENGINE_V2_AUDIT.md:128`「局部修复（Inpainting/LaMa）❌ 尚未实现」；`:170/:467` 建议评估 LaMa 类方案与许可/包体 |

### 4.2 祛痘（blemish.rs）能否复用为通用 inpaint？

结论：**不能直接复用；但其中 3 个零件可抽出复用。**

已确认的算法（`ai_engine/retouch/blemish.rs`）：
- 输入 `repair_blemishes(image, mask:&SkinMask, blemish, spots, blackheads, repair_points, cancel)`（`:82`）；策略头注释 `:1-8`。
- 只处理皮肤蒙版内 ROI；`repair_pass`（`:223`）：亮度残差（`luma - box_mean(r_large)`，`r_large = ROI 宽 7.5% clamp 10..48`）→ 皮肤置信度 `box_mean(alpha,3) > 0.85` 才可修（`:291`）→ 噪声 σ 用 2px 高通残差 MAD×1.4826（`:307`）→ 阈值 `max(threshold, min(3σ, 1.6·threshold))`（`:310`）→ 阴性残差 + 面积/长宽比/对比度约束（`max_area = max(skin_pixels × max_area_frac, 48)`，按皮肤像素占比随分辨率缩放，`:368`）→ 连通域过滤 → 用**皮肤加权大尺度 RGB 基底**（`:637 skin_weighted_rgb_base`）作为填充色，`source + (target−source)·mix` 羽化混合（`:600-601`）。
- 修复点 `repair_points` 可强制命中（`:207 repair_targets`）。

判定原因：
1. 填充值是"大尺度低通基底颜色"，对痘印这类**小于基底尺度的色斑**有效；对纹身/胡渣/路人这类**有结构、有纹理、面积远大于 48px 的物体**，结果只能是平滑色块（糊掉纹理与结构），不满足修图观感。
2. 无结构传播/纹理合成/边缘连接，无"内容感知"或生成式补洞。
3. 只在皮肤蒙版内工作，无法处理皮肤以外的区域（衣服、背景、天空、手臂）。
4. 无"残留检测"与"修复失败回退"。

可抽出复用件：`filter::box_mean`（`retouch/filter.rs:12`，O(N) 滑动窗口）、`guided_filter`（`:50`，保边低频）、皮肤加权基底（`blemish.rs:637`）、连通域过滤与羽化混合（`blemish.rs:223-601`）、修复点命中逻辑（`:207`）。

### 4.3 缺口清单（阶段 2 必须新建）

1. **补洞算法本体**：至少需要"传统结构感知"（如 patch-based / exemplar / 粗到细扩散）与"模型式"（LaMa 类）两条路线评估；当前无任何实现。
2. **掩膜扩张 + 保护带**：修纹身/胡渣/穿帮要求"笔触 → 掩膜 → 外扩 2-8px 羽化"，并保护眼/唇/发丝/背景边缘；现有蒙版运算不支持（见 §2）。
3. **降级与失败处理**：无模型时的兜底（如小面积克隆/模糊填充或明确禁用），需与 `capability()` 模式一致。
4. **质量门**：修复后残留检测、纹理/结构保留指标、过度平滑检测；现有 `retouch/quality.rs` 是美肤后的像素质量指标，可作模板但不是修复质量门。
5. **性能预算**：CPU tract 现状下，1600px 预览约 2.1s、其中皮肤 ONNX 约 1.88s（旧 HEAD 文档实测，`docs/AI_ENGINE_V2_AUDIT.md`）；若引入 inpaint 网络，需在 1024/1600 预览上单独做尺度与 ROI 预算（🕓 需复测）。
6. **许可与包体**：LaMa 类权重许可与体积需先过 `model_registry::license` 门禁与 `MODEL_LICENSE_REGISTER.md` 流程；当前随包权重总量仅 16.7MB。

### 4.4 建议的最小接口形状（建议，非施工）

```rust
// 建议：新模块 ai_engine/inpaint/{mod.rs, engine.rs, mask_ops.rs, fallback.rs}
pub struct InpaintRequest {
    pub mask: GenericMask,          // 全图 alpha，0..1
    pub grow_px: u32,               // 掩膜外扩
    pub feather_px: u32,
    pub protect: Option<GenericMask>, // 眼/唇/发丝/背景保护
    pub quality: InpaintQuality,    // Fast / Balanced / Quality
}
pub fn inpaint(image: &Image16, req: &InpaintRequest, cancel: &CancelToken) -> AppResult<InpaintReport>;
// InpaintReport { engine, fallback_used, repaired_pixels, elapsed_ms, warnings: Vec<String>, quality: Option<...> }
```
同时提供 `fn capable() -> EngineCapability { available, reason, model, license, version }`，与 `segmentation/mod.rs:117` 的"接口 + 禁用原因"模式保持一致。

### 4.5 相邻模块定位（不是 inpaint）

- `ai_engine/background/`：仅"人物 Alpha 以外"的虚化/景深/纯色/渐变/本地图片替换（`background/mod.rs:31 apply_background`），前景依赖手绘人物蒙版；不识别背景内容，不做移除。
- `ai_engine/body/`：身材调整（轮廓带位移 + 保护层），姿态模型禁用（`body/pose.rs:27`），轮廓来自逐行扫描（`body/landmarks.rs:1-5`）；与局部修复无关，但其 `ProtectionMask`/`SubjectMasks` 设计可借鉴。

---

## 5. 统一管线现状与扩展点

### 5.1 `render_with_report` 阶段顺序（`src-tauri/src/image_engine/pipeline.rs:103-320`）

| 进度 | 阶段 | 入口 | 备注 |
|---|---|---|---|
| — | 参数钳制 | `params.clamped()`（:110） | 所有新参数必须在此被 clamp/截断 |
| — | 中性短路 | `is_neutral()`（:113） | **新参数必须加入 `is_neutral`，否则整体被短路** |
| 0.02 | 人物蒙版 | `segmentation::build_subject_mask`（:129）、`build_mask_from_strokes`（:136） | 手绘 + alpha 处理 |
| 0.08 | 身材 | `body::apply_body`（:176） | 依赖人物蒙版/人脸框 |
| 0.16 | 背景 | `background::apply_background`（:206） | 需人物蒙版（combined alpha>0.5），否则警告跳过（:212-219） |
| 0.24 | 皮肤分割 + 美肤 | `build_skin_mask`（:341）→ `apply_face_retouch`（:400）；逐脸循环 `apply_beauty`（:318-415） | 唯一"语义蒙版"消费者 |
| 0.52 | 面部塑形 | `face_reshape`（:266） | 可用稠密关键点（默认锁定） |
| 0.60 | 调色 | `grade::GradePlan::build/apply`（:292） | 曝光/对比/白平衡/HSL/LUT |
| 0.68 | 清晰度 | `detail::unsharp_mask`（:297） | 半径 `(min(w,h)/160).clamp(2,18)`（:296） |
| 0.76 | 锐化 | `detail::unsharp_mask`（:303） | — |
| 0.84 | 颗粒 | `detail::add_grain`（:308） | — |
| 0.90 | 暗角 | `detail::add_vignette`（:313） | — |
| 0.96 | 编码 | 预览/导出编码（:317） | — |

返回 `PipelineReport { reshape, faces, body, background, mask, warnings, qc }`（:52-82）；预览命令 `render_preview`（`commands/render.rs:168`）与导出命令 `export_image`（`:284`）都调用同一函数（预览调用点 `:229`，导出走 `:364 export::write`），保证一致性。无 inpaint/局部修复阶段。

### 5.2 参数扩展点与"坑"

- `EditParams`（`image_engine/params.rs:870`）：标量 + `faces: Vec<FaceBeauty>` + `subject_mask` + `body` + `background` + `manual_mask` + `repair_points` + `hsl/curves/lut` + `extra: BTreeMap<String, Value>`（flatten）。
- `clamped()`（:962-1070）：已对 `manual_mask`（:1013-1027）、`repair_points`（:1028-1031，`retain` 有限值 + `truncate(200)` + 坐标/半径 clamp）、`subject_mask`/`body`/`background` 做钳制——**新参数必须在此补 clamp**。
- `is_neutral()`（:1072-1105）：只检查标量 / `faces` / `reshape` / `body` / `background` / `hsl` / `curves` / `lut`，**不检查 `manual_mask`、`repair_points`、`subject_mask`**。新阶段参数若不加进去，只调新参数时 `render_with_report` 会在 :113 直接返回原图。
- `has_*`：`has_reshape`（:1136）、`has_subject_mask`（:1143）、`has_body`（:1151）、`has_background`（:1157）——新阶段建议同样提供 `has_xxx` 供管线/前端判断。
- `preset.rs`：`PresetParams`（`:58`）为参数级快照，`apply_preset`（`:709`）只拷值；对象级数据（人脸 UUID、蒙版、锚点、背景引用）按文件头注释不入预设——**新引擎的选区数据也应排除在预设之外**。

### 5.3 是否已有可复用的"局部操作框架"？

结论：**部分有，但不是像素级局部操作框架。**
- `image_engine/operations/`：全图算子（`blur.rs:6/95`、`detail.rs:5/34/46/69`、`grade.rs:25/65`），不是局部操作。
- `face_reshape`：真正的局部"位移场"框架——`ControlPointOp/LocalWarpOp`（`geometry/types.rs:82/114`）、`merge_ops`（`geometry/merge.rs:31`）、`ProtectionMask`（`geometry/protection.rs:16/121/142`）、`WarpStrength`（`:10`）、`degrade_scale`（`geometry/quality.rs:44`）。可借鉴其"保护层合成取 min"的思路，但不能直接产生像素补洞。
- `segmentation`/`retouch`：各自实现 ROI 循环（`almond ROIs`/蒙版内滑动窗口），无统一 trait；`retouch/filter.rs:89 RgbPlanes` 是"只在蒙版 ROI + padding 计算、边缘复制填充"的局部计算模板。
- `image_engine/changeset.rs`：项目保存协议（`ChangeSet:30`/`Operation:50`，原子写 + revision + request_id 幂等），**不是图像局部操作**。

### 5.4 最安全的插点建议

候选 A（**推荐**）：**背景之后、美肤之前**（`pipeline.rs:220-222` 之间插入，背景块在 `:219` 结束、`wants_beauty` 判断在 `:222`；进度建议 0.20）。
- 理由：此时人物蒙版、身材、背景已完成，新阶段只做"像素修复"，不改变后续阶段的输入顺序；与美肤无耦合。
- 风险：若修复区域覆盖人脸（例如去掉遮脸的物体），已算好的 `faces`/蒙版不会自动更新；需约定"修复不改人脸/蒙版"或插到更前。

候选 B：**人物蒙版之后、身材/背景之前**（`pipeline.rs:161-175` 之间，进度 0.05）。
- 理由：修复最早执行，避免后续阶段放大修复痕迹；去路人后人物蒙版已生成，可同时把"被移除人物"从蒙版中去掉。
- 风险：需要"先蒙版后修复"，逻辑耦合高；若修复依赖背景语义则拿不到。

候选 C：独立"局部修复"阶段放在塑形之前（`pipeline.rs:260-266` 之间，进度 0.44-0.52）。
- 理由：修复结果不受几何变形影响（变形会拉伸修复痕迹）。
- 风险：若修复目标是衣物/穿帮且经过塑形，顺序可能反直觉。

无论选哪个，**必须同步修改**：`EditParams` 字段 + `clamped` + `is_neutral` + `has_xxx` + pipeline 阶段/进度常量 + `PipelineReport`/`RenderResult` + 前端参数分组/撤销栈 + 测试（`pipeline.rs:416-738` 有阶段顺序、进度单调、跳过场景断言，`src/state/paramGroups.test.ts:64` 有"不复制 repairPoints"的断言，新增字段需同样处理）。

### 5.5 需要同步的持久化/缓存面

- 项目文件：`image_engine/changeset.rs`（保存协议）、`commands/project.rs`（revision/undo 校验）、`preset.rs`（预设排除对象级数据）。
- 预览/缓存：`image_engine/preview.rs:8/9/11`（1800/400/3200 上限）、`perception/cache.rs`（感知缓存）、`image_engine/cancel.rs`（取消令牌，所有新阶段必须响应 `CancelToken`）。
- 导出：`image_engine/export.rs:61`、`commands/render.rs:364`、`commands/batch.rs:600/932/954`（原子写 + 覆盖/副本/目录）。

---

## 6. GPU 与推理后端

| 问题 | 结论 | 证据 |
|---|---|---|
| wgpu 引擎是否被管线调用 | ❌ 没有。仅 `lib.rs:110` 注册托管，`commands/gpu.rs:20/25/43` 提供状态/benchmark/设置命令；`gpu/mod.rs:169/185` 的 exposure/curve fallback 仅测试调用（`:298/:303`） | `gpu/mod.rs:45 ComputeEngine`、`gpu/device.rs:28 GpuEngine`、`gpu/ops.rs:12 RgbaF32Image`（仅模块内使用） |
| 渲染路径 | 全 CPU：`grade.rs` 逐像素、`detail.rs`/`blur.rs` CPU 卷积、`par_pixels_mut`（rayon） | `image_engine/operations/*` |
| 推理后端 | CPU tract-onnx 0.23；GPU 后端是 stub（`GpuBackend::available=false`，原因：缺 640×640 检测 benchmark 依据） | `inference/backend.rs:24-40`、`inference/cpu_tract.rs:210/281/322`、`inference/gpu_stub.rs:33` |
| 设置项是否影响渲染 | ❌ 不影响：`BackendPreference` 只在 `image_engine/project.rs:134` 持久化，无渲染分支读取 | grep `.preference()` 仅命中 project 测试 `:656/:672` |
| 性能现状 | 旧文档实测（HEAD `20adf0b`）：1600px 预览 2101ms，其中皮肤 ONNX 1878ms（89%），磨皮 223ms；当前 HEAD（skin-v3、感知缓存）未复测 🕓 | `docs/AI_ENGINE_V2_AUDIT.md`；`skin_segmentation/mod.rs:80` 注释亦引用"推理占渲染 89%" |

对阶段 2 的含义：**不要假设 GPU 可用**；inpaint 若走模型，需按 CPU + ROI/多尺度/缓存设计，或先补 GPU 推理路径（工作量大，不在阶段 1 审计范围）。

---

## 7. 可复用模块清单（施工优先级从高到低）

| # | 模块 | 位置 | 能复用什么 | 阶段 2 用法 | 风险 |
|---|---|---|---|---|---|
| 1 | 通用 Mask + 感知缓存 | `perception/mask.rs:16`、`perception/cache.rs:119` | ROI alpha 容器、`feathered/union/exclude/to_full`、64MiB LRU | 作为新 mask 引擎底座/统一类型 | 缺形态学与类型互转，需先补 |
| 2 | 模型接入模板 | `skin_segmentation/onnx.rs:84/108/148`、`model_registry/*` | 许可→校验→SHA256→契约→编译→失败透传 | 接入 inpaint/分割新模型 | 需按 License 流程登记 |
| 3 | Alpha 处理套件 | `segmentation/alpha.rs:26/81/99`、`refinement.rs:14/46`、`hair.rs:11` | box blur、remap 收缩扩张、smoothstep、去污染、发丝保护 | 修复掩膜外扩/羽化/边缘融合 | 只是近似形态学 |
| 4 | 手绘蒙版 + 前端笔刷 | `params.rs:519/554`、`manual.rs:62`、`SubjectMaskPanel.tsx`、`CanvasStage.tsx:362`（人物蒙版笔触入栈）/`:257`（repair 笔触点） | 4 种笔触、胶囊光栅化、撤销/预览 | "涂抹要去掉的目标"交互 | 需新增"物体笔刷/框选"语义 |
| 5 | 保边低频与连通域 | `retouch/filter.rs:12/50/89`、`blemish.rs:223/637` | box_mean、guided_filter、RgbPlanes ROI 计算、连通域+基底填充+羽化 | 小面积修复兜底 / 修复后纹理保持 | 大面积失效 |
| 6 | 图像缓冲与编码 | `image_engine/buffer.rs:10/42`、`preview.rs:19/23`、`export.rs:61` | Image16(u16 RGBA)、fit_within、Canvas/Thumb 编码 | 预览/导出同一路径 | 大图内存需注意 |
| 7 | 局部变形框架（思路） | `geometry/types.rs:114`、`merge.rs:31`、`protection.rs:121/142` | 位移场合成、保护层取 min、分块降采样 | 保护带设计/多区域合成 | 不是像素补洞 |
| 8 | 质量门模板 | `retouch/quality.rs:319`、`quality_gate.rs:76/150`、`image_engine/qc.rs:159` | 分区多尺度指标、纹理恢复、QC 报告结构 | 修复残留/糊化/结构保留质检 | 需新指标定义 |
| 9 | 能力上报 + 命令模板 | `segmentation/mod.rs:117`、`commands/segmentation.rs:29`、`commands/background.rs:19` | "available + reason + method + warnings" 契约 | 新引擎前后端契约 | 需前端面板同步 |
| 10 | 项目保存/预设 | `changeset.rs:30/50`、`preset.rs:709`、`project.rs` | 参数持久化、撤销、预览一致性 | 新参数持久化 | 新字段需处理旧项目兼容 |
| 11 | 测试资产 | `tests/`（40 个集成测试）、`tests/fixtures/images/portrait.jpg`、`test-assets/skin-v3/` | 真实样张、qc/验收测试骨架 | 修复前后对比与回归 | 未在本轮执行 🕓 |

---

## 8. 缺口表（面向阶段 2：去路人 / 祛纹身 / 去胡渣 / 消除穿帮）

| 优先级 | 缺口 | 现状 | 影响的能力 | 建议动作（阶段 1 不做，列出供计划） |
|---|---|---|---|---|
| P0 | 全图/多人语义分割（人物实例、人体/头发/皮肤/衣物、背景） | 只有单脸 ROI 6 类 + 手绘人物蒙版；AI 分割接口禁用（`segmentation/mod.rs:117`） | 去路人、去穿帮（"选谁/选哪里"） | 选型 + 权重许可 + 全图推理接口；或先做"手动笔刷蒙版 + 传统修复"的降级路线 |
| P0 | Inpainting 引擎 + 接口 + 降级 | 无（全仓零实现） | 四项全部 | 先定算法路线（传统 patch-based vs LaMa 类）与 CPU 预算；建 `ai_engine/inpaint` 模块 + capability + 命令 + 管线阶段 |
| P0 | 通用蒙版运算与质量闭环 | 3 套 alpha 类型互不兼容；无腐蚀/膨胀/距离变换/连通域/交集；无蒙版质量指标 | 四项全部（选区、保护带、残留检测） | 统一 `GenericMask`（或给 `perception::Mask` 补 `erode/dilate/distance_transform/intersect/connected_components` 并做类型互转）；新建修复质量指标 |
| P1 | 精细人脸/皮肤语义（Face Parsing、唇/眼睑/胡渣区域） | Face Parsing ❌；牙齿仅保护注释 | 去胡渣、祛纹身（下颌/颈部）、口周处理 | 评估 Face Parsing 权重（BiSeNet 类）或几何近似（现有 `lip_exclusion.rs` 是临时方案） |
| P1 | 多人脸/多主体跟踪与 UUID 归属 | 已有 FaceRepository Uuid 跟踪（`face_frame.rs`），但语义分割只单脸 | 去路人后的人脸重新编号/选区持久化 | 复用 UUID 跟踪，新增"被移除主体"快照 |
| P2 | GPU 推理/算子 | 未接入（wgpu 仅 benchmark） | 性能 | 若 inpaint 走模型再评估；阶段 1 不建议动 |
| P2 | 修复后观感质检（残留、糊、色差、结构断裂） | 只有美肤质量门 | 四项全部（"修完不能穿"） | 建修复专用指标 + 自动降级 |

---

## 9. 风险与待核验

### 风险
1. **误判"已有能力"**：`segmentation/inference.rs`、`body/pose.rs`、`skin_segmentation/model.rs:33`、`changeset` 等存在"接口 + 禁用/参数"形态，容易被施工方误认为可用；本文已逐个标注真实状态。
2. **`is_neutral` 短路**：新参数不加进 `is_neutral`（`params.rs:1072`）会导致"调了参数但画面不变"。
3. **双蒙版坐标/羽化不一致**：`SkinMask`（局部坐标、无 to_full）与 `SubjectMask`（全图）并存，若新引擎混用会产生 1-2px 偏移；需要统一坐标契约与测试。
4. **预览与导出不同步**：预览走 1800px、导出走原图（`preview.rs:8`、`commands/render.rs:284/364`）；修复算法若依赖尺寸（如 patch 尺度）需做尺度无关设计，并在 1600px 预览上验收。
5. **模型许可与包体**：LaMa 类权重许可、体积（当前随包仅 16.7MB）、tract 算子覆盖（LaMa 含 FFT/大卷积，tract 支持度 🕓 待核验）。
6. **性能**：CPU tract 下引入第二个大模型可能使预览从 ~2s 升到不可接受；需先做 benchmark（现有 `gpu_benchmark` 命令与 `docs/SKIN_ENGINE_V3_PERFORMANCE.md` 可参考）。
7. **性能/内存 ROI**：全图推理 4000×6000 原图需分块/降采样，注意 `par_pixels_mut` 与 64MiB 感知缓存预算。

### 待核验
- Apple Vision 稠密关键点集成测试实际通过情况（`tests/face_intelligence.rs:72`，本轮未执行）。
- 当前 HEAD 全量测试/`cargo clippy` 状态（本轮未执行，只读审计）。
- 当前 HEAD 性能数值（旧文档为 `20adf0b`，skin-v3 后未复测）。
- "14 项 AI 修图能力建设计划"文档不在仓库内（全仓 grep 未命中），阶段 2 验收口径以本审计 + 计划文档为准（🕓）。
- LaMa/扩散类模型在 `tract-onnx` 下的算子覆盖率与包体增量（选型阶段验证）。
- 真实样张上祛痘检出率、皮肤蒙版覆盖率/边缘指标（旧文档有定性结论，本轮未采样复测）。

---

## 10. 给阶段 2 的三条最关键结论

1. **先建"选区"再建"修复"**：没有全图/多人语义分割，去路人无法自动定位；建议阶段 2 第一件施工是"手动笔刷/框选掩膜 + 传统修复"的完整闭环（复用 `SubjectMaskPanel`/`CanvasScene`），把 AI 分割作为增量替换，而不是前置依赖。
2. **inpaint 必须是独立引擎**：`blemish` 只解决"皮肤小色斑"，不要在其上打补丁做纹身/胡渣/穿帮；建议新建 `ai_engine/inpaint`（capability + 接口 + 降级 + 质量门 + 管线阶段 + 命令），与 `retouch` 解耦。
3. **蒙版层要先"合三为一"**：把 `perception::Mask`/`SkinMask`/`SubjectMask` 统一为可互转的 `GenericMask`，补腐蚀/膨胀/距离变换/连通域/交集/质量指标，再做修复；否则修复边缘、保护带、残留检测会在三套坐标/运算间反复出错。

---

## 附录 A：本审计用到的关键 grep 结论

- `inpaint|Inpaint|LaMa|diffusion|poisson|seamless|patchmatch|content-aware|texture-synthesis|fill_hole`：**0 命中**（全仓 `.rs`），仅 `docs/AI_ENGINE_V2_AUDIT.md` 讨论过路线。
- `sky|teeth|天空|牙齿`：仅命中保护性注释（`face_reshape/face_mesh.rs:163`、`face_intelligence/topology.rs:139`），无实现。
- `wgpu|ComputeEngine`：仅 `gpu/` 模块、`lib.rs:110`、`commands/gpu.rs`；`image_engine/` 与 `ai_engine/` 无调用。
- `parse_cached`：仅 `skin_segmentation/mod.rs:80`、`body/mod.rs:183` 两处消费 + `perception/mod.rs:32` 定义。
- `parsing.hair/.clothes/.background`：仅 `body/protection.rs:101-103`、`human_parsing.rs:75-91` 使用；未被皮肤蒙版直接消费（皮肤只用 `parsing.skin()`）。
- `repair`：仅 `repairPoints`/祛痘（`params.rs:918`、`pipeline.rs:394`），无通用修复入口。

## 附录 B：既有文档交叉引用（注意基准 HEAD 不同）

- `docs/AI_ENGINE_V2_AUDIT.md`（HEAD `20adf0b`）：能力矩阵、执行路径表、§六 建议（`:467` 祛痘路线：局部 Inpainting vs 传统修复）。其 `:128` 已记「Inpainting/LaMa 尚未实现」，当前 HEAD 仍成立。
- `docs/AI_ENGINE_V2_PHASE_A_REPORT.md`（感知层）、`PHASE_B_REPORT.md`（美肤）、`PHASE_C_REPORT.md`（塑形）、`PHASE_D_REPORT.md`（身材）、`PHASE_E_REPORT.md`（统一管线）、`AI_ENGINE_V2_ACCEPTANCE_REPORT.md`：阶段 A–E 施工记录，本文未逐条复核其中数值。
- `docs/SKIN_ENGINE_V3_*`：蒙版/磨皮/质量门/性能，当前 HEAD 的 skin-v3 实现说明。
- `docs/MODEL_LICENSE_REGISTER.md`：新模型许可登记流程。
