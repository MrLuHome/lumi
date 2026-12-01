# AI Suite V1 · 阶段 1 报告：底层基础设施

- 基线 commit：`5dbcea9`（阶段 1 审计与实施方案）
- 交付 commit：`b82c44c`（Inpaint）、`e4cbe66`（Mask）、`6082280`（Segmentation）、`fe2e69a`（Local Adjust）、`e1fed10`（History）、`90d20f1`（Render Target）、`42ee52d`（Cache/Scheduler）
- 范围：只做底层引擎与测试，**不新增 UI、不改现有渲染行为**；UI 接线在阶段 2+ 逐功能进行（不允许先摆假按钮）。

## 1. 七引擎落地状态

| 引擎 | 模块 | 状态 | 测试 |
|---|---|---|---|
| Mask Engine | `src-tauri/src/ai_engine/mask/mod.rs` | ✅ 完成 | 12 单元测试 |
| Segmentation Engine | `src-tauri/src/ai_engine/segmentation/engine.rs` | ✅ 骨架 + 可用任务真实执行 | 6 集成 + 2 单元 |
| Inpainting Engine | `src-tauri/src/ai_engine/inpaint/mod.rs` | ✅ Patch/Fill 真实实现 + Model 显式降级 | 7 集成 |
| Local Adjustment Engine | `src-tauri/src/ai_engine/local_adjust/mod.rs` | ✅ 完成（复用全局实现） | 7 集成 + 2 单元 |
| History Engine | `src-tauri/src/image_engine/history.rs` | ✅ 后端栈完成，未接 IPC | 7 单元 |
| Render Pipeline | `src-tauri/src/image_engine/render_target.rs` | ✅ 目标策略 + 一致性测试，命令层迁移待后续阶段 | 4 集成 + 1 单元 |
| Cache / Scheduling | `ai_engine/cache.rs`、`ai_engine/scheduler.rs` | ✅ 通用实现，阶段 2 首个重任务接入 | 8 单元 |

## 2. 各模块要点

### 2.1 Mask Engine（`ai_engine/mask/mod.rs`）

- 统一容器 `MaskBuffer { x0, y0, width, height, alpha }`，ROI 外语义固定为 alpha=0；
- 运算：`feather / erode / dilate / threshold / resample_to / union / intersect / subtract / invert / distance_transform(chamfer) / connected_components / holes / paint_circle / paint_stroke / cropped / to_full / from_full`；
- 质量：`MaskQuality { coverage, active_pixels, mean_alpha, bounds, edge_width_px, components, holes, largest_component_ratio, touches_border }` + `warnings()`；
- 适配器：`From<&PerceptionMask>`、`From<&SkinMask>`、`From<&SubjectMask>`，把审计发现的「四套互不兼容蒙版」收敛到一个中间层（旧结构保留，不破坏既有调用）；
- 已知边界：`distance_transform` 用 chamfer 3-4 近似（±2% 误差，够羽化/按距离降权用）；`connected_components` 4 邻接。

### 2.2 Segmentation Engine（`ai_engine/segmentation/engine.rs`）

- 统一任务枚举 `SegTask{FaceDetect, SkinParsing, Person, Sky, Teeth, Object}`；
- 能力表 `capabilities()` 如实声明：人脸检测（YuNet）、皮肤解析（MediaPipe Selfie）可用；Person/Sky/Teeth/Object **缺失**并给出原因；
- 缺失任务返回 `SegDegrade::ModelUnavailable` + 1×1 空蒙版，**不做 HSV/椭圆冒充**；
- 皮肤解析在模型缺失时仍返回几何蒙版，但 `degraded` 必须为 `ModelUnavailable`，`provider=None`；新增 `skin_segmentation::model_available()` 作为判断依据；
- FaceDetect 真实调用 `FaceEngine::detect` 并返回检测框与 ROI 蒙版（框≠语义分割，已在文档注明）。

### 2.3 Inpainting Engine（`ai_engine/inpaint/mod.rs`）

- `InpaintMethod{Auto, Patch, Fill, Model{model_id}}`；`InpaintQuality{filled_px, method_used, degraded, residual_score, boundary_gradient, max_outside_delta, warnings}`；
- Patch：按连通域用「选区外侧边界环」做 SSD 匹配 8 方向×3 距离的候选源，平移合成，失败退回扩散并标 `NoValidSource`；
- Fill：Gauss-Seidel 调和插值（边界固定、200 轮、提前收敛）；
- Model：没有通过许可/契约闸门的模型时显式 `Degraded(ModelUnavailable)` 并真实执行 Patch，报告里 `method_used` 写真实方法，不允许 UI 标注为 AI；
- 选区外像素逐字节不变（测试逐像素断言）。

### 2.4 Local Adjustment Engine（`ai_engine/local_adjust/mod.rs`）

