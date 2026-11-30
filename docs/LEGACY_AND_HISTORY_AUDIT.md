# LUMI RETOUCH · 历史演变与技术债审计

> 审计对象：HEAD `20adf0b`（2026-11-30）
> 审计范围：全部 74 个 commit、当前前后端源码、`.lumi` 项目格式、打包产物
> 结论分级：**有意设计** / **历史遗留** / **为已不存在的问题而引入**
> 可移除置信度：**高**（无调用者、无 UI 入口、无数据风险）/ **中**（需产品决策或涉及旧项目文件）/ **低**（不建议动）

---

## 一、时间线：10 天、74 个 commit、11+ 轮

单作者、无 PR 流程，全部直接提交到主干。每轮 = 代码提交 + `docs/ROUND*_REPORT.md` + 验收截图 + 一条「回填 SHA」提交（共 14 条）。

| 日期 | 阶段 | 关键提交 | 交付 |
|---|---|---|---|
| 11-20 | 底座 + Round2 | `14deaa9` `016f8f9` | 统一图像引擎、调色、非破坏项目、人脸检测 |
| 11-20 | Round3 | `91a8120` | AI 美肤、皮肤蒙版、多人脸独立参数 |
| 11-20 | Round4 | `ba183f7` | 面部塑形 LEVEL 1/2、faceId 持久化、稠密关键点 |
| 11-20 | Round5 | `f536642` | 手动人物蒙版、身材调整、背景引擎 |
| 11-20 | Round6 | `937b304` | 智能精修建议、预设库、批量导出 |
| 11-21 | Round7 | `3d90597` | RAW 引擎、ICC 色彩管理、GPU 内核 |
| 11-21 | Round8/8.1 | `479416f` `a9970dc` | 人脸 Provider 抽象、能力门控、模型库 |
| 11-21 | Round9 | `5e92e22`… | 项目恢复状态机、原子快照、NME 工具链 |
| 11-22 | Round9.1 | `fa41a06` | 持久化等价性、原子保存、UUID 合并 |
| 11-22 | Round10 | `d075282`…`3104bf4` | 类型化 changeset 保存、TIFF 导入、LibRaw feature 隔离、Beta 打包 |
| 11-22 | Round11 | `ff91cee`… | 统一模型注册表与推理准入链 |
| **11-22 22:21→23:07** | **产品转向** | `452278e` → `cffaa19` | **九工作区 → 双入口（一键精修 / 手动调整）** |
| 11-23 | G11–G16 | `a60f71d`…`e9ac982` | 几何底座、人像分析、AI 瘦脸瘦身、一键集成、手动八项 |
| 11-23 | P0 + 磨皮重写 | `1771aa3` `71e6d7b` `76c62ee` `1d346f1` | 修伪影 → SkinRetouchEngine 重写 → 3 层排障 |
| 11-24 | S1.2.2 | `c531b7c` | 修 warp 自污染（梳纹/鬼影根因） |
| 11-30 | 收尾三提交 | `f71af80` `70de110` `20adf0b` | 美肤升级 + 项目管理、空格看原图、zustand 黑屏修复 |

### 唯一的架构转折点

`452278e`（22:21）的审查报告指出 9 个工作区里 4 个是工程页、批量美肤静默失效等问题；**46 分钟后** `cffaa19`（23:07）落地双入口。设计依据是 `docs/SLIMMING_AUDIT_AND_DESIGN.md`（583 行，后被删）引用的「主理人裁决 Q1–Q4」，**属于有意的产品决策，不是顺手重构**。

转向后结构稳定至今，但承诺的三件事没有兑现：

1. **回滚开关是死的** —— `SLIM_UI_ENABLED = true` 注释写「false 时回退到旧的九工作区切换」，但旧的 9-Tab TopBar 已删、该常量**全仓从未被 import**（`src/components/slim/featureFlags.ts:9`）。
2. **「只保留两个入口」12 小时内回潮** —— 设计文档明令暂缓的瘦脸/瘦身，在 11-23 12:56/12:59 由 G14/G15 重新加回（`ManualPanel.tsx:272,289`），注释「手动调整面板：只六项」已失真。
3. **审查报告列出的 Beta 前必做项未闭环** —— 批量参数来源、图库删除无确认、导出设置仅两项等问题原样保留。

---

## 二、有意为之的设计（不要当技术债清理）

