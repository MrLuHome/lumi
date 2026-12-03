# LUMI 旧技术淘汰与直接替换执行计划

> 依据：项目方 2026-12-04《旧技术淘汰与新引擎直接替换强制要求》（下文简称「淘汰令」）。
> 性质：强制规则，优先于此前 S0 文档中「保留 fallback / feature flag 一个版本」的旧建议。
> 当前状态：S0 已结束（移植物证完成），本文件定义 S1–S7 的**旧引擎退出路径与删除台账**，并登记本轮已执行的死代码删除。

## 0. 硬性规则（来自淘汰令，逐条落地）

| # | 淘汰令要求 | 本计划落地方式 |
|---|---|---|
| R1 | 四分类：已替代/效果差不删不行 → 删除；基础设施 → 保留；实现落后 → 重写 | §2 四类总表逐模块给出行号、行数、去向 |
| R2 | 新技术验证后**直接接管正式入口**，不允许用户选择新旧引擎 | 每个 S 阶段 §3 明确「接管入口」，同一函数换内核，不做并行开关；前端不出现新旧二选一 |
| R3 | 禁止双引擎长期共存：不做 `LegacyX + NewX`、不做旧算法作失败回退 | §4 禁令清单；推理失败 = `AppResult::Err` + UI 明确错误/安全停止，禁止静默回退旧算法 |
| R4 | 删除前查调用、确认接管、删入口/参数/测试/模型注册、全量编译测试、验预览导出 | §3 每阶段删除前置条件 + §6 验证门禁；每个删除批次必须附 grep 证据与 `cargo test` 结果 |
| R5 | 每阶段提交删除报告（新增/修改/删除文件、删除行数、接管入口、残留依赖） | §3 输出到 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md`（S0 已初始化） |
| R6 | 最终输出 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md` 证明旧引擎退出正式链路 | S7 终验：全文 + `grep` 不可达证明 + 删除行数汇总 |
| R7 | 不得为删旧代码破坏 RAW/色彩/项目文件/导出 | §5 兼容红线；每阶段回归 `core_preview_export_consistency`、`render_consistency`、RAW/ICC 用例 |
| R8 | 已花的开发时间不是保留理由 | §2「效果差不删不行」直接删除，旧结论只作证据引用，不再维护旧参数 |

## 1. 判定方法与证据标准

每个待删模块必须按以下顺序取证，缺一不可：

1. **调用取证**：`grep -rn '<符号>' src/ tests/`，确认正式入口（`commands/*` → `image_engine/pipeline.rs` → `ai_engine/*`）与测试引用；记录 file:line。
2. **接管取证**：新模块在同一入口产出真实结果（真实照片、导出分辨率、预览分辨率各一组），且与任务书验收标准对齐。
3. **A/B 一次性对比（仅用于删除决策，不作为长期开关）**：同一照片、同一组参数，新旧输出与耗时对照；新实现不劣于旧实现（磨皮/瘦脸按验收标准，不是逐像素相等）。
4. **删除执行**：先删调用点，再删模块文件，再删仅服务于旧实现的测试与参数；同一 commit 内完成，不留 feature flag。
5. **回归**：`cargo check --lib` + `cargo test` + 预览/导出一致性 + 真实照片抽检；结果写入阶段删除报告。

> 与淘汰令「不得一次性重写整个项目」的关系：删除按阶段进行，但**同一阶段内接管与删除必须同批完成**，不把旧实现留到下一阶段。

## 2. 现有代码四类处置总表

基线：`ai_engine/` 20,459 行（不含 `face_intelligence`、`face_reshape`、`image_engine`）；`retouch/` 8,836、`face_reshape/` 4,419、`body/` 2,732、`segmentation/` 1,597、`skin_segmentation/` 1,874、`inference/` 1,576、`face_intelligence/` 5,127、`ai/` 778、`gpu/` 897。测试：86 个集成测试文件 / 342 个 `#[test]`，其中 56 个文件 直接引用旧引擎模块。

### 2.1 A 类：立即删除（已验证无调用、无替换负担）

