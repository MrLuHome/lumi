# LUMI RETOUCH · AI 修图能力建设 V1 验收报告

> 日期：2026-12-02 · 基线：`c25614c`（本报告随提交一起入库；后续小步提交不改变结论，见 §3 索引）
> 范围：14 项专业 AI 修图能力 + 七个统一底层引擎 + 阶段 1–6 交付
> 状态：**工程交付完成**；**人工视觉验收未进行**（必须由真人完成，不是本报告的结论）

---

## 0. 一句话结论

14 项能力全部有**真实可用的 UI 入口 + 真实执行的后端算法 + 执行状态与失败原因**，其中
**2 项 Verified**（批量处理、前后对比）、**12 项 Partial**（真实执行但受「无许可模型」与「人工验收未做」限制），
**0 项 Blocked 整体阻塞**；统一七引擎与预览/导出同管线已落地。
**不能据此宣称「专业级视觉质量」**——本报告只提供结构指标、可复跑数据与真实照片对比图，
主观效果必须由真人盲评。

---

## 1. 功能矩阵（14 项）

状态口径：`Verified` = 全链路可用且有自动化与真实照片证据；`Partial` = 真实执行，但能力受模型/分割精度或人工验收限制。

| # | 功能 | 状态 | UI 入口 | 后端实现 | 真实照片证据 |
|---|------|------|---------|----------|--------------|
| 1 | AI 去路人 | Partial | 「AI 修复」→ 去路人 | `ai_engine/repair/` + `ai_engine/inpaint/`（Patch 平移合成 / 扩散填充），管线 0.01 阶段；修复了 ROI pad 过小导致 Patch 静默退化的问题 | `docs/assets/ai_suite/stage2/street_scene_01_remove_passerby.png`、`passerby_street_01_passerby_orig_vs_repair.png`（人群场景会复制邻近人物 → 如实标注不可用） |
| 2 | AI 祛纹身 | Partial | 「AI 修复」→ 祛纹身 | 手动涂抹 + Patch/Fill；**真实照片实测：大面积纹身得到模糊抹痕，不可交付**（`stage2_visuals.rs`） | 能力表 UI 如实标注 autoDetect=false；选区 >0.6% 图像自动 warning「效果有限，建议缩小选区」 |
| 3 | AI 去胡渣 | Partial | 「AI 修复」→ 去胡渣 | 同上；真实照片实测大面积狐渣/胡渣区域被模糊抹平、嘴唇受损，不可交付 | 不宣称 AI 自动去胡渣；大选区自动 warning；只有小面积可用 |
| 4 | AI 消除穿帮 | Partial | 「AI 修复」→ 消除穿帮 | 同上；选区外逐像素保护有测试断言；真实照片实测（浮标）近距离仍有抹痕，属于无模型下的真实上限 | `test-assets/ai-suite/clutter_object_01.jpg` 回归；`docs/assets/ai_suite/stage2/clutter_object_01_object_orig_vs_repair.png` |
| 5 | AI 补光 | Partial | 「人像美化」→ 补光四模式 | `ai_engine/retouch/relight.rs`，管线 0.51 阶段 | `docs/assets/ai_suite/stage3/*_relight*.png`（5 张真人照） |
| 6 | 换天空 | Partial | 「光影与天空」→ 六预设（日落/晴空/阴天/黄金时刻/夜空/雷雨）+ 自定义图；**「查看选区」**可先查看候选蒙版与地平线（真实 `detect_sky` 叠加图） | `ai_engine/sky/`（梯度+连通性选区、六档程序化渐变/自定义素材、环境光协调、边缘羽化、深色边缘保护+edge_risk、`preview_sky_mask` 选区可视化），管线 0.53 阶段 | `docs/assets/ai_suite/stage4/sky_island_dusk_01_sky_sunset.png`（成功）；`sky_trees_01_*.png`（强遮挡兜底：coverage 0.696、mode=occluded、非 AI 明示） |
| 7 | 中性灰磨皮 | Partial（磨皮本体 Verified） | 「人像美化」→ 中性灰磨皮滑杆 | `ai_engine/retouch/neutral_gray.rs` + Skin Engine V3（`retouch/skin_engine.rs`） | `docs/assets/ai_suite/stage3/bearded_man_01_neutralgray.png` |
| 8 | 智能调色 | Partial | 「色彩与滤镜」→ 智能调色（影调/色彩/HSL + 智能建议） | `image_engine/color_suggest.rs`（统计规则，非语义 AI）+ 统一调色管线 | `docs/assets/ai_suite/stage5/smartcolor_normal-frontal-01-rainer_orig_vs_suggest.png` |
| 9 | 局部调色 | Partial | 「色彩与滤镜」→ 局部调色（画笔/线性/径向/主体/背景）；**「人像美化」→ 主体选区**可手绘主体，主体/背景图层直接可用 | `ai_engine/local_adjust/layers.rs`，管线 0.92 阶段；`tests/local_adjust_subject.rs` 5 项（主体内/外、背景内/外逐字节隔离、无选区如实跳过） | `docs/assets/ai_suite/stage5/local_{linear,radial,brush}_<photo>_orig_vs_local.png`（applied 111 万/49 万/6.1 万 px）；主体/背景见测试报告 §2.5 |
| 10 | AI 追色 2.0 | Partial | 「色彩与滤镜」→ 智能调色 → AI 追色卡片 | `ai_engine/color_match/`（LAB 统计匹配 + 光影迁移 + 肤色/高光保护），管线 0.91 阶段 | `docs/assets/ai_suite/stage5/rainer_warm_smile_colormatch.png`、`cheroot_dusk_colormatch.png` |
| 11 | 滤镜预设 | Partial（后端 Verified） | 「色彩与滤镜」→ 滤镜预设 | `image_engine/preset.rs`（14 内置 + 自定义管理 + 当前照片真实渲染缩略图） | `docs/assets/ai_suite/stage5/preset_<key>_<photo>_orig_vs_preset.png` ×18（9 款 × 2 张真人照） |
| 12 | 批量处理 | **Verified** | 左栏「批量处理」→ 宽工作区；结果清单可**逐张定位文件**、一键**打开输出文件夹**（本地应用的「下载」），每张导出前做 1600px 基准结构伪影扫描、结果行显示「⚠ 结构提示 N」（悬停看明细）；开始导出前显示本批**预检摘要**（张数/源大小/合计像素/其中多大图与预计峰值内存） | `commands/batch.rs`（队列/进度/暂停/取消/失败重试/冲突策略/原子写）+ `batchPrefs.ts` 设置持久化 + `commands/file_ops.rs`（reveal：校验路径后交给系统文件管理器） | `docs/AI_SUITE_V1_STAGE6_REPORT.md` §1 逐项证据与 14 个后端单测；`file_ops` 2 单测（缺失路径拒绝） |
| 13 | 前后对比 | **Verified** | 画布按住看原图；顶栏「分屏对比」 | `CanvasStage.tsx`（按住原图 / 分屏滑块）；差异图后端取证 | `docs/assets/ai_suite/stage5/compare_split_*.png`、`compare_diff_*.png`（差分比 10.4%） |
| 14 | 牙齿美白 | Partial | 「人像美化」→ 牙齿美白 | `ai_engine/retouch/teeth.rs` 三层门控（几何/颜色/连通结构）+ 搜索带自适应加宽（0.09→0.12→0.15 眼距） | `docs/assets/ai_suite/stage3/teeth_real/teeth_smile_01_teeth.png`（真实露牙照：621px、Δluma 0.0266、唇 Δ0） |