| # | 设计 | 证据 | 说明 |
|---|---|---|---|
| 1 | **单一渲染管线，预览=导出** | `image_engine/pipeline.rs:73` | 两处调用同一 `render_with_report`；README 的核心承诺 |
| 2 | **非破坏参数 + 类型化持久化** | `changeset.rs`(1097 行) 的 revision 冲突保护、幂等 `requestId`、rebase | Round10 的正经设计，非过度工程 |
| 3 | **能力不删、只隐藏** | `featureFlags.ts:4-5,14-21` | 主理人 Q3 裁决：批量/RAW 收进「文件」菜单。这是**有意的**，但执行不彻底（见第三节） |
| 4 | **旧调整清理兼容层** | `AdvancedSettings.tsx:20-23` | 与转向同一次提交引入，作者自认「这是本轮兼容性的关键」 |
| 5 | **许可台账与合规边界** | `MODEL_LICENSE_REGISTER.md`、`tauri.beta.conf.json` | Beta 构建正确排除 LibRaw 资源；`--no-default-features` 经实测确实传到 cargo |
| 6 | **质量评估器与逐环节执行报告** | `FaceRetouchReport` 12 个字段、`quality.rs` 732 行 | 虽由返工驱动，但已成为回答「这次到底跑没跑」的固定设施，且已上 UI |
| 7 | **`extra` 未知字段保留** | 8 处 `#[serde(flatten)] extra` + `mergeUnknownKeys` | 便宜且有防御价值，见第五节 |
| 8 | **legacy 兼容分支** | `merge_saved_faces`、`FaceFrame::stable_key` 的 `legacy-{id}`、`legacy_strength` 取 max | 服务真实存在的旧 `.lumi`，是活的 |

---

## 三、历史遗留：无入口、无调用者

### 3.1 前端：15 个死面板，5,309 行

两类不同性质：

**(a) 静态不可达（连 import 都没有）—— 3,131 行**

`Inspector.tsx` 全仓只有自引用，**没有任何地方 import 它**，其下 8 个子面板因此全死：

```
Inspector 385  FacePanel 179  BeautyPanel 792  ReshapePanel 440  BodyPanel 354
BackgroundPanel 368  SubjectMaskPanel 355  HslPanel 73  CurveEditor 185   = 3,131
```

**(b) 动态不可达（被 App.tsx import，但 workspace 永不等于其值）—— 2,178 行**

`workspace` 只能由「文件」菜单设置为 `batch`/`raw`（`featureFlags.ts:18-21`），故下列分支永不渲染：

```
SmartPanel 327  PresetPanel 478  ColorPanel 319  PerformancePanel 184
AiPortraitPanel 516  ModelHubPanel 354                                     = 2,178
```

**(c) 死代码确实进了发布包** —— 实测 `dist/assets/index-*.js`（446,615 B）中含 **89 个只存在于死面板的中文字符串**（如「应用智能精修建议」「我的预设」「自定义预设已删除」）。

**(d) 连带死重**

- CSS：`app.css` 4,060 行中约 **1,624 行（40%）** 只服务死组件独占的 241 个类名。
- Store：`EditorState` 300 个成员中 **104 个**只被死组件使用（`updateParam`、`resetGroup`、`setCurve`、`updateHsl`、`setLut`、`updateFaceBeauty`、`setColorSettings` 等核心 setter 全在其中 —— 新 UI 走整包 `applyExternalParams`，这些细粒度 setter 已无消费者）。
- IPC：`backend.ts` 86 个 wrapper 中 **36 个**只被死组件调用。

### 3.2 Rust：命令层 85 个中约 57 个（≈67%）从正式 UI 不可达

可达的只有约 23–28 个（`pick_images`/`load_images`/`render_preview`/`export_image`/`save_project`/`apply_project_changeset`/`open_project`/`detect_faces`/`analyze_beauty`/`analyze_retouch`/`restore_faces`/`plan_face_shape`/`plan_body_shape`/`preview_subject_mask`/`reshape_mesh`/`batch_*`/`raw_capabilities` 等）。

不可达的 57 个连带的子系统：