| 对象 | 位置 | 行数 | 证据 | 状态 |
|---|---|---|---|---|
| 旧引导滤波磨皮 `smooth_skin` + `crop_plane` | `src-tauri/src/ai_engine/retouch/smoothing.rs:13-125`（原文件） | 158 行（含随之失效的 `mean_skin_luma`/`texture_energy` 与 4 个失效 import） | `grep -rn "smooth_skin("` 仅定义处；`texture_energy` 在 `tests/beauty.rs:69` 是测试内自建同名函数，非库函数引用；上游注释自证 S1 起已被 `skin_engine` 取代 | **✅ 本轮已删除**（`git diff --stat`：-158/+7，`cargo check --lib` EXIT=0，51.64s） |

### 2.2 B 类：被新技术接管后删除（按阶段台账）

| # | 旧实现（文件:行号） | 行数 | 现状/问题证据 | 新技术接管者 | 接管+删除阶段 | 删除动作 | 删除前置条件 |
|---|---|---|---|---|---|---|---|
| B1 | `ai_engine/retouch/skin_engine.rs:57` `run_skin_retouch` | 642 | 自研频率分离+halo 引导+ROI 双边网格；旧结论：高频抹掉 50%、`over_smooth_risk` 恒 0（`docs/AI_ENGINE_V2_AUDIT.md:140-180`） | Bilateral Skin Smoothing（Rust 16-bit 定点） | S3 | 整文件删除，磨皮编排由新 `ai_engine/beauty/` 模块接管 | BSS 真实照片 ≥ 旧实现（视觉盲评+纹理保留指标）+ 预览/导出一致性通过 |
| B2 | `ai_engine/retouch/bilateral_grid.rs:117` `bilateral_grid_smooth`、`:372` `_splat_experiment` | 1,674 | 手写 f32 双边网格实验；被 B1 独占调用 | BSS grid 实现 | S3 | 整文件删除；测试 `stage6_grid_profile.rs`、`s1_1_performance.rs`、`s1_1_real_photos.rs` 中旧实现断言同步删除/迁移 | B1 接管完成 |
| B3 | `ai_engine/retouch/smoothing.rs` 剩余 `line_smoothing` | 47 | 眼部细纹用的引导滤波；旧几何来源 | 478 点眼部轮廓 + 新纹理保护 | S4 | 删除该文件 | `eyes.rs` 重写完成 |
| B4 | `ai_engine/retouch/blemish.rs:82` `repair_blemishes` | 684 | 阈值+邻域修复，旧审计：只修 26–30px、几乎无感 | BSS 细节层 + 6 类皮肤概率图 + 新瑕疵检测 | S3 | 重写为皮肤概率驱动的检测/修复，旧文件删除 | 新检测在真实痘印图上检出率/修复率优于旧实现 |
| B5 | `ai_engine/retouch/teeth.rs:257` `whiten_teeth` | 728 | 几何带近似牙齿位置，无口腔模型 | 478 点唇部 polygon 精确定位 | S4 | 删除几何带实现，重写定位 | Face Landmarker 接管（S1）+ 真实露齿照片验收 |
| B6 | `ai_engine/retouch/eyes.rs:18` `treat_eye_area` | 237 | 几何椭圆眼周 | 478 点眼部轮廓 | S4 | 重写几何来源，删除旧椭圆 | 同 B5 |
| B7 | `ai_engine/retouch/tone.rs:14`、`neutral_gray.rs:385`、`fusion.rs` | 143+385+289 | LAB 均值牵引/中性灰/融合，旧参数标定 | GPUPixel 美颜 shader（肤色/提亮/均匀） | S2（tone/neutral_gray）/ S3（fusion 视依赖） | 删除旧 CPU 美颜实现 | GPUPixel 桥接真实输出通过验收（颜色不溢色、肤色不灰） |
| B8 | `ai_engine/retouch/relight.rs` | 469 | 旧 CPU 补光/光影 | GPUPixel 局部光影 | S2 | 删除旧 relight 实现 | 同上 |
| B9 | `ai_engine/retouch/frequency.rs`、`filter.rs` | 506+205 | 频率分离/引导滤波工具；BSS 自带多尺度结构 | BSS 移植实现 | S3 | 仅保留新代码实际引用函数，其余删除 | 新磨皮不依赖旧 `filter.rs` |
| B10 | `ai_engine/retouch/quality.rs`、`quality_gate.rs`、`adaptive.rs`、`commands/analysis.rs:65` | 926+281+251 | 旧三档配方/质量门/一键建议；旧标定作废 | 新引擎参数与质量体系 | S6 | 删除旧配方值与旧建议逻辑，保留报告结构（重写） | 新一键精修接管 `analyze_retouch`/`apply_retouch_suggestions` |
| B11 | `face_reshape/`：`mod.rs:195` `apply_face_reshape`、`landmarker.rs:83` `Yunet5Provider`/`:136` `DisabledDenseProvider`、`face_mesh.rs:196`、`warp.rs:27`、`mesh.rs`、`triangulation.rs`、`presets.rs`、`quality.rs` | 4,419 | 5 点 + 模板网格 + 三角 warp；旧瘦脸被质量门腰斩（3.6–4.9%） | 478 点几何 + 受约束变形 | S4 | 删除 5 点 provider/模板/旧 warp/旧 mesh；保留并重写边界衰减数值核心 | 478 接管 + 正脸/侧脸/多人真实照片验收 |
| B12 | `ai_engine/body/`：`mod.rs:91` `apply_body`、`ai_slim.rs:26`、`one_click.rs:54`、`pose.rs:27` `DisabledPoseProvider`、`analysis.rs`、`protection.rs`、`mesh.rs`、`landmarks.rs`、`constraints.rs` | 2,732 | 手绘蒙版+轮廓行分析+网格 warp；旧瘦身无真实感知输入 | BiRefNet alpha + Pose 33 点 + Selfie 6 类 | S5 | 删除旧轮廓分析/一键/网格/Disabled 占位；`deformation.rs` 数值核心重写 | 感知三件套接管 + 背景/衣物保护验收 |
| B13 | `ai_engine/segmentation/inference.rs:11-35` `AiMaskProvider` 禁用、`model.rs:36-75` BiRefNet Disabled 占位 | 1,597（目录） | 伪 AI 占位：无权重只能手绘 | BiRefNet ORT + guided 细化 | S1 | 删除 Disabled provider 与占位注册；手绘入口按产品口径保留（不作为回退） | BiRefNet 接管 `build_auto_subject_mask` source |
| B14 | `ai_engine/skin_segmentation/`：`mod.rs:85` `build_skin_mask`、`onnx.rs:156` tract 推理、`:112` `refine_mask_with_face_parsing` | 1,874 | 6 类模型真实但 tract 旧运行时；蒙版只作二值皮肤用 | ORT + 6 类概率融合（皮肤/头发/衣服/背景/身体） | S1 | 替换概率源与推理后端，重写融合；删除旧 tract 路径 | ORT 同模型输出 A/B 一致（容差内）+ 6 类可视化验收 |
| B15 | `ai_engine/inference/`：`cpu_tract.rs:210`、`tensor.rs`、`backend.rs`、`error.rs`、`gpu_stub.rs` | 1,576 | 旧模型加载器/旧 CPU 后端/GPU 占位 | ORT backend + CoreML EP | S1（loader/后端）/ S2（GPU 占位） | 删除 `cpu_tract.rs`、`tensor.rs` 与 tract 依赖；`backend.rs`/`error.rs` 保留接口重写；`gpu_stub.rs` 随 S2 GPU 后端定稿删除 | ORT 接管 YuNet/Selfie/BiRefNet 后 A/B 通过；`Cargo.toml` 移除 `tract-onnx` |
| B16 | `ai/`：`face.rs` FaceEngine、`model.rs` 旧加载器/`MODEL_FILE`、`postprocess.rs` | 778 | 旧 YuNet 加载与后处理 | runtime 统一加载 + FaceProvider | S1 | 迁移 `commands/faces.rs`、`model_status.rs` 到新 runtime 后删除旧加载器；保留类型契约 | ORT YuNet 输出与旧实现一致（关键点容差） |
| B17 | `face_intelligence/providers/onnx.rs`（禁用 provider）、`providers/yunet.rs` | — | 伪 provider / 旧实现 | MediaPipe Face Landmarker Provider | S1 | 删除禁用 provider；YuNet provider 改为 runtime 驱动或删除 | 478 provider 接管 `FaceProvider` 列表 |
| B18 | `model_registry/` 中 BiRefNet Disabled CATALOG、旧 provider 注册、过时条目 | 356+237 | 无效模型注册/占位 | 新模型登记（SHA/许可/版本） | S1 | 删除 Disabled/占位注册；保留 license/verify/snapshot 基础设施并扩展 | 新模型登记测试通过 |
| B19 | `src-tauri/src/gpu/`：`exposure_with_fallback`/`curve_with_fallback`（`gpu/mod.rs:169,185`） | 897 | wgpu 真实实现但从未进入渲染路径（`gpu/mod.rs:298,303` 仅自身测试） | GPUPixel（OpenGL→Metal）后端 | S2 决策 | 若 Metal/wgpu 路线采用则改造进管线；否则**删除**。不得作为 dead code 留到 S7 | GPUPixel 桥接架构定稿 |
| B20 | 前端旧入口/旧参数/旧配方：`params.ts:711,919`、`paramGroups.ts:21,36,45`、`editorStore.ts:190`、隐藏面板（`docs/PRODUCT_SIMPLIFICATION_AUDIT.md`） | — | 隐藏但保留代码的旧功能入口 | 新参数体系 | S6 | 删除旧入口与失效参数；`skinSmooth` 等旧字段**复用并映射新强度**，不并存两套参数 | 新一键精修 UI 接管；项目文件迁移测试通过 |

