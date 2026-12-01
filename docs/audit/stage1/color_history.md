# 阶段 1 施工前审计：色彩引擎 / 局部调整 / 历史撤销 / 批量处理 / 预览导出一致性

- 仓库：`/Users/lu/Documents/lumi人像`（Rust + Tauri + React，macOS 修图软件）
- HEAD：`7e792a35a8c17b77f81c44840331ee89414f7825`（2026-12-01 16:21:58 +0800）
- 审计方式：只读静态审计（阅读源码 + grep 可达性分析），未执行 `cargo test` / `pnpm tauri dev`，运行时行为标记「待核验」。
- 范围：`src-tauri/src/image_engine/`、`ai_engine/retouch/`、`color_management/`、`commands/`、`src-tauri/src/state.rs`、`src/state/`、`src/components/`、`src/App.tsx`、`docs/SKIN_ENGINE_V3_PERFORMANCE.md`。
- 结论一句话：**渲染管线（预览/导出/批量的像素生成）是真实且同源的；但"调色 UI 可达面"、"局部调色"、"撤销持久化"、"批量与对比的成品化"四个环节存在明显断层，且分辨率/位深/色彩输出三条路径不一致。**

---

## 0. 结论速览（TL;DR）

| 能力 | 现状 | 判定 |
|---|---|---|
| 统一色彩空间 | 有，但只有**sRGB 编码域**一个工作空间（`color_management/mod.rs:3-12`）；线性仅用于 RAW 解码早期，LAB 只用于肤色局部与 ΔE 测量 | 部分具备 |
| 统一 tone 参数结构 | 有，唯一权威结构 `EditParams`（`params.rs:870-925`）；但无独立 tone 模型/感知域抽象，14 标量 + 4 通道曲线 + LUT 叠加 | 基本具备 |
| 调色参数是否"真消费" | **14 个标量全部真消费**（`operations/grade.rs:67-76` 等）；但用户可达写入只有 8 个，6 个标量 + HSL + 曲线 + LUT 属"渲染真消费、UI 无入口"的僵尸参数 | 真消费，但 UI 断链 |
| 局部调整（画笔/线性/径向/主体/背景调色） | **零实现**；项目 schema 已有 `MaskLayer{Brush,Linear,Radial}` 壳，但无参数、无算子、无 UI、渲染不消费 | 缺失 |
| 历史撤销/重做 | 前端纯内存快照栈，机制完整（`history.ts`，上限 100）；覆盖全部 `apply/commit` 的参数变更，但不覆盖 RAW/色彩/导出/批量/人脸元数据/派生 UI | 基本可用，有缺口 |
| 批量处理 | **真实后端批量导出引擎**（进度/暂停/取消/重试/冲突策略/原子写，`commands/batch.rs`），非空壳；但入口是 legacy、批量预设失效、设置不持久化 | 可用但未成品化 |
| 预览导出一致性 | 同一 `render_with_*` 管线、同一参数、同一坐标；差异来自**分辨率相关参数核、输出色彩仅导出做、8bit 预览 vs 16bit 导出** | 同管线，但非"所见即所得" |
| AI 智能调色 | 本地规则引擎 + 8 参数硬上限（`image_engine/analysis.rs`、`src/state/slim.ts:399-408`），无模型 | 基础版，非 AI 调色 |
| AI 追色 / 滤镜 | 无参考图追色（无模型/无命令/无代码）；预设库后端完整（14 个内置 + CRUD + 预览），但预设 UI 不可达、LUT 无入口 | 不成体系 |

---

## 1. 色彩引擎

### 1.1 色彩空间与工作流

| 事实 | 证据 |
|---|---|
| 工作空间固定为 **sRGB 编码域**（非线性，0..1），注释明确"保持第六轮编辑算法的语义"；输入 RAW/Raster 先转工作空间，输出时一次性转目标 Profile | `src-tauri/src/color_management/mod.rs:3-12` |
| 色彩引擎状态：`ColorEngine` 持 `RwLock<ColorOutputSettings>` | `src-tauri/src/color_management/mod.rs:21` |
| 输出链只在导出时触发；ICC 嵌入 JPEG APP2 / PNG iCCP / TIFF 34675；CMYK 无 profile 时用通用公式；主画布固定 sRGB 由系统显示管理 | `src-tauri/src/color_management/mod.rs:73-98`（ColorStatus.notes） |
| 线性空间只存在于 RAW 解码早期：CFA 线性、不去马赛克、不做 gamma | `src-tauri/src/image_engine/raw/linear.rs:1-5` |
| RAW 解码在 `demosaic → 白平衡 → camera_to_srgb → encode_srgb` 后**转回 sRGB 编码域**，后续所有编辑均工作在 sRGB 编码值上 | `src-tauri/src/image_engine/raw/develop.rs:116-153`（`:151-153` encode_srgb） |
| LAB 能力存在且完整：`srgb_to_xyz` / `srgb_to_lab` / `rgb16_to_lab` / `delta_e00`（CIEDE2000） | `src-tauri/src/color_management/lab.rs:6` / `:26` / `:46` / `:55` |
| 但 LAB 有**第二套重复实现**（肤色链路自带），存在漂移风险 | `src-tauri/src/ai_engine/retouch/lab.rs:4` / `:33` / `:67` |
| 肤色/影调在 LAB 里做：`even_skin_tone` 逐像素 `srgb_to_lab`，四因子（均匀/白净/红润/去暗黄），chroma 限制原值 0.35..1.25，L>96 高光保护 | `src-tauri/src/ai_engine/retouch/tone.rs:14` / `:48` / `:88-104` / `:111-119`，接线 `ai_engine/retouch/mod.rs:134` |
| 显示端的软打样/显示器 Profile 预览只在不可达的 `ColorPanel`（见 §1.4） | `src/components/ColorPanel.tsx:106` / `:121`；命令 `src-tauri/src/commands/color.rs:97` / `:137` |

**结论**：已有"统一色彩空间"= 统一 sRGB 编码工作空间；**没有**线性光工作空间，也**没有** LAB 调色主链路。肤色局部在 LAB、其余在 sRGB 编码域，属混合域实现（工程上可接受，但阶段 5 若要做可预测的智能调色，需要明确"参数 → 显示域"的映射约定）。

### 1.2 tone 参数结构

