# LUMI RETOUCH 第二代 AI 人像引擎重构 · 阶段 E 报告：统一管线与质量控制

> 阶段：E（统一管线与质量控制）
> 工作区：`/Users/lu/Documents/lumi人像`，Rust crate 在 `src-tauri/`
> 基线：`HEAD = 6ae3ff6`（阶段 B 祛痘检测器已提交）+ 工作区中其他 agent 的未提交改动
> 测量环境：macOS debug 构建，1600px 预览素材，`--test-threads=1`；测量期间同机还有
> 其他 agent 的 `cargo test` 在跑（CPU 争用），因此**绝对耗时偏高、比值可信**。
> 唯一允许且实际修改的公共模块：`src-tauri/src/image_engine/mod.rs:21`（新增一行 `pub mod qc;`）。
> **未改动** `src-tauri/src/ai_engine/retouch/**`、`ai_engine/perception/**`、`face_reshape/**`、`commands/**`。

---

## 1. 摘要

| 项 | 结论 | 证据 |
|---|---|---|
| 进度非单调（P0） | **已修复**。进度点按执行顺序重排，并加 `MonotonicProgress` 包装器兜底；任意两次回调非递减、值域 `[0,1]`；新增 2 个 lib 单测 + 1 个真实素材 e2e 测试 | 本文 §3.1、§5.1 |
| `over_smooth_risk` 恒 0 | **不在阶段 E 修复范围内**（归阶段 B 重建）。本次补充根因 file:line 证据与「即使合成重度磨皮仍报 0」的新实测；定稿时观测到阶段 B 新标定已在途（轻 0.0000 / 重 0.1623），阶段 E 的 QC 透传无需改动即可承接 | 本文 §3.2、§5.2 |
| 感知缓存复用 | 阶段 A 已把 `build_skin_mask → perception::parse_cached` 接好；`render_with_report` 全链路**无重复解析/推理**（1 张脸 → 冷渲染恰好 1 次未命中）。同一 image+geometry 二次渲染 **2,420ms → 376ms（6.44×）**，像素完全一致 | 本文 §3.3、§5.3 |
| 像素变化量 vs 视觉质量 | 新增 `image_engine::qc`：只报告**可计算的结构指标/代理指标**，`visual_quality_available=false`，并在 `known_limits` 里明文写「已知局限：非视觉质量」；不保留任何假分数 | 本文 §3.4、§4.2 |
| 回归 | 阶段 E 验证时刻 `cargo test --lib` **614 passed / 0 failed / 3 ignored**（基线 603 + 本次 7 + 并发 agent 新增）；定稿前全量 624 passed / 1 failed（失败为他人正在开发的 `retouch/lip_exclusion` 单测，与本阶段无关）；`one_click_regression` **4 passed** | 本文 §6 |

---

## 2. 任务与范围

原始阶段 E 任务包含四件事：进度单调性、`over_smooth_risk` 重建、感知缓存复用、统一 QC 报告结构。
阶段执行中途 lead 澄清范围（m00055）：

- `over_smooth_risk` 与美肤指标位于 `ai_engine/retouch/**`，现由另一 agent（phase-b-skin）重建，阶段 E **不得修改**该目录；恒 0 根因只写进本报告。
- 阶段 E 自身范围改为：① `image_engine/pipeline.rs` 进度单调（含测试）；② 感知缓存复用 + `render_with_report` 性能对照；③ 统一 QC 报告的**结构**（在 `image_engine` 内组装/透传现有指标，标注结构指标 vs 视觉质量代理指标；需要 risk 数值时只调用 retouch 已有 API）；④ 本报告。

因此本阶段没有实现新的风险公式——那属于阶段 B；阶段 E 负责把「哪些数字能算、算什么口径、哪些不能当视觉质量」结构化。

---

## 3. 问题清单与根因

### 3.1 进度值非单调（P0，已修复）

**现象**：同一人像同时启用身材/背景/美肤时，UI 进度条从背景 0.18 跳回美肤 0.06（阶段 0 审计实测，`docs/AI_ENGINE_V2_AUDIT.md:304-305`）。

**根因**：旧进度常量是按「功能区块的书写顺序」编排，而不是按管线**执行顺序**编排。`render_with_report` 里美肤阶段在背景阶段之后执行，但常量写成了更小的 0.06：