### 2.3 C 类：明确保留的基础设施（不删、不可破坏）

| 能力 | 位置 | 保留理由 | 约束 |
|---|---|---|---|
| RAW 解码 | `image_engine/decoder.rs`、`raw/*`、`libraw_rs_vendor` | 产品核心输入 | 每阶段回归 RAW 用例 |
| 16-bit 图像数据 | `image_engine/buffer.rs:10` `Image16` | 全链路唯一像素格式 | 新模块必须收发 `Image16` |
| 色彩管理/ICC | `color_management/transform.rs:41`、`export.rs:132-160` | 产品级能力 | 不得绕开 ICC 写导出 |
| 预览/导出/一致性 | `image_engine/pipeline.rs:125`、`render.rs`、`export.rs` | 预览=导出是验收红线 | `core_preview_export_consistency` 每阶段必绿 |
| 蒙版容器 | `ai_engine/mask/mod.rs:23`、`perception/mask.rs:16`、`SkinMask`（`skin_segmentation/mod.rs:32-41`） | 新感知/变形的通用输入 | 扩展而非新造第五套 |
| 人脸数据契约 | `ai_engine/face_frame.rs:20-38`、`face_intelligence/{provider,types}.rs` | 478/33 点接入缝 | 只填数据、不重造类型 |
| 模型治理 | `model_registry/{spec,verify,license,snapshot}.rs` | SHA256/许可闸门/打包定位 | 扩展新格式与登记 |
| 项目/参数/撤销/批量/缓存 | `image_engine/params.rs`、`project.rs`、`cache.rs`、`scheduler.rs`、`memory.rs` | 用户数据与稳定性 | 参数复用重解释，不并存新旧两套 |
| 进度/取消/报告 | `image_engine/cancel.rs`、`pipeline.rs:36-58`、各 `*Report` 结构 | 交互与可观测性 | 新模块必须接入取消 |

