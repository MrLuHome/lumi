# LUMI RETOUCH · 14 项 AI 修图能力建设 · 阶段 1 审计报告

> 基线：HEAD `7e792a3`（Skin Engine V3.0 已交付），工作区在本次审计开始时干净。
> 方法：只读静态审计（4 组并行）+ 抽样运行/引用既有实测报告；**未修改任何生产代码**。
> 详细逐项证据：`docs/audit/stage1/engines.md`、`color_history.md`、`frontend.md`、`models.md`。
> 配套实施方案：[AI_SUITE_V1_PLAN.md](AI_SUITE_V1_PLAN.md)。
> 限制：任务书原文不在仓库；参考项目 `guihuaxiang1-cmd/pixel-cake` 本次网络不可达（curl 到 GitHub 失败），
> 功能清单按任务书 14 项原文执行。

---

## 1. 结论摘要

- **14 项中：Verified 1、Partial 3、Missing 10、Blocked 0（但 4 项依赖缺失模型的「AI」部分在模型许可核验前不可承诺）。**
- 现有代码有大量可复用资产：统一渲染管线 + 取消 + 缓存 + 项目文件 + 批量渲染、Skin Engine V3、YuNet、6 类皮肤语义、祛痘修复、预设后端、前端对比控件、蒙版/选区数据结构壳。
- 真正缺的底层是 **4 个引擎**：通用 Mask 运算、结构感知 Inpainting、局部调整、统一色彩工作空间；以及 **1 个迁移**：历史撤销从前端搬到后端。
- 最大阻塞不是代码而是**权重许可**：inpainting 与天空/牙齿/人物/物体分割所需模型均未引入，且不得用阈值/几何/椭圆冒充 AI 结果。

## 2. 14 项功能矩阵

| # | 功能 | 状态 | 现有能力（file:line） | 缺口 |
|---|---|---|---|---|
| 1 | AI 去路人 | **Partial**（阶段 2） | 手动选区 + 统一 Inpainting Engine（Patch 平移合成 / 扩散填充），管线内真实执行（`ai_engine/repair/mod.rs`、`image_engine/pipeline.rs`）；UI `RepairPanel.tsx` | 自动检测仍 Blocked（无通过许可闸门的模型）；无 LaMa 级结构修复 |
| 2 | AI 祛纹身 | **Partial**（阶段 2） | 同上：皮肤蒙版 + 手动涂抹 + Patch/Fill 修复；能力表如实标注 autoDetect=false | 纹身自动检测、结构级纹理重建仍需模型（许可待拍板） |
| 3 | AI 去胡渣 | **Partial**（阶段 2） | 手动涂抹 + 皮肤邻域纹理补丁（`RepairPanel` → `InpaintingEngine::Patch`） | 胡渣自动检测与 bee 毛发级重建需要模型；当前不宣称 AI 自动去胡渣 |
| 4 | AI 消除穿帮 | **Partial**（阶段 2） | 手动笔刷/点选 + Patch/Fill 真实修复，选区外逐像素保护（测试断言 max_outside_delta=0） | 自动物体检测 Blocked（模型许可/契约未解决） |
| 5 | AI 补光 | **Partial**（阶段 3） | 四种模式（自然/戏剧/柔光/逆光）真实渲染，高光保护、逆光皮肤保护（`ai_engine/retouch/relight.rs`）；UI `BeautyPolishPanel` | 背景/肤色联动仍为启发式；无真实光照方向估计 |
| 6 | 换天空 | **Partial**（阶段 4） | 真实参数 + 管线 + UI：`ai_engine/sky/mod.rs`（颜色梯度 + 连通性选区、五档程序化渐变 + 自定义素材、环境光协调、边缘羽化）、`SkyPanel.tsx`、`import_sky_image` 命令；无模型时 `mode="gradient"` 并在报告/UI 如实标注 | 天空语义分割模型（许可与下载均未解决，`SegTask::Sky` 仍 ModelUnavailable）；强遮挡天空走「颜色+边缘辅助候选」兜底（`mode="occluded"`，裸枝实测 coverage 0.696，`sky_trees_01.jpg`），但仍非 AI、细枝残影与浅色误判未消除；预设为程序化渐变而非实景素材 |
| 7 | 中性灰磨皮 | **Partial**（阶段 3，磨皮本体 Verified） | 新增 `neutral_gray` 参数与 `retouch/neutral_gray.rs`（低频匀化 + 高频保留），复用 Skin Engine V3 蒙版；UI 已接 | 仍基于低频均值的近似「中性灰」；无 dodge&burn 级局部减淡加深 |
| 8 | 智能调色 | **Partial** | 阶段 5：`SmartColorPanel` 真实生效（影调 14 参数 + HSL 八通道）+ 统计式智能建议（`color_suggest.rs`，非语义 AI） | 非语义理解；仅作起点建议 |
| 9 | 局部调色 | **Partial** | 阶段 5：五类选区（画笔/线性/径向/主体/背景）共用 `local_adjust/layers.rs` + 管线 0.92 阶段（`9a44dbc`） | 主体/背景依赖手动主体蒙版；无自动语义选区 |
| 10 | AI 追色 2.0 | **Partial** | 阶段 5：LAB 统计匹配 + 光影迁移 + 肤色/高光保护（`color_match/mod.rs`，`369e61d`） | 统计匹配、非生成式模型；不做天空/皮肤分区域独立匹配 |
| 11 | 滤镜预设 | **Partial（后端 Verified）** | 阶段 5：恢复 `PresetPanel` 入口；14 内置预设 + 自定义保存/导入导出 + 当前照片真实渲染缩略图（`19d7397`）；9 款 × 2 张真人照证据图 18 张（`stage5_evidence.rs`） | UI 未人工点检；缩略图为当前照片渲染而非固定样张库 |
| 12 | 批量处理 | **Verified** | 阶段 6 复核：批量参数同步/预设套用/批量渲染/失败重试/结果清单全部真实可用（`BatchWorkspace.tsx`、`commands/batch.rs:423/524`、`backend.ts:648`）；设置持久化 `src/state/batchPrefs.ts`（单测 5）；左栏「批量处理」分组入口。证据见 `AI_SUITE_V1_STAGE6_REPORT.md` §1 | 批量引擎仍单 worker 顺序队列（P2）；跨机器同步未做 |
| 13 | 前后对比 | **Verified** | 按住看原图 + 分屏滑块可拖（`CanvasStage.tsx:486-523/811-833`、顶栏「分屏对比」）；差异图已有后端取证（`docs/assets/ai_suite/stage5/compare_diff_*.png`） | 差异图模式尚未接入 UI（P2）；高倍放大时原图与效果图分辨率不同步 |
| 14 | 牙齿美白 | **Partial**（阶段 3） | 几何+颜色+连通结构三层门控的真实识别（`retouch/teeth.rs`），只美白可信连通域，唇/牙龈不变；真实照片验证（`tests/teeth_real_case.rs`） | 5 点关键点下非语义分割；闭口强高光极端情况可能误检（实测 ~51px/Δluma 0.01，可忽略未消除）；无牙齿模型 |

