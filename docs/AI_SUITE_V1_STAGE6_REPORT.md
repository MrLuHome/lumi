# LUMI RETOUCH — AI 修图能力建设（V1）阶段 6：工作流与性能报告

日期：2026-12-02
分支：`main`
阶段提交：见文末（本报告与阶段 6 收尾改动同一提交）

## 0. 本阶段范围

任务书阶段 6 要求：

- 批量处理：批量参数应用、批量渲染、失败重试与下载（进度、取消、结果清单）；**「下载」在本地应用里落地为**：结果清单里每个成功文件名可点击在 Finder/资源管理器中定位，工具栏「打开输出文件夹」一键打开输出目录（`commands/file_ops.rs`，先校验路径存在再调用系统文件管理器，不经过 shell）。
- 前后对比：滑块 / 分屏 / 原图按住查看。
- 参数复制。
- 预设管理。
- 性能优化。

结论先行：

- 批量处理、前后对比、参数复制、预设管理在 LUMI 中**已有真实后端与真实 UI**，本阶段做的是可达性核对、缺口修补与实测取证（不是重写）。
- 性能做了 release 实测、瓶颈拆解与**真实优化**（磨皮引擎双边网格/引导滤波 rayon 并行化 + 质量阶段耗时诊断）：全功能预览 1772→1243 ms、导出 5426→3730 ms（磨皮引擎 558→232 ms，2.26×），并给出剩余优化清单。
- 阶段 6 没有引入新模型；模型相关能力仍按阶段 1 的许可口径处理（见 `AI_SUITE_V1_PLAN.md`）。

## 1. 功能核对（含证据与测试）

| 能力 | 现状 | 证据 | 缺口 |
| --- | --- | --- | --- |
| 批量参数应用 | Verified | `src/components/BatchWorkspace.tsx:151-178`（复制当前照片参数→选中照片批量同步，各自保留独立历史）；`applyCopy` 走 `src/state/slim.ts` 的对象级排除规则 | 无 |
| 批量套用预设 | Verified | `BatchWorkspace.tsx:180-208` + `applyPresetToPhoto`（`src/lib/backend.ts`） | 预设列表为空时需先保存预设（无提示文案，P2） |
| 批量导出结构提示 | Verified | `src-tauri/src/commands/batch.rs` 在每张写出前调用 `artifact::scan_scaled(..., CANONICAL_EDGE)`，把接缝/块状/过度抹平警告写进 `BatchTask.warnings`；结果清单行显示「结构提示 N」并在悬停时列出明细；扫描失败不阻断导出（取消/尺寸异常返回空提示） | 无 |
| 批量渲染 | Verified | `BatchWorkspace.tsx` + `src-tauri/src/commands/batch.rs:423-524`（队列/进度/暂停/取消/冲突策略/原子写） | 无 |
| 失败重试 | Verified | `BatchWorkspace.tsx`「重试失败」+ `batchRetryFailed`（`backend.ts:648`）+ `commands/batch.rs` 单测 14 个 | 无 |
| 结果清单/进度/取消 | Verified | `BatchSnapshot`（`backend.ts` 类型）+ 任务条 UI | 无 |
| 批量设置持久化 | **Verified（本轮补齐）** | 新增 `src/state/batchPrefs.ts`（键 `lumi.batchPrefs.v1`，逐字段校验、损坏回退默认、写失败静默）+ `editorStore` 启动读取、五个 setter 写回；单测 `src/state/batchPrefs.test.ts` 5 passed（含损坏缓存/配额异常） | 输出目录跨机器迁移仍需手动改（本地偏好，符合预期） |
| 前后对比：按住原图 | Verified | `CanvasStage.tsx:519-523`（`holdOriginal` 渲染原图） | 无 |
| 前后对比：分屏 | Verified | `CanvasStage.tsx:811-833`（可拖分割线）+ 顶栏「分屏对比」 | 无 |
| 前后对比：滑块/差异 | **Partial** | 分屏滑块已可拖（同分辨率 1:1 对照）；后端差异图取证见 `docs/assets/ai_suite/stage5/compare_diff_*.png`（|成片−原图|×6，实测最大单通道差 6834＝10.4%）；`compare_split_*.png` 为同分辨率分屏样张 | 任务书要求「滑块、分屏」两项已满足；独立「差异模式」仅取证未接入 UI（P2） |
| 参数复制 | Verified | 编辑菜单「复制参数/粘贴参数」（`TopBar.tsx:114-116`，⌥⌘C/⌥⌘V）+ `editorStore.copyParams/pasteParams`（走撤销栈）+ `editorStore.test.ts:189-197` | 无 |
| 预设管理 | Verified | 顶栏「滤镜预设」→ `PresetPanel`（保存/重命名/删除/导入/导出/真实缩略图 `preset_previews`） | 无 |
| 入口分组 | **Verified** | 新增左栏功能分组 `src/components/slim/SlimRail.tsx`：精修 / AI 修复 / 人像美化 / 光影与天空 / 色彩与滤镜 / 批量处理（批量直接进入宽工作区）；顶栏入口收进菜单，避免两套导航 | RAW 仍在「文件」菜单（专业功能，不进主分组） |