### 2.4 D 类：保留名称但实现方式落后 → 重写

| 模块 | 现状 | 重写要求 |
|---|---|---|
| 皮肤分割概率融合 | 6 类概率→二值皮肤 alpha（1.5× bbox ROI） | 6 类全概率图融合：皮肤权重、头发/衣服/背景保护、五官保护；低覆盖率显式失败 |
| 人脸变形数值核心 | 5 点+模板网格+限幅 warp | 478 点轮廓驱动、MLS/受约束 warp、平滑衰减、背景不动 |
| 身体变形数值核心 | 手绘蒙版+行轮廓 | BiRefNet alpha 边界 + Pose 区域约束 + 背景/衣物保护 |
| 一键配方/质量门 | 旧三档标定 | 新参数体系重新标定，旧值作废 |
| 推理后端 | tract CPU | ORT（CoreML EP）+ 明确 backend 字段 |
| GPU 后端 | wgpu 曝光/曲线（未接管线） | GPUPixel C-ABI 桥（OpenGL 先行，Metal 终态） |
| 参数映射层 | 旧 strength/LUT 映射 | 新参数→上游算法参数显式映射表（含 macOS /10 补偿等） |

## 3. 分阶段接管与删除台账（S1–S7）

> 每阶段结束必须：① `cargo check --lib` 与 `cargo test` 通过；② 真实照片前后对比落盘；③ 更新 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md`；④ 打 git tag `s<N>-done` 作为回滚依据（回滚看 git 历史，不在产品代码保留旧实现）。

### S1：AI 感知层 + 统一运行时

- **新增**：`ai_engine/runtime/`（`model_manager`、`onnx_runtime`、`coreml_runtime`、`device_manager`、`model_integrity`）；`ai_engine/perception/{face_landmarker,selfie_multiclass,person_segmentation,pose_landmarker}.rs`；`src-tauri/python/mediapipe_sidecar/`；`PoseFrame`/`PoseProvider`。
- **正式入口接管**：`commands::faces`（478 关键点真实输出）、`face_intelligence` provider 列表（478 provider 取代 Disabled）、`reshape_capability`（解锁真实稠密数据）、`render_with_report` 分析阶段收集 `FaceFrame.dense`/`PoseFrame`/人物 alpha。
- **删除（同批）**：B13 Disabled mask provider/占位注册、B14 旧 tract 推理路径（A/B 通过后）、B15 `cpu_tract.rs`/`tensor.rs`/tract 依赖、B16 `ai/model.rs` 旧加载器、B17 禁用 provider、B18 BiRefNet Disabled CATALOG。
- **测试**：删除断言「Disabled/不可用」的用例；新增 478/33 点/6 类/BiRefNet 的真实照片 golden；原有不依赖旧引擎的用例保持全绿。
- **门禁**：模型只加载一次、SHA256/许可校验、缺失/损坏必须 `Err`；CPU/CoreML 结果容差对比；不得静默回退。

### S2：GPUPixel 接管美颜与预览

- **新增**：`gpupixel_bridge/`（C ABI、build.rs、vendor 过滤后的 Apache-2.0 源码、LUT/贴图资源）；参数映射层。
- **正式入口接管**：`apply_face_retouch` 的美颜段（肤色/提亮/均匀/光影/五官保护）+ `relight` 阶段 + 预览路径（GPU）；预览/导出同一套算法。
- **删除**：B7 `tone.rs`/`neutral_gray.rs`/`fusion.rs`、B8 `relight.rs` 旧 CPU 实现；B19 `gpu/` 曝光/曲线（按 GPU 架构决策：采用则改造，不采用则删除）；`gpu_stub.rs`。
- **测试**：删除旧美颜参数断言；新增 GPUPixel 与上游示例对照（一致或更好）；磨皮仍走旧路径到 S3，不得出现两套美颜。

### S3：Bilateral Skin Smoothing 接管磨皮

- **新增**：`ai_engine/beauty/`（BSS Rust：16-bit YCC、grid splat/blur/normalize/slice、多尺度、两 pass、mask 只乘一次）、`skin_mask_refine.rs`（眼/唇/舌排除、孔洞填补、羽化）。
- **正式入口接管**：`apply_face_retouch` 磨皮段（同函数签名，内换内核）；皮肤蒙版来源换 S1 6 类概率图。
- **删除**：B1 `skin_engine.rs`、B2 `bilateral_grid.rs`、B3 剩余 `smoothing.rs`、B4 `blemish.rs`（重写后删旧）、B9 `frequency.rs`/`filter.rs` 中失效部分。
- **测试**：删除 `stage6_grid_profile.rs`、`s1_1_performance.rs`、`s1_1_real_photos.rs`、`skin_v3_*` 中旧内核断言，迁移为 BSS 验收；新增三档真实照片纹理保留率/瑕疵减少指标。
- **门禁**：真实照片明显优于旧磨皮（盲评 + 纹理保留/瑕疵减少指标），无塑料感、无方块、无接缝。

### S4：478 点瘦脸接管

- **新增**：478 点人脸几何、受约束变形、五官/侧脸/背景保护。
- **正式入口接管**：`face_reshape::apply_face_reshape` 正式入口（同入口换实现）；`level3` 质量门按真实 478 数据解锁。
- **删除**：B11 旧 5 点 provider/模板网格/三角 warp/旧 mesh/旧 presets（4,419 行主体）；B3 剩余 smoothing、B5 teeth、B6 eyes 旧几何。
- **测试**：删除 `slim_items.rs`、`face_intelligence.rs` 中旧 5 点断言；新增正脸/侧脸/多人/不同角度验收与背景不变形检查。

### S5：BiRefNet + Pose 瘦身接管

- **新增**：人物/身体几何、受约束局部形变、衣物/背景/结构保护、边缘连续性检查。
- **正式入口接管**：`body::apply_body` 正式入口；人物 alpha 来自 BiRefNet、部位锚点来自 Pose、保护蒙版来自 Selfie 6 类。
- **删除**：B12 旧 `body/` 轮廓分析/一键/网格/Disabled pose（2,732 行主体，`deformation.rs` 数值核心重写保留）。
- **测试**：删除 `v2_phase_d_body_protection.rs` 等旧轮廓断言；新增多姿势/衣物/复杂背景真实照片验收。

### S6：一键精修整合与参数/UI 清理

- **新增**：统一处理管线（自动分析→自动参数→手动调整→开关→预览→高分辨率导出）。
- **正式入口接管**：`analyze_retouch`/`apply_retouch_suggestions`/preset/前端参数面板全部指向新引擎。
- **删除**：B10 旧配方/质量门/建议、B20 旧前端入口与失效参数；旧 preset 值重标定，旧值删除。
- **门禁**：预览和导出一致；旧项目文件可打开（字段复用迁移），不出现新旧两套参数同时生效。

### S7：终验与旧引擎退出证明

- 真实照片盲测（正脸/侧脸/多人/不同肤色/光照/瑕疵/姿势/复杂背景/高分辨率）。
- 不同分辨率、GPU/CPU 回退、预览导出一致性、内存与性能。
- **旧引擎退出证明**：`grep -rn` 旧入口/旧模块/旧模型注册 → 0 命中（或仅注释）；`cargo test` 全绿；删除清单汇总。
- 输出并提交 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md` 最终版。