| 执行位置（HEAD 6ae3ff6） | 旧进度值 |
|---|---|
| `src/image_engine/pipeline.rs:96` 人物蒙版 | 0.02 |
| `:144` 身材调整 | 0.10 |
| `:175` / `:182` 背景处理 / 跳过 | 0.18 |
| `:199` / `:202` 美肤 跳过 / 皮肤分割 | **0.06**（< 0.18，回退） |
| `:330` / `:349` beauty 内部（无脸 / 逐脸） | 0.40 / 0.08 + 0.30·i |
| `:230` / `:233` 塑形 跳过 / 应用 | 0.38 |
| `:259` 调色 / `:264` 清晰度 / `:270` 锐化 / `:275` 颗粒 / `:280` 暗角 / `:284` 编码 | 0.42 / 0.58 / 0.70 / 0.82 / 0.90 / 0.96 |

**修复方式（两层）**：

1. **按执行顺序重排序号**（只改常量，不改阶段执行顺序，避免改像素结果）：
   人物 0.02 → 身材 0.08 → 背景 0.16 → 美肤 0.24 → 磨皮内部 0.26 + 0.24·i → 无可用人脸 0.50 → 塑形 0.52 → 调色 0.60 → 清晰度 0.68 → 锐化 0.76 → 颗粒 0.84 → 暗角 0.90 → 编码 0.96；中性参数仍直接 1.0。
2. **`MonotonicProgress` 包装器兜底**（`pipeline.rs:26-48`）：任何小于上一次的值被抬到上一次，NaN/Infinity 夹回 `[0,1]`，阶段文字仍更新。这样即使未来调整阶段顺序、多脸循环或调用方插入进度点，进度条也不会倒退。

### 3.2 `over_smooth_risk` 恒 0（归阶段 B；阶段 E 只给证据与透传口径）

**结论：根因在 `ai_engine/retouch/quality.rs` 的阈值标定，不在 image_engine。阶段 E 按要求未修改。**

根因链条（以 HEAD 6ae3ff6 为准；工作区中 `retouch/skin_engine.rs` 正被阶段 B 修改，行号可能漂移）：

1. `src/ai_engine/retouch/quality.rs:79-93` `QualityReport::summarize()` 里 `over_smooth_risk` **只有三档硬阈值**，且只依赖 `skin.texture_keep_ratio`：
   - `texture_keep_ratio < 0.25` → `1.0`
   - `texture_keep_ratio < 0.45` → `0.5`
   - 否则 → `0.0`
2. 真实渲染的纹理保留率恰好落在 `0.45` 以上：阶段 0 审计 18 次真实/合成渲染 `over_smooth_risk` **全部为 0.000**，而同期皮肤高频被抹掉约 50%，keep 实测约 `0.42~0.50`（`docs/AI_ENGINE_V2_AUDIT.md:151,179,234,310`）。
3. 即使本次阶段 E 用**合成重度磨皮**（`skin_smooth=100, texture=0, detail=0`）跑同一张好皮肤素材，实测 `keep=0.7276`、`over_smooth_risk=0.0000`；轻磨皮（`15/90/40`）`keep=0.8725`、同样 `0.0000`。也就是说：在这个阈值下，越接近真实的过度磨皮越报 0，**只有把纹理彻底打没（keep<0.25）才会报 1.0**。
4. 更关键的是这个「风险值」被当作**自动质量闸门**用：`src/ai_engine/retouch/skin_engine.rs:247-248` `quality_blocks()` 在 `over_smooth_risk >= 1.0 || protected_leak >= 1.0` 时降强度重跑。由于风险恒 0，闸门在真实场景永远不会触发——「过度磨皮时自动降强度」实际上不存在。
5. 现有单测 `quality.rs` 的 `over_smooth_risk` 用例也是用「近乎全灭」的合成输入触发 1.0，因此单测能过、线上全 0，问题不在算术而在**标定与阈值形状**（硬阈值没有区分度）。