- `LocalAdjustments{exposure, contrast, highlights, shadows, saturation, temperature, tint}`；
- 实现方式：只在蒙版 ROI 上构建 `EditParams` 交给已验证的 `GradePlan::apply`，再用 alpha 合成 —— 局部曝光与全局曝光是**同一个公式**，不会出现两套调色；
- 支持羽化/反转/不透明度；选区外不变；`skipped_reason` 明确告诉 UI 为什么没处理。

### 2.5 History Engine（`image_engine/history.rs`）

- `HistoryStack`：`EditParams` 快照历史，`push/undo/redo/jump_to/meta`；新操作截断 redo、容量默认 200 条、相同参数去重；
- 未接 IPC：前端现有快照历史仍在工作，后端栈在阶段 5 参数体系与阶段 2 操作记录接入时启用，届时不保留两套并行历史。

### 2.6 Render Pipeline（`image_engine/render_target.rs`）

- `RenderTarget{Preview{max_edge, interactive}, Export}` + `render_for_target`：预览与导出调用**同一个** `pipeline::render_with_report`，缩放策略集中（复用 `buffer::fit_within/resize`）；
- 测试锁定：同分辨率时预览与导出逐字节一致；像素无关参数的预览/导出差异 <0.02；预览不放大；
- 命令层尚未迁移到这个入口（`commands/render.rs` 仍在做自己的 resize），迁移在阶段 2 引入首个新渲染阶段时统一做，避免大改。

### 2.7 Cache / Scheduling（`ai_engine/cache.rs`、`ai_engine/scheduler.rs`）

- `BudgetCache/SharedCache`：内容指纹为键、字节预算 LRU、命中/未命中/淘汰统计、超预算单条拒绝；
- `HeavyTaskGate`：重任务串行（避免预览与 40MP 修复/推理抢 CPU）、排队前与开始前双检取消、统计 active/waiters/acquisitions；
- 当前尚未接入具体功能（阶段 2 的去路人/祛纹身是首批消费者），这是有意的：先把接口和测试做好，避免每个功能各写一套。

## 3. 与审计缺口的对照

| 审计发现 | 阶段 1 处理 |
|---|---|
| 蒙版 4 套容器、缺腐蚀/膨胀/距变/连通域/质量 | Mask Engine 统一容器 + 全部运算 + 质量报告 + 三向适配器 |
| 分割能力与 UI 标注不一致 | Segmentation Engine 能力表 + 显式降级，禁止冒充 |
| 局部调色零实现 | Local Adjustment Engine 真实可用（引擎层） |
| 历史只有前端快照 | 后端 HistoryStack（未接 IPC，阶段 5 迁移） |
| 预览/导出策略分散 | Render Target 统一入口 + 一致性测试 |
| 无缓存/无任务调度 | 通用 BudgetCache + HeavyTaskGate |
| 修复能力零实现 | Inpainting Engine Patch/Fill 真实实现（Model 待许可拍板） |

## 4. 测试与回归证据

- `cargo test --lib`：**666 passed / 0 failed / 3 ignored**。
- 新增集成测试：
  - `tests/inpaint_engine.rs`：7 passed
  - `tests/seg_engine.rs`：6 passed
  - `tests/local_adjust_engine.rs`：7 passed
  - `tests/render_consistency.rs`：4 passed
- 原有能力回归在阶段 1 期间未动渲染/UI 代码，仍以阶段 0/A 的测试套件为准；本报告提交前重跑 `one_click_regression` 与前端检查（见最终 commit 信息/交付消息）。

## 5. 未完成 / 下一阶段依赖

1. **模型许可拍板**：inpainting 只有 Patch/Fill；LaMa/MI-GAN 等权重的训练数据许可需要产品/法务口径，未拍板前不接入（报告里 `InpaintingV1_RESOURCES.md` 会如实写明）。
2. **tract 契约扩展**：双输入/动态 shape 模型暂不能加载，阶段 2 首个模型接入前需要扩展 `inference/cpu_tract.rs`。
3. **UI 接线**：阶段 1 各引擎尚无用户可点入口 —— 阶段 2 起每完成一个功能同时接真实 UI + 命令 + 撤销，不做只有按钮的假页面。
4. **History 迁移**：后端栈已就绪，但前端仍是旧快照；阶段 5 统一历史（含导出/批量/RAW）时切换。
5. **Render Target 迁移**：命令层仍走各自 resize，阶段 2 引入新渲染阶段时统一迁移。

## 6. 结论

阶段 1 的 7 个基础设施模块全部落地并通过测试；没有改动现有渲染行为，也没有新增未接线的 UI。
下一阶段（AI 修复四件套）可以开始：Mask Engine 提供选区、Inpainting Engine 提供修复、Cache/Scheduler 提供重任务管理、Segmentation 能力表负责如实降级。
