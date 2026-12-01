# 阶段 1 · 前端 UI 覆盖审计（14 项 AI 修图能力）

- 审计对象：`/Users/lu/Documents/lumi人像`（Rust + Tauri + React，macOS 修图）
- 基线：`HEAD = 7e792a3`（`test(perf): 阶段5 release 实测与取消及时性`）
- 审计方式：只读。依据 `src/App.tsx` 渲染树、全仓 import 关系、`src-tauri/src/lib.rs` invoke_handler、`src/lib/backend.ts` 封装与调用点、组件测试、全仓关键词检索；未运行应用、未修改任何代码。
- 判定口径：
  - **Verified**：入口可达 + 交互真实 + 后端命令绑定 + 有测试或明确实现。
  - **Partial**：能力部分存在（真实实现但入口不可达/缺关键子能力/数量或形态不符）。
  - **UI-only**：只有界面无真实实现（本次未发现）。
  - **Missing**：无入口、无实现。
- 审计结论速览：14 项中 **Verified 1 项（⑬）**、**Partial 3 项（⑧⑪⑫）**、**Missing 10 项（①②③④⑤⑥⑦⑨⑩⑭）**；未发现「UI 有按钮但后端无命令」的情况；存在 15 份前端面板文件属于死代码/死分支（9 份无 importer、6 份不可达分支），以及 50+ 条后端命令在可达 UI 中无调用（详见第 5 节）。

---

## 1. 入口与工作区：哪些面板真正挂在渲染树里

### 1.1 顶层渲染树（`src/App.tsx`）

`showLegacy = LEGACY_PANELS_ENABLED && workspace !== "edit"`（`src/App.tsx:588`）。`App` 的渲染树（`src/App.tsx:590-675`）：

```
<div class="app">
  <TopBar … />                                   App.tsx:591-619
  <div class="workspace">
    {showLegacy && workspace === "batch"        App.tsx:620-624
      ? <LegacyHost label="批量处理" wide><BatchWorkspace /></LegacyHost>
      : <>
          <LibraryRail … />                      App.tsx:626
          <CanvasStage … />                      App.tsx:627
          {!showLegacy
            ? (slimEntry === "oneclick" ? <OneClickPanel /> : <ManualPanel />)   App.tsx:628-634
            : <LegacyHost …>                     App.tsx:635-655
                smart→SmartPanel(641) / presets→PresetPanel(643) / raw→RawPanel(645)
                / color→ColorPanel(647) / performance→PerformancePanel(649)
                / ai→AiPortraitPanel(651) / models→ModelHubPanel(653)
              </LegacyHost>}
        </>}
  </div>
  <StatusBar photo={photo} />                    App.tsx:661
  <Toast />                                      App.tsx:662
  {projectIndicator}                             App.tsx:663-673
</div>
```

关键判断：`workspace` 的写入点只有两处——`useEditorStore.setWorkspace`（`App.tsx:123`、`App.tsx:601`）经 `TopBar` 的 `onLegacyWorkspace`（`TopBar.tsx:110`）触发，而该菜单项只来自 `LEGACY_MENU_ITEMS`（`slim/featureFlags.ts:18-21`，仅 `batch`/`raw`）；退出旧面板时 `onBack={() => setSlimEntry(slimEntry)}` 会把 `workspace` 重置为 `"edit"`（`editorStore.ts:797`）。因此 `smart / presets / color / performance / ai / models` 六个 workspace 分支**永远不可达**（死分支），`BatchWorkspace` / `RawPanel` 是唯一可达的旧面板。

### 1.2 工作区切换与可见入口

- `TopBar.tsx` 的 `slim-switch` 只有两个入口：一键精修（`TopBar.tsx:149-158`）、手动调整（`TopBar.tsx:159-168`）。
- 文件菜单：导入/打开项目/保存/导出（`TopBar.tsx:91-104`）+ 旧能力入口（`TopBar.tsx:105-114`，内容由 `LEGACY_MENU_ITEMS` 决定：批量处理…、RAW 显影…）+ 退出（`TopBar.tsx:115-117`）。
- 编辑菜单：撤销/重做/复制参数/粘贴参数/重置全部参数（`TopBar.tsx:120-131`）。
- 视图菜单：适应窗口/实际像素/放大 200%/分屏对比（`TopBar.tsx:132-146`）。
- 工具栏：导入（`TopBar.tsx:170-175`）、对比（`TopBar.tsx:176-186`）、撤销/重做/保存/导出等（`TopBar.tsx:187+`）。

### 1.3 左/中/下三块

- `LibraryRail.tsx`：左侧图库列表 + 导入按钮 + 编辑中圆点（`LibraryRail.tsx:13-40`）。**左侧只有图库，没有任何能力分组导航。**
- `CanvasStage.tsx`：画布、缩放、局部变形笔刷、人物选区块、修复点、蒙版预览、分屏对比（详见 §3）。
- `StatusBar.tsx`：底部状态条 = 加载阶段徽标（`StatusBar.tsx:45-50`）+ 缩放控制（`StatusBar.tsx:60-80`）+ 渲染/预览状态。
- `Toast`（`ui/Toast.tsx`）与 `project-indicator`（`App.tsx:663-673`）为全局反馈。

### 1.4 面板可达性矩阵（live / legacy-reachable / dead）