**定稿补充（阶段 B 在途观测，非本阶段成果）**：截至本报告定稿，工作区中 phase-b-skin 的新标定已开始落地（未提交、可持续变化；`retouch/quality.rs` 已新增对 `retouch/report` 的引用）。同一 e2e 测试实测：轻磨皮（15/90/40）`keep=0.8829, over_smooth_risk=0.0000`，重磨皮（100/0/0）`keep=0.7774, over_smooth_risk=0.1623`——**新实现已能通过透传字段区分轻/重磨皮**。阶段 E 的 QC 透传与测试（只断言透传相等、不硬编码 0）无需修改即可承接；最终口径与数值以阶段 B 报告为准。

**阶段 E 的处理**：不计算、不改写 risk；统一 QC 报告里**原样透传** `over_smooth_risk`/`protected_leak`，并在指标口径表里把它们标为 `VisualProxy`（视觉质量代理指标），在 `known_limits` 里写明「属透传代理指标，标定有效性与重建由阶段 B 负责，不能直接当视觉质量结论」。阶段 B 落地新实现后，透传代码自动生效（若字段名/类型变化，`pipeline.rs` 的透传是编译期字段访问，会直接编译失败提醒同步）。

### 3.3 感知缓存复用核查（阶段 A 已覆盖，本次只验证 + 量化）

- `build_skin_mask`（`src/ai_engine/skin_segmentation/mod.rs:72-95`）在 ONNX 可用时走 `perception::parse_cached(image, geometry)`（`perception/mod.rs:32-41`，内容指纹缓存，命中不跑 ONNX）。
- `render_with_report` 全链路核查结果：每张可用脸只调用 **一次** `build_skin_mask`（即一次 `parse_cached`），管线内没有其它 `onnx::infer` / `parse` 调用点，也没有同一 image+geometry 的二次解析。
- 实测证据（`second_render_reuses_perception_cache_and_keeps_pixels`）：
  - 清空进程级缓存后，第一次渲染缓存统计 `未命中 +1`、`命中 +0` → 恰好一次解析，**证明没有重复解析**；
  - 第二次渲染 `命中 +1`、`未命中 +0` → 完全命中缓存；
  - 渲染耗时 2,420 ms → 376 ms（**6.44×**），两次输出 `into_raw()` 完全一致（缓存复用不改像素）。
- 1600px 预览下每张脸的 Parsing 缓存占用仅 **1,103,568 字节（≈1.05 MB）**（6 类全分辨率 f32 蒙版），与 64MB 全局预算相比很宽裕。
- 结论：**本阶段无需再改缓存代码**；阶段 A 的 8.7×（`docs/AI_ENGINE_V2_PHASE_A_REPORT.md:25`，2101ms→242ms）在本次「同一 image+geometry 直接调管线」的路径上复现为 6.44×（本次测量环境有并发负载，且包含管线其余阶段）。

### 3.4 像素变化量 ≠ 视觉质量（本阶段的核心交付：统一 QC 报告结构）

阶段 0 报告的 ΔRGB / 高频保留只是**结构指标**，不能当视觉质量。阶段 E 的立场：

- 没有人工主观评分数据，就**不产出**视觉质量分数、也不保留任何恒 0 的假风险指标；
- 只把管线里**已经算出**的结构指标/代理指标收拢到一个统一结构里，并对每个指标显式标注口径；
- 消费方（未来 UI、报告、自动调参）必须先看 `visual_quality_available` 与 `known_limits`。

新增模块 `src-tauri/src/image_engine/qc.rs`（359 行）：

| 类型/函数 | 行号 | 说明 |
|---|---|---|
| `QcMetricClass { Structural, VisualProxy }` | `qc.rs:30` | 指标口径：结构指标 / 视觉质量代理指标 |
| `QcBasis { StructuralOnly }` | `qc.rs:46` | 报告口径：仅结构指标 |
| `FaceQc` | `qc.rs:73` | 单脸透传：face_id、skin_pixels、fused_pixels、process_coverage、skin_keep_ratio、skin_mean_delta、over_smooth_risk、protected_leak、notes |
| `QcSummary` | `qc.rs:115` | 跨脸聚合：按 `skin_pixels` 加权；`skin_pixels==0` 的脸不进均值（避免污染）；含 `min_skin_keep_ratio`、`max_over_smooth_risk`、`max_protected_leak` |
| `QcReport` | `qc.rs:139` | 顶层：basis、`visual_quality_available`（恒 false）、faces、summary、metrics（口径表）、known_limits |
| `QcReport::assemble(&[FaceRetouchReport])` | `qc.rs:159` | 从美肤报告组装；NaN/Infinity 聚合前归 0 |
| `QcReport::is_measured()` | `qc.rs:210` | 是否真的评估过（有脸且皮肤像素 > 0） |
| `metric_catalog()` | `qc.rs:216` | 7 个指标的口径表：`skinPixels/fusedPixels/processCoverage/skinKeepRatio/skinMeanDelta` = Structural；`overSmoothRisk/protectedLeak` = VisualProxy |
| `known_limitations()` | `qc.rs:266` | 5 条已知局限，第 1 条固定含「已知局限：非视觉质量」 |