| 模块 | 行数 | 证据 | 判断 | 置信度 |
|---|---|---|---|---|
| `src/gpu/` + `commands/gpu.rs` | 975 + 48 | **`pipeline.rs` 零引用**；`exposure_with_fallback`/`curve_with_fallback` 注释称「供管线调用」但全仓零调用；唯一消费者 `PerformancePanel` 不可达 | 为一次从未发生的管线接入而写 | **高** |
| `src/geometry/` | 1,014 | 生产引用仅 `body/analysis.rs:15` 的 `ProtectionMask` 类型，而使用它的 `background_protection`/`body_edge_protection` **本身零调用**；其余只有 `tests/geometry_foundation.rs` | G11 底座交付后 G13/G14 未采用 | **高** |
| `face_reshape/landmarker.rs` | 223 | 全仓唯一引用是 `mod.rs:20` 的声明本身 | 与 `face_intelligence::provider` 并行的第二套已废弃抽象 | **高** |
| `inference/gpu_stub.rs` + `PlanHandle::Gpu` | 120 | 仅 re-export，零构造 | R11 预埋占位 | **高** |
| `retouch/smoothing.rs` 旧磨皮 | ~180 | `smooth_skin`/`mean_skin_luma`/`texture_energy` 零调用；仅 `line_smoothing` 被 `eyes.rs:122` 使用 | S1 已被 `skin_engine` 替代 | **中高** |
| `retouch/bilateral_grid.rs` 调试/实验分支 | ~150 | `GridDebugCapture`、`_debug`、`_splat_experiment` 零引用（实验函数只被一个测试调用） | S1.2.2 消融实验残留 | **高** |
| `commands/model_status.rs` + `snapshot.rs` + `Registry` | ≈1,240 | 4 个命令前端零调用点 | R11 权威层做了但没接 | **高** |
| `commands/preset.rs` + `image_engine/preset.rs` | 1,728 | 11 命令全无可达调用者；`BatchWorkspace` 的预设下拉因 `state.presets` 恒空而永不触发 | Round6 预设库 + 面板 | **高**（代码）/ **中**（若产品要回滚） |
| `commands/color.rs` + `color_management/display.rs` | ≈416 | 8 命令仅 `ColorPanel` 调用；display 链仅软打样命令 | 色彩**核心**是活的（ICC 输入/导出），只有命令层死 | **高** |
| LEVEL 3 / 稠密关键点生成链 | ≈2,000 | 唯一生产者 `analyze_photo_faces` 只被不可达的 `AiPortraitPanel` 调用；启动时 active provider 恒重置为 yunet，旧项目恢复必经 `matches_identity` 失败 → `dense/level3` 恒 `None`；`push_dense_points` 调用次数为 0 | Round8/9 未完成能力，README 已列为已知限制 | **高**（生成链）/ **中**（schema 字段） |

> **重要修正**：`ai_engine/model_registry/`（2,830 行）**不是整体死代码** —— `builtin/verify/license/spec/locate` 是 YuNet 与皮肤分割模型的 SHA/许可准入闸门，**是活的**。死的只是 `Registry` + `snapshot.rs` + 命令层（≈1,240 行）。

### 3.3 参数层：25 个顶层字段中 11 个（44%）无任何可达写入者

| 字段 | 可达 UI 能改 | Rust 仍消费 | 说明 |
|---|---|---|---|
| `whites` / `blacks` | ❌ | ✅ `grade.rs:71-72` | 僵尸 |
| `clarity` / `sharpness` / `grain` / `vignette` | ❌ | ✅ `pipeline.rs:263-282` | 僵尸 |
| `skinSmooth`（第二轮旧字段） | ❌（唯一活路径是**置 0**） | ✅ `pipeline.rs:359` | 僵尸，双端注释仍写「保留项目兼容」 |
| `hsl`（24 叶） | ❌ 仅死 `HslPanel` | ✅ `grade.rs:33-55` | 僵尸对象 |
| `curves`（4 通道） | ❌ 仅死 `CurveEditor` | ✅ `grade.rs:58-59` | 僵尸 |
| `lut` | ❌ 仅死 `Inspector` | ✅ `grade.rs:26-31` | 僵尸；**旧项目引用已删的 .cube 会让预览/导出永久报错**，唯一清除入口是「旧调整清理」 |
| `background`（16 叶） | ❌ 仅死 `BackgroundPanel` | ✅ `pipeline.rs:168` | 僵尸对象 |

另有 5 个「部分可达」字段仍带一批不可写死的子结构：`subjectMask` 8 项、`body` 的 `anchors`/`strokes`/`maskStrokes`、`manualMask` 3 项、`reshape.manual`（6 种 WarpMode 全不可达）、`reshape.eyes/nose/mouth/chin`（22 字段 LEVEL 3）。