| 面板 | 引入位置 | 挂载条件 | 判定 |
| --- | --- | --- | --- |
| `TopBar`、`LibraryRail`、`CanvasStage`、`StatusBar` | `App.tsx:4-19` | 常驻 | **live** |
| `slim/OneClickPanel`、`slim/ManualPanel` | `App.tsx:20-21` | 右栏二选一（`App.tsx:628-634`） | **live** |
| `slim/AdvancedSettings`、`SixItemRow`、`ShapeItemRow`、`analysis.ts` | slim 子组件 | 手动调整/一键精修内 | **live** |
| `OriginalViewControls` | `OneClickPanel.tsx:21`、`ManualPanel.tsx:23` | 两个 slim 面板顶部 | **live** |
| `BatchWorkspace` | `App.tsx:9`、`App.tsx:621` | 文件 → 批量处理…（`workspace="batch"`） | **legacy-reachable** |
| `RawPanel` | `App.tsx:10`、`App.tsx:644` | 文件 → RAW 显影…（`workspace="raw"`） | **legacy-reachable** |
| `SmartPanel` / `PresetPanel` / `ColorPanel` / `PerformancePanel` / `AiPortraitPanel` / `ModelHubPanel` | `App.tsx:7-14`、`App.tsx:641-653` | workspace 永不置位 | **死分支（编译进产物、不可达）** |
| `Inspector` | 无任何文件 import（仅自身） | — | **死代码（整树）** |
| `HslPanel`、`CurveEditor`、`FacePanel`、`BeautyPanel`、`ReshapePanel`、`SubjectMaskPanel`、`BodyPanel`、`BackgroundPanel` | 仅被 `Inspector.tsx:10-17` import | — | **死代码（随 Inspector 整树不可达）** |

说明：`featureFlags.ts` 头部注释明确「旧面板代码不删，只用开关控制可达性」（`slim/featureFlags.ts:1-6`），因此上表「dead」是产品裁决（Q3：主入口只留一键精修/手动调整）下的隐藏，不等于代码废弃；阶段 1 的新 14 项 UI 需要决定这些隐藏面板是否复用。

---

## 2. `src/components/slim/` 售 UI 能力与交互流程

### 2.1 `OneClickPanel.tsx`（566 行，一键精修）

- 界面结构：标题「一键精修」（`OneClickPanel.tsx:401`）、对比原图区（`:407-409`，内嵌 `OriginalViewControls`）、力度三档（`:412-428`，来自 `ONE_CLICK_MODES`：自然/精致/高级，`state/slim.ts:56+`）、整体强度滑杆（`:432-446`）、主按钮「一键精修/重新精修」（`:518-538`）、对比/撤销（`:540-554`）、notices。
- 交互链路（真实实现）：`detect_faces` → `analyze_beauty` → `analyze_retouch`（`analysis.ts` 的 `ensureFaces/ensureBeauty/ensureGlobalReport`）→ `plan_face_shape`/`plan_body_shape`（`backend.ts` 调用，见 `OneClickPanel.tsx:187-321`）→ `applyExternalParams` 合并为**单条撤销**；已手动改过的项会被保留，覆盖前弹确认（`:488`）。
- 结论：**一键精修是真实可用的能力**，但覆盖面只有「磨皮美肤/祛痘祛斑/眼睛/肤色提亮/光影调整/照片色调 + 瘦脸瘦身」，与 14 项中的 ①②③④⑤⑥⑦⑧⑨⑩⑪⑭ 无关。

### 2.2 `ManualPanel.tsx`（356 行，手动调整）

- 标题「手动调整」+ 副文案「八个开关，调到你觉得自然就行」（`ManualPanel.tsx:246-247`）；对比原图区（`:252`）。
- 两项塑形：瘦脸/瘦身（`ShapeItemRow`，`:272-321`）。无人物选区（`subjectMask` 笔迹）时瘦身禁用并引导去「高级设置」涂选区（`:309-321`）。
- 六项美肤/光影/色调：`SIX_ITEM_ORDER.map`（`:323-351`），每项 = Switch + Slider(0-100) + 「恢复默认」+ 方向提示；label/hint/字段映射在 `state/slim.ts:318+` 的 `ITEM_META`：
  - 磨皮美肤 = `skinSmooth + texture + detail`；祛痘祛斑 = `blemish + spots + blackheads`；眼睛 = `darkCircles + eyeLines`；肤色提亮 = `whitening + toneEven + dullness + redness`；光影调整 = `exposure + contrast + highlights + shadows`（`needsAnalysis:true`）；照片色调 = `temperature + tint + saturation + vibrance`（`needsAnalysis:true`）。
- `AdvancedSettings`（折叠面板，`ManualPanel.tsx:353`）承载全部高级项（见 2.3）。
- 结论：live 的「人像美化」只覆盖到磨皮/祛痘/眼睛/肤色 + 瘦脸瘦身；⑦中性灰磨皮、⑭牙齿美白、⑨局部调色均不在其中。

### 2.3 `AdvancedSettings.tsx`（348 行）

| 区块 | 行号 | 能力 | 与 14 项关系 |
| --- | --- | --- | --- |
| 分别调整每个人 | `AdvancedSettings.tsx:76-93` | 多人脸逐脸开关 | 基础设施，可复用 |
| 人物选区（瘦身用） | `:95-152` | 主体蒙版涂抹（画笔/橡皮/半径/撤销/清空） | 可复用为④/⑨的选区基础 |
| 点掉小瑕疵 | `:154-229` | 修复画笔：涂抹/擦除/修复点/半径/撤销/清空（`params.repairPoints`） | **手动**修饰，非 AI 去路人、非 AI 消除穿帮 |
| 旧调整清理 | `:232-302` | 旧版参数审计与清除（保留手绘） | 兼容层，非新能力 |
| 导出 | `:305-343` | 格式 JPEG/PNG/WebP + 质量 | 复用 |

### 2.4 其余文件

- `SixItemRow.tsx` / `ShapeItemRow.tsx`：六项/塑形行的受控展示组件，交互真实（开关、滑块、恢复默认）。
- `analysis.ts`：人脸/美肤/整图分析的分层缓存与失败重试（`ensureFaces`/`ensureBeauty`/`ensureGlobalReport`），live 使用。
- `featureFlags.ts`：`SLIM_UI_ENABLED=true`（`:9`）、`LEGACY_PANELS_ENABLED=true`（`:12`）、`LEGACY_MENU_ITEMS` batch/raw（`:18-21`）、`DEBUG_OVERLAYS_ENABLED`（`:28-38`）。
- `render.test.ts`（253 行）：覆盖双入口无照片引导、三档+整体强度、六项 switch/range、无检测禁用、分析失败与检测失败重试、工程词白话替换；**没有 14 项新能力相关测试**。