## 4. 双引擎禁令与失败语义

**禁止**（违反即视为阶段不通过）：
- `LegacySkinEngine` 与 `NewSkinEngine` 同时注册为正式方案；
- 旧瘦脸/新瘦脸同时出现在 UI；
- 新模型推理失败时自动回退旧算法；
- 两套磨皮参数同时生效；
- 新旧一键精修管线同时运行；
- 新引擎只在测试页/隐藏开关运行，正式入口仍走旧代码；
- 「保留旧实现直到下个版本」的 feature flag（git tag 即回滚依据）。

**失败语义**：感知/推理/GPU 失败 → 返回带原因的 `AppError`（中文可读）+ 管线安全停止（不再执行依赖该结果的高强度变形）；UI 明确提示；**不得**静默改为旧算法或跳过全部修图后报「成功」。

## 5. 参数、项目文件与导出兼容（删除红线）

1. `EditParams` 旧字段不删除（如 `skinSmooth`），但**重新解释**为新引擎强度；不新增并行的 `legacyX/newX` 双字段。
2. `PROJECT_VERSION=3` 项目文件迁移：旧字段读入映射新实现，保存后仍为单一版本；不产生双轨项目格式。
3. 删除参数时同步删除 `params.ts` 默认值、`paramGroups.ts` 入口、后端解析与测试，避免「UI 有入口、后端无实现」。
4. 导出仍走 `export_image` 原分辨率重渲染与 ICC 回嵌；预览/导出一致性阈值不放宽。
5. RAW/色彩/项目/导出用例每阶段必跑，任何失败先修复再继续删。