**量化代价**（实测序列化）：
- 默认 `EditParams` = 83 叶 / 1,312 B compact / **2,030 B pretty**。
- 真实文件 `~/Documents/lumi-batch-out/round6-acceptance.lumi` 单照片 params 2,031 B，其中**无 UI 可改的组占 1,133 B ≈ 56%**。
- 真实文件 `~/Documents/lumi-project-1.lumi` 27,088 B，其中 `faces` 记录 16,982 B（含 13,231 B 稠密关键点）——**一个「未来 AI」数据块比全部编辑参数大 4 倍**，而当前 Provider 恒丢弃它。
- 热路径：`paramsKey = JSON.stringify(params)` 被用作渲染缓存键与 undo/dirty 判定（`params.ts:1136`、`usePreviewRenderer.ts:53`），**每次参数变化都把 2KB+ 僵尸字段序列化一遍**。

### 3.4 格式层：协议比 UI 模型完备

| 结构 | 状态 | 置信度 |
|---|---|---|
| changeset `updateReshapeParams` / `updateBatchParams` | 双端 enum + 实现 + 校验 + 测试，但 **0 生产者**（reshape 实际走 `updatePhotoParams`） | **高** |
| changeset `addMask`/`updateMask`/`removeMask` + `ProjectPhoto.masks` | **从第一版起就是硬编码 `masks: []`**，从未有任何编辑 UI | **高** |
| `ProjectPhoto.subjects` / `maskMeta` | 每次保存由 `params.body`+`subjectMask` **派生重建**的副本；真实文件里 `maskMeta` 非空而 `subjects: []`，自相矛盾 | **高** |
| v1/v2 迁移日志层（`< PROJECT_VERSION` 分支、`count_unknown_fields`、`append_migration_log`） | **空墓**：v1 存活约 4 小时、v2 存活 **34 分钟**，均早于 Beta 打包（第一版发行就是 v3），本机迁移日志目录从未生成 | **高**（保留 `> PROJECT_VERSION` 拒绝即可） |
| `reshape.face.length` / `balance` | 可达 UI 恒写 0；唯一非零写入者是未被引用的 `face_reshape/presets.rs` | **高** |
| `ProjectColor` / `ProjectCompute` | 存了但从不生效：`open_project`/`export_image` 从不把项目色彩设置推给 `ColorEngine`；`compute.preference` 只写不读 | **中** |

### 3.5 文档与注释

- **7 处指向已删文档的悬空引用**（`2892abd` 删了 85 个 `docs/*.md` 但未回扫）：
  `THIRD_PARTY_LICENSES.md:34,59`、`MODEL_LICENSE_REGISTER.md:172`、`model_registry/mod.rs:241`、`commands/model_status.rs:413`、`tests/round10_performance.rs:4`、`tests/round10_real_photos.rs:4`。
  其中两条是**合规材料的指针**，属实质影响。
- **README 自身悬空**：`README.md:224` 指向 `docs/ROUND10_RELEASE_CHECKLIST.md` 与 `docs/ROUND10_REAL_PHOTO_WORKFLOW.md`，两者均已删除。
- **193 处带轮次编号的注释**（`第二轮`/`Round 9.1`/`G14`/`S1.2`/`LEVEL 3`），其中已知失真：`ManualPanel.tsx:122`「只六项」（实际八项）、`face_mesh.rs:8`「dense 永远 false」（`face_mesh.rs:353` 又有 dense 分支）。
- 16 个 `#[ignore]` 集成测试依赖 `beauty-validation/`（gitignore）与本机照片，仓库内不可复现（设计上「缺失时跳过，不伪造」，属可接受的取舍）。

---

## 四、为已不存在的问题而引入