---

## 3. 对比能力（⑬ 前后对比）专项：**Verified**

三种交互全部有真实实现（分屏与可拖动分界线 = 「滑块」）：

| 交互 | 证据 |
| --- | --- |
| 分屏对比（可拖动分界线 = 滑块） | 入口：工具栏「对比」按钮（`TopBar.tsx:176-186`）、视图菜单「分屏对比 ⌘\」（`TopBar.tsx:139-145`）、快捷键 ⌘\（`App.tsx:530-536`）；状态 `CompareMode = "off" \| "split"`（`editorStore.ts:123`），`toggleCompare`（`editorStore.ts:1467`）；画布 `clipPath: inset(0 0 0 compareSplit*100%)`（`CanvasStage.tsx:519-523`）；可拖动分界柄 `<div class="split-handle">`（`CanvasStage.tsx:811-833`）；分界线限制 0.02–0.98（`editorStore.ts:1468`）；标签「原图/效果」（`CanvasStage.tsx:832-833`） |
| 按住看原图 | 全局空格按下：`state.setHoldOriginal(true)`（`App.tsx:537-547`，含输入框/按钮不抢的判定 `spaceHoldsOriginal`）；抬起/失焦复位（`App.tsx:572-575`）；画布隐藏效果层（`CanvasStage.tsx:35`、`:513`）；角标「原图（按住空格）」（`CanvasStage.tsx:842-847`）；与按钮共用同一 store 状态 |
| 按住以外的「查看原图」锁定 | `toggleOriginalView`（`editorStore.ts:1471-1478`）、`setOriginalPinned`（`editorStore.ts:1479`）；参数归零时按钮禁用并给原因（`OriginalViewControls.tsx:70-99`）；两种状态互斥判定 `selectEffectUrl`（`editorStore.ts:2393-2410`） |
| 还原到精修前 | `OriginalViewBar` 的「还原原图」按钮（`OriginalViewControls.tsx:74-83`）+ `REVERT_UNAVAILABLE_REASON = "没有可还原的修图结果：先执行一次一键精修"`（`:99`）；`revertToBeforeRetouch`（`editorStore.ts:1493+`）；基线 `retouchBaseline`（`editorStore.ts:1481+`） |
| 测试 | `OriginalViewControls.test.ts:48-119`（无照片/未修/修后/锁定/空格同步/可还原/按钮始终在 DOM/禁用点击给原因）；`state/originalView.test.ts`、`originalView.store.test.ts` |

唯一差异：任务书写「滑块/分屏/按住看原图」三种交互，当前只有 `off|split` 两种模式——「滑块」与「分屏」合并为同一种可拖动分界线的分屏；若验收要求独立的「滑块」模式，需要补一个模式开关（`CompareMode` 扩展），其余已达标。

---

## 4. 批量处理（⑫）专项：**Partial（真实但入口隐蔽、有断点）**

- 真实实现：`BatchWorkspace.tsx`（701 行）绑定全部 batch 命令——`batchStart`（`:238`，请求含 photos/params/settings/outputDir/naming/startIndex/conflict/overwriteConfirmed，`:238-260`）、`batchStatus`（`:100`）、`subscribeBatchProgress`（`:94`，事件 `lumi://batch-progress`）、`pickBatchOutputDir`（`:216`），以及暂停/恢复/取消当前/取消全部/重试失败/清空（工具栏与队列区，`BatchWorkspace.tsx:606-660`）。
- 功能区块：照片选择（`:291-390`）、参数同步（`:392-441`）、批量套用预设（`:443-470`）、导出设置（`:472-570`，格式/质量/目录/命名/序号/冲突覆盖确认，`:472-500` 起）、任务队列与失败清单（`:571-660`）。
- 入口：唯一入口是 文件 → 批量处理…（`TopBar.tsx:105-114` → `App.tsx:620-624`）；不在左侧主分组，也不在一键/手动双入口中。
- **断点（需阶段 1 修复）**：`presets` store 初始为空数组（`editorStore.ts:946`），唯一加载 `listPresets()` 的地方是死代码 `PresetPanel.tsx:79`（`:95` 同文件加载预览）→ 可达 UI 中「批量套用预设」下拉（`BatchWorkspace.tsx:443-449` + `handleApplyPreset:179-212`）**永远为空、按钮禁用**。即：命令与 UI 都在，但预设数据源未在可达路径加载。
- 结论：批量处理本身 Verified（能力真实），作为「14 项之一」判 Partial——因为入口不符合任务书左侧「批量处理」分组、且预设子功能在 live UI 不可用。

---

## 5. 前端 ↔ 后端绑定对照（`src/lib/backend.ts` ↔ `src-tauri/src/lib.rs`）

- `src/lib/backend.ts` 852 行，封装 80 个 `invoke` 名；`src-tauri/src/lib.rs:111-196` 的 `generate_handler` 列表共 84 条命令（80 条被 `backend.ts` 封装 + 4 条仅后端）**全部覆盖**这 80 个名字 → **不存在「UI 有按钮但无后端命令」**（逐项比对结果 0 缺口）。
- `src-tauri/src/commands/mod.rs` 仅 18 行模块声明：analysis/background/batch/beauty/body/color/face_intelligence/faces/gpu/library/model_status/preset/project/raw/render/reshape/segmentation/shape_plan。

### 5.1 live 调用链（真实可达）