| 事实 | 证据 |
|---|---|
| 唯一权威结构 `EditParams`：14 个影调标量 + 肤色/塑形/人物蒙版/身材/背景/手动蒙版/修复点/HSL/曲线/LUT + `extra` flatten（保留未知字段） | `src-tauri/src/image_engine/params.rs:870-925` |
| 默认值与 `clamped()` 归一 | `params.rs:927-958` / `:960-985` |
| 子结构：`HslChannel/HslParams:7-73`、`CurvePoint:75`、`CurveSet:91`、`LutSettings:108`（path/name/strength）、`BeautyParams:118-179`、`ManualMask:237-280`、`RepairPoint:282-300`、`SubjectMaskParams:554-613`、`BackgroundParams:810` | `src-tauri/src/image_engine/params.rs` |
| 智能分析建议以字符串 `field` 指向参数（无类型化 tone 对象） | `src-tauri/src/image_engine/analysis.rs:86-108` |
| 预设参数是其子集表达：14 个 `Option<f32>` + HSL map + curves + LUT 名称 + beauty map | `src-tauri/src/image_engine/preset.rs:52-96` |

**结论**：有统一参数结构（`EditParams`），但无统一的"tone 模型/曲线抽象层"。阶段 5 若要建设统一调色（色调曲线、分离色调、白平衡模型、追色目标），建议在 `EditParams` 之上定义独立的 `ToneModel`（线性/感知域映射 + 可序列化），避免继续把语义塞进 14 个标量。

### 1.3 调色算子实现（`operations/grade.rs`，单遍 sRGB 编码域）

执行顺序（`operations/grade.rs:65` 起）：**白平衡 → 曝光 → 阴影/高光/白/黑 → 对比度 → HSL → 饱和度/自然饱和度 → 曲线 → LUT**，全程一次 `par_pixels_mut`，无线性化、无色调映射，末尾 clamp。

| 算子 | 公式/行为 | 证据 |
|---|---|---|
| 曝光 | `exposure_gain = 2^(exposure/100*2)` | `grade.rs:67` |
| 对比度 | `contrast_slope = 1 + contrast/100*0.75`，围绕 0.5 | `grade.rs:68` / `:141` |
| 阴影/高光 | 位移 ±0.34，掩码 `(1-light)^2` / `light^2` | `grade.rs:69-70` / `:113-125` |
| 白/黑 | ±0.22，`smoothstep(0.55,1.0)` / `1-smoothstep(0,0.45)` | `grade.rs:71-72` / `:128-138` |
| 白平衡 | `warm = temp/100*0.16`、`tint/100*0.10`（分通道增益） | `grade.rs:73-74` |
| 饱和度/自然饱和度 | 亮度加权色度因子，`vibrance` 对低饱和加权 | `grade.rs:75-76` / `:155` |
| HSL | rgb→hsl，60° 权重窗，色相 ±30°，亮度增量 `*0.22*(1-\|L-0.5\|)`；饱和 <0.005 跳过 | `grade.rs:189-221`（`:203` / `:209` / `:221`） |
| 曲线 | RGB 分通道曲线后 master；`CurveLut` 4096 级单调三次插值，输出 clamp | `image_engine/color.rs:64-112`、`grade.rs:161-167` |
| LUT | 仅 3D `.cube`（1D 明确报错）；三线性采样 + strength 混合；文件缺失时 `Lut3D::load(path)?` **直接失败** | `image_engine/color.rs:181-260`（`:212` 1D 报错）、`grade.rs:26-30` / `:170-175` |
| 清晰度 | `radius=(min(w,h)/160).clamp(2,18)`，`unsharp(clarity/100*0.6)` | `image_engine/pipeline.rs:296-300` |
| 锐化 | 固定 `radius=1`，`amount=sharpness/100*1.5`，叠加 `unsharp` | `pipeline.rs:302-305`；`operations/detail.rs:5` |
| 颗粒 | `amplitude=strength*0.055*CHANNEL_MAX`，逐像素 hash 噪声 | `operations/detail.rs:34-44`；调度 `pipeline.rs:307-310` |
| 暗角 | 归一化距离 `smoothstep(0.42,1.0)`，`factor=1-strength*0.62*falloff` | `operations/detail.rs:46-64`；`pipeline.rs:312-315` |

管线总注释与阶段进度（预览/导出共用 `render_with_report`，唯一区别输入缓冲尺寸；人脸用归一化坐标）：`image_engine/pipeline.rs:77-90`；`render_with_progress:92`、`render_with_report:103`、`params.clamped():110`、neutral 直接 clone `:113`、调色 `:292`、编码 `:317`。

**色彩引擎能力表**：

| 能力 | 现状 | 证据 |
|---|---|---|
| 统一 sRGB 工作空间 | ✅ | `color_management/mod.rs:3-12` |
| ICC 输出转换/嵌入 | ✅（仅导出） | `export.rs:139` / `:145-158`；`commands/color.rs:54-237` |
| 软打样/显示器预览 | ✅ 代码存在，❌ UI 不可达 | `ColorPanel.tsx:106` / `:121`；`commands/color.rs:97` / `:137` |
| 线性光编辑 | ❌ | `raw/develop.rs:151-153` 已转回编码域 |
| LAB 调色主链路 | ❌（仅肤色局部） | `tone.rs:48`；`grade.rs:89` 在编码域 |
| 3D LUT | ✅ | `image_engine/color.rs:181-260` |
| 1D LUT | ❌ 明确报错 | `image_engine/color.rs:212` |
| 曲线（RGB 分通道 + master） | ✅ | `image_engine/color.rs:64-112` |
| HSL 8 通道 | ✅ | `grade.rs:189-221`；前端 `HslPanel.tsx`（不可达） |
| 白平衡自动估算 | ✅ 命令存在 | `commands/project.rs:305 auto_white_balance` |

### 1.4 前端参数消费矩阵：谁是"僵尸参数"

用户可达 UI 事实（静态可达性，重要）：`src/App.tsx:4-19` 只 import 了少量组件；主编辑入口只有 `OneClickPanel` / `ManualPanel`（`App.tsx:630-632`）；legacy 面板仅在"更多/旧功能"里挂载 `smart / presets / raw / color / performance / ai / models`（`App.tsx:636-658`），而 `LEGACY_MENU_ITEMS` 只包含 batch 与 raw（`src/components/slim/featureFlags.ts:14-21`，菜单由 `TopBar.tsx:107` 生成）。`batch` 走 `BatchWorkspace`（`App.tsx:622`）。

因此：**`Inspector.tsx` 及其引用的 `HslPanel`/`CurveEditor` 无任何 import 者**（`Inspector.tsx:10` / `:11` 引用它们；grep 全仓无 `from "./Inspector"`）→ 14 滑杆编辑面板、HSL、曲线、LUT 选择器、导出设置面板全部是**死 UI**；`ColorPanel`、`PresetPanel`、`SmartPanel`、`PerformancePanel`、`AiPortraitPanel`、`ModelHubPanel`、`BackgroundPanel`、`BodyPanel`、`FacePanel`、`BeautyPanel`、`ReshapePanel`、`SubjectMaskPanel` 同样不可达（`App.tsx` 未 import）。

