# LUMI RETOUCH · 14 项 AI 修图能力建设 · 实施方案（阶段 1 设计）

> 配套审计：[功能矩阵与缺口清单](AI_SUITE_V1_AUDIT.md)；分项证据见 `docs/audit/stage1/`。
> 基线：HEAD `7e792a3`（Skin Engine V3.0 已交付）。本文件是**施工前**设计，尚未写实现代码。

## 0. 阶段划分与验收口径

按任务书顺序，一次只做一个阶段，每阶段：审计 → 设计 → 实现 → 测试 → 单独 commit → 功能矩阵 + 测试报告。

| 阶段 | 范围 | 验收硬门槛 |
|---|---|---|
| 1（本轮先交付审计+本设计） | 底层基础设施：Mask / Segmentation / Inpainting / LocalAdjustment / Color / History / RenderPipeline | 7 个引擎接口与质量报告落地；老功能全部回归通过；新能力未接入 UI 前默认不生效 |
| 2 | AI 修复：去路人、祛纹身、去胡渣、消除穿帮 | 手绘+自动选区、边缘修正、强度、选区外保护、前后对比、失败/降级原因 |
| 3 | 人像美化：中性灰磨皮（复用 V3）、牙齿美白、四种补光 | 牙齿必须真有牙齿区域识别；补光保护高光/肤色/背景 |
| 4 | 天空：分割 + 6 预设 + 自定义 + 边缘融合 + 环境光 | 不用 HSV 阈值冒充；树枝/头发/建筑边缘检查 |
| 5 | 色彩：智能调色、局部调色、AI 追色 2.0、滤镜预设 | 统一色彩空间与统一管线；追色保护肤色高光；预设真实样张 |
| 6 | 工作流：批量、对比、参数复制、预设管理、性能 | 批量进度/取消/失败重试/结果清单；对比四种模式；性能基线 |

统一验收口径（每阶段复用）：
1. 有真实 UI 入口（可操作、可撤销、可对比）；
2. 后端真实算法（禁止 UI 假实现、禁止把「无模型」说成「AI」）；
3. 明确状态机：`Idle / Running / Done / Degraded / Failed(reason)`；降级必须向用户显示原因；
4. 单元 + 集成测试；真实照片样本（正常/困难/失败三档）；
5. 选区外像素保护有量化断言（保护区 |Δ| 阈值 + 无接缝检测）；
6. 预览与导出走同一 `render_with_*` 管线；分辨率敏感参数按脸宽/ROI 归一化；
7. 人工视觉验收由真人完成并记录；未完成时报告必须写「未验证」。

## 1. 现状一句话（详见 AUDIT）

- **可复用且成熟**：图像管线/取消/缓存/项目文件/批量渲染、Skin Engine V3（磨皮）、YuNet 人脸检测、MediaPipe 6 类语义（单脸 ROI 内）、祛痘修复（仅小色斑）、前端对比控件、预设后端（14 内置 + CRUD）。
- **核心缺口**：通用 Mask 运算、结构感知 Inpainting、全图人物/天空/牙齿/物体分割、局部调整引擎（零实现）、统一色彩引擎（sRGB 编码域 + 参数僵尸）、后端历史引擎（现在纯前端快照）、10 项功能完全没有 UI/后端。
- **最大阻塞**：可商用 inpainting / 分割权重（见 §6），以及 tract-onnx CPU 的算子覆盖与性能；在权重许可核验完成前，只能做「传统算法 + 手绘选区」的可交付降级路径。

## 2. 七引擎设计（接口 / 数据 / 错误 / 质量报告）

设计原则：**一个能力一个入口，模型只加载一次，功能不各自为政**；所有引擎共用 `MaskBuffer` 与 `StageContext`；错误统一 `AppError` + `DegradeReason`。