| # | 对象 | 问题当时存在，现在已消失的原因 | 现状 | 置信度 |
|---|---|---|---|---|
| 1 | `SLIM_UI_ENABLED`「回退九工作区」 | 旧的 9-Tab TopBar 已删，回退目标不存在 | 常量从未被 import，永远只能 true | **高** |
| 2 | P0 对 `smoothing.rs::smooth_skin` 的 halo/软蒙版修复（`1771aa3` 13:46） | **81 分钟后** `71e6d7b`(15:07) 把调用点换成新引擎 | 该函数全仓零调用，P0 的打磨随之作废 | **高** |
| 3 | GPU 管线接入胶水 `exposure_with_fallback`/`curve_with_fallback` | 管线从未接 GPU，未来也不会（入口已删） | 注释「供管线调用」与事实相反 | **高** |
| 4 | `bilateral_grid_smooth_splat_experiment` + `SplatMode::Bilinear` | S1.2.2 已用 24 组消融证明网格无罪，实验结论已达成 | 实验分支仍留在正式文件 | **高** |
| 5 | **「旧调整清理」与瘦脸/瘦身的语义冲突** | 清理器把 `reshape`/`body` 判为「旧调整」（`slim.ts:1284-1287`），而**可达的瘦脸/瘦身滑块写的正是这两个结构**（`slim.ts:237-303`） | **当前真实用户可见缺陷**：拉一下瘦脸 → 高级设置提示「1 项旧调整在生效」→ 点「全部清除」→ 刚做的瘦脸被抹掉（`slim.ts:1323-1324` 置 `reshape: []`、`body: []`）。单测还把 `reshape.face.slim=30` 当 legacy 固化了（`slim.test.ts:723-751`） | **立即修** |
| 6 | `compute.preference` 项目字段 | GPU 从不参与渲染 | 只写不读 | 中 |
| 7 | RAW 引擎的默认 feature | Round10 以许可审核为由封死导入入口（`decoder.rs:68-76` 对所有构建都拒绝） | 默认 `app:build` 仍静态链接 4.5 MB LibRaw、`--no-default-features` 仍编译约 1,400 行算法（实测 dep-info：`demosaic.rs` 被编、仅 `libraw_ffi.rs` 被裁） | **高**（改默认 feature） |
| 8 | `masks` 蒙版层通道 | 从第一版起就没有编辑器 | 双端一套 changeset 操作 + 校验，永久空转 | **高** |
| 9 | v1/v2 迁移层 | v1 存活 4 小时、v2 存活 34 分钟，均无发布物 | 约 90 行生产代码 + 2,500 行测试服务于一个从未发生的迁移 | **高** |
| 10 | `face_reshape/presets.rs` | 从未被引用 | 93 行死模块 | **高** |

### 反复返工为何留下这么多防御代码

P0→S1→S1.1→S1.2→S1.2.2 并非同一根因修 5 次，而是 **1 次重写 + 3 层排障，根因分散在 3 个子系统**（旧 `smoothing.rs` / 新 `bilateral_grid`+`frequency` / `face_reshape/warp.rs`）。

但**同类坑确实重犯**：P0 已在旧代码修过「ROI 无 halo / 蒙版硬切」，S1 重写没有继承这两条纪律 → S1.1 重新给引导滤波加 halo、S1.2.2 再次给 `even_low` 加 halo、给保护蒙版连续化。这直接解释了今天代码里为什么有：
`DEBUG_OVERLAYS_ENABLED` 总开关、`quality.rs` 从 193 行涨到 732 行、全仓 67 处 `is_finite`、16 个 `#[ignore]` 诊断测试、2 个一键诊断脚本、以及「绿测试不等于有效测试」这条写进 `.workbuddy/memory` 的教训。

这类代码**不建议当技术债清理** —— 它们是被真实事故买来的保费。

---

## 五、可安全移除清单

### 阶段 0（先修 bug，优先于任何删除）

- **修「旧调整清理」与瘦脸/瘦身的语义冲突**：`auditLegacyAdjustments` 应只统计「当前无 UI 可写」的字段（排除 `reshape.face`/`body.shape` 中滑块可写的轮廓项），或把这两个结构从清理列表移除。
- 补全 `.lumi` 保存时**每张照片的 `color.output` 从不推给后端 `ColorEngine`** 的回路（否则是「存了不生效」）。

### 阶段 1（高置信、低风险、可独立回滚）