| 参数 | Rust 是否真消费 | 可达 UI 写入 | 实际数据来源 | 判定 |
|---|---|---|---|---|
| exposure | ✅ `grade.rs:67` | ✅ 六项 light / 一键（`slim.ts:318-366`） | 滑杆/一键报告 | 真消费+可达 |
| contrast | ✅ `grade.rs:68` | ✅ 同上 | 同上 | 真消费+可达 |
| highlights | ✅ `grade.rs:69` | ✅ 同上 | 同上 | 真消费+可达 |
| shadows | ✅ `grade.rs:70` | ✅ 同上 | 同上 | 真消费+可达 |
| whites | ✅ `grade.rs:71` | ❌ | 仅复制参数组（`paramGroups.ts:21-33`）/ 旧项目 | **僵尸（无入口）** |
| blacks | ✅ `grade.rs:72` | ❌ | 同上 | **僵尸（无入口）** |
| temperature | ✅ `grade.rs:73` | ✅ 六项 color / 一键 | 滑杆/一键/自动白平衡 | 真消费+可达 |
| tint | ✅ `grade.rs:74` | ✅ 同上 | 同上 | 真消费+可达 |
| saturation | ✅ `grade.rs:75` | ✅ 同上 | 同上 | 真消费+可达 |
| vibrance | ✅ `grade.rs:76` | ✅ 同上 | 同上 | 真消费+可达 |
| clarity | ✅ `pipeline.rs:296-300` | ❌ | 复制参数组/旧项目 | **僵尸** |
| sharpness | ✅ `pipeline.rs:302-305` | ❌ | 同上 | **僵尸** |
| grain | ✅ `pipeline.rs:307-310` | ❌ | 同上 | **僵尸** |
| vignette | ✅ `pipeline.rs:312-315` | ❌ | 同上 | **僵尸** |
| hsl | ✅ `grade.rs:189-221` | ❌（`HslPanel` 死） | 复制参数组/旧项目 | **僵尸** |
| curves | ✅ `grade.rs:161-167` | ❌（`CurveEditor` 死） | 复制参数组/旧项目 | **僵尸** |
| lut | ✅ `grade.rs:170-175` | ❌（`pick_lut` 命令在 `commands/project.rs:272`，无 UI） | 旧项目；缺文件→渲染失败 | **僵尸+高危** |

补充事实：

- 六项/一键写入映射：`src/state/slim.ts:318-366 ITEM_META`（light=exposure/contrast/highlights/shadows，color=temperature/tint/saturation/vibrance），一键计划 `:941-1019 buildOneClickPlan`，应用 `:1113 applyOneClickPlan`；安全上限 `:399-408 ADJUST_CAP`（如 exposure ±30、highlights[-45,10]、temperature ±25），即使引擎支持更大范围，UI 层也硬限幅。
- 六项报告/强度：`slim.ts:374 ITEM_PROFILE`、`:384 BEAUTY_CAP`、`:418 MODE_FACTOR`、`:429 AI_SUGGEST_CAP`、`:460 ONE_CLICK_EXPOSURE_LIMIT`、`:467 WRITE_TOLERANCE`。
- 旧调整清理是当前唯一能"看见并清掉"这些僵尸参数的入口：`src/components/slim/AdvancedSettings.tsx:21-23` 注释明确"塑形/身材/背景/HSL/曲线/滤镜仍参与渲染，新界面看不到它们，必须在这里能发现并清除"；实现 `:232-302`；审计逻辑 `slim.ts:1297-1300`（clarity/sharpness/grain/vignette、whites/blacks 均算 legacy）。
- 复制参数组可间接写入僵尸参数（`src/state/paramGroups.ts:4-19`、`:21-33`、`:39-46`），但这是"迁移旧参数"的补丁，不是编辑能力。

**结论（回答"哪些是真消费、哪些是僵尸"）**：**全部 14 个影调标量都是真消费**（Rust 渲染逐项读取）；但**用户可达写入只有 8 个**（exposure/contrast/highlights/shadows/temperature/tint/saturation/vibrance，经六项与一键）；whites/blacks/clarity/sharpness/grain/vignette + HSL + 曲线 + LUT 属"渲染消费、UI 无入口、仅旧项目/复制/清理可达"的僵尸参数。阶段 5 修复成本低（UI 已写只是未挂载），但必须与"智能调色只覆盖 8 参数"的上限问题一起决策。

---

## 2. 局部调整

### 2.1 现状：有对象级蒙版，无局部调色

| 事实 | 证据 |
|---|---|
| 全仓**无**局部调色实现：`EditParams` 无局部调整字段，`pipeline` 无局部调色阶段，`operations/` 仅 `blur.rs` / `detail.rs` / `grade.rs` / `mod.rs`，无 radial/linear/gradient 蒙版算子 | `src-tauri/src/image_engine/params.rs:870-925`；`src-tauri/src/image_engine/operations/`；grep 无 `RadialMask`/`LinearMask` |
| 已有对象级蒙版 1：手动皮肤蒙版 `ManualMask`（strokes 归一化、radius 按图像宽度归一化 0.005..0.25、feather） | `params.rs:237-280`；`MaskStroke:219-235` |
| 已有对象级蒙版 2：修复点 `RepairPoint{x,y,radius}`（归一化） | `params.rs:282-300` |
| 已有对象级蒙版 3：人物选区 `SubjectMaskParams`（AI 分割 + 笔触，模型版本/毛发保护/去污染） | `params.rs:554-613`；`segmentation/mod.rs:148 build_manual_mask` |
| 已有对象级蒙版 4：身材笔触 `BodyAdjust`（`body[].maskStrokes`，上限 400 笔） | `params.rs:715`；`editorStore.ts:2083`（slice(-400)） |
| 已有对象级蒙版 5：背景参数 `BackgroundParams`（模式/适配/渐变） | `params.rs:810` |
| 消费点：人物/身材/背景分支、`apply_face_retouch(..., &params.repair_points, ...)`、皮肤蒙版叠加 | `pipeline.rs:123-215`、`:388`；`blemish.rs:88` / `:146` |
| 这些蒙版只承载"美肤/瑕疵/塑形/背景"，**不承载任何调色参数**（无局部曝光/局部色温/局部 HSL） | 同左；`grade.rs` 只有全局调色 |