> 说明：⑦ 任务书要求「中性灰磨皮」；现有 V3 磨皮已 Verified（阶段 0–3 有完整报告与测试），阶段 3 只在其上加「中性灰/光影分离」参数与 UI，不重复造磨皮引擎。

## 3. 七引擎缺口

### 3.1 Mask Engine（无通用引擎）
- 现状：**4 套 alpha 容器互不兼容**：`perception::Mask`、`SkinMask`、`SubjectMask`、几何 `ProtectionMask`；运算只有羽化（`perception/mask.rs:155`）、union（`:213`）、exclude（`:229`）与坐标转换。
- 缺：**腐蚀/膨胀/距离变换/连通域/交集/掩膜外扩与保护带/质量检测**；无统一存储格式与互转。
- 影响：阶段 2 的「选区外保护 / 边缘修正」、阶段 4 的天空边缘精修、阶段 5 的局部蒙版全部缺底座。

### 3.2 Segmentation Engine（真实可用仅 3 类）
- 可用：YuNet 5 点多脸检测（全图）；MediaPipe 6 类语义（**仅在单脸 bbox×1.5 ROI 内推理**，`skin_segmentation/onnx.rs:198`）；Apple Vision 稠密点（真实但 LEVEL3 门控，`face_intelligence/quality.rs:433`）。
- 缺失：全图人物分割（`segmentation/mod.rs:117` 明确「AI 人物分割禁用，无再分发权重」）、背景/天空、牙齿、物体/通用前景、Face Parsing、姿态。
- 影响：①③④⑥⑭ 的「自动识别」全部无法落地；不得用几何椭圆/HSV 阈值冒充。

### 3.3 Inpainting Engine（零实现）
- 现状：无模型、无接口、无参数、无管线阶段、无降级状态；最近邻 `blemish::repair_blemishes`（`retouch/blemish.rs:82`）只是皮肤蒙版内低通基底色块填充，只能修小色斑，无法修纹身/胡渣/路人这类结构目标。
- 缺：结构感知修复（Patch/Model 阶梯）、修复强度、边界羽化、残留检测、降级原因、保护区断言。