| 项 | 收益 |
|---|---|
| 删除 9 个静态死面板 + 6 个动态死面板（15 文件 5,309 行）及其独占 CSS（≈1,624 行） | 前端代码 −23%，CSS −40% |
| 删除只被死面板使用的 104 个 store 成员、36 个 IPC wrapper、约 57 个 Tauri 命令 | 命令面从 85 收敛到 ~28，**攻击面同步缩小** |
| 删除 `src/gpu/` + `commands/gpu.rs` + Cargo 的 `wgpu`/`pollster` | macOS 目标少 **18 个 crate**（naga/wgpu-core/wgpu-hal…），debug rlib 少约 117 MB，Beta 包不再链 wgpu |
| 删除 `src/geometry/`(1,014) + `landmarker.rs`(223) + `gpu_stub.rs`(120) | Rust −1,357 行 |
| 删除 `smoothing.rs` 的 `smooth_skin`/`mean_skin_luma`/`texture_energy`（保留 `line_smoothing`） | 消除 P0 的无效修补 |
| 删除 `bilateral_grid.rs` 的 debug/实验分支（≈150） | 正式文件里不再有非正式算法 |
| 删除 `commands/model_status.rs` + `snapshot.rs` + `Registry`（≈1,240，保留 `builtin/verify/license/spec/locate`） | 模型准入链保留，权威层去掉 |
| 删除 LEVEL 3 生成链（`level3_gate`、`dense.rs`、apple_vision Provider、analyze/probe 命令、`push_dense_points`、`attach/clear_analyses`），**保留 `dense/level3` serde 字段** | 简化 `restore_faces`（其恢复逻辑反正恒 None） |
| 删除 7 处悬空文档引用 + 修正 README:224 | 文档可信度 |
| 删除 `SLIM_UI_ENABLED` | 消除假承诺 |

### 阶段 2（需产品决策或涉及旧数据）

| 项 | 前置判断 |
|---|---|
| preset 子系统（1,728 行 + 11 命令 + PresetPanel） | 若要保留「回滚」叙事，至少应让 `BatchWorkspace` 的预设下拉能真正拉到数据，否则是空下拉 |
| 色彩命令层 + `display.rs`（≈416 行） | 软打样是否仍是产品路线 |
| `face_intelligence` 主体（≈4,000 行） | 与 `restore_faces`/项目 schema 耦合，需同时简化 LEVEL3 恢复 |
| 僵尸参数（hsl/curves/lut/background/whites/blacks/clarity/sharpness/grain/vignette/skinSmooth） | **Beta 时期 UI 曾可达，磁盘上可能有真实用户值**。删除需升 `PROJECT_VERSION=4` + 一次性迁移策略；若不删，至少要修阶段 0 的冲突 |
| `masks` 通道、`subjects`/`maskMeta` 派生副本、v1/v2 迁移层、`updateReshapeParams`/`updateBatchParams` | 纯格式清理，删后旧文件由 `extra` 兜住 |
| RAW：把 `raw` 从 `default` features 移除，并用 `feature="raw"` 门控 `demosaic`/`develop`/`xtrans` + `develop_from_path` | 保留许可通过后重开的能力，立刻少编译 1,400 行、默认构建不再链 4.5 MB LibRaw |

### 不要删（有意的兼容）

`extra` 未知字段保留机制、`merge_saved_faces` / `stable_key` 回退、迁移日志（仅保留 `> PROJECT_VERSION` 拒绝）、`legacy_strength` 取 max、`raw`/`color`/`compute` 的 schema 字段、`commands/batch.rs` 主体（唯一仍可达的旧能力）、`raw_capabilities`（用于诚实提示「未开放」）、`quality.rs` 的评估与 `is_finite` 防御、16 个诊断测试与 2 个诊断脚本。

---

## 六、一句话总结

> 这个仓库用 10 天做完了「专业九工作区修图应用」的全量引擎，第 3 天晚上因一次 UX 审查转向「双入口」，**结构转过去了、清理没做完**：旧面板选择「隐藏而非删除」，直接导致 15 个死面板（5,309 行）、40% 的死 CSS、67% 的死命令，以及一个为了给「隐形的旧参数」兜底而发明的「旧调整清理」——它反过来与新的瘦脸/瘦身功能语义冲突，是当前最该先修的真 bug。
>
> 技术债的主因不是能力弱，而是**两次方向切换都没有付清理成本**：第一次是 Round7 的 RAW/GPU（许可与产品双重原因封死），第二次是 11-22 的双入口。可安全移除的部分约 **前端 5,300 行 + Rust 1.2 万行（≈25%）+ 18 个 crate**，且删除不影响渲染管线的任何一条承诺。

---

*本报告为只读审计，未修改任何源码。所有结论均带 file:line 或提交号证据；不确定处已标注置信度。*