## 6. 测试迁移与删除规则

- 56/86 个测试文件、约 40 个直接引用旧磨皮/瘦脸/瘦身/祛斑/牙齿 API：按阶段迁移到新入口，**断言旧实现行为的用例直接删除**（替换为新技术验收用例），不保留「旧行为快照」。
- 保留并扩展：感知契约、模型治理、许可闸门、预览一致性、RGB/16-bit/ICC、RAW、项目文件、取消/进度、内存护栏。
- 每个阶段的新增测试必须包含：真实照片前后对比图 + 指标 + 推理后端 + 耗时（落 `docs/` 或 `tests/` 证据目录）。
- 删除测试前在阶段报告中列出「被删测试 → 替代测试」映射，证明覆盖未丢失。

## 7. 阶段删除报告模板（写入 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md`）

```markdown
### S<N> — <阶段名>
- 日期 / commit / git tag：
- 新增文件（路径 + 行数）：
- 修改文件（路径 + 变更摘要）：
- 删除文件（路径 + 行数 + 删除理由 + 调用取证 grep 结果）：
- 删除代码行数（git diff --stat 汇总）：
- 新技术接管的正式调用入口（命令/函数/file:line）：
- 旧模块剩余依赖（必须为 0，否则列出原因与清除计划）：
- 旧模型剩余引用（必须为 0，否则列出原因）：
- 参数/前端清理：
- 编译结果（cargo check/test 命令与结论）：
- 真实照片验收（图 + 指标 + 后端 + 耗时）：
- 预览/导出一致性：
- 回滚方式（git tag / commit）：
- 遗留问题与下阶段删除项：
```