### 2.2 局部蒙版的"数据壳"：项目 schema 有、渲染不消费

| 事实 | 证据 |
|---|---|
| 项目 schema 定义 `MaskKind{Brush,Linear,Radial}`、`MaskLayer{id,name,kind,enabled,invert,feather=40,opacity=100,points}`，注释明确"只保存可重放矢量数据，不存像素结果" | `src-tauri/src/image_engine/project.rs:19-66` |
| `ProjectPhoto` 带 `masks: Vec<MaskLayer>` | `project.rs:142-167` |
| 保存协议 `ChangeSet` 已定义 `AddMask/UpdateMask/RemoveMask`（以及 `UpdateBatchParams`） | `src-tauri/src/image_engine/changeset.rs:50-123` |
| 前端只在保存时**原样透传** masks，并 diff 出 add/update/remove 操作；工具函数 `diffMasks` | `src/state/project.ts:69`、`:267-287`；`src/types.ts:515`、`:608-615` |
| 渲染管线 / `EditParams` / 任何 UI 都**不读取** `masks`；`MaskLayer` 无创建入口 | grep 全仓无消费点 |

**结论**：局部调整目前是"**有壳无核**"——数据模型与保存协议已占位（`MaskLayer` + ChangeSet 操作），但缺三件事：①局部调整参数结构（哪块区域调什么：曝光/色温/HSL/曲线…）②蒙版→权重的渲染算子与管线阶段 ③画笔/线性/径向/主体/背景的 UI 与交互。这是阶段 5「局部调色」的直接施工前沿。

### 2.3 前端现有"局部相关" UI

| UI | 内容 | 证据 |
|---|---|---|
| `ManualPanel`（可达） | 六项 + 瘦脸/瘦身 ShapeItemRow + 高级设置；`subjectMaskReady = enabled && strokes>0`，瘦身无选区时禁用 | `src/components/slim/ManualPanel.tsx:173-174` |
| `AdvancedSettings`（可达） | ①人物选区画笔：涂/擦/撤销/清空 + 笔刷大小 0.4%..30% `:94-151`；②点选小瑕疵：paint/erase/repair 三模式 + 撤销/清空（写 `manualMask`/`repairPoints`）`:153-229`；③旧调整清理 `:232-302`；④导出设置 `:304-343` | `src/components/slim/AdvancedSettings.tsx` |
| `CanvasStage` | 蒙版/修复点画布交互，读 `repairPoints` | `src/components/CanvasStage.tsx:75` |
| 缺失 | 画笔局部调色、线性渐变、径向渐变、主体/背景局部调色 UI | — |

**局部调整能力表**：

| 能力 | 现状 | 证据 |
|---|---|---|
| 皮肤/瑕疵局部笔刷（仅修复） | ✅ | `AdvancedSettings.tsx:153-229`；`pipeline.rs:388` |
| 人物选区（AI+笔刷，仅塑形/背景） | ✅ | `params.rs:554-613`；`AdvancedSettings.tsx:94-151` |
| 身材笔触（仅塑形） | ✅ | `params.rs:715`；`editorStore.ts:2262` |
| 背景替换/渐变 | ✅ 代码，❌ UI（`BackgroundPanel` 不可达） | `params.rs:810`；`pipeline.rs:206` |
| 画笔局部调色 | ❌ | 无参数/算子/UI |
| 线性渐变调色 | ❌（仅 `MaskKind::Linear` 壳） | `project.rs:19-66` |
| 径向渐变调色 | ❌（仅 `MaskKind::Radial` 壳） | 同上 |
| 主体/背景局部调色 | ❌ | 无 |
| 局部 HSL/曲线/色温 | ❌ | 无 |

---

## 3. 历史撤销 / 重做

### 3.1 机制

| 事实 | 证据 |
|---|---|
| 纯前端内存快照栈：`HistoryStack{past,future,limit}`、`DEFAULT_HISTORY_LIMIT=100`、`pushHistory`（变更前入 past、清空 future）、`undoHistory`/`redoHistory`、`canUndo/canRedo` | `src/state/history.ts:1-70`（`:13` / `:20` / `:38` / `:51` / `:64-70`） |
| 每张照片独立一个栈：`history: Record<string, HistoryStack<EditParams>>` | `src/state/editorStore.ts:198` |
| 所有受控写入统一 `apply(updater,label,coalesceKey)` / `commit(label,next)`；600ms 内同 key 合并为一条历史 | `editorStore.ts:106 COALESCE_WINDOW_MS=600`、`:648 commit`、`:665 apply` |
| undo/redo 写回 `params + history`，`lastEdit=null`；回到 neutral 自动取消"原图钉住" | `editorStore.ts:1431 undo`、`:1450 redo` |
| 已接快捷键/菜单：⌘Z / ⇧⌘Z | `src/App.tsx:408-409`、`:501-502`；`TopBar.tsx` 编辑菜单 |
| 后端**完全没有**撤销/历史：`state.rs` 只有图片 LRU 缓存与 `FaceRepository`；每次 render/export 由前端传全量参数 | `src-tauri/src/state.rs:12-27`、`:36-50`、`:68`、`:152-301` |
| 撤销粒度 = **整份 `EditParams` 快照**（非字段级）；撤销回退 `params`，不回退 UI 派生状态（`slimItems`/`oneClick`/`retouchBaseline`） | `editorStore.ts:660-695`、`:1431-1468` |

### 3.2 覆盖矩阵：撤销覆盖了哪些变更

| 变更 | 是否进历史 | 证据 |
|---|---|---|
| 六项/一键应用、强度、重置 | ✅ | `editorStore.ts:813-848`、`:941/1113`（slim.ts） |
| 滑杆/参数整体更新、粘贴参数、批量同步（`applyExternalParams`） | ✅ | `editorStore.ts:665`、`:984-1000` |
| LUT 设置 | ✅ | `editorStore.ts:1391`（走 `apply`） |
| 手动皮肤蒙版（增/删/清） | ✅ | `editorStore.ts:1990-2049` |
| 修复点（增/删/清） | ✅ | 同上 |
| 人物选区（增/删/清/启用） | ✅ | `editorStore.ts:2074-2151` |
| 身材笔触 / 背景（图/重置/参数） | ✅ | `editorStore.ts:2262`、`:2302`、`:2307`、`:2322` |
| 旧调整清理 | ✅ | `AdvancedSettings.tsx:232-302`（走 `apply`） |
| **RAW 显影参数** | ❌ 直接 set | `editorStore.ts:902 setRawParams`、`:913 resetRawParams` |
| **色彩输出设置（输出 Profile/意图/嵌入）** | ❌ 直接 set | `editorStore.ts:923 setColorSettings` |
| **导出设置（格式/质量/16bit）** | ❌ 直接 set | `editorStore.ts:1395 setExportSettings` |
| **批量设置（选中/命名/冲突策略/导出设置/快照）** | ❌ 直接 set | `editorStore.ts:963-983` |
| **人脸检测结果/UUID 同步/恢复合并** | ❌ 直接 set params.faces | `editorStore.ts:1595 setFaces`、`:1649 applyFaceRestore`、`:1709 applyConfirmedFaces` |