接入方式：

- `PipelineReport` 新增 `#[serde(default)] pub qc: Option<QcReport>`（`pipeline.rs:74`）。**美肤未执行时为 `None`（未评估），美肤执行但无脸时给空摘要 + 已知局限（也是未评估），绝不伪造分数。**
- 仅在 `wants_beauty` 分支末尾组装（`pipeline.rs:258`）。
- 不改 `commands/render.rs`（不在允许范围），因此 QC 报告目前**只存在于 Rust 侧 `PipelineReport`**，预览/导出 IPC 的 `RenderResult` 尚未包含它（见 §8 待决策项）。

---

## 4. 改动清单（文件:行号）

### 4.1 `src-tauri/src/image_engine/pipeline.rs`（修改）

| 位置 | 改动 |
|---|---|
| `pipeline.rs:22-48` | 新增 `struct MonotonicProgress<'a>`：`new(ProgressFn)`、`report(value, stage)`（非递减 + NaN/越界夹取 + 更新阶段标签） |
| `pipeline.rs:74` | `PipelineReport` 新增 `qc: Option<QcReport>`（注释说明 None = 未评估） |
| `pipeline.rs:111` | `render_with_report` 入口把调用方回调包进 `MonotonicProgress::new(progress)` |
| `pipeline.rs:127/175/206/213/230/233/263/266/292/297/303/308/313/317` | 进度常量按执行顺序重排为 0.02/0.08/0.16/0.16/0.24/0.24/0.52/0.52/0.60/0.68/0.76/0.84/0.90/0.96 |
| `pipeline.rs:326`、`:363`、`:383` | `apply_beauty` 的进度参数改为 `&mut MonotonicProgress<'_>`；内部 `0.50`（无可用人脸）、`0.26 + 0.24·i`（逐脸） |
| `pipeline.rs:258` | `report.qc = Some(QcReport::assemble(&report.faces));` |
| `pipeline.rs:589-598` | 新增单测 `progress_wrapper_clamps_regressions_and_bad_values` |
| `pipeline.rs:605-710` | 新增单测 `progress_is_monotonic_across_skipped_and_active_stages`（64×64 合成图，覆盖身材/背景/美肤跳过/调色/锐化等分支） |

> 说明：`pipeline.rs` 在 HEAD 上是 582 行，本次改动后为 738 行；所有旧行号均为 HEAD 值，新行号为本文件当前值。

### 4.2 `src-tauri/src/image_engine/qc.rs`（新增，359 行）

统一 QC 报告结构，见 §3.4 表格；文件内 5 个单测（`qc.rs:289-359`）：
`report_is_explicitly_not_visual_quality`（:305）、`catalog_marks_structural_and_proxy_metrics`（:317）、`summary_is_weighted_by_skin_pixels`（:334）、`faces_without_skin_pixels_do_not_poison_averages`（:345）、`non_finite_values_are_sanitized_in_aggregates`（:353）。

### 4.3 `src-tauri/src/image_engine/mod.rs`（公共模块最小改动）

`mod.rs:21` 新增 `pub mod qc;`（唯一一行；无既有模块签名变化）。

### 4.4 `src-tauri/tests/v2_phase_e_pipeline.rs`（新增，482 行）