### 2.1 Mask Engine（通用蒙版）
- `MaskBuffer { x0, y0, width, height, alpha: Vec<u8> }`（u8 为存储格式，运算时转 f32 累加；全图蒙版用 `full: true` 标记避免冗余分配）。
- 运算：`new/from_polygon/from_brush_strokes/resample/feathered/erode/dilate/distance_transform/connected_components/grow_shrink(clamp)/union/intersect/subtract/invert/threshold/bounds`。
- 质量报告：`MaskQuality { coverage, mean_alpha, edge_width_px, holes, edge_gradient_mean, touches_roi_border }`；`check_mask_quality()` 在 <阈值时给 UI 提示（如「选区太软/有空洞」）。
- 适配器：`From<&SkinMask> / From<&SubjectMask> / From<&ProtectionMask> / From<&perception::Mask>`；旧结构不动，逐步迁移调用点（阶段 1 只加适配，不删旧码）。
- 文件：`src-tauri/src/ai_engine/mask/mod.rs`（新），测试 `src-tauri/tests/mask_engine.rs`。

### 2.2 Segmentation Engine（统一分割调度）
- `SegTask { FaceDetect, SkinParsing, Person, Sky, Teeth, Object }`；`SegProvider`（`YuNet`、`MediaPipeSelfie`、`AppleVision`、未来 ONNX 模型）；`run(task, image, hint: Option<Geometry>) -> SegOutput { mask: MaskBuffer, confidence: f32, degraded: Option<DegradeReason>, quality: MaskQuality }`。
- **现状复用**：FaceDetect = YuNet；SkinParsing = 6 类（注意当前只在单脸 bbox×1.5 ROI 推理，全图多人需循环每脸 + 背景判定）；Person/Sky/Teeth/Object = Missing，接口先按「能力表 + 不可用原因」返回 `Degraded(NoModel)`，禁止静默用几何/阈值兜底冒充。
- 模型注册：复用 `model_registry`（许可→文件→格式→契约→SHA256→解析），新增模型必须先入册才能加载。
- 文件：`src-tauri/src/ai_engine/segmentation/engine.rs`（新，与既有 `segmentation/mod.rs` 的接口壳合并），测试 `src-tauri/tests/seg_engine.rs`。

### 2.3 Inpainting Engine（局部修复）
- `InpaintRequest { image: &mut Image16, mask: &MaskBuffer, feather_px: u32, strength: f32 (0..1), method: InpaintMethod }`；`InpaintMethod { Auto, Patch, Model(id), Fill }`。
- 方法阶梯（**按真实能力排序，不虚报**）：
  1. `Patch`：CPU 传统补丁合成（PatchMatch 简化版 / 由外向内方向性填充），适合纹理/皮肤区小伤；实现自研，无许可问题；
  2. `Model`：LaMa 类 ONNX（若权重许可核验通过且 tract 算子覆盖）——**阶段 2 前不引入**；
  3. `Fill`：低通/邻近扩散填充，只作为「模型不可用」的显式降级，报告 `Degraded(FillOnly)`，UI 必须提示。
- 质量报告：`InpaintQuality { filled_px, boundary_gradient, residual_score, method_used, degraded }`；residual 超阈值提示「修复不完整，可扩大选区重试」。
- 保护：选区外像素逐像素断言不变（`max_outside_delta == 0`），羽化带内允许过渡。
- 文件：`src-tauri/src/ai_engine/inpaint/mod.rs`，测试 `src-tauri/tests/inpaint_engine.rs`。

### 2.4 Local Adjustment Engine（局部调整统一底座）
- 数据结构（`EditParams` 新增，带 serde 默认值，旧项目文件兼容）：
  `LocalLayer { id, kind: Brush|Linear|Radial|Subject|Background, mask_ref: MaskLayerRef, enabled, opacity, blend, params: LocalParams }`，
  `LocalParams { exposure, contrast, highlights, shadows, temperature, tint, saturation, vibrance, clarity, sharpen, denoise, dehaze }`（局部调色）+ `LocalEffect { TeethWhiten, Relight, SkyLightWrap }`（局部效果共用同一蒙版底座）。
- 渲染算子：`apply_local_adjustments(image, params, masks, cancel) -> QualityReport`，按层顺序合成（同一参数空间，避免每功能一套）；在管线「背景之后、美肤之前」插局部调色，效果类（牙齿/补光/天空）在各自阶段内用同一 mask 混合器。
- 蒙版来源统一走 Mask Engine（画笔/线性/径向；主体/背景来自 Segmentation）。
- 文件：`image_engine/operations/local_adjust.rs`（新）+ `params.rs` 扩展，测试 `src-tauri/tests/local_adjust.rs`。