| UI/模块 | 实际调用的命令 |
| --- | --- |
| `App.tsx` | `pickImages`、`importPaths`、`exportImage`、`detectFaces`、`restoreFaces`、`saveProject`、`applyProjectChangeset`、`openProject`、`setUnsavedChanges`、`subscribeFaceProgress`、`subscribeBeautyProgress`、`subscribeToFileDrop` |
| `hooks/usePreviewRenderer.ts` | `renderPreview`、`cancelRender`、`subscribeRenderProgress` |
| `slim/analysis.ts` | `detectFaces`、`analyzeBeauty`、`analyzeRetouch` |
| `OneClickPanel.tsx` | `planFaceShape`、`planBodyShape`（+上述分析命令） |
| `CanvasStage.tsx` | `previewSubjectMask`、`reshapeMesh` |
| `BatchWorkspace.tsx` | `batchStart`、`batchStatus`、`subscribeBatchProgress`、`pickBatchOutputDir`、`applyPresetToPhoto` + 暂停/恢复/取消/重试/清空等 |
| `RawPanel.tsx`（legacy 可达） | `rawInfo`、`rawCapabilities` |

### 5.2 有后端命令但无 live UI（阶段 1 可复用的沉睡资产）

**A. handler 有、`backend.ts` 无封装（4 条）**：`raw_probe`、`color_profiles`、`color_convert_cmyk`、`last_face_analysis`（`lib.rs:111-196`）。

**B. `backend.ts` 封装但全仓 0 调用（10 条）**：`rawPreview`、`rawDevelop`、`backgroundImageInfo`、`exportFaceRecords`、`batchFailures`、`faceQualityThresholds`、`modelRegistrySnapshot`、`modelRegistryCheck`、`modelLoad`、`modelUnload`。

**C. 仅死代码面板调用（约 40 条，按面板聚类）**：
- `SmartPanel`：`applyRetouchSuggestions`（`SmartPanel.tsx:111`）+ `analyzeRetouch`（`:68`）→ ⑧智能调色的现成后端。
- `PresetPanel`：`listPresets`（`:79`）、`presetPreviews`（`:95`）、`presetPreview`、`presetParamsFromEdit`、`saveCustomPreset`（`:173`）、`deleteCustomPreset`、`duplicateCustomPreset`、`renameCustomPreset`、`exportPreset`（`:200`）、`importPreset`（`:187`）。
- `ColorPanel`：`colorSetOutput`、`colorCheckProfile`、`displayProfileRefresh`、`softProof`、`displayPreview`、`colorStatus`。
- `PerformancePanel`：`gpuBenchmark`、`setComputeBackend`、`gpuStatus`。
- `Inspector`：`pickLut`（`:50`）、`autoWhiteBalance`（`:63`）。
- `FacePanel`：`faceModelStatus`；`BeautyPanel`：`skinModelStatus`、`previewSkinMask`；`ReshapePanel`：`reshapeCapability`、`confirmFaceMatch`；`BodyPanel`：`bodyAnchorPresets`；`BackgroundPanel`：`pickBackgroundImage`；`AiPortraitPanel`/`ModelHubPanel`：`listFaceProviders`、`faceIntelligenceStatus`、`analyzePhotoFaces`、`probeFaceQuality`、`selectFaceProvider`、`listFaceModels`、`pickFaceModelFile`、`importFaceModel`、`revalidateFaceModel`、`removeFaceModel`。
- `bodyCapability`：全仓无调用。

### 5.3 结论

后端能力面明显大于可达 UI：14 项中 ⑧（智能调色）和 ⑪（滤镜预设）的**后端主体已存在**，缺的是可达入口与数据装配；①-④、⑥、⑩、⑭ 的后端命令面则为零（`lib.rs` 无对应命令），属真缺失而非仅缺 UI。

---

## 6. 14 项功能逐项判定

> 证据通用说明：全仓关键词检索（含 `src/` 与 `src-tauri/src/`）中，去路人/祛纹身/去胡渣/穿帮/补光/天空/中性灰/智能调色/局部调色/追色/牙齿美白及对应英文词（sky/relight/teeth/tattoo/beard/passerby/inpaint/object-removal）**均 0 命中**（仅 2 处无关的 OVER_SMOOTH 命中）。下表各项据此判定 Missing 时不再重复引用该检索。

### 6.1 汇总表

| # | 功能 | 判定 | 一句话结论 |
| --- | --- | --- | --- |
| ① | AI 去路人 | **Missing** | 无任何检测/移除实现；只有手动「点掉小瑕疵」修复画笔 |
| ② | AI 祛纹身 | **Missing** | 无纹身区域概念；无局部修复/重绘命令 |
| ③ | AI 去胡渣 | **Missing** | 无胡渣检测与分区处理；FaceBeauty 无对应字段 |
| ④ | AI 消除穿帮 | **Missing** | 无穿帮检测；手动修复画笔可擦小物但非 AI |
| ⑤ | AI 补光（自然/戏剧/柔光/逆光） | **Missing** | 只有手动光影六项 + 自动分析方向，无四种风格模板 |
| ⑥ | 换天空（六预设+自定义+环境光） | **Missing** | 无天空素材/预设/环境光；背景替换基础参数仅存在于死面板 |
| ⑦ | 中性灰磨皮 | **Missing** | 只有 AI 磨皮/美肤（skinSmooth 等），无中性灰 dodge&burn |
| ⑧ | 智能调色 | **Partial（死代码）** | `SmartPanel`+`analyze_retouch` 已实现，但入口不可达 |
| ⑨ | 局部调色（画笔/线性/径向/主体/背景） | **Missing** | 无 UI、无参数；旧 masks 仅作为历史数据透传 |
| ⑩ | AI 追色 2.0 | **Missing** | 无参考图/追色命令与 UI |
| ⑪ | 滤镜预设（九款+自定义保存） | **Partial（死代码）** | 14 款内置+自定义全套命令在，但预设面板不可达、批量下拉为空 |
| ⑫ | 批量处理 | **Partial** | 真实实现且可达，但入口藏在文件菜单、批量预设子功能断开 |
| ⑬ | 前后对比（滑块/分屏/按住看原图） | **Verified** | 分屏+可拖分界线、空格按住、查看原图/还原原图均真实 |
| ⑭ | 牙齿美白 | **Missing** | 全仓无牙齿相关实现；美白仅全局 whitening |