| 行号 | 测试 | 内容 |
|---|---|---|
| `:186` | `progress_is_monotonic_for_full_stage_set_on_real_preview` | 真实 1600px 素材 + 全阶段参数，收集进度序列，断言非递减/[0,1]/12 个阶段标签齐全/产出 QC |
| `:252` | `unified_qc_report_is_structural_only_with_limits` | 断言 basis=StructuralOnly、`visual_quality_available=false`、known_limits 含「非视觉质量」、口径表分类正确、QC 与美肤报告逐字段透传相等 |
| `:338` | `qc_report_tracks_smoothing_strength_structurally` | 轻磨皮(15/90/40) vs 重磨皮(100/0/0)：重磨皮的纹理保留率必须显著更低（≥0.10）且确有像素写回；risk 只断言透传、不断言「能区分」 |
| `:411` | `second_render_reuses_perception_cache_and_keeps_pixels` | 清缓存后连续两次渲染：首次必未命中、二次必命中且无新未命中、二次 < 首次/2、输出像素完全一致 |

helper：`preview_path`（:37）、`yunet_path`（:43）、`load_preview`（:51，`decoder::decode` + `fit_within(1600)`）、`detect_faces`（:59）、`beauty_params`（:79）、`full_stage_params`（:98）。只用 `src-tauri/tests/fixtures/v2_preview/*.jpg`（1600×1066），不用 40MP 原图。

### 4.5 `docs/AI_ENGINE_V2_PHASE_E_REPORT.md`（新增，本文）

---

## 5. 修复前后实测对照

> 所有数字均为本机 debug 构建实测；测试命令与原始输出见 §6。并发负载说明见文首。
> `over_smooth_risk` 相关数字来自当前工作区（含阶段 B 未提交的 `skin_engine.rs` 改动），
> 阶段 B 继续改动后数值可能漂移；测试断言只依赖「重磨皮 keep 显著低于轻磨皮」这一结构关系。

### 5.1 进度序列

修复前（HEAD 6ae3ff6 常量 + 审计实测的 0.18→0.06 回退，`docs/AI_ENGINE_V2_AUDIT.md:304-305`）：

```
人物 2% → 身材 10% → 背景 18% → 美肤 6%（回退）→ 磨皮 8% → 塑形 38% → 调色 42% → 清晰 58% → 锐化 70% → 颗粒 82% → 暗角 90% → 编码 96%
```

修复后（本次实测，真实 1600px 素材 + 全阶段参数，单脸）：

```
  2.0%  人物蒙版
  8.0%  身材调整
 16.0%  背景处理
 24.0%  皮肤分割
 26.0%  自然磨皮
 52.0%  面部塑形
 60.0%  调色
 68.0%  清晰度
 76.0%  锐化
 84.0%  颗粒
 90.0%  暗角
 96.0%  编码
```

判定：非递减成立（e2e 与 lib 单测双重断言：`windows(2)` 全部 `>=`，且 `[0,1]` 内）。

### 5.2 QC 数值（结构指标 vs 代理指标）

| 输入/处理 | skin_pixels | keep（纹理保留率） | ΔRGB | over_smooth_risk | protected_leak | coverage | fused_pixels |
|---|---|---|---|---|---|---|---|
| 好皮肤素材，轻磨皮 15/90/40 | 21512 | **0.8725** | 0.0053 | 0.0000 | 0.0000 | 0.3492 | 25085 |
| 同一素材，重磨皮 100/0/0（合成过度磨皮） | 21512 | **0.7276** | 0.0175 | **0.0000** | 0.0000 | 0.3492 | 25085 |
| 同一素材，常规 40/60/20（QC 结构测试） | 21512 | 0.7365 | 0.0147 | 0.0000 | 0.0000 | — | 25085 |
| 轻磨皮 15/90/40（阶段 B 在途标定观测） | 21512 | 0.8829 | 0.0048 | 0.0000 | 0.0000 | 0.3375 | 24635 |
| 重磨皮 100/0/0（阶段 B 在途标定观测） | 21512 | 0.7774 | 0.0156 | **0.1623** | — | 0.3375 | 24635 |