### 2.5 Color Engine（统一色彩空间与算子）
- 决策：**以线性 sRGB f32 为唯一工作空间**（8/16bit sRGB → 线性 → 算子 → 编码回 sRGB），RAW 解码后即转线性；LAB 仅用于肤色保护/追色中局部统计。（现状是 sRGB 编码域直接算子，记为技术债，迁移要在阶段 5 前完成，且用回归测试锁定近似等价。）
- 算子集：曝光/对比/高光/阴影/白场/黑场/色温/色调/饱和度/自然饱和度/清晰度/去朦胧/锐化/降噪/HSL/曲线/LUT；统一 `ColorParams`（现有 `EditParams` 字段迁移，不新造平行参数）。
- 追色 2.0：LAB 统计匹配（分亮度分区、肤色/高光保护、拒绝整体均值匹配）+ 光影迁移（低频亮度分布），输出 `ColorMatchReport { ΔE_mean, skin_shift, highlight_clip }`。
- 预设：现有 14 内置 + CRUD 复用，9 款「滤镜预设」= 参数预设 + 可选 LUT；预设必须有真实照片样张与前后对比图。
- 文件：`src-tauri/src/color_engine/`（新，逐步接管 `color_management/` 与 `image_engine/color.rs`），测试 `src-tauri/tests/color_engine.rs`。

### 2.6 History Engine（统一撤销/重做）
- 现状：纯前端快照栈（上限 100/600ms 合并），RAW、色彩输出、导出、批量、人脸元数据不覆盖；项目文件不落盘 history。
- 方案：后端 `HistoryEngine { stack: Vec<EditParams>, cursor, capacity, coalesce_window }` + `push/undo/redo/reset/snapshot`；命令 `history_undo/history_redo/history_state`；前端只发命令与渲染状态，不再自己维护参数快照。
- 覆盖：所有参数变更（含图层/蒙版/选区/预设套用/批量单张）；**图像像素操作（修复、天空）只入参数，不入像素快照**（非破坏性）；项目文件保存最近 N 步（默认 20，不膨胀）。
- 一致性测试：连续 50 次交替 undo/redo 后 `EditParams` 与操作序列等价；新功能必须接 History。
- 文件：`src-tauri/src/image_engine/history.rs`（新）+ `project.rs` 版本字段，测试 `src-tauri/tests/history_engine.rs`。

### 2.7 Render Pipeline（统一管线）
- 现状：手写线性阶段（11 阶段 + 进度常量），新阶段要同步 `EditParams/clamped/is_neutral/PipelineReport/前端`。
- 方案：`Stage` trait（`name/id/applies(params)/apply(ctx) -> StageReport`）+ `StageGraph` 固定顺序渲染，动态跳过 inactive 阶段；`StageContext { image, params, masks: MaskStore, faces, cancel, progress, reports }`；`PipelineReport` 聚合各阶段质量报告（含降级原因）。
- 一致性：`RenderTarget { Preview { max_edge: 1800 }, Export { max_edge: None }, Thumb }` 显式传入；所有分辨率敏感参数（皮肤 adaptive/质量门、清晰度半径、锐化）按 `face_width / 1600px 标定脸宽` 归一化（阶段 1 做接口，V3 阈值在阶段 3 一并归一化）。
- 新阶段插入点（已核）：背景之后、美肤之前放局部调整；美肤之后放牙齿/补光局部效果；最后放天空与环境光合成。
- 进度单调：由 `StageGraph` 统一分配权重，禁止阶段各自写常量。
- 不破坏保证：阶段注册表默认只登记现有阶段，新阶段 `applies()` 在参数未启用时返回 false；现有默认渲染行为由回归测试锁定（`one_click_regression`、V2/V3 各阶段测试、`pipeline_applies_multiple_stages_in_order`）。

## 3. 阶段 1 施工清单（基础设施实现，下一轮开始）