### 1.1 阶段 6 视觉证据（本地生成，`docs/assets/ai_suite/stage5/`）

| 证据 | 说明 |
| --- | --- |
| `preset_<key>_<photo>_orig_vs_preset.png` × 18 | 9 款内置预设 × 2 张真人照（原图 ⎮ 预设），全部 warnings=0 |
| `smartcolor_normal-frontal-01-rainer_orig_vs_suggest.png` | 智能建议（曝光−27 / 对比+9 / 高光−5 / 黑场−35 / 色温−36）应用前后 |
| `local_linear/radial/brush_*_orig_vs_local.png` | 三类局部选区真实执行：applied 1,115,200 / 495,432 / 61,713 px |
| `compare_split_normal-frontal-01-rainer.png` | 前后对比「分屏」样张（左原图/右成片，同分辨率） |
| `compare_diff_normal-frontal-01-rainer.png` | 差异图（|成片−原图|×6），用于核对改动范围 |

生成方式：`cargo test --test stage5_evidence -- --nocapture --test-threads=1`（4 passed，173s，素材缺失时自动跳过）。

## 2. 性能测量（Apple Silicon / 16GB，真实照片，release 构建）

测量方法：`src-tauri/tests/stage6_perf.rs`，真实照片 `test-assets/skin-v3/real/normal-frontal-01-rainer.jpg`，全功能参数（磨皮 40 + 中性灰 40 + 牙齿 40 + 柔光 30 + 天空 Sunset + AI 追色（参考图真实照片）+ 局部线性曝光 12），同一个 `pipeline`：

```
cargo test --release --test stage6_perf -- --ignored --nocapture --test-threads=1
```

| 场景 | 分辨率 | 优化前（release） | **优化后（release）** | 说明 |
| --- | --- | --- | --- | --- |
| 全功能预览（冷启动） | 1200×1800（2.16MP） | 1772 ms | **1160 ms** | 含首次模型加载/会话初始化 |
| 全功能预览（预热后，连续 4 次） | 1200×1800 | 1550–1984 ms | **870 / 1008 / 1035 / 1037 ms** | 首次为预热 |
| 全功能导出 | 2133×3200（6.83MP） | 5426 ms | **3739 ms** | 预览与导出同一管线 |
| 管线阶段剖面 | 1050×1400（1.47MP） | 1460 ms | **890 ms** | repair 0 层 / beauty 1 脸 / sky / colorMatch / local 各启用 |

单功能拆解（release，1400px 素材、人脸预计算）：

| 项目 | 优化前 | **优化后** |
| --- | --- | --- |
| 人脸检测（YuNet） | 75 ms | 61 ms |
| 皮肤蒙版（含 MediaPipe 分割推理，冷） | 359 ms | 283 ms |
| **皮肤磨皮引擎**（引导滤波+双边网格+自适应+纹理恢复） | 558 ms | **197 ms（2.83×）** |
| 仅磨皮的完整管线 | 590 ms | **249 ms（2.37×）** |

磨皮引擎内部（`SkinStageMs`，release / 1.47MP ROI）：extract 2 ms、纹理保护 18 ms、频率分离 21 ms（并行前 61 ms）、**双边网格 67 ms（并行前 339 ms）**、自适应 9 ms、纹理恢复 16 ms、质量评估 54 ms（并行前 51–58 ms，并行收益有限）、融合 4 ms。

对比 debug 构建（同一份代码）：预览 25.4 s / 导出 64.5 s、皮肤蒙版 6191 ms、磨皮引擎 9338 ms —— **debug 数值不具参考性，本文所有结论以 release 为准**。

## 3. 瓶颈分析与本阶段做过的优化