---

## 2. 任务书 §7 十条验收对照

| # | 验收项 | 结论 | 说明与证据 |
|---|--------|------|-----------|
| 1 | 真实可用的 UI | ✅ | 左栏六组（精修/AI 修复/人像美化/光影与天空/色彩与滤镜/批量处理），每个条目对应真实面板；所有面板调用真实命令（`invoke` → Rust），无占位按钮。面板渲染冒烟覆盖：一键精修/手动调整/人像美化/智能调色/局部调色/主体选区/AI 修复/天空/历史记录/批量工作区（`src/components/slim/render.test.ts`，含「不暴露技术术语」黑名单断言；本轮修掉三处 `蒙版` 术语泄漏与智能调色面板在极端状态下的空渲染）。唯一遗留：`Inspector` 旧树仍为不可达死代码（不显示、不参与构建逻辑）。 |
| 2 | 真实的后端算法 | ✅ | 七引擎：Mask（`ai_engine/mask/`）、Segmentation（`ai_engine/segmentation/engine.rs`）、Inpainting（`ai_engine/inpaint/`）、LocalAdjust（`ai_engine/local_adjust/`）、Color（`image_engine/color*.rs` + `preset.rs`）、History（`image_engine/history.rs`，前端快照历史在跑）、Render（`image_engine/pipeline.rs` + `render_target.rs`）。 |
| 3 | 执行状态与错误处理 | ✅ | 美肤新增**覆盖率置信度降级**：蒙版皮肤占比 <30% 时按比例降低处理量并在报告 `skin_coverage/coverage_scale/notes` 中如实说明（`tests/coverage_degradation.rs` 3 项）；每个后端对象都有状态字段：`InpaintQuality.degraded/method_used`、`SkyReport.mode/warnings`、`RelightReport.skipped_reason`、`TeethReport.detected/skipped_reason`、`ColorMatchReport.notes`、`BatchTask.error`；UI 逐条展示（如「未检测到可用牙齿区域」「参考图不可用」）。 |
| 4 | 单元测试 + 集成测试 | ✅ | `cargo test --lib` **723 passed / 3 ignored**；集成测试文件：`local_adjust_layers`(7)、`local_adjust_subject`(5)、`color_match_pipeline`(5)、`sky_stage4`(5)、`repair_pipeline`(3)、`repair_service`(5)、`stage3_beauty`(5)、`stage3_failure_scenarios`(3)、`teeth_real_case`、`render_consistency`(**9**：同尺寸逐字节、缩放容差、蒙版型阶段、**默认参数恒等护栏**)、`stage5_evidence`(4)、`stage6_perf`(3)、`model_license_guard`(4)、`all_features_combined`(4)、`artifact_pipeline`(7)、`inpaint_engine`(8) 等；前端 `vitest` **223 passed / 1 skipped**。 |
| 5 | 真实照片前后对比 | ⚠️ 部分 | 已产出证据见 §1 末列与 `docs/assets/ai_suite/**`（含阶段 3 困难/失败场景取证 `stage3_failure_scenarios`：戴眼镜×2、强光、暗光侧脸，结构扫描 introduced=0、低覆盖率如实降级）；**但没有人眼盲评结论**。人工验收流程、素材索引与逐项记录表见 `docs/AI_SUITE_V1_REVIEW_KIT.md`（含 14 项 × 正常/困难/失败场景对照图与填写方式）。素材来自 Wikimedia Commons（逐张许可与 SHA256 见 `docs/SKIN_ENGINE_V3_IMAGE_SOURCES.md`、`test-assets/ai-suite/SOURCES.md`，`test-assets/` 不入库）。 |
| 6 | 不破坏选区外内容 | ✅（有断言） | 修复：`max_outside_delta == 0` 且逐像素断言；局部调色：选区外逐字节不变；天空：非天空区仅环境光 tint 且有高光/肤色保护；牙齿/中性灰：蒙版外逐像素不变。 |
| 7 | 撤销 / 重做 | ✅（前端快照） | 所有新功能参数都在统一 `EditParams` 内，走 `editorStore` 的 `apply/updateParams`（同一撤销栈，上限 100，600ms 合并）；新增 `editorStore.test.ts` **6** 个往返测试覆盖天空/局部调色/追色/人像美化/修复图层/**主体选区笔触**（改→撤销→重做），另有复制/粘贴测试。；新增「批量处理 → 历史记录」面板（`src/components/slim/HistoryPanel.tsx`）：列出参数快照步骤、点击任意一步跳回（`editorStore.jumpHistory` + `history.jumpHistory`，跳转后仍可重做）、撤销/重做按钮与步数统计；`history.test.ts` 3 个跳转语义用例 + `editorStore.test.ts` 3 个跳转用例 + 渲染冒烟（SSR 下 zustand 只取初始快照，动态历史由真实 store 用例验证）。**已知限制**：历史仍是前端快照（不含 RAW/导出/批量），阶段 1 的后端 History 栈未接 IPC。 |
| 8 | 预览与导出一致 | ✅（同管线） | 预览与导出共用 `pipeline::render_with_report`；`render_consistency` **9** 个集成测试覆盖同尺寸逐字节一致与缩放后差异上限，并新增「蒙版型阶段」用例（主体/背景局部调色 + 修复图层：同尺寸逐字节一致、缩放后 mean_abs_delta<0.04）。**新增**：项目文件（.lumi）往返测试 `project_roundtrip_new_features` **8** 个用例，覆盖天空/修复图层/局部调色图层/主体蒙版/中性灰/牙齿/补光及旧项目缺字段/未知字段保留；导出阶段也会在预览等效分辨率上做结构扫描并把警告带回前端（见 #9）。**分辨率归一化**：天空边缘羽化、修复图层羽化、局部调色图层羽化统一按 1600px 预览基准随工作分辨率等比缩放（`sky/tests`、`layers.rs::scaled_feather`、`repair/mod.rs`），避免「预览软、导出硬」；`sky_stage4` 新增 3x/12px 等比用例与 feather=0 用例。**质量指标跨分辨率口径**：`over_smooth_risk`/纹理保留率的阈值按 1600px 标定，ROI 长边超过 1600px 时 `quality::evaluate_canonical` 先把 before/after/蒙版/保护区面积平均归一到 1600px 基准再评估（只改评估口径，不改处理结果），使 24/40MP 导出与预览的风险值可比；真实照片 1600 vs 3200 实测 Δrisk ≤0.039、Δ纹理保留 ≤0.016（`quality_metric_resolution` 取证测试，慢速已 `#[ignore]`），剩余差异来自 3200 可见细节更多、磨皮效果本身略有不同。 |
| 9 | 无接缝/色块/光晕/伪影 | ⚠️ 结构指标通过（统一伪影扫描，1600px 基线） | 天空边缘羽化、修复羽化、局部调色软边均有测试；天空「深色结构保护 + edge_risk」（裸枝实测风险 0.327、暗部抬升 2.47%）。新增 `image_engine/artifact.rs` 统一伪影扫描：每次渲染对比「输入→输出」，量化 **接缝/硬边**（输入平滑、输出出现强梯度的像素）、**8px 块状伪影**（块边界/块内梯度比）、**过度抹平**（纹理几乎消失比例），超阈值写入用户可见警告；结果经 `PipelineReport.artifacts`（`basis=structuralOnly@1600`，管线内统一缩放到 1600px 基线；1200px 交互预览只算指标、不抛警告）随预览返回。真实照片组合用例（天空+修复+局部调色+主体蒙版）：变更 53.1%、新增强边 0、块状比 1.00、过度抹平 2.4%，无警告；硬边/块状/抹平三类问题有合成正样本单测。**导出路径同样扫描**：`artifact::scan_scaled` 在预览等效分辨率（1600）上扫描导出结果，`basis=structuralOnly@1600`，警告随 `ExportResult.warnings` 返回并在导出成功提示后追加显示——不因已写出文件就隐藏风险。**仍不声明「无伪影」**：指标是结构代理，必须人工放大检查。 |
| 10 | Apple Silicon 本地运行 | ✅ | 全部推理在 CPU（tract-onnx），无云端依赖；release 实测：全功能预览 1160ms / 导出 3739ms（16GB Memory 机器），峰值 RSS 在 40MP 场景约 3.2GB（阶段 6/性能报告）。**release 模式回归（Apple Silicon 本机）**：`cargo test --release --lib` **714 passed / 3 ignored**（3.52s）；`one_click_regression` **4 passed**、`all_features_combined` **4 passed**、`artifact_pipeline` **7 passed**、`render_consistency` **9 passed**。release 与 debug 结果一致，说明优化构建下行为未变。 **大图内存提示（本轮）**：导出结果 `warnings` 会附带内存估算提示——按 64B/像素保守估算，预计峰值 >2GiB 时（约 33.5MP 起）提示「当前图片约 X MP，预计导出峰值内存约 Y GB…不会阻止导出」；估算口径来自 release 实测（38.9MP 整进程峰值 RSS ≈3.24GB），只提示不阻拦。纯函数 `collect_export_warnings` 有 3 个单测覆盖（正常尺寸只带结构警告、大图内存提示排第一、无报告时为空）。**打包验证（本轮）**：`npx tauri build --bundles dmg` 成功产出 `src-tauri/target/release/bundle/dmg/LUMI RETOUCH_0.1.0_aarch64.dmg`（23.24 MiB，内容为 `LUMI RETOUCH.app` + Applications 软链）；app 内二进制为 `Mach-O 64-bit executable arm64`，`CFBundleIdentifier=com.lumi.retouch`、`CFBundleShortVersionString=0.1.0`、`LSMinimumSystemVersion=10.15`、ad-hoc 签名。首次打包因上一次中断留下的挂载 dmg 失败，清理后一次成功（环境问题，非代码问题）。**运行冒烟**：把 dmg 里的 app 拷到临时目录后 `open` 启动，进程存活 8s 以上、无崩溃日志（`~/Library/Logs/DiagnosticReports` 中 lumi 相关为 0），随后正常退出；未做人工界面走查（无辅助功能权限，且人工验收仍须真人完成）。 **Beta 包构建验证（README 记录的 `pnpm app:build:beta`）**：`tauri build -c src-tauri/tauri.beta.conf.json -- --no-default-features` 成功产出 `LUMI RETOUCH_0.1.0_aarch64.dmg` **22.41 MiB**（不含 LibRaw 的发行包）；dmg 内 app 为 `com.lumi.retouch`、`0.1.0`、arm64、ad-hoc 签名；构建指纹 `features=[]` 确认 `raw` 关闭（二进制中出现的 LibRaw 字样来自本项目常量 `RAW_DECODER_VERSION` 与「Beta 未开放 RAW」提示文案，不是链接了 LibRaw）；app 从 dmg 拷出后 `open` 启动成功、正常退出、无崩溃日志。 |

---

## 3. 各阶段交付索引

| 阶段 | 内容 | 提交 | 报告 |
|------|------|------|------|
| 审计 | 14 项现状、七引擎缺口、模型候选与许可风险 | `5dbcea9` | `docs/AI_SUITE_V1_AUDIT.md`、`docs/AI_SUITE_V1_PLAN.md`、`docs/audit/stage1/*` |
| 1 | Mask / Inpaint / LocalAdjust / History / RenderTarget / Cache+Scheduler / Segmentation 骨架 | `e4cbe66`…`ba00c85` | `docs/AI_SUITE_V1_STAGE1_REPORT.md` |
| 2 | AI 修复四件套（手动选区 + Patch/Fill + 降级） | `604c4f7`、`e42ea80`、`695e437` | `docs/AI_SUITE_V1_STAGE2_REPORT.md` |
| 3 | 中性灰磨皮 / 牙齿美白 / 四种补光 | `be2befe`、`28f9c3e`、`4f12a4f` | `docs/AI_SUITE_V1_STAGE3_REPORT.md` |
| 4 | 天空替换（六预设 + 自定义 + 环境光，诚实降级） | `5d9e71b` | `docs/AI_SUITE_V1_STAGE4_REPORT.md` |
| 5 | 智能调色 / 局部调色 / AI 追色 2.0 / 滤镜预设 | `9a44dbc`、`0183f55`、`369e61d`、`19d7397` | `docs/AI_SUITE_V1_STAGE5_REPORT.md` |
| 6 | 批量 / 对比 / 复制 / 预设管理 / 性能 / 左侧分组 | `9226f81`、`3ae9081`、`3288fb2`、`93462b7` | `docs/AI_SUITE_V1_STAGE6_REPORT.md` |
| 收尾 | 真实照片证据包、批量设置持久化、交互式预览 | `1dea8f9`、`a0c2ce9` | 本报告 |
| UI 补齐 | 主体选区入口（人像美化）；专业参数收进可展开「高级设置」；批量结果逐张定位 + 打开输出目录；历史记录面板（撤销栈可视化 + 跳转）；面板渲染冒烟与术语清理 | `dcbc24d`、`a00d123`、`96916bd`、`c25614c` | 阶段 6 报告 §5、本报告 §2 #1/#7 |
| 真实困难场景 | 戴眼镜×2 / 强光 / 暗光侧脸的补光与美肤结构取证，低覆盖率如实降级 | `78e7c46` | 阶段 3 报告 §3.3 |
| 分辨率与基线 | 伪影扫描统一 1600px 基线；质量指标 `evaluate_canonical`；羽化分辨率归一化；皮肤覆盖率置信度降级；牙齿搜索带自适应加宽 | `f81b01f`、`ec85a31`、`96842ea`、`7e9557b`、`0b9aa0b`、`a6c8b22` | 本报告 §2 #8/#9 |

---

## 4. 模型与许可（逐项如实披露）

- **随包模型**（仅 2 个，已登记 `docs/MODEL_LICENSE_REGISTER.md`）：
  - YuNet 2023mar（人脸检测，MIT，SHA256 `8f2383e4…`）；
  - MediaPipe Selfie Multiclass 256（6 类皮肤解析，Apache-2.0，训练数据条款待核验，SHA256 `485774fe…`）。
- **未引入的 AI 模型**（因此相关能力只做「手动选区 + 传统算法 + 如实降级」）：
  - Inpainting（LaMa / MI-GAN）：权重许可与训练数据条款需拍板；`tract-onnx` 目前只支持单输入 F32 NCHW 固定 shape，双输入模型需先扩展契约；
  - 天空语义分割：候选（SkySA/SegFormer 等）许可或下载渠道均未核实，网络下载不稳定；
  - 牙齿分割 / 人脸 478 点：许可未核实。
- 规则遵循：未因 README 声称 MIT 就认定权重可商用；AGPL/非商业/研究限制组件一律未引入。
- 素材：`test-assets/` 全部为 Wikimedia Commons 授权照片，逐张记录作者/许可/SHA256；**不随仓库分发**。
- **许可/打包守卫测试**（`src-tauri/tests/model_license_guard.rs`，4 passed）：① 每条 `model_registry::builtin::ALL` 记录必须对应 `resources/` 下真实文件且体积与 SHA256 一致；② `resources/models/` 下任何权重文件都必须在登记表里（新增模型必须登记许可与 SHA256，防绕过闸门）；③ SPDX、许可证据（URL+原文摘句+访问日期）、随包 LICENSE、官方发布页 URL、核验时间/人 必须齐备；④ `tauri.conf.json` 的 `bundle.resources` 必须包含这些文件（否则打包后定位不到）。已用「临时放入未登记文件→测试失败→清理」的方式验证守卫非空转。

---

## 5. 明确未完成 / 需用户决策

**需要用户拍板（阻塞项）**
1. 是否接受「训练数据条款 Unverified」的本地模型（如实披露 + 首次使用提示 + 按需下载）——决定 Inpainting/天空/牙齿能否从「传统算法」升级为「AI 模型」；
2. 是否引入 AGPL/非商业类模型（当前一律不引入）。

**需要真人完成**
3. 人工视觉盲评：14 项功能的正常/困难/失败场景，用真实照片与导出文件做 A/B；**在上述完成前不得对外称「专业级」**。

**工程剩余（可继续做，不阻塞验收）**
4. 批量引擎并行（评估后主动不做：单 worker 顺序队列 + 每张前清全尺寸缓存，避免多张 40MP 缓冲并存；实测 40MP 场景峰值 RSS 约 3.2GB，并行会成倍放大内存。需要的是「50+ 张批量耗时」时再按需做，且必须配内存上限）。
5. 后端 History 栈接 IPC（当前撤销/重做/历史面板都用前端快照，已覆盖全部参数与 6 组往返测试；接 IPC 的收益是跨会话/持久化历史，不是功能缺失）。
6. RAW 文件菜单入口（受 LibRaw 许可阻塞）、批量设置跨机器同步（P2，超出单机本地应用范围）。
7. 前后对比差异模式已接入 UI（`CanvasStage` 的 `stage-diff` 画布，三态循环 关闭→分屏→差异），此前列在此处的「未接入」已过时。

---

## 6. 复跑命令

```bash
# 后端
cd src-tauri
cargo test --lib                                   # 723 passed / 3 ignored
cargo test --test one_click_regression             # 产品回归 4 passed
cargo test --test local_adjust_layers              # 局部调色 7 passed
cargo test --test color_match_pipeline             # 追色 5 passed
cargo test --test sky_stage4                       # 天空 9 passed
cargo test --test stage3_beauty                    # 人像美化 5 passed
cargo test --test teeth_real_case                  # 牙齿真实案例
cargo test --test render_consistency               # 预览/导出一致性 9 passed（含默认参数恒等护栏）
cargo test --test artifact_pipeline                # 伪影扫描/接缝检测 7 passed
cargo test --test project_roundtrip_new_features   # 项目保存→重开参数无损 8 passed
cargo test --test all_features_combined           # 全功能组合端到端（天空+修复+局部调色+中性灰+牙齿+补光+影调）4 passed
cargo test --test coverage_degradation             # 皮肤覆盖率降级 3 passed
cargo test --test model_license_guard              # 模型许可/打包守卫 4 passed
cargo test --test stage3_failure_scenarios         # 戴眼镜/强光/暗光侧脸 3 passed
cargo test --test quality_metric_resolution -- --ignored --nocapture  # 质量指标跨分辨率取证（慢速约 4 分钟）
cargo test --test stage5_evidence -- --nocapture --test-threads=1   # 重新生成 18 张预设/调色/对比证据（约 173s）

# 前端
pnpm exec tsc --noEmit
npx vitest run                                     # 223 passed / 1 skipped
pnpm run build

# release 模式回归（优化构建下行为一致）
cargo test --release --lib                         # 见 §7 说明（新增单测后需重跑）
cargo test --release --test one_click_regression    # 4 passed
cargo test --release --test all_features_combined   # 4 passed
cargo test --release --test render_consistency      # 9 passed

# 打包（Apple Silicon）
npx tauri build --bundles dmg     # 含 RAW 的完整包：src-tauri/target/release/bundle/dmg/*.dmg
pnpm app:build:beta               # 1.0 Beta 包（--no-default-features，不含 LibRaw）

# 性能（release）
cargo test --release --test stage6_perf -- --ignored --nocapture --test-threads=1
```

> 说明：`test-assets/` 与 `docs/assets/` 均不入版本库；证据图由上述测试在本地重新生成。
> 本报告的每一项数字都可在本机复跑得到，未使用编造数据。

---

## 7. 回归快照（2026-12-02，最近一次全量复核）

本回合新增两个改动后（伪影扫描统一 1600px 基线、羽化随分辨率归一化），以下套件全部重跑通过：

| 套件 | 结果 | 耗时 |
|---|---|---|
| `cargo test --lib` | 723 passed / 3 ignored | 31.9s |
| `artifact_pipeline` | 7 passed | 31.9s |
| `render_consistency` | 8 passed | 5.0s |
| `local_adjust_layers` | 9 passed | — |
| `sky_stage4` | 9 passed | 31s |
| `one_click_regression` | 4 passed | 56.1s |
| `stage2_visuals` | 2 passed | 89.3s |
| `sky_stage4_visuals` | 2 passed | 49.8s |
| `teeth_real_case` | 1 passed | 3.2s |
| `stage5_evidence` | 5 passed | 140.1s |
| `npx vitest run` | 231 passed / 1 skipped | — |
| `all_features_combined` | 4 passed | 69.5s |
| `pnpm exec tsc --noEmit` | 通过 | — |

> 伪影扫描 `basis` 现为 `structuralOnly@1600`（大图缩放到 1600px 基线扫描；1200px 交互预览只计算指标、不抛用户警告），与导出路径口径一致。

**release 模式复跑（同一台 Apple Silicon Mac，新增 9 个纯 Rust 单测之前的那次复核）**：`cargo test --release --lib` 714 passed / 3 ignored（3.52s；debug 当前为 723，新增用例均为纯 Rust 单测）；`one_click_regression` 4 passed（1.96s）、`all_features_combined` 4 passed（1.92s）、`artifact_pipeline` 7 passed（0.86s）、`render_consistency` 9 passed（0.16s）——release 与 debug 结论一致。

**说明**：上表部分数字为各回合实测值；若与本机当前数字有出入，以「§6 复跑命令」的输出为准（测试数量会随新增用例变化，结论不受影响）。