### 6.2 逐项证据与差距

**① AI 去路人 — Missing。**
无 AI 物体检测/掩码生成/大区域修复命令（`lib.rs:111-196` 中无 `remove_*`/`inpaint`/`erase_object` 类命令）。最近邻是手动修瑕：`params.repairPoints`（`state/params.ts:482`）+「点掉小瑕疵」修复画笔/修复点（`slim/AdvancedSettings.tsx:154-229`），依赖人工涂抹，不具备自动识别路人、大区域补全的能力，不能计为实现。改造需「区域涂抹/自动检测」UI + 新后端 inpaint 命令。

**② AI 祛纹身 — Missing。**
无 tattoo 相关关键词与参数；`BeautyParams`（`state/params.ts:36-52`）无纹身/色素区域字段；后端只有皮肤蒙版 `previewSkinMask`（死 BeautyPanel 调用），无纹身区域输出。改造：区域涂抹或自动识别 + 局部修复/颜色均化；需确认是否复用磨皮/修复管线（待核验）。

**③ AI 去胡渣 — Missing。**
无 beard/stubble 关键词；`BeautyParams` 无胡渣字段（磨皮、纹理、细节为全局皮肤参数）；一键精修计划也不处理胡渣。改造：脸部分区（胡渣区）识别 + 局部磨皮/遮盖；「去胡渣」的产品定义（淡胡青 vs 完全去除）待核验。

**④ AI 消除穿帮 — Missing。**
无穿帮/穿模/背景杂物检测。现存能力为：手动画笔修复（`slim/AdvancedSettings.tsx:154-229`）+ 死的 `BackgroundPanel` 背景替换/虚化（`BackgroundPanel.tsx:13-19`）。改造：AI 检测（衣物穿模/穿帮边缘/背景杂物）+ 手动修补双入口；「穿帮」判定标准待产品定义（待核验）。

**⑤ AI 补光（自然/戏剧/柔光/逆光）— Missing。**
现存「光影调整」是六个通用光参（`state/slim.ts:318+`：`exposure/contrast/highlights/shadows`）的自动方向提示 + 手动滑杆（`ManualPanel.tsx:323-351`），由 `analyze_retouch` 给出方向，但没有「自然/戏剧/柔光/逆光」四种补光风格模板，也无专门的补光面板/局部补光。改造：新建补光面板（4 风格 × 强度 + 可选人像脸区/全身），可复用 `analyze_retouch` 的整图分析（`lib/backend.ts` `analyzeRetouch`，当前仅死 SmartPanel/一键精修使用）。

**⑥ 换天空（六预设+自定义+环境光）— Missing。**
现存背景参数：`BackgroundMode = original | blur | solidColor | gradient | image`（`state/params.ts:391`）与 `BackgroundParams`（含 `imagePath/imageFit/imageScale/offset/decontaminate` 等，`state/params.ts:405`（BackgroundParams）；Rust 对应 `image_engine/params.rs:754`（BackgroundMode）/`:810`（BackgroundParams），合成在 `ai_engine/background/mod.rs`）；但**唯一 UI 是死的 `BackgroundPanel`**（`BackgroundPanel.tsx:13-19` 仅五个模式）。无天空素材库、六个天空预设、天空-前景边缘融合、环境光（色温/光向/强度）匹配。改造：新建「换天空」面板（六预设+自定义上传+环境光联动），复用背景管线与主体分割 `previewSubjectMask`（`CanvasStage.tsx` 已在用）；天空素材来源待核验。

**⑦ 中性灰磨皮 — Missing。**
现存磨皮 = AI 磨皮美肤：`skinSmooth/texture/detail`（`state/params.ts:36-52`；UI 见 `ManualPanel.tsx:323-351`；一键精修链路亦调用），后端为皮肤蒙版+平滑管线。没有中性灰（50% 灰层）叠加、加深减淡、频率分离等修图法参数与 UI（`EditParams` 无字段，`state/params.ts:489-518`）。改造：新增中性灰面板（灰层叠加 + 加深/减淡笔刷 + 强度），需扩展 `EditParams` 与渲染管线；与现有磨皮的分工/是否二选一待核验。

**⑧ 智能调色 — Partial（死代码，后端已具备）。**
证据：`SmartPanel`（`src/components/SmartPanel.tsx`）是「智能精修建议」：四档模式 `natural/light/standard/strong`（`:11-16`）→ `analyzeRetouch`（`:68`）→ `applyRetouchSuggestions`（`:111`）→ `applyExternalParams`（`:112`）；后端命令在 `lib.rs:145-146`。但 `SmartPanel` 只在 `workspace === "smart"` 渲染（`App.tsx:640-641`），而 UI 无法置位该 workspace（`featureFlags.ts:18-21` 只保留 batch/raw）→ **能力已存在但用户不可达**。改造：复活为「智能调色」入口（是否等同现有智能精修建议，待产品核验），并补齐「调色」维度的独立结果页/前后对比。

**⑨ 局部调色（画笔/线性/径向/主体/背景）— Missing。**
- 无局部调色 UI：`CanvasStage.tsx` 的画笔只服务人物选区/局部变形/修复点；`ManualPanel`/`AdvancedSettings` 无「局部」面板。
- 无局部调色参数：`EditParams`（`state/params.ts:489-518`）无局部调整字段；`PARAM_GROUPS` 仅基础/光线/色彩/细节全局组（`state/params.ts:716-756`）。
- HSL/曲线只在死 `Inspector`（`Inspector.tsx:10-11` import `HslPanel/CurveEditor`），且都是全局参数。
- 旧版局部蒙版数据只以 JSON 透传保存：`state/project.ts:68` 注释「蒙版层是旧版可重放数据，当前面板不编辑它；保存必须原样保留」；测试夹具见 `state/persistence.test.ts:148`（`kind:"radial"`）、`:158`（`kind:"brush"`）——**有历史数据模型、无编辑能力**。
改造：新建局部调色（蒙版图层编辑器：画笔/线性/径向/主体/背景五类蒙版 + 局部曝光/色彩/清晰度），参数与 CSS/渲染管线需扩展；主体/背景蒙版可复用 `segmentation` 与 `previewSubjectMask`；是否沿用旧 masks JSON 结构待核验。

