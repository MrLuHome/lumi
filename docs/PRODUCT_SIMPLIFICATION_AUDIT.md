# 产品精简审计（阶段 0）

> 任务来源：用户任务书《LUMI RETOUCH — 核心引擎优先与产品精简重构》。
> 本阶段只做「功能审计 + 产品精简」，不新增任何功能、不改核心算法。
> 每个处置都附证据（文件:行）与依赖/兼容检查结论。

## 1. 审计方法

1. 从真实可达路径出发清点入口：`src/App.tsx` 的工作区分支 → `src/components/slim/SlimRail.tsx`
   的左侧分组 → 各面板；`src/components/TopBar.tsx` 的「文件」菜单。
2. 对每个入口确认后端是否真实执行（命令 → Rust 管线 → 像素变化/报告），而不是只有按钮。
3. 用 `grep` 检查被判定为死代码/重复文件的引用关系，确认无运行时引用后才删除。
4. 精简后用 `tsc --noEmit`、`vitest run`、`cargo test --lib`、`pnpm run build` 验证。

## 2. 精简前的入口清单（真实可达）

左侧 SlimRail 共 6 组 12 个入口：

| 分组 | 入口 | 面板 | 后端状态 |
| --- | --- | --- | --- |
| 精修 | 一键精修 | `OneClickPanel.tsx` | 真实：整图分析 → 美肤/塑形/瘦身计划 → 管线渲染 |
| 精修 | 手动调整 | `ManualPanel.tsx` + `AdvancedSettings.tsx` | 真实：六项开关（磨皮/祛斑/眼周/肤色/光影/色彩）+ 瘦脸/瘦身 + 基础调整 |
| AI 修复 | AI 修复 | `RepairPanel.tsx` | 真实但降级：手动选区 + Patch/Fill（无许可的 inpaint 模型） |
| 人像美化 | 人像美化 | `BeautyPolishPanel.tsx` | 真实：中性灰磨皮 / 牙齿美白 / 四种补光 |
| 人像美化 | 主体选区 | `SubjectMaskPanel.tsx` | 真实：本地手绘主体/背景选区 |
| 光影与天空 | 光影与天空 | `SkyPanel.tsx` | 真实但降级：颜色梯度辅助候选（无天空分割模型） |
| 色彩与滤镜 | 局部调色 | `LocalAdjustPanel.tsx` | 真实：画笔/线性/径向/主体/背景图层 |
| 色彩与滤镜 | 智能调色 | `SmartColorPanel.tsx` | 真实：建议值/追色 2.0/HSL |
| 色彩与滤镜 | 滤镜预设 | `PresetPanel.tsx` + 旧 `SmartPanel` | 真实：14 款内置预设 + 自定义预设 |
| 批量处理 | 历史记录 | `HistoryPanel.tsx` | 真实：撤销栈可视化与跳转 |
| 批量处理 | 批量处理 | `BatchWorkspace.tsx` | 真实：批量渲染/取消/重试/结果清单 |

「文件」菜单：批量处理…、RAW 显影…（`featureFlags.ts: LEGACY_MENU_ITEMS`）。
Toolbar：导入 / 导出 / 保存 / 打开 / 撤销 / 重做 / 复制粘贴参数 / 重置 / 对比 / 缩放。

死代码（精简前已不可达，本次一并删除）：

- `src/components/Inspector.tsx` 整树（含 FacePanel / BeautyPanel / ReshapePanel /
  BodyPanel / BackgroundPanel / HslPanel / CurveEditor），全仓 0 引用。
- 旧工作区面板 `SmartPanel.tsx`、`ColorPanel.tsx`、`PerformancePanel.tsx`、
  `AiPortraitPanel.tsx`：只在 `App.tsx` 的 legacy 分支可达，而该分支的 workspace
  （`smart/presets/color/performance/ai`）没有任何菜单入口，实际不可达；
  且与 Slim 版面板重复（`SmartColorPanel`/`PresetPanel`）。

## 3. A/B/C 分类与处置

### A 类：保留（普通界面可达）

| 能力 | 入口 | 说明 |
| --- | --- | --- |
| 照片导入 | Toolbar / 拖放 / 图库 | 不变 |
| 照片预览 | `CanvasStage` | 不变 |
| 原图与效果对比 | Toolbar 对比模式（分屏/差异/按住原图） | 不变 |
| 一键精修 | SlimRail「一键精修」 | 不变 |
| AI 磨皮 | SlimRail「手动调整」→ 磨皮美肤 | 复用 Skin Engine V3（阶段 2 继续强化） |
| AI 瘦脸 | 「手动调整」→ 瘦脸 | 复用 face_reshape |
| AI 瘦身 | 「手动调整」→ 瘦身（高级设置→人物选区） | 复用 body reshape |
| 基础曝光和色彩 | 「手动调整」→ 基础调整 / 高级设置 | 不变 |
| 撤销与恢复 | Toolbar 撤销/重做 + 快捷键 | 不变（HistoryPanel 隐藏，撤销能力不受影响） |
| 图片导出 | Toolbar 导出 | 不变 |
| RAW 基础支持 | 「文件」菜单 → RAW 显影… | 不变（LibRaw feature 关闭时为受控提示） |
| 项目与编辑状态保存 | Toolbar 保存/打开 + 自动未保存提示 | 不变 |
| 模型管理及本地推理基础设施 | 「文件」菜单 → 模型状态… | **新增菜单入口**（此前该面板不可达，模型状态无法查看） |
| 批量基础能力 | 仅「文件」菜单 → 批量处理… | 软件验收要求「批量基础能力正常」，保留能力但不在主界面占入口 |