- **结构指标可区分**：轻 vs 重磨皮 keep 差 **0.1449**（断言阈值 ≥0.10），且 `fused_pixels>0` 证明重磨皮确实写回了像素；这是纯结构结论，不代表视觉质量。
- **旧实现风险指标不可用（阶段 B 标定前的证据）**：即使合成重度磨皮把 keep 从 0.87 压到 0.73，旧实现的 `over_smooth_risk` 仍然 **0.0000**；只有 keep<0.45 才会出 0.5、<0.25 才出 1.0（`retouch/quality.rs:86-93`，HEAD 6ae3ff6）。这与阶段 0 的 18 次实测全 0（`docs/AI_ENGINE_V2_AUDIT.md:234,310`）一致，说明旧实现**不能用于区分过度磨皮**。阶段 E 不在该目录动手，只按透传口径标注。
- **阶段 B 新标定（在途，非阶段 E 成果）**：定稿前同一测试观测到 light `0.0000` / heavy `0.1623`，即透传字段已能反映磨皮强度差异。这验证了「QC 结构只透传、不重算风险」的集成设计：阶段 B 换实现后 `image_engine::qc` 与测试不需要改动。最终数值/口径以阶段 B 报告为准。

### 5.3 同一 image + geometry 二次渲染（感知缓存）

| 指标 | 第一次（冷） | 第二次（热） | 说明 |
|---|---|---|---|
| `render_with_report` 耗时 | **2,420 ms** | **376 ms** | 加速 **6.44×**（多轮实测 2,475/390=6.35×、2,770/441=6.28×、末轮 5.92×，均在 5.9~6.4× 区间） |
| 感知缓存命中 | +0 | **+1** | 第二次全部命中 |
| 感知缓存未命中 | **+1** | +0 | 1 张脸恰好 1 次解析，证明无重复解析 |
| 缓存占用 | 1,103,568 B（≈1.05 MB/脸），1 条 | 不变 | 1600px 预览远低于 64MB 预算 |
| 像素结果 | — | `into_raw()` 与第一次**逐字节相同** | 缓存复用不改输出 |

对比阶段 0/阶段 A 基线：`render_with_report` 40MP 素材 2101ms → 242ms（8.7×，`docs/AI_ENGINE_V2_PHASE_A_REPORT.md:25`）；本次 1600px 素材冷 2.4s 中约 2s 是 ONNX 推理（与阶段 0 热推理 1878ms 吻合），热渲染 376ms 含管线其余阶段，数量级一致。

---

## 6. 新增测试、运行命令与结果

```bash
# 新增阶段 E 测试（4 个）
cd src-tauri && cargo test --test v2_phase_e_pipeline -- --nocapture --test-threads=1
# → test result: ok. 4 passed; 0 failed; 0 ignored; finished in 17.45s（多轮 17.32s / 18.72s / 19.88s / 26.26s，随并发负载波动）
#   进度单调 / QC 口径与透传 / 磨皮强度结构区分 / 二次渲染缓存与像素一致

# lib 回归（含新增 7 个单测）
cargo test --lib -- --test-threads=1
# → 阶段 E 验证时刻：test result: ok. 614 passed; 0 failed; 3 ignored; finished in 30.20s
#   基线为 603 passed（阶段 0 记录），阶段 E 新增 7（pipeline 2 + qc 5）；
#   其余来自同工作区其他 agent 的并发新增测试（阶段 B/C 等），会随其工作变化。
# → 定稿前最后一次全量：624 passed; 1 failed; 3 ignored
#   唯一失败为其他 agent 正在开发的 ai_engine::retouch::lip_exclusion::
#   tests::rotated_band_follows_tilted_mouth（与阶段 E 无关）。
#   本阶段 7 个单测单独过滤运行均通过：
#     cargo test --lib -- image_engine::qc::tests            → 5 passed
#     cargo test --lib -- image_engine::pipeline::tests::progress → 2 passed
#   统计时请以「阶段 E 相关测试 0 failed」为准，总条数会随他人工作变化。

# 一键回归
cargo test --test one_click_regression -- --test-threads=1
# → test result: ok. 4 passed; 0 failed; finished in 89.23s
```

执行过程中出现过**瞬时编译失败**（`ai_engine/body/**`、`face_reshape/quality.rs` 等被其他 agent 并发修改，与我改动无关），等其保存后重跑即通过；本报告所有结果均来自最终工作区状态的通过运行。

未运行 `v2_phase0_stage` / `v2_phase0_timing`：两者使用 40MP 原图、单次约 150s/40s，且当前机器有并发 cargo 测试争用 CPU 与内存；阶段 0 基线数字引自已提交的审计报告，阶段 E 的改动不涉及解码/检测/推理算子，其行为不变。