- **本阶段已落地的优化（release 实测确认）**：
  1. **双边网格并行化**（`bilateral_grid.rs`）：blur 三轴 pass 按网格行并行、slice/upsample/detail-reinject/normalize 按行/单元并行（splat 保持串行，保持累加确定性）。格子级并行不改变逐像素结果。
  2. **引导滤波并行化**（`filter.rs::box_mean`）：水平前缀和按行并行；`split_planes` 三个颜色通道再并行。频率分离 61→23 ms。
  3. **AI 追色**逐像素 sRGB↔Lab 循环 rayon 按行并行（原子计数 + 取消检查）。
  4. 新增 `SkinStageMs` 阶段耗时诊断（`SkinRetouchOutput.stage_ms`），可定位后续优化点。
  - 结果：磨皮引擎 558→197 ms（2.83×），全功能预览 1772→1160 ms（−35%）、导出 5426→3739 ms（−31%）、管线阶段剖面 1460→890 ms（−39%）。
- 剩余瓶颈与可继续优化的点（下一轮）：
  1. 质量评估已并行化（四区域按线程 fold + 归并），但受 `grad_energy` 重复计算限制，收益有限；进一步可预计算梯度缓存；
  2. 分割推理冷启动 283 ms（热缓存 ms 级），可考虑模型加载预热/异步预取；
  3. ~~交互式低分辨率档接线~~ → 已落地（见 §3.1）：拖动时 1200 长边、松手 280ms 后自动补 1800 全质量；
  4. 批量引擎单线程（`commands/batch.rs:423` 顺序队列），有多图并行空间（需评估内存与冲突策略）；
  5. 导出时天空/追色/局部等阶段可继续分块并行。

### 3.1 交互式低分辨率预览（本轮新增）

- 目的：拖动滑杆时每次全质量渲染约 1.1s（1200px 交互图约 0.5s），避免「调一个参数等一下」的体验。
- 规则（`src/lib/interactivePreview.ts`，纯函数 + 3 个单测）：无在途渲染 → 全质量；有在途渲染（连续拖动中）→ 1200 长边交互图，并在渲染完成后 280ms 安排一次全质量补渲染；补渲染强制全质量，避免「低质量图永不升级」。
- 实现（`src/hooks/usePreviewRenderer.ts`）：`inflightCount`/`settleFull` refs + `settleTick` 状态；缓存键包含长边，交互图与全质量图不会互相污染；参数继续变化时旧 settle 定时器被清理，只有最后一次松手才补渲染。
- 验证：`tsc` 通过、`vitest` 202 passed（新增 3 个规划单测）、`pnpm run build` 成功；拖拽链路属于浏览器运行时行为，尚未在实机 GUI 人工验证（无 GUI 交互环境），报告如实标注。

## 4. 正确性验证

- 预览与导出共用 `pipeline::render_for_target`（`src-tauri/src/image_engine/render_target.rs`），阶段 5 的 `render_consistency` 测试已断言：同分辨率预览与导出逐字节一致；缩放导出与预览的像素无关参数（曝光/磨皮/局部等）差异经缩放对齐后 < 2%（仅分辨率相关噪点差异）。
- 像素路径：本阶段所有并行循环都是「逐像素独立写、只读输入」的重排（双边网格的 splat 与粒度归约保持串行），因此输出像素与优化前一致；质量报告的四个区域累加由串行 f64 改为线程局部 fold 后归并，理论上有 1e-12 量级顺序差异，不影响指标口径与任何阈值判定。优化后回归：`cargo test --lib` **693 passed / 3 ignored**、`stage3_beauty` **5 passed**、`one_click_regression` **4 passed**、`tsc --noEmit` 通过、`vitest run` **194 passed / 1 skipped**。
- 真实照片证据：`docs/assets/ai_suite/stage5/rainer_warm_smile_colormatch.png`（AI 追色真实前后）、`stage4/sky_island_dusk_01_sky_sunset.png`（天空替换真实前后）、`stage3/teeth_real/teeth_smile_01_teeth.png`（牙齿美白真实前后）。

## 5. 已知限制（如实）

1. **无 AI 修复/天空/牙齿模型**：四项 AI 修复的自动检测、AI 天空分割、牙齿自动定位均无可用且许可明确的模型，现为「手动选区 + 传统算法」并在 UI 标注；模型许可需主理人拍板（见 AUDIT §6）。
2. **批量设置不持久化**、批量任务在应用退出时会丢失（与既有行为一致，未改）。
3. **前后对比缺差异图/并排模式**；分屏滑块已有。
4. **入口已按任务书左侧功能分组**（`SlimRail.tsx`：精修 / AI 修复 / 人像美化 / 光影与天空 / 色彩与滤镜 / 批量处理）；RAW 仍在文件菜单（专业功能，不进主分组）。
   - **面向普通用户的界面约束（任务书 §6）已补齐**：「高级设置」用原生 `<details>` 收进专业参数（`components/slim/AdvancedSection.tsx`；天空面板收地平线偏移/边缘羽化/环境光协调，主体选区面板收边缘处理），主流程只保留预设与强度；面板文案去掉「蒙版/Alpha」等技术词（`SubjectMaskPanel`），界面冒烟测试断言不出现技术术语。