**⑩ AI 追色 2.0 — Missing。**
无参考图上传/追色命令：`lib.rs:111-196` 无 reference/color-transfer/match 类命令；`backend.ts` 无对应封装；`image_engine` 无相关模块。改造：参考图上传 + 分析 + 参数迁移（新后端能力），UI 需参考图管理/对比预览。

**⑪ 滤镜预设（九款+自定义保存）— Partial（死代码，能力资产最完整）。**
- 后端：`preset.rs:278` `builtin_presets()` 共 14 款内置预设（自然通透/人像柔光/人像强化/净肤/暖肤/冷肤/电影青橙/都市冷调/经典黑白/浓郁/胶片柔/复古/日落/柔哑）；5 个分类（`preset.rs:17-42`）；自定义保存/重命名/复制/导出/导入命令齐全（`lib.rs:147-157`）。
- 前端：`PresetPanel.tsx`（预设库，`:258` h2；`listPresets:79`、`saveCustomPreset:173`、`importPreset:187`、`exportPreset:200`）**不可达**（见 §1.4）。
- 数据断点：`presets` store 初始 `[]`（`editorStore.ts:946`），`listPresets` 只在死 `PresetPanel.tsx:79` 调用 → 批量面板「批量套用预设」下拉恒空（`BatchWorkspace.tsx:443-469`）。
- 数量差异：要求「九款」，实现为 14 款内置——以任务书还是现网为准待核验。
改造：复活预设库并接入主 UI（搜索/分类/预览/收藏/自定义保存），修复批量下拉的数据装配；「九款」需要产品确认裁掉/精选或分组呈现。

**⑫ 批量处理 — Partial（真实，入口与子功能需修）。**
见 §4：`BatchWorkspace.tsx` 701 行真实绑定 11 个 batch 命令（`batchStart:238`、`batchStatus:100`、`subscribeBatchProgress:94`、`pickBatchOutputDir:216` + 暂停/恢复/取消/重试/清空），参数同步（`:392`）、导出设置（`:472`）、任务队列（`:571`）齐全。差距：入口仅文件菜单（`TopBar.tsx:105-114`），不符合任务书左侧「批量处理」分组；批量套用预设空下拉（预设数据未加载）；批量能力未覆盖新增 14 项（阶段 1 后应支持批量套用如去路人/补光等，需产品确认范围）。

**⑬ 前后对比 — Verified。** 见 §3。

**⑭ 牙齿美白 — Missing。**
全仓无 teeth/tooth 关键词；无嘴部/牙齿区域检测命令；美白只有全局 `whitening`（`BeautyParams`，`state/params.ts:36-52`）与死 `BeautyPanel.tsx:529`「自然美白」。无「牙齿去黄提亮」局部处理。改造：局部选区（嘴部/牙齿）+ 去黄/提亮，需新后端能力（牙齿分割是否可用待核验）。

---

## 7. 现存组件清单与死代码清单

### 7.1 现存组件（按可达性）

- **live（主流程）**：`App.tsx`、`TopBar.tsx`、`LibraryRail.tsx`、`CanvasStage.tsx`、`StatusBar.tsx`、`slim/OneClickPanel.tsx`、`slim/ManualPanel.tsx`、`slim/AdvancedSettings.tsx`、`slim/SixItemRow.tsx`、`slim/ShapeItemRow.tsx`、`slim/analysis.ts`、`slim/featureFlags.ts`、`OriginalViewControls.tsx`、`ui/Slider.tsx`、`ui/Switch.tsx`、`ui/Menu.tsx`、`ui/Toast.tsx`、`hooks/usePreviewRenderer.ts`、`hooks/useOriginalView.ts`、`lib/backend.ts`、`lib/platform.ts`、`lib/format.ts`、`lib/shortcuts.ts`（`App.tsx` 使用）。
- **legacy 可达（文件菜单）**：`BatchWorkspace.tsx`（`App.tsx:621`）、`RawPanel.tsx`（`App.tsx:645`）。
- **死分支（App import、workspace 永不置位）**：`SmartPanel.tsx`、`PresetPanel.tsx`、`ColorPanel.tsx`、`PerformancePanel.tsx`、`AiPortraitPanel.tsx`、`ModelHubPanel.tsx`（`App.tsx:7-14`，`App.tsx:640-653`）。
- **死代码（无 importer）**：`Inspector.tsx` 及仅被其引用的 `HslPanel.tsx`、`CurveEditor.tsx`、`FacePanel.tsx`、`BeautyPanel.tsx`、`ReshapePanel.tsx`、`SubjectMaskPanel.tsx`、`BodyPanel.tsx`、`BackgroundPanel.tsx`（`Inspector.tsx:10-17`）。
- **测试文件**：`OriginalViewControls.test.ts`、`slim/render.test.ts`、`state/*.test.ts`（history/persistence/editorStore/originalView/paramGroups/params/slim/changeset/projectRecovery/s1_2_plan_bridge）——**覆盖的是现有 8 项能力，无 14 项新能力测试**。

### 7.2 死代码清单（9 份无 importer 文件 + 6 个不可达分支 = 15 份）