按依赖顺序，每个 item 一个 commit（或 2-3 个小 commit）：
1. **Mask Engine**：`mask/mod.rs` 全部运算 + 四个旧结构适配 + 质量报告；测试覆盖 erode/dilate/connected_components/边界/羽化等价性（与现有 `finalize_mask` 行为对照）。
2. **Inpainting Engine**：`Patch` 与 `Fill` 实现 + 接口 + 保护区断言 + 质量报告；`Auto` 在无模型时返回 `Degraded(FillOnly)`。不引入新模型。
3. **Local Adjustment Engine**：`LocalLayer` 参数结构 + 渲染算子 + 画笔/线性/径向蒙版生成（复用 Mask Engine）+ 保护/混合测试。
4. **History Engine**：后端栈 + 命令 + 前端接线（替换 `history.ts` 快照，保留 ⌘Z/⇧⌘Z/多步）；覆盖现有参数与新增图层；项目文件版本迁移。
5. **Render Pipeline**：`Stage` trait + `StageGraph` + `RenderTarget` 归一化接口 + `PipelineReport` 聚合；把现有 11 个阶段机械迁移（行为等价回归）。
6. **Segmentation Engine 骨架**：`SegTask/SegProvider` + 能力表 + 现有 YuNet/6 类接入 + 缺失任务的显式 `Degraded`；不做新模型。
7. **缓存与调度**：pipeline 级蒙版缓存（复用 `perception::cache` 键）+ AI 任务调度（复用/扩批量引擎队列：进度、取消、重试、失败原因）。
8. 全量回归 + 阶段报告 `docs/AI_SUITE_V1_STAGE1_REPORT.md` + 功能矩阵更新。

阶段 1 完成定义：上述 7 个引擎接口存在、有单元/集成测试、现有测试全绿（lib 633、vitest 190、one_click_regression 4）、默认渲染行为与基线像素差在容差内（逐阶段等价测试），**不新增任何 UI**（UI 在阶段 2 起逐步接）。

## 4. 阶段 2–6 施工要点（摘要，详细在各自阶段开始前再审计）

- **阶段 2 AI 修复**：先做「选区闭环 + Patch/Fill 修复」可用版本（去路人/穿帮/纹身/胡渣共用）；自动选区依赖阶段 1 分割能力，缺模型时明确「手动选区模式」；每项功能：强度、边缘羽化、选区外保护、前后对比、失败原因。去胡渣/祛纹身需要皮肤纹理重建（祛痘的低通填充不够）→ Patch 合成 + 高频纹理回注。
- **阶段 3 人像美化**：中性灰磨皮 = 现有 V3 之上加「光影分离（高频/低频 + 中性灰引导）」参数，不改默认行为；牙齿美白需 Teeth 分割（Missing→阶段 1 接口返回 Degraded，阶段 3 前必须解决模型/算法，否则该功能 Blocked，不得用嘴部椭圆冒充）；四种补光用局部 mask（高光/肤色/背景保护）+ 亮度/色温分层。
- **阶段 4 天空**：Sky 分割（Missing 模型）+ 边缘精修（Mask Engine 的 erode/dilate/距变 + 颜色去溢色）+ 6 预设 + 自定义图 + 环境光（低频频段匹配到天空区域色温/亮度）；边缘质量检查（树枝/头发）用多尺度边缘差异检测并提示。
- **阶段 5 色彩**：先完成 Color Engine 线性空间迁移与 8 参数→完整参数 UI 复活；局部调色基于 Local Adjustment Engine；追色 2.0 用分区分层 LAB 匹配；9 款预设需真实照片样张。
- **阶段 6 工作流**：批量入口提级到主 UI、批量参数持久化、失败单张重试、结果清单/缩略对比；对比四种模式（原图按住/分屏/滑块/并排）；参数复制、预设管理；性能基线（用 V3 的 release 口径）。

## 5. 不破坏现有能力的保证

1. **默认行为不变**：所有新参数默认 `None/false`；阶段 1 只做重构与接口，`EditParams::default()` 渲染结果与 `7e792a3` 基线逐像素等价（容差 0 或 ≤1 LSB，按阶段测试）。
2. **回归门槛**：每 commit 前跑 `cargo test --lib`（633）、`cargo test --test one_click_regression`、`pnpm vitest run`（190）、`tsc --noEmit`；阶段 1 结束再加「管线等价测试」。
3. **项目文件兼容**：`EditParams` 新增字段全部 `#[serde(default)]`；`ProjectDoc` 加 `format_version`，旧文件可读、新文件对旧版本给明确错误（不静默丢参数）。
4. **非破坏性编辑**：所有新功能只写参数 + 蒙版引用，不写像素；像素只在渲染时生成；导出仍是「原图 + 参数」重算。
5. **命令/IPC 兼容**：不删除既有命令；新增命令按 `commands/<domain>.rs` 注册；前端 `backend.ts` 加类型化包装。
6. **模型闸门**：任何新权重必须先进 `model_registry`（许可四字段 + SHA256 + 来源），未过闸的权重一个字节不读；无模型的路径必须显式 `Degraded`。
7. **特性开关**：`src/lib/featureFlags.ts`（新）控制新面板可见性；未完成功能默认隐藏，避免「有按钮没能力」。