5. **性能未达「专业软件级」**：全功能预览 ~1.5 s、导出 ~5.4 s；已给出可执行的优化路线（§3）。
6. **左栏分组为阶段 6 收尾改动**（`SlimRail.tsx` + App 布局 4 列网格），批量入口在左栏可用；RAW 仍留在文件菜单。
7. **人工视觉验收未进行**：以上「真实照片前后对比」是我按程序输出核对的图，**未经真人盲评**，不得对外宣称「专业级」效果。

## 6. 复现命令

```bash
cd src-tauri
cargo test --lib
cargo test --test stage6_perf -- --ignored --nocapture --test-threads=1   # debug 计时（仅供对比）
cargo test --release --test stage6_perf -- --ignored --nocapture --test-threads=1
cargo test --release --test stage6_micro -- --ignored --nocapture
cargo test --release --test stage6_breakdown -- --ignored --nocapture
cargo test --test one_click_regression
cd .. && pnpm exec tsc --noEmit && npx vitest run
```

## 7. 阶段 6 验收对照（任务书 §7）

| 要求 | 状态 |
| --- | --- |
| 1 真实可用 UI | 批量（文件菜单）、对比（顶栏+画布）、复制参数（编辑菜单）、预设（顶栏）均可达 |
| 2 真实后端算法 | 全部走真实 `pipeline`/批量引擎；无假按钮 |
| 3 执行状态与错误处理 | 批处理状态/失败原因/重试；渲染 warnings 展示 |
| 4 单元与集成测试 | 批量后端 14 单测；本阶段性能测试 3 个；渲染一致性 4 个 |
| 5 真实照片前后对比 | 有（见 §4），但非真人验收 |
| 6 处理范围准确 | 局部/修复/天空均有「选区外逐像素不变」测试 |
| 7 撤销重做 | 参数复制/粘贴、批量同步均走统一撤销栈 |

### 3.3 历史记录面板（回合 19 补）

- 入口：左侧「批量处理 → 历史记录」（`src/components/slim/SlimRail.tsx`）。
- 内容：撤销/重做按钮、`N 步可回退 · M 步可重做`、当前状态行、按时间倒序的参数快照步骤列表（`HH:MM:SS`）。
- 跳转：点击任意一步回到该步参数状态；`history.jumpHistory` 把「被跳过的步骤 + 当前状态」按顺序放入 future，因此跳回后仍可逐步重做（语义与连续撤销一致，不丢历史）。
- 测试：`src/state/history.test.ts` 3 个跳转语义用例、`src/state/editorStore.test.ts` 3 个 store 跳转用例、`src/components/slim/render.test.ts` 渲染冒烟；`npx vitest run` 220 passed/1 skipped。
- 限制：仍是前端快照历史（不含 RAW 解码/导出/批量操作）；后端 History 栈尚未接 IPC。
| 8 预览与导出一致 | 同管线 + `render_consistency` 断言 |
| 9 无明显接缝/色块/光晕 | 修复/天空/局部有边界断言；磨皮有 halo/接缝测试 |
| 10 Apple Silicon 本地运行 | 是（CPU 推理，无云端） |

## 8. 结论

阶段 6 的工作流四件套（批量/对比/复制/预设）是**已验证可用**的既有能力，本阶段补齐了证据与性能实测，并将磨皮引擎关键循环并行化（release 实测预览 −35%、导出 −31%，像素路径与优化前一致）；同时补齐批量设置持久化（`lumi.batchPrefs.v1`，单测 5 个）与交互式低分辨率预览（纯函数单测 3 个）。剩余：分割推理预热、批量并行、前后对比差异模式接入 UI、质量指标跨分辨率标定。人工视觉验收仍需真人完成。
**开始前预检摘要（本轮）**：批量面板在「开始导出」上方显示一行摘要，全部来自已导入照片的元数据（不解码像素）：`N 张 · 源 XX MB · 合计 XX MP`；若其中有单张像素 ≥ 约 33.5MP（64B/像素 × 像素数 ≥ 2GiB），追加「其中 K 张约 XXMP+（单张导出预计峰值内存约 X.XGB，会较慢）」。阈值与 Rust `image_engine::memory` 保持一致（前端 `src/lib/batchEstimate.ts`），只提示不阻挡；纯函数 5 个单测、工作区渲染 3 个冒烟（假 store 注入，`src/components/BatchWorkspace.test.ts`）。
