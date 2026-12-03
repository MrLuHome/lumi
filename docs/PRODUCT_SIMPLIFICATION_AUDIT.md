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
| 批量基础能力 | 「文件」菜单 / SlimRail「基础能力」 | 软件验收要求「批量基础能力正常」，保留 |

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

## 4. 精简后的普通界面（以 ai-engine-rebuild 当前分支为准）

- 左侧：精修（一键精修 / 手动调整）、基础能力（批量处理）。
- 「文件」菜单：批量处理…、RAW 显影…、模型状态…。
- 手动调整面板的独立开关只展示：磨皮美肤、光影调整、照片色调；瘦脸与瘦身控制仍在面板内；基础曝光/色彩滑杆保留。
- 祛痘祛斑、眼睛美化、肤色提亮不再作为普通用户的独立开关入口。对应历史参数与后端兼容逻辑暂时保留，不等于删除算法。
- 这是一轮入口收敛，不代表「手动调整」已经达到最终产品设计；后续需再检查一键精修与手动参数是否重复、是否让普通用户理解困难。
- 用户可见路径：导入 → 一键精修/手动核心调整 → 对比 → 导出；批量、RAW、模型状态仍从文件菜单进入。

## 5. 验证记录与当前分支边界

以下是本审计文档最初生成时记录的历史验证结果，不应自动视为当前 `ai-engine-rebuild` 最新提交的 CI 结果：
- 当时记录：`pnpm exec tsc --noEmit` 通过。
- 当时记录：`npx vitest run` 为 **231 passed / 1 skipped**。
- 当时记录：`cargo test --lib` 为 **714 passed / 3 ignored**。
- 当时记录：`pnpm run build` 通过。

本次 `ai-engine-rebuild` 分支的 UI 精简测试已更新，但本轮没有可用的 GitHub Actions workflow run，也没有在本机重新运行上述命令；因此不得把历史测试数字写成当前分支通过结果。

## 6. 已知问题与下一阶段衔接

1. 隐藏不等于禁用：旧项目里已保存的天空/修复/调色参数仍会在渲染时生效，这是
   「数据兼容」的有意取舍；普通用户无法再新增这些参数。
2. 遗留的 C 类候选（本阶段未做，避免一步改太多）：僵尸参数
   （whites/blacks/clarity/sharpness/grain/vignette/HSL/曲线/LUT 等不可达 UI）、
   旧 CSS、`retouch/smoothing.rs` 等被新引擎替代的旧算法。是否删除需在阶段 1/2
   结合核心引擎改动再评估项目兼容性。
3. 阶段 1 起进入「AI 人像感知引擎」：先审计现有 YuNet + MediaPipe 6 类能力边界，
   再决定是否需要引入新模型（须先解决许可与本地推理契约问题）。