### 3.3 持久化与项目文件

| 事实 | 证据 |
|---|---|
| 撤销栈**不落盘**：`ProjectDoc` 只有 `version/created_at/active_index/export/compute/photos/project_uuid/revision/updated_at/extra`，无 history；`ProjectPhoto` 无 history | `project.rs:226-260`、`:142-167` |
| 打开/关闭项目时清空历史 | `editorStore.ts:1312-1317 closeProject` |
| 保存链：已有项目走增量 `ChangeSet`（`applyProjectChangeset`），新项目 `saveProject` 整包；保存后回写 revision 并刷新持久化基线 | `src/App.tsx:210 handleSaveProject`、`:219-245`、`:239`；`src/lib/backend.ts:201`、`:210-218`；`src-tauri/src/commands/project.rs:145`、`:211`、`:52 set_unsaved_changes` |
| `ChangeSet` 是**保存协议不是撤销**：类型化增量、缺省不改、null 清空、未知字段保留、原子写、`baseRevision` 冲突、`request_id` 幂等、成功才 revision+1 | `changeset.rs:1-18`（模块注释）、`:30-47`、`:50-123`、`:196+ apply()`；暴露 `commands/project.rs:212` |
| 项目文件保存的信息：每张 `params`（含手绘蒙版矢量/修复点/身材锚点/背景）、`export`、`sourceHash`、`faces`、`subjects`、`maskMeta`、`source`、`raw`（`params` + decoderVersion）、`color`、未知字段 `extra`；顶层 `compute/active_index/revision/project_uuid` | `project.rs:142-167`、`:226-260`；前端构建 `src/state/project.ts:40-100` |
| 前端测试覆盖：`src/state/history.test.ts`、`editorStore.test.ts`、`persistence.test.ts`、`projectRecovery.test.ts`、`changeset.test.ts` | 目录存在 |

**结论**：撤销机制本身可用且覆盖了绝大多数"画面参数"变更；缺口是①RAW/色彩/导出/批量等"工程设置"不可撤销，②人脸检测/UUID 同步绕过历史（人像场景下最易出现"撤销后参数回退但脸元数据不一致"），③撤销栈不持久化（符合主流修图软件，但崩溃/重开即丢），④撤销不回退派生 UI（需实测确认是否会显示不一致）。

---

## 4. 批量处理

### 4.1 后端：真实批量导出引擎（非空壳）

| 事实 | 证据 |
|---|---|
| 数据结构：`BatchStatus` 六态、`ConflictPolicy{Skip,Rename,Overwrite}`、`BatchTask{jobId,path,name,number,status,stage,progress,outputPath,error,startedAtMs,finishedAtMs,bytes,width,height,params,rawParams}` | `src-tauri/src/commands/batch.rs:21-32`、`:41-64` |
| 快照/进度：`BatchSnapshot`（计数 + current + overall + elapsedMs + etaMs） | `batch.rs:84-111`、`:203 snapshot_of` |
| 请求：`BatchExportRequest{photos,settings,outputDir,naming 默认"{name}-lumi",startIndex=1,conflict=skip,overwriteConfirmed}`；`BatchPhoto{path,params,rawParams}` | `batch.rs:123-141` |
| 引擎：`BatchEngine{inner,pause,cancel_all,cancel_current,jobs}`；`begin/spawn_worker/claim_next/update/set_progress/run` | `batch.rs:172-192`、`:313`、`:382`、`:392`、`:406`、`:414`、`:423` |
| 单张任务：RAW 走 `develop_from_path`，否则全尺寸渲染，`pipeline::render_*` 生成像素后 `export::write` 原子写；回写 bytes/width/height；单张失败不中断整批 | `batch.rs:524 process_task`、`:538-539`、`:563-571`、`:573-606`、`:641 TaskOutcome` |
| 冲突/命名：占位符 `{name}/{index}/{format}`、文件名校验、skip/rename/overwrite 分支 | `batch.rs:654 destination_for`、`:710 sanitize` |
| 命令：`batch_start/status/pause/resume/cancel_current/cancel_all/retry_failed/clear_completed/failures` + `pick_batch_output_dir` | `batch.rs:725-798`；注册 `src-tauri/src/lib.rs:108`、`:158-167`；前端封装 `src/lib/backend.ts:577-617`、进度事件 `:625 subscribeBatchProgress` |
| 测试：命名/跳过/重命名/覆盖确认/原子写/混合尺寸/取消不留半成品/重试只重置失败 | `batch.rs:810-1206` |

### 4.2 前端：批量是 legacy 面板，且预设链路断

| 事实 | 证据 |
|---|---|
| 入口是"文件 → 批量处理"legacy 菜单，不是主界面工作区 | `src/components/slim/featureFlags.ts:14-21`；`TopBar.tsx:107`；`App.tsx:622` |
| 状态在 `editorStore`：`batchSelection/batchSnapshot/batchOutputDir/batchNaming"{name}-lumi"/batchStartIndex=1/batchConflict="skip"/batchSettings=DEFAULT_EXPORT` | `editorStore.ts:388-394`、`:963-983` |
| 启动：逐张用各照片当前 `params[photo.id]` + `rawByPhoto` 组装请求 | `BatchWorkspace.tsx:223-260` |
| 控制：pause/resume/cancelCurrent/cancelAll/retryFailed/clearCompleted；进度事件订阅 | `BatchWorkspace.tsx:94-100`、`:272-280`、`:610-650` |
| 复制参数批量同步（逐张 `applyExternalParams`，可撤销） | `BatchWorkspace.tsx:161-175`；`paramGroups.ts:21-33` |
| 批量套预设：调用 `applyPresetToPhoto`，预设下拉来自 `state.presets` | `BatchWorkspace.tsx:177-212`、`:444-450` |
| **但**预设列表只由不可达的 `PresetPanel` 通过 `listPresets` 加载（`PresetPanel.tsx:48`、`:76-84`）→ 静态推断运行时下拉恒空、批量套预设不可用 | 待运行时核验 |