| 类别 | 文件 | 证据 |
| --- | --- | --- |
| 无 importer | `Inspector.tsx` | 全仓 grep `Inspector` 仅命中自身；`App.tsx` 未 import |
| 随 Inspector 不可达 | `HslPanel.tsx`、`CurveEditor.tsx`、`FacePanel.tsx`、`BeautyPanel.tsx`、`ReshapePanel.tsx`、`SubjectMaskPanel.tsx`、`BodyPanel.tsx`、`BackgroundPanel.tsx` | 仅 `Inspector.tsx:10-17` import |
| 死分支 | `SmartPanel.tsx`、`PresetPanel.tsx`、`ColorPanel.tsx`、`PerformancePanel.tsx`、`AiPortraitPanel.tsx`、`ModelHubPanel.tsx` | `App.tsx:640-653` 的 workspace 分支无写入点（`featureFlags.ts:18-21`） |
| 后端沉睡 | 见 §5.2（4 + 10 + 约 40 条命令） | `lib.rs:111-196` vs `backend.ts` 调用点 |

注意：这些死文件不是「无价值」——⑧⑪ 的实现、⑥ 的背景参数、⑨ 的旧 masks 结构、⑦ 的 BeautyPanel 皮肤美白、⑭ 的美白滑杆都在其中；阶段 1 应优先「复活/改造」而非从零重写。

---

## 8. 首页信息架构差距

### 8.1 现状

- 首页（有照片）结构：顶部 `TopBar`（brand + 文件/编辑/视图菜单 + 一键精修/手动调整两入口 + 导入/对比/撤销/重做/保存/导出）→ 左 `LibraryRail`（图库）→ 中 `CanvasStage`（画布）→ 右 `OneClickPanel` 或 `ManualPanel` → 底 `StatusBar`。
- 首页（无照片）：图库空态 + 画布导入引导 + slim 面板引导（含「先拖一张照片进来」类文案，`OneClickPanel.tsx`/`ManualPanel.tsx` 空态分支）。
- 能力入口总量：**2 个**（一键精修/手动调整）+ 2 个隐藏旧入口（文件菜单 batch/raw）。

### 8.2 任务书左侧五分组 vs 现状

| 任务书左侧分组 | 现状承载 | 差距 |
| --- | --- | --- |
| AI 修复（①②③④） | 无 | 4 项全缺；仅有手动修瑕画笔 |
| 人像美化（⑦⑭ 等） | 手动调整六项 + 瘦脸瘦身 | ⑦中性灰磨皮、⑭牙齿美白缺；其余能力可迁移 |
| 光影与天空（⑤⑥） | 手动调整内「光影调整」「照片色调」（全局自动分析） | 补光四风格缺；换天空缺（背景参数藏在死面板） |
| 色彩与滤镜（⑧⑨⑩⑪） | 无主入口 | 智能调色/局部调色/追色缺；滤镜预设死代码 |
| 批量处理（⑫） | 文件菜单隐藏入口 | 需提级为主分组；预设子功能断开 |

### 8.3 信息架构层面的具体差距

1. **左侧无能力导航**：`LibraryRail` 只有图库，无「AI 修复/人像美化/光影与天空/色彩与滤镜/批量处理」分组；任务书要求的左侧分组在代码中不存在。
2. **右栏是单面板二选一**：`App.tsx:628-634` 只按 `slimEntry` 在 `OneClickPanel`/`ManualPanel` 间切换，没有「分组 → 子面板」路由；14 项新面板无处挂载。
3. **工作区概念仍在但不可见**：`Workspace` 枚举仍保留 9 个值（`types.ts:648-657`），实际只到 2 个（batch/raw），说明旧 IA 尚未被正式替换，阶段 1 需要一次明确的「双入口 → 五分组」IA 迁移。
4. **入口与能力不对称**：后端有 40+ 条命令（预设/色彩管理/性能/模型库/背景/智能建议）在 UI 上不可达；而 14 项中 10 项前后端全缺——阶段 1 的工作量主要在「新建能力」，不是「修按钮」。
5. **无能力入口注册表**：能力发现、loading/禁用/原因说明（现有 `OriginalViewControls`、`ManualNotice` 有很好范式）未抽象成可复用的「能力条目/面板壳」组件，新增 10+ 面板会重复造轮子。

---

## 9. 改造建议（按阶段 1 优先级）

### 9.1 最需要新建/改造的 3 个 UI 点

1. **首页左侧五分组导航 + 右栏「分组 → 面板」路由（新建，最高优先级）**
   - 位置：`src/App.tsx:620-659` 渲染树 + `src/components/LibraryRail.tsx` 左侧栏。
   - 做法：把现在「一键精修/手动调整」双入口升级为左侧分组导航（AI 修复/人像美化/光影与天空/色彩与滤镜/批量处理），右栏按选中能力挂载对应面板；保留一键精修作为「智能」分组/AI 修复组内的总入口；批量处理从文件菜单提级。
   - 依据：任务书左侧分组；现状 `App.tsx:628-634` 单面板无路由能力。

2. **新建三组能力面板壳 + 10 个能力入口（新建，主体工作量）**
   - AI 修复组：①②③④（去路人/祛纹身/去胡渣/消除穿帮）——需要「涂抹选区/自动检测」画布工具 + 前后对比；复用 `CanvasStage` 现有画布 overlay、`previewSubjectMask`/选区笔迹、`OriginalViewControls`。
   - 光影与天空组：⑤补光（4 风格 + 强度）+ ⑥换天空（六预设 + 自定义 + 环境光）——复用背景参数/管线（`state/params.ts:391+`、`ai_engine/background`）、`analyze_retouch`。
   - 色彩与滤镜组：⑧智能调色（复活 SmartPanel 能力）、⑨局部调色（蒙版图层编辑器，复用旧 masks 结构待核验）、⑩追色 2.0（新后端）、⑪滤镜预设（复活 PresetPanel 并接通数据）。
   - 人像美化组：⑦中性灰磨皮（新面板/参数）、⑭牙齿美白（新局部处理），与现有六项并列。
   - 统一范式：能力条目 = 入口 + 空态引导 + 禁用原因 + 对比入口（现有 slim + `OriginalViewControls` 的交互范式可复制）。