### 3.4 Local Adjustment Engine（零实现）
- 现状：`MaskLayer` 数据壳只透传（`project.rs:19-66`、`src/state/project.ts:69`），渲染不消费；现有蒙版都是对象级（皮肤/瑕疵/身材/背景），不承载调色。
- 缺：局部参数块、蒙版混合算子、画笔/线性/径向/主体/背景 UI 与渲染接线。

### 3.5 Color Engine（有但不成体系）
- 现状：工作空间固定 **sRGB 编码域**（非线性，`color_management/mod.rs:3-12`）；14 影调标量单遍算子（`operations/grade.rs:65-76`）全部被渲染真消费，但可达 UI 只写 8 个，whites/blacks/clarity/sharpness/grain/vignette/HSL/曲线/LUT 是「渲染消费、UI 无入口」的僵尸参数；LAB 两套重复实现（肤色/ΔE）。
- 缺：统一线性工作空间迁移、完整参数 UI、局部调色、参考图追色、预设样张；LUT 缺文件会让整张渲染失败（`grade.rs:26-30`）。

### 3.6 History Engine（纯前端快照）
- 现状：`src/state/history.ts:13` 快照栈（上限 100、600ms 合并），覆盖所有参数变更；RAW、色彩输出、导出、批量、人脸元数据不覆盖；撤销栈不落盘（`project.rs:226-260`）。
- 缺：后端统一历史、覆盖全部操作、项目文件持久化、序列等价测试。

### 3.7 Render Pipeline（线性手工接线）
- 现状：11 阶段手写顺序 + 进度常量（`image_engine/pipeline.rs:103-320`）；新阶段需同步 `EditParams/clamped/is_neutral/PipelineReport/前端`；`is_neutral` 未含 `manual_mask/repair_points/subject_mask`（`params.rs:1072`）是短路陷阱；无局部操作框架。
- 推荐插点：背景之后（`:220-222`）放局部调整；美肤后放牙齿/补光；最后天空 + 环境光。
- 缺：`Stage` 抽象、阶段注册/动态跳过、统一进度、`RenderTarget` 分辨率归一化、质量报告聚合。

## 4. 可复用资产清单（禁止重复建设）

- 渲染/任务：`image_engine/pipeline.rs`（取消/进度/报告）、`cancel.rs`、`perception/cache.rs`、`commands/batch.rs`（批量队列真实可用）、`project.rs`（非破坏性项目文件）、`encoder/decoder`。
- AI：`ai_engine/retouch/skin_engine.rs` + `adaptive.rs` + `quality_gate.rs`（V3 磨皮）、`blemish.rs`（小色斑）、`onnx.rs`（推理封装 + 许可闸门）、`model_registry`、`ai/FaceEngine`（YuNet）、`face_intelligence`（Apple Vision，LEVEL3）。
- 数据：`EditParams`（唯一权威参数，`params.rs:870-925`）、`MaskStroke/ManualMask/SubjectMaskStroke/RepairPoint`、`MaskLayer` 壳、`ChangeSet`。
- 前端：`CanvasStage`（画布/选区 overlay/分屏）、`OriginalViewControls`、slim 交互范式（`OneClickPanel/AdvancedSettings/ManualPanel`）、`BatchWorkspace`、`editorStore` 撤销栈。
- 后端命令：84 条已注册（`lib.rs:111-196`），其中 50+ 条当前 UI 无调用——阶段 2 起按需复活，不必重写。

## 5. UI 现状与信息架构

- 可达界面（阶段 6 完成左栏分组后）：左侧功能分组「精修（一键/手动）、AI 修复、人像美化、光影与天空、色彩与滤镜（局部/智能调色/滤镜预设）、批量处理」；批量与 RAW 另有「文件」菜单入口；右侧为对应面板。
- 死代码：`Inspector` 整树 + 9 个旧面板（无 import）；`PresetPanel/SmartPanel/ColorPanel/PerformancePanel/AiPortraitPanel/ModelHubPanel` 六分支无写入点（`App.tsx:640-653`）。
- 与任务书要求的差距（阶段 6 后）：左栏分组已实现（`src/components/slim/SlimRail.tsx`，含批量入口）；统一流程「选功能→自动识别→看选区→调强度→应用→对比」仍靠各面板自行组织（自动识别受模型缺失限制，均在 UI 如实标注）；能力状态提示体系已有（无模型/降级原因写入 warnings 与面板提示）。

## 6. 模型与许可（详见 models.md）