### 4.3 能力表与缺口

| 能力 | 现状 | 证据 |
|---|---|---|
| 真实批量渲染/导出 | ✅ | `batch.rs:524-606` |
| 进度/ETA | ✅ | `BatchWorkspace.tsx:94-100`；`batch.rs:84-111` |
| 暂停/恢复 | ✅ | `batch.rs:725-798` |
| 取消当前/全部 | ✅（任务级取消 token） | `batch.rs:423 run`、`:641` |
| 重试失败 | ⚠️ 只有"重试全部失败"，无单张重试 | `batch.rs:616 reset_failed` |
| 冲突策略/命名/起始序号 | ✅ | `batch.rs:654`；`editorStore.ts:388-394` |
| 结果清单 | ⚠️ 只有状态/字节/尺寸/错误，无缩略图/前后对比 | `BatchWorkspace.tsx:656-690` |
| 批量套预设 | ❌ 静态推断失效（预设未加载） | `BatchWorkspace.tsx:444-450`；`PresetPanel.tsx:76-84` |
| 批量调色/局部调整语义 | ❌ 实际是"批量导出"，参数需逐张准备 | `BatchWorkspace.tsx:223-260` |
| 批量设置持久化 | ❌ `ProjectDoc` 无 batch 字段；`ChangeSet` 有 `UpdateBatchParams` 但前端从不发送 | `project.rs:226-260`；`changeset.rs:50-123`；grep 无发送方 |
| 队列/进度重启恢复 | ❌ 内存态，重启丢失 | `batch.rs:172-192` |
| 导出后建立结果视图 | ❌ 无 | — |

**结论**：批量"能跑、能取消、能重试、能写盘"，不是空壳；但它定位仍是"批量导出工具"而非"批量修图工作流"，且入口 legacy、设置不持久、预设与结果对比缺失。

---

## 5. 预览 / 导出一致性

### 5.1 同一管线的证据

| 事实 | 证据 |
|---|---|
| 管线注释明确"预览与导出共用 `render_with_report`，唯一区别是输入缓冲尺寸；人脸用归一化坐标" | `pipeline.rs:77-90` |
| 预览：`render_preview` → 决定 maxEdge（默认 1800、clamp 到 320..3200）→ 选 `cached.preview` 或 `cached.full` → `pipeline::render_with_report` → `encode_canvas` | `commands/render.rs:168`、`:184-185`、`:215-218`、`:229`、`:239` |
| 导出：`export_image` → RAW 全尺寸 `develop(max_edge=None)` / 非 RAW `cached.full.clone()` → `pipeline::render_with_progress` → `export::write(...,Some(&color))` | `commands/render.rs:284`、`:312-320`、`:353`、`:364` |
| 常量：`PREVIEW_MAX_EDGE=1800`、`THUMB_MAX_EDGE=400`、`DETAIL_MAX_EDGE=3200`；`encode_canvas`；`supports_sixteen_bit_export` | `image_engine/preview.rs:8`、`:9`、`:11`、`:23-29`、`:36` |
| 高清预览（100%）取 3200 | `src/hooks/usePreviewRenderer.ts:61`；`editorStore.ts:2388-2408 selectEffectUrl` |
| 预览编码固定 8bit：JPEG q88（无 alpha）/ PNG（有 alpha）；缩略图 q82 | `image_engine/encoder.rs:73-79 preview_data_url`、`:83-89 thumb_data_url` |
| 导出编码：JPEG 默认 q92；PNG 可 16bit（`ImageRgba16`）；TIFF 自实现 16bit；WebP 两个分支都用 `new_lossless`（有损 WebP 实际无损，待核验是否已知） | `encoder.rs:13`、`:22`、`:43-56`；`export.rs:159`；`params.ts:661 DEFAULT_EXPORT` |
| 导出写入：`write_atomic`（禁止覆盖原图、临时文件 + rename）、`transform::to_output`、按 `embed` 嵌入 ICC | `export.rs:107`、`:123`、`:139`、`:145-158` |

### 5.2 不同分辨率的差异点（按影响排序）

| # | 差异 | 证据 | 影响 |
|---|---|---|---|
| 1 | **输出色彩变换/ICC 只有导出做**：预览 data URL 固定 sRGB 8bit JPEG（`encoder.rs:73-79`），不经过 `transform::to_output`；软打样/显示器预览仅在不可达的 `ColorPanel` | `export.rs:139`、`:145-158`；`encoder.rs:73-79`；`ColorPanel.tsx:106`/`:121` | 选非 sRGB 输出 Profile 时，预览必然不预示成品；默认 sRGB（`types.ts:750-756`）时影响较小（sRGB→sRGB 近似恒等，仅 embed 差异） |
| 2 | **分辨率相关参数核**：清晰度 `radius=(min(w,h)/160).clamp(2,18)`（>2880px 饱和）、锐化固定 `radius=1`、颗粒逐像素幅度、暗角归一化距离 | `pipeline.rs:296-305`、`:307-315`；`detail.rs:34-64` | 大图导出时清晰度/锐化在像素尺度上相对减弱，小图预览相对更强 |
| 3 | **皮肤引擎 ROI 半径随图幅缩放，但有 clamp 上限**：`radius=(mw*0.02).clamp(3,96)`；注释承认原 `clamp(3,20)` 导致 40MP 只有 1600px 预览的 56%–64% 磨皮强度 | `ai_engine/retouch/skin_engine.rs:78-80`；`frequency.rs:94 radius=(width*0.04).clamp(6,160)`；`smoothing.rs:27 clamp(2,18)`（仅眼周 line_smoothing，`eyes.rs:11`） | 已缓解但未消除（见下） |
| 4 | **纹理保护阈值按 1600px 标定，未做分辨率归一化** | `docs/SKIN_ENGINE_V3_PERFORMANCE.md §5.1`（`adaptive.rs texture_low=0.008/high=0.045`、`quality_gate.rs min_texture=0.010`、`report.rs risk 0.86/0.42`） | keep 率：1600px 0.713 → 3200 0.740 → 4243 0.746，但 24.7MP/38.9MP 跌到 **0.670/0.668**；预览(1800内)与导出(3200/12MP) keep 差 **0.013–0.033**，24/40MP 掉到 0.67 |
| 5 | 位深/编码差异：预览 8bit JPEG；导出可 JPEG/PNG16/TIFF16 | `encoder.rs:73-79`；`export.rs:123-190` | 高光/渐变处预览有 banding、导出没有（或反之在 8bit 导出时出现） |