### B 类：暂时隐藏（代码与数据保留，普通界面不可达）

隐藏入口，不删除实现：AI 修复、人像美化（中性灰/牙齿/补光）、主体选区、
光影与天空、局部调色、智能调色、滤镜预设、历史记录。

数据兼容：`EditParams` 中这些字段仍在（`sky`、`repair_layers`、`local_adjust_layers`、
`teeth_whiten`、`relight_*`、`subject_mask` 等），旧项目文件可以正常打开与渲染；
只是普通界面不再提供入口。

### C 类：删除（本次执行）

| 文件 | 删除依据 | 引用检查 |
| --- | --- | --- |
| `src/components/Inspector.tsx` | 全仓 0 引用，旧版参数面板整树 | `grep` 无引用 |
| `src/components/FacePanel.tsx` | 仅被 Inspector 引用 | 删除后 `grep` 无引用 |
| `src/components/BeautyPanel.tsx` | 同上 | 同上 |
| `src/components/ReshapePanel.tsx` | 同上 | 同上 |
| `src/components/BodyPanel.tsx` | 同上 | 同上 |
| `src/components/BackgroundPanel.tsx` | 同上 | 同上 |
| `src/components/HslPanel.tsx` | 同上 | 同上 |
| `src/components/CurveEditor.tsx` | 同上 | 同上 |
| `src/components/SmartPanel.tsx` | legacy 工作区，无菜单入口，功能已被 `SmartColorPanel` 覆盖 | 删除后无引用 |
| `src/components/ColorPanel.tsx` | 同上，被基础调整覆盖 | 同上 |
| `src/components/PerformancePanel.tsx` | 同上，调试面板无实际使用 | 同上 |
| `src/components/AiPortraitPanel.tsx` | 同上，功能已被磨皮/塑形覆盖 | 同上 |

同时删除 `Workspace` 联合类型中不可达的 `smart/presets/color/performance/ai`
与 `featureFlags.ts` 的 `LEGACY_PANELS_ENABLED`/`SLIM_UI_ENABLED` 开关。

**未删除、保留为 B 类代码**：`RepairPanel`、`BeautyPolishPanel`、`SkyPanel`、
`LocalAdjustPanel`、`SmartColorPanel`、`SubjectMaskPanel`、`HistoryPanel`、
`PresetPanel`，以及全部对应 Rust 引擎与命令。原因：任务书要求 B 类保留代码与数据
兼容性，后续若核心质量验收通过可再决定是否恢复入口。

## 4. 精简后的普通界面

- 左侧：只有「精修」一组（一键精修 / 手动调整），不再出现批量入口。
- 顶栏：导入 / 对比 / 撤销 / 重做 / 保存 / 导出。
- 「文件」菜单：批量处理…、RAW 显影…、模型状态…（基础能力，不占主入口）。
- 手动调整面板内：磨皮美肤 / 祛痘祛斑 / 眼睛美化 / 肤色提亮 / 光影调整 / 照片色调
  六项开关，加上瘦脸、瘦身；其中「光影调整」「照片色调」承担基础曝光与色彩调整。
  关键度、蒙版与导出参数收进默认折叠的「高级设置」。
- 用户可见操作路径符合任务书第五阶段要求：导入 → 一键精修/手动调节 → 对比 → 导出。

## 5. 验证

- `pnpm exec tsc --noEmit`：通过（删除文件与类型精简后无残留引用）。
- `npx vitest run`：**231 passed / 1 skipped**；
  其中 `src/components/slim/render.test.ts` 断言普通界面**不得出现**
  AI 修复 / 光影与天空 / 局部调色 / 智能调色 / 滤镜预设 / 主体选区 / 历史记录；
  `src/components/slim/SlimRail.test.ts` 断言左侧只允许两个精修入口，
  批量处理不得出现在左侧栏。
- `cargo test --lib`：**733 passed / 3 ignored**（本次未改 Rust）。
- `pnpm run build`：通过（前端 bundle 重新生成）。

## 6. 已知问题与下一阶段衔接

1. 隐藏不等于禁用：旧项目里已保存的天空/修复/调色参数仍会在渲染时生效，这是
   「数据兼容」的有意取舍；普通用户无法再新增这些参数。
2. 旧参数（whites/blacks/clarity/sharpness/grain/vignette、HSL、曲线、LUT、
   background 等）**判定为保留，不是 C 类**：界面虽已不可达，但 Rust 管线仍在
   真实渲染它们，删除会让旧 `.lumi` 项目打开后画面改变，违反项目文件兼容性。
   界面提供「高级设置 → 旧调整清理」作为显式出口。
   `ai_engine/retouch/smoothing.rs` 的 `line_smoothing` 仍被 `eyes.rs` 使用，
   不属于「已被新引擎替代」，未删除。
3. 阶段 1 起进入「AI 人像感知引擎」：先审计现有 YuNet + MediaPipe 6 类能力边界，
   再决定是否需要引入新模型（须先解决许可与本地推理契约问题）。