## 8. 风险与回滚

| 风险 | 应对 |
|---|---|
| 删除导致编译大面积失败 | 每阶段先删调用点再删文件；单批复用 `cargo check`；tag 回滚 |
| 旧测试覆盖被误删 | 阶段报告要求「被删测试→替代测试」映射；S7 全量对照验收矩阵 |
| 项目文件/导出回归 | §5 红线 + 每阶段核心回归；`PROJECT_VERSION` 迁移测试 |
| 新引擎效果未达标就删旧 | 删除前置条件含真实照片验收；不达标则**重做新技术，不恢复旧算法**（淘汰令允许报告问题，不允许回退低质量实现） |
| 双引擎残留 | S7 用 `grep` + 数据流检查证明旧模块不可达；代码评审清单含「是否新增双路径」 |

## 9. 本轮已执行删除（S0 → S1 前，死代码批）

| 对象 | 证据 | 结果 |
|---|---|---|
| `src-tauri/src/ai_engine/retouch/smoothing.rs`：`smooth_skin`（旧引导滤波磨皮）、`crop_plane`、`mean_skin_luma`、`texture_energy` 与 4 个失效 import | 调用取证：`grep -rn "smooth_skin("` 仅定义；`mean_skin_luma` 仅定义；库版 `texture_energy` 仅定义（测试内为同名局部函数）；`crop_plane` 仅被 `smooth_skin` 调用 | `git diff --stat`：1 file changed，+7/−158；`cargo check --lib` EXIT=0（51.64s）；保留 `line_smoothing` 供 `eyes.rs` 使用，待 S4 删除 |
| 仓库根 2 个 0 字节 ORT profile 残留（PNG 尺寸）| 文件 0 字节、gitignored 规则覆盖 | 删除（上一轮） |

> 本轮未动任何正式入口、未删任何仍在使用中的旧引擎代码；B 类删除严格按 §3 阶段执行。

## 10. 需要项目方确认的决策

1. **GPU 路径（S2 决策）**：GPUPixel OpenGL C-ABI 先行 + Metal 终态（推荐），或直接 Metal/wgpu 重写；决定 `gpu/` 旧 wgpu 曝光/曲线是改造还是删除。
2. **BiRefNet 形态（S1/S5 前）**：随包 general（928MB）vs 首用下载 vs lite/量化；影响安装包与离线承诺。
3. **法务（S3 前）**：Bilateral 逆向复原代码仅移植公开数学结构 + 取得权利人确认；BiRefNet DIS5K 训练数据非商业条款的商用披露方案。
4. **产品口径（S6）**：`PRODUCT_SIMPLIFICATION_AUDIT` 中已隐藏的 AI 修复/换天空/局部调色入口，是删除还是接入新引擎（二选一，不允许「隐藏但保留旧引擎」）。