补充：性能文档实测 1600/3200/4243 渲染耗时 16/63/108ms、meanΔRGB 0.0118/0.0086/0.0084（`docs/SKIN_ENGINE_V3_PERFORMANCE.md §2`）；耗时可接受，问题在"结果稳定性"而非速度。

### 5.3 对比视图现状

| 事实 | 证据 |
|---|---|
| 原图始终用 `photo.previewUrl`（1800px 缓存） | `CanvasStage.tsx:509` |
| 效果图用 `effectUrl`，100% 时取 3200 渲染结果 | `CanvasStage.tsx:513-523`；`editorStore.ts:2388-2408` |
| 前后对比只有"半幅叠加"：`clipPath: inset(0 0 0 ${compareSplit*100}%)` + 拖柄 | `CanvasStage.tsx:520-521`、`:811-830` |
| `originalView` 判定：pinned/hold、参数中性时 disabled 并给原因、`RELEASE_ORIGINAL_VIEW_ON_RETOUCH` | `src/state/originalView.ts:84-107`、`:110` |
| 无后端对比命令、无并排/差异图、无多版本/历史版本对比 | grep 无 |

**风险**：100% 放大做前后对比时，左半原图是 1800px 缓存放大，右半效果图是 3200px 渲染，清晰度不对称（对比观感受影响，属"待实测"的 UI 质量问题，非渲染正确性问题）。

---

## 6. 阶段 5 / 阶段 6 最关键缺口（各 3 条）

### 阶段 5（智能调色 / 局部调色 / AI 追色 / 滤镜预设）

1. **智能调色仍是本地规则 + 8 参数硬上限，无模型、无细节决策。**
   证据：`image_engine/analysis.rs:12-128`（`local-analysis-1`、四档因子表）；`slim.ts:318-366`（只写 8 个键）、`:399-408 ADJUST_CAP`（exposure ±30 等硬限幅）、`:429 AI_SUGGEST_CAP`。
   缺口：whites/blacks/clarity/sharpness/grain/vignette/HSL/曲线/LUT 不在智能决策空间内；无"参考图/风格目标"输入；无模型推理（`model_registry/builtin.rs` 只有 YuNet 人脸检测与 MediaPipe 皮肤分割）。
   施工建议：抽象 `ToneModel`/`ToneSuggestion`（类型化 field + 置信度 + 解释），把 14 参数 + HSL/曲线纳入建议空间；先做"规则 v2"再换模型，避免一次性重写。

2. **局部调色零实现，只有一个数据壳。**
   证据：`project.rs:19-66`（`MaskKind{Brush,Linear,Radial}` + `MaskLayer`）、`:142-167`（`ProjectPhoto.masks`）、`changeset.rs:50-123`（Add/Update/RemoveMask）与 `src/state/project.ts:69/267-287` 的透传；但 `EditParams` 无局部调色字段、`operations/` 无蒙版算子、UI 无画笔/线性/径向。
   缺口：局部蒙版与调色参数没有连接；项目文件里的 masks 永远为空（除非外部写入）。
   施工建议：先定义 `LocalAdjustment{maskId, exposure, temp, tint, hsl, curve...}` 与 `MaskLayer` 的引用关系，再实现"蒙版权重 × 局部参数"的乘性混合算子，最后补 UI 与历史/批量打通。

3. **AI 追色/滤镜预设不成体系：追色从零、滤镜预设后端齐但 UI 死。**
   证据：无 color match 代码/命令/模型；`preset.rs:281-559` 14 个内置 + `commands/preset.rs:311-548` 全套 CRUD/预览；但 `PresetPanel.tsx` 不可达（`App.tsx` 未 import），`pick_lut`（`commands/project.rs:272`）无 UI，且 LUT 文件缺失会让整张渲染失败（`grade.rs:26-30`）。
   缺口：无法从参考图提取色调；无法把滤镜 LUT 作为成品功能呈现；批量套预设因预设列表未加载而失效。
   施工建议：先"接通"（挂载 PresetPanel/LUT 选择、补批量预设加载与错误兜底），再谈追色（线性域统计特征 + 3D LUT 烘焙是现成落点）。

### 阶段 6（批量 / 对比）

1. **批量是"能跑的导出工具"，不是批量修图工作流。**
   证据：`batch.rs:524-606` 真实渲染/导出，但入口是 legacy（`featureFlags.ts:14-21`、`TopBar.tsx:107`、`App.tsx:622`）；批量设置不持久化（`ProjectDoc` 无字段，`changeset.rs` 的 `UpdateBatchParams` 前端从不发送）；预设下拉静态失效（`BatchWorkspace.tsx:444-450` + `PresetPanel.tsx:76-84`）。
   缺口：无批量调色/批量局部调整；无批量结果可视化；参数需逐张准备。

2. **无批量结果清单/对比/差异检查。**
   证据：`BatchWorkspace.tsx` 任务列表只有状态/字节/尺寸/错误（`:656-690` 任务列表、`:683-690` 失败原因）；无缩略图、无前后对比、无导出结果预览；导出完成后不建立结果视图。
   缺口：批量调色最需要的"筛片/验收"环节缺失。

3. **对比能力只有画布前后半幅叠加，且分辨率不对称。**
   证据：`CanvasStage.tsx:509/513-523/811-830`（clip-path split）；无并排/差异/多版本对比；100% 时原图 1800px 缓存 vs 效果 3200px（`CanvasStage.tsx:509` + `usePreviewRenderer.ts:61`）。
   缺口：无"裁剪/吸管/差异图/多版本"对比；批量结果也无法进入对比。

---

## 7. 风险登记