- 现有随包**只有 2 个模型**：YuNet 232,589 B（MIT；训练数据 WIDER FACE 待核验）、MediaPipe Selfie Multiclass 16,453,400 B（Apache-2.0；训练数据未披露，待核验）。四字段许可闸门 + SHA256 校验见 `model_registry/builtin.rs:23-60,143-246`、`license.rs:3-6,175-196`、`verify.rs:37,146`；模型 15.9MiB；Apple Silicon 打包实测（2026-12-02 本轮复测）：`npx tauri build --bundles dmg` 产物 **23.24 MiB**（arm64、ad-hoc 签名、app 内二进制 arm64）。此前记录的「dmg 59MB / app 33MB」来自一次被中断的打包临时产物，不作为体积口径。
- 运行环境：**只有 CPU**（tract-onnx 0.23.10，无 ort/onnxruntime）；GPU 仅 stub（`gpu_stub.rs:44` available=false），不承诺 GPU。模型契约**只接受单输入 + F32 + NCHW + 固定 shape**（`cpu_tract.rs:67-73`、`tensor.rs:20-26`），`ModelTask` 无 Inpaint/Matting/Sky（`spec.rs:18-25`），**无模型下载器**。
- 候选（许可已尽量经代理核实，仍未核验的标注待核验）：
  * **MI-GAN 26MB**：代码 MIT + **权重 LICENSE-WEIGHTS 明示 MIT**（目前唯一权重许可明确者），官方 ONNX 导出脚本；训练数据 Places2（学术限定）→ **推荐作为 inpainting 首版 PoC**（双输入）。
  * **LaMa（OpenCV Zoo）88MB**：目录与上游 advimman/lama 均 Apache-2.0；512² 固定、image+mask 双输入；Places2。
  * **MODNet 24MB**：README 明示 code+models+demos Apache-2.0；可作随包候选，训练数据待核验。BiRefNet MIT（lite 169MB，CPU 4–8s，按需）；MediaPipe Face Landmarker 3.76MB（权重许可待核验、TFLite 与栈不匹配）。
  * **不可引入**：RMBG-1.4/2.0（非商用）、CelebAMask-HQ 系人脸解析（非商业+禁分发衍生）、InsightFace（全非商用）、MAT（CC BY-NC）、SkyAR（无 LICENSE）、Ultralytics YOLO（AGPL）、RVM（GPL-3.0）。
  * **天空/牙齿无干净开源候选**：SkySeg-ONNX 仅 MIT 声明且 provenance 不明、SegFormer-ADE 为 NVIDIA 自定义许可；牙齿无可用预训练 → 天空建议「手绘天空 MVP + 自研/后续模型」，牙齿先用 YuNet 5 点 + 启发式并在 UI 标「算法版」。
- **三个阻塞**：① 契约不匹配——LaMa/MI-GAN 是 image+mask 双输入，当前单输入契约登记不了，需扩契约或把 mask 并入通道重导出；② 许可风险在训练数据（Places2 学术限定、CelebAMask-HQ 非商用），而 `license.rs:175-196` 对 Builtin 要求训练数据也 Allowed → 需法务拍板「Unverified+如实披露」口径，否则只能按需/用户自备；③ 无 GPU、CPU 有天花板（LaMa 512² 估 1.5–3s、BiRefNet-lite 4–8s、SAM vit_b 150–250s），且无下载器/签名 manifest，需新建下载链路 + 后台任务 + ROI 分块。
- 体积建议：主包只加 MODNet + LaMa（dmg≈170MB），BiRefNet/SkySeg/SAM 按需下载，IC-Light/RMBG 永不随包。

## 7. 阻塞项与风险

1. **权重许可（最大阻塞）**：无商用明确的 inpainting/分割权重 → 阶段 2/4 的「AI 识别」部分只能先用手绘选区 + 传统算法，报告不得写「AI 自动」。
2. **tract 算子覆盖**：LaMa 类模型多为 dynamic shape/大算子，tract-onnx 未必支持；阶段 1 做算子探测，不可行则不引入。
3. **16GB 内存 + 40MP**：分块处理与峰值预算必须设计（V3 已实测 3.24GB 峰值上限口径）。
4. **色彩工作空间迁移**：影响所有观感，需等价测试 + 回滚开关。
5. **历史引擎迁移**：前后端双写过渡 + 序列等价测试，防止撤销不一致。
6. **人工视觉验收**：必须真人完成；未完成时报告注明「未验证」。

## 8. 阶段 1 审计结论

- 现行架构可承载 14 项能力，**不需要推倒重来**；但必须先补 4 个引擎（Mask/Inpaint/LocalAdjust/Color 空间统一）与 2 个底座改造（History、Pipeline Stage 化），否则每加一个功能都会再抄一套蒙版/混合/参数，正是任务书禁止的重复建设。
- 阶段 1 不动 UI、不引入新模型，交付接口与测试，默认渲染行为保持不变（逐像素等价门槛）。
- 立即开始施工的顺序与文件级清单见 [AI_SUITE_V1_PLAN.md §3](AI_SUITE_V1_PLAN.md)。