---

## 7. 为什么这样设计（决策记录）

1. **不改阶段执行顺序，只重排进度常量**：调换阶段执行顺序可能改变像素结果（例如美肤在背景后、塑形在美肤后，顺序影响遮罩与采样），超出本阶段"修复进度"的授权；先重编号 + 包装器，既修复回退又不碰图像结果。
2. **包装器而不是到处断言**：进度回退的本质是"UI 契约"问题，集中在一个包装器里保证比在每个阶段手写 `max` 更可靠，且未来新增阶段/跳过分支自动受益。
3. **QC 只做组装，不做新风险公式**：① 范围上 `retouch` 指标归阶段 B；② 没有人工标注集时任何"综合视觉质量分"都是伪科学；③ 透传 + 口径标注可以让阶段 B 的新风险指标自动进入统一报告，不用二次集成。
4. **`Option<QcReport>` 而不是默认空报告**：区分"没评估"（美肤未执行）与"评估了但没问题"（空摘要），避免 QC 被误读为通过。
5. **已知局限写进数据结构**：把「非视觉质量」「跨图不可比」「over_smooth_risk 暂不可用」放进 `known_limits` 随报告一起传，防止下游把结构指标当视觉质量。

---

## 8. 仍未解决 / 需要 lead 决策

1. **`over_smooth_risk` 重建归阶段 B**（已确认，且定稿时其新标定已在工作区在途）。当前 `image_engine/qc.rs` 的 `known_limits` 第 3 条已改为「透传代理指标、标定由阶段 B 负责」的中性表述，不再假设恒 0；`pipeline.rs` 的透传字段按 `FaceRetouchReport` 现有字段读取，阶段 B 若改字段名/类型会编译失败提醒同步。建议阶段 B 交付后由其报告补充该指标的最终实测局限，并确认是否需要在 UI 展示。
2. **QC 报告尚未接入 UI/IPC**：`commands/render.rs` 不在阶段 E 允许修改范围，`RenderResult` 未带 `qc`。若要让前端展示"结构质量/已知局限"，需要 lead 决定是否授权后续小改 `commands/render.rs`（增加字段透传）与前端类型。
3. **预览进程条停在 96%**：`commands/render.rs` 只透传管线值，管线最后是"编码" 0.96，预览路径之后不再发 1.0（导出路径有 96/100）。这属于既有行为，修复需要改 `commands/render.rs`，留给 lead 决策是否顺手修。
4. **40MP 导出路径的感知缓存内存风险**：预览 1600px 下 Parsing 仅 1.05MB/脸；但导出分辨率下 ROI 是全分辨率（脸 bbox 可达 2000×3000+），6 类 f32 蒙版可能达数百 MB/脸，远超 64MB 全局预算，多脸会互相淘汰且显著吃内存（本机 16GB、swap 紧张）。需要 lead 决定是否在后续阶段处理（例如 ROI 降采样缓存、按分辨率调整预算、或限制导出时缓存条目）。
5. **结构指标 ≠ 视觉质量**：本阶段能给出的只有结构指标与代理指标；要谈"看起来是否自然"必须引入人工标注集与视觉质量回归，当前项目没有该数据。这是阶段 E 无法靠工程手段解决的客观限制。
6. **耗时数据的测量噪声**：本次测量期间同机有其它 agent 的 cargo 测试并发（CPU/IO 争用），绝对耗时偏高（如冷渲染 2.4s vs 阶段 A 的 2.1s 基线包含 40MP 解码，不可直接对比），但"二次渲染显著快于首次（6.35~6.44×）"的比值结论稳定。集成后建议在静默环境复测一次并更新报告数字。

---

## 9. 复现命令

```bash
cd /Users/lu/Documents/lumi人像/src-tauri
cargo test --test v2_phase_e_pipeline -- --nocapture --test-threads=1   # 4 passed
cargo test --lib -- --test-threads=1                                   # 610 passed
cargo test --test one_click_regression -- --test-threads=1             # 4 passed
```

前置素材：`tests/fixtures/v2_preview/03-good-skin_DSCF0055.jpg`（1600×1066），YuNet 权重 `resources/models/yunet/yunet_2023mar.onnx`（仓库自带）。