| ID | 风险 | 等级 | 证据 | 说明 |
|---|---|---|---|---|
| R1 | 预览 ≠ 导出（色彩/位深/分辨率核） | 高 | `export.rs:139-158`、`encoder.rs:73-79`、`pipeline.rs:296-315` | 用户选非 sRGB 输出或大图导出时，成品与画布有可感知差异 |
| R2 | skin engine 阈值按 1600px 标定，24–40MP keep 率掉到 0.67 | 高 | `docs/SKIN_ENGINE_V3_PERFORMANCE.md §5.1-5.2`；`skin_engine.rs:78-80` | 已知问题，性能文档已量化，阶段 1 需决定是否做分辨率归一化 |
| R3 | 撤销覆盖漏洞（RAW/色彩/导出/批量/人脸元数据/派生 UI） | 中 | `editorStore.ts:902/913/923/1395/963-983/1595/1649/1709` | 人像场景下"撤销后参数回退、脸元数据不回退"可能导致偶发不一致 |
| R4 | LUT 缺文件导致整张渲染失败 | 中 | `grade.rs:26-30` | 当前 LUT 无 UI，概率低；阶段 5 接通 LUT 后必须做缺文件降级（warning） |
| R5 | 死 UI / 僵尸参数造成"功能已存在"的误判 | 中高 | `Inspector.tsx` 无 import 者；`App.tsx:630-658`；`featureFlags.ts:14-21` | 规划阶段 5 时容易重复建设；建议先决定"复活"还是"移除" |
| R6 | 局部蒙版数据壳与渲染脱节 | 中 | `project.rs:19-66/142-167`；`EditParams` 无 masks | 若外部/旧版本写入 masks，当前版本会静默保存但不渲染；将来实现需数据迁移与兼容 |
| R7 | 批量设置/队列不持久化 | 中 | `project.rs:226-260`；`batch.rs:172-192` | 重启丢队列、项目间不保留批量设置 |
| R8 | 两套 LAB 实现漂移 | 低中 | `color_management/lab.rs` vs `ai_engine/retouch/lab.rs` | 肤色链路与色彩管理 ΔE 校验可能不同源 |
| R9 | 一致性测试覆盖不足（待核验） | 中 | 未运行测试；无"预览 vs 导出"像素级对比测试 | 阶段 1 验收应补 golden 测试（同一参数、两种分辨率、断言关键区域 ΔE 上限） |

---

## 8. 待核验（本次静态审计无法确认）

1. 运行时可达性：`PresetPanel`/`SmartPanel`/`ColorPanel` 等是否确实没有其它动态挂载路径；批量预设下拉是否运行时恒空（建议实际启动验证）。
2. 100% 分屏对比的清晰度差异是否肉眼可辨（原图 1800 缓存 vs 效果 3200 渲染）。
3. `undo` 与派生 `slimItems` 是否会出现 UI 显示与参数不一致（需交互测试）。
4. WebP 有损分支实际输出无损（`encoder.rs:43-56`）是否为已知问题。
5. 预览/导出的像素级差异度量（本次仅引用 `docs/SKIN_ENGINE_V3_PERFORMANCE.md` 的既有数据，未复测）。
6. 项目文件中的 `masks` 是否可能被其他工具/旧版本写入（`MaskKind` 壳的来历）。

---

## 9. 建议施工顺序（阶段 1 后）

1. **决策"复活 or 移除"死 UI**（`Inspector`/`PresetPanel`/`ColorPanel`/`LUT`）——影响阶段 5 全部工作量估计，前置成本最低、收益最大。
2. **补齐一致性契约**：分辨率归一化（清晰度、锐化、皮肤阈值）+ 预览侧色彩输出（或明确"预览仅近似"）+ 导出降级策略（LUT 缺失、16bit）。
3. **局部调色骨架**：`LocalAdjustment` 参数 + `MaskLayer` 引用 + 蒙版混合算子 + 画笔/线性/径向 UI + 历史/项目/批量打通。
4. **批量成品化**：主界面入口、批量设置入项目、结果缩略图/前后对比、单张重试。
5. **智能调色 v2**：类型化 `ToneSuggestion` 覆盖全参数 + 规则升级 + 为追色（参考图 → LUT 烘焙）预留接口。

---

## 附录 A：本文档证据索引（file:line）

- 色彩空间/引擎：`src-tauri/src/color_management/mod.rs:3-12`、`:21`、`:73-98`；`lab.rs:6/26/46/55`；`ai_engine/retouch/lab.rs:4/33/67`；`raw/linear.rs:1-5`；`raw/develop.rs:116-153`。
- 肤色/调色：`ai_engine/retouch/tone.rs:14/48/88-126`；`ai_engine/retouch/mod.rs:134`；`operations/grade.rs:14-30/65-221`；`image_engine/color.rs:64-112/181-260`；`operations/detail.rs:5/34-44/46-64`；`pipeline.rs:77-90/92-113/292-317/388`。
- 参数结构：`image_engine/params.rs:870-925`、`:927-985`、`:7-300`、`:554-613`、`:715`、`:810`。
- 智能分析/预设：`image_engine/analysis.rs:12-128`；`commands/analysis.rs:88/110`；`image_engine/preset.rs:13-96/128-196/281-559/709-760`；`commands/preset.rs:311-548`；`ai_engine/model_registry/builtin.rs:23/45`。
- 前端调色可达性：`src/App.tsx:4-19/622-658`；`src/components/slim/featureFlags.ts:14-21`；`TopBar.tsx:107`；`Inspector.tsx:10-11`；`slim.ts:318-366/399-408/941-1019/1113`；`paramGroups.ts:4-33/39-53`；`AdvancedSettings.tsx:21-23/94-343`；`ManualPanel.tsx:173-174`。
- 局部调整：`params.rs:237-300/554-613/715/810`；`project.rs:19-66/142-167`；`changeset.rs:50-123`；`src/state/project.ts:69/267-287`；`types.ts:515/608-615`；`editorStore.ts:1990-2322`；`pipeline.rs:123-215/388`；`segmentation/mod.rs:148`；`blemish.rs:88/146`。
- 历史：`history.ts:1-70`；`editorStore.ts:106/198/648-695/813-1000/1312-1317/1391/1395/1431-1468/1595/1649/1709/1990-2322`；`state.rs:12-301`；`project.rs:142-167/226-260`；`changeset.rs:1-18/30-123/196+`；`commands/project.rs:52/145/211/239/272/305`；`App.tsx:210-245/408-409/501-502`；`backend.ts:201/210-218`。
- 批量：`commands/batch.rs:21-140/153-192/203/289/313/382-423/524-710/725-798`；`lib.rs:108/158-167`；`backend.ts:577-625`；`editorStore.ts:388-394/963-983`；`BatchWorkspace.tsx:57-100/161-260/272-280/444-450/530-650`；`PresetPanel.tsx:48/76-84`。
- 预览/导出：`render.rs:168-239/284-364`；`preview.rs:8-36`；`encoder.rs:13/22/43-56/73-79/83-89`；`export.rs:15/61/107/123/139-158/159`；`commands/color.rs:54-237`；`ColorPanel.tsx:106/121`；`CanvasStage.tsx:509-523/811-830`；`originalView.ts:84-107`；`editorStore.ts:2388-2408`；`usePreviewRenderer.ts:61`；`types.ts:750-756`；`params.ts:661`。
- 已知 skin 问题：`docs/SKIN_ENGINE_V3_PERFORMANCE.md §2/§4/§5.1/§5.2/§6`；`ai_engine/retouch/skin_engine.rs:78-80/99/107/143`；`retouch/frequency.rs:94`；`retouch/smoothing.rs:27`。