## 6. 模型与许可策略（审计结论见 models.md）

- 现有随包模型只有 YuNet（MIT，训练数据待核验）与 MediaPipe Selfie Multiclass（Apache-2.0，训练数据待核验）——维持现状，新增必入册（四字段许可 + SHA256 + 来源）。
- **运行时限制**：tract-onnx CPU，契约仅单输入 F32 NCHW 固定 shape，无 Inpaint/Matting/Sky 任务类型，无下载器；GPU 为死代码。
- 推荐路径（阶段 2 起）：
  1. **inpainting PoC = MI-GAN（权重 MIT，26MB，官方 ONNX 导出脚本）**，优先级最高；LaMa（OpenCV Zoo，Apache-2.0，88MB）为备选。两者都是 image+mask 双输入，需先扩模型契约（阶段 1 做接口设计，不引入权重）。
  2. **人物/前景分割 = MODNet（Apache-2.0，24MB）**，训练数据待核验；BiRefNet 按需下载（169MB，CPU 4–8s）。
  3. **天空**：无干净开源候选 → 阶段 4 先做「手绘天空 MVP + 边缘融合 + 环境光」的真实可用版本；模型作为后续增量，不得用 HSV 阈值冒充。
  4. **牙齿**：无可用预训练 → 用 YuNet 5 点 + 启发式牙齿区域（唇内高亮低饱和 + 连通域），UI 明确标注算法版，不做「AI 牙齿分割」宣称。
  5. 明确不可引入：RMBG-1.4/2.0、CelebAMask-HQ 系、InsightFace、MAT、SkyAR、Ultralytics YOLO（AGPL）、RVM（GPL-3.0）。
- 许可口径：`license.rs` 目前对 Builtin 要求训练数据也 Allowed，连 LaMa/MODNet 随包都会被拒 → 需法务确认「Unverified + 如实披露」是否可接受；在此之前新模型只能走「按需下载 + 用户确认」或用户自备（Model Hub 口径），默认能力不启用。
- 体积预算：主包只加 MODNet + LaMa（dmg≈170MB）；BiRefNet/SkySeg/SAM 按需；安装包增长需在阶段 2 报告里给出实测。
- Apple Silicon：CPU 推理；性能预算按 V3 release 口径（1600px 预览 <200ms/次、12MP <1s/张）；LaMa 512² 估 1.5–3s/次，需后台任务 + 进度 + 取消 + ROI 内分块。

## 7. 风险与阻塞

| 风险 | 影响 | 处置 |
|---|---|---|
| 可商用 inpainting/分割权重未核验 | 阶段 2/4 的「AI」部分无法按计划交付 | 先交付传统算法 + 手绘选区的真实可用版本，模型作为增量；报告明确标注 |
| tract-onnx 算子覆盖不足（LaMa/Transformer 类） | 即使有许可也可能跑不起来 | 阶段 1 先做算子探测；不可行则维持 Patch/Fill 方案 |
| 16GB 内存 + 40MP | 高分辨率 inpaint/天空可能 OOM | 分块处理 + 峰值预算测试 |
| 统一色彩空间迁移 | 影响所有现有调色观感/回归 | 分阶段迁移 + 逐像素等价测试 + 可回滚开关 |
| 历史引擎从纯前端搬到后端 | 可能引入撤销不一致 | 双写过渡 + 序列等价测试 |
| 人工视觉验收 | 无真人验收不得宣布完成 | 每阶段产出对比图 + 盲评表格，验收状态如实标注 |

## 8. 下一步

阶段 1 立即执行顺序已定（§3）：Mask → Inpaint → LocalAdjust → History → Pipeline → Segmentation 骨架 → 缓存/调度 → 回归 + 报告。第一个 commit 从 **Mask Engine** 开始；每个 commit 附带测试与简短说明，不合并大提交。