3. **复活既有资产并修复断点（改造，先做、成本最低）**
   - 预设库：把 `PresetPanel` 从死分支复活为「色彩与滤镜」组内主面板，启动时/进入时调用 `listPresets()` 装配 `presets` store（当前初始 `[]`，`editorStore.ts:946`），顺带修复 `BatchWorkspace.tsx:443-469` 的空下拉。
   - 批量处理：从文件菜单提级到左侧「批量处理」分组；保留 `LegacyHost` 宽版布局；补批量套用新能力（阶段 2 范围）。
   - 对比控件：`OriginalViewControls` 已验证可用，直接复用到所有新面板；若验收要求独立「滑块」模式，扩展 `CompareMode`（`editorStore.ts:123`）。
   - 死代码处置：`Inspector` 树与 6 个死分支面板先保留（featureFlags 注释明确不删），但阶段 1 需在能力注册表里标注「改造来源」；`CurveEditor/HslPanel/BackgroundPanel` 的全局色彩/背景能力建议在「色彩与滤镜」「光影与天空」组内复活。

### 9.2 建议的能力路由数据结构（供开发参考）

建议在 `src/state/` 新增能力注册表（如 `capabilities.ts`）：`id`（①-⑭）、`group`（五分组）、`label/Icon`、`status`（verified/partial/missing）、`entry`（面板组件）、`paramsKey`（EditParams 扩展字段）、`backendCommands`（就绪状态）。当前 `state/slim.ts` 的 `ITEM_META`（`:318+`）与 `PARAM_GROUPS`（`params.ts:716-756`）可作为范式。

---

## 10. 待核验清单（本审计无法从代码断言）

1. **任务书原文/验收口径不在仓库**：根目录 `LUMI RETOUCH.docx` 是早期开发总方案（非 14 项任务书）；`docs/` 25 份报告中无 14 项定义。14 项名称与五分组来自本次任务说明；「九款预设」「六天空预设」「四种补光风格」的具体清单是否已有产品稿，待核验。
2. **各功能的产品定义**：
   - ③「去胡渣」= 淡化胡青 vs 完全去除？
   - ④「穿帮」= 衣物穿模 / 背景杂物 / 反光穿帮中的哪些？
   - ⑤「补光」四风格与现有「光影调整」六项的关系（替换还是并列）？
   - ⑦「中性灰磨皮」是否采用中性灰 50% 灰层 dodge&burn 修图法（而非现有 AI 磨皮）？
   - ⑧「智能调色」是否等同现有 `SmartPanel` 的智能精修建议（后端 `analyze_retouch`/`apply_retouch_suggestions` 已具备）？
   - ⑪「九款」与现有 14 款内置预设的关系（精选 9 款 / 九类 / 其他）？
   - ⑫ 批量处理需覆盖哪些新能力（批量去路人？批量补光？）？
3. **⑨ 局部调色是否复用旧版 masks JSON 数据模型**：仅见 `project.ts:68` 透传与 `persistence.test.ts:148/158` 的历史数据夹具，无类型定义与编辑逻辑（旧版实现是否可复用待核验）。
4. **⑥ 换天空的天空素材来源/版权**与「环境光」参数定义（是否等同背景参数中的色温/亮度/饱和度+边缘融合）待核验。
5. **⑭ 牙齿美白的后端可行性**：现无牙齿分割命令，是否复用主体分割或新增模型待核验。
6. **运行时 UI 未实机验证**：本审计为只读代码审计，未启动 Tauri 应用；「不可达」结论基于渲染树与命令调用图静态分析（若存在隐藏的开发调试入口可绕过 `LEGACY_MENU_ITEMS`，需运行时确认——但生产开关为常量 `true/false`，无运行时改写入点）。

---

## 附录 A：审计方法与范围（可复现）

- `git log`/HEAD 确认基线 `7e792a3`，工作区干净。
- 渲染树：逐段阅读 `src/App.tsx`（674 行）与 `src/components/TopBar.tsx`（227 行），结合 `useEditorStore` 的 `workspace`/`slimEntry` 写入点（`state/editorStore.ts:793-797`）。
- 可达性：对 `src/components/**` 全量 grep 组件名，构建 importer 图（`Inspector` 0 importer；8 个子面板仅 Inspector；6 个旧面板仅 App 且 workspace 无写入点）。
- 后端对照：提取 `src-tauri/src/lib.rs:111-196` 的 `generate_handler!` 全部命令名，与 `src/lib/backend.ts` 80 个 `invoke` 名逐一比对；再对每个封装做全仓调用点 grep（区分「无调用」「仅死面板调用」「live 调用」）。
- 能力关键词：全仓 grep 14 项中英文关键词及近义词；对应 Rust 侧检查 `commands/`、`image_engine/`、`ai_engine/` 模块与命令。
- 证据以静态代码为准，行号取自审计时点；未做任何代码修改（本文件除外）。

## 附录 B：结论速览表（供阶段 1 计划直接引用）

| 判定 | 项 |
| --- | --- |
| Verified（1） | ⑬ 前后对比 |
| Partial（3） | ⑧ 智能调色（死代码）、⑪ 滤镜预设（死代码，14≠9）、⑫ 批量处理（入口/预设断点） |
| Missing（10） | ① 去路人、② 祛纹身、③ 去胡渣、④ 消除穿帮、⑤ 补光、⑥ 换天空、⑦ 中性灰磨皮、⑨ 局部调色、⑩ 追色 2.0、⑭ 牙齿美白 |
| 需新建后端命令 | ①②③④⑥（部分）⑦⑨⑩⑭ 相关；⑤ 可复用 analyze_retouch |
| 可复用现成资产 | ⑧ SmartPanel+analyze_retouch；⑪ 预设全套命令+PresetPanel；⑥ 背景参数/合成管线；⑨ 旧 masks 数据模型（待核验）+ segmentation；⑦⑭ 现有美肤/美白滑杆与皮肤蒙版 |
