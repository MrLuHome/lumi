# LUMI RETOUCH · AI 能力建设 阶段 5 报告（色彩系统）

- 阶段：阶段 5「色彩系统」（智能调色 / 局部调色 / AI 追色 2.0 / 滤镜预设）
- 基线 commit：阶段 4 收尾 `5d9e71b`
- 本阶段提交：`9a44dbc`（局部调色）、`0183f55`（智能调色）、`369e61d`（AI 追色 2.0）、`19d7397`（滤镜预设入口）
- 结论：四项功能全部**真实执行**（无假 UI）；其中「智能调色」为确定性统计建议、「AI 追色 2.0」为 LAB 统计匹配而非生成式模型，报告如实标注。人工视觉盲评**未进行**。

## 1. 智能调色（第 8 项 → Partial）

- 后端 `src-tauri/src/image_engine/color_suggest.rs`：对 1600px 预览采样（上限 20 万像素），统计亮度分位数 p01/p50/p99、均值 RGB、平均饱和度，输出
  - 曝光（目标中位亮度 0.46）
  - 对比（目标动态范围 0.85）
  - 高光/阴影（端点回收/恢复，钳制 ±40 内）
  - 白场/黑场（端点归一）
  - 色温/色调（红-蓝色偏与绿-品红偏）
  - 自然饱和度（低饱和时小幅提升）
  - 每条建议附带人话原因（`notes`）
- 命令 `suggest_color_adjustments(path)`；前端 `SmartColorPanel`「智能建议」按钮把建议填入统一 `EditParams`（可继续手动微调，支持撤销）。
- 单测 4 passed（曝光方向、暗部提亮、对比、暖色偏建议冷色温）。
- 限制：这是**统计分析**，不是语义理解；对人工加光、局部光源、创意色彩的照片可能给出保守或反向建议，因此只作为起点，不做自动应用。

## 2. 局部调色（第 9 项 → Partial）

- 引擎沿用阶段 1 的 `ai_engine/local_adjust`（与修图管线共用 `GradePlan`），新增 `layers.rs`：
  - 五类选区：画笔（笔触）、线性渐变、径向渐变、主体、背景
  - 主体/背景复用**本地手动主体选区**（`SubjectMaskParams`），不使用未授权分割模型；选区缺失时如实跳过并返回原因
  - **UI 已打通**（本轮修复）：左侧「人像美化 → 主体选区」面板可手绘/擦除/前景背景标记、调羽化/扩张/平滑/发丝辅助，画布实时显示红色遮罩或黑白视图；局部调色的主体/背景图层直接消费该选区
  - **修复真实 bug**：`LocalMaskKind::Background` 之前对 `MaskBuffer::from(&subject_mask)` 直接 `invert()`，而 `from` 会裁剪到主体 bbox，导致「背景」实际只反选主体框内区域（背景像素几乎不动）。改为全画布 alpha 反选；`tests/local_adjust_subject.rs` 用「主体内/外左右两侧」采样断言逐字节隔离
  - 每个图层独立强度/羽化/反选/透明度；最多 12 层
- 参数 `EditParams.localAdjustLayers`（serde 默认，旧项目文件兼容）；管线在暗角之后、编码之前插入 0.92「局部调整」阶段；`RenderResult.localAdjust` 返回每层执行明细。
- 前端 `LocalAdjustPanel`：五类选区 tab、七项滑杆、图层列表（启停/删除）、画笔画布。
- 测试 `tests/local_adjust_layers.rs` 7 passed（线性只改一侧、径向只改中心、画笔只改涂抹区、主体缺失跳过、透明度线性、camelCase）。
- 取证（本轮补）：`tests/stage5_evidence.rs` 新增 `subject_background_local_adjust_on_real_photo` —— 真实人像上围绕人脸手绘头肩选区，主体 +11 曝光 / 背景 −20 曝光，逐像素断言主体区平均亮度上升、背景区下降（主体区 +0.1、背景区 −0.1，归一化亮度），并输出
  - `local_subject_background_<photo>_orig_vs_local.png`（440px 裁切 2 联）
  - `local_subject_background_<photo>_overview.png`（整图 2 联）
  - `local_subject_background_<photo>_diff_x6.png`（差异图 ×6，核对「只改了选区」）
  - `local_subject_background_<photo>_mask.png`（羽化后的选区形状）
- **修复羽化不足**：`segmentation/refinement.rs` 的手动蒙版羽化上限原为短边 2%（1600px 图上最多约 21px），主体/背景做不同曝光时交界出现肉眼可见的硬边；改为短边 6%，并新增单测 `feather_widens_soft_edge_band`（羽化 0 无软边带、羽化 80 软边带显著变宽）。
- 限制：主体/背景依赖用户手动涂抹的主体选区；渐变方向/形态由参数决定，没有「自动识别天空/人物」的语义选区。

## 3. AI 追色 2.0（第 10 项 → Partial）

- 后端 `src-tauri/src/ai_engine/color_match/mod.rs`：
  - sRGB ↔ CIE-Lab（D65）；对源图与参考图采样（各 ≤10 万点）统计 L/a/b 均值与标准差
  - `dest = (src − μs) / σs · σr + μr`，位移限幅 L ±0.16、a/b ±0.14
  - **肤色保护**：有可用人脸时构建皮肤蒙版，alpha>0.25 区域色度降权 45–55%
  - **高光保护**：`smoothstep(0.90, 0.995, luma)` 降权 85–92%
  - 光影迁移强度独立于色彩强度（`light_transfer`）
- 命令 `import_color_reference(data_url)`：前端读文件 → 后端校验（≤48MB、长边 ≤2560）→ 落盘应用数据目录 → `EditParams` 只存路径。
- 前端 `SmartColorPanel`「AI 追色 2.0」卡片：选择参考图、启用开关、强度/光影迁移滑杆、肤色/高光保护开关。
- 测试：单元 4 passed（暖参考拉暖、0 强度恒等、高光保护、肤色保护）；集成 `tests/color_match_pipeline.rs` 5 passed（真实照片参考生效、参考缺失警告且逐字节不变、0 强度恒等、camelCase）。
- 真实照片对比：`docs/assets/ai_suite/stage5/rainer_warm_smile_colormatch.png`、`cheroot_dusk_colormatch.png`（左原图/右追色；由 `tests/color_match_visuals.rs` 生成）。实测 rainer：applied 54 万像素、采样 2.16 万点、源 LAB 均值 [0.658, 0.080, 0.113] → 目标 [0.564, 0.027, −0.045]（参考图为中性冷调），画面明显去暖但保留高光。
- 限制：这是**统计匹配**，不做语义分层（天空/皮肤/主体没有各自独立匹配）；极端参考图会被限幅，效果偏保守；肤色保护依赖人脸检测，多人合影只保护检测到的脸。

## 4. 滤镜预设（第 11 项 → Partial/Verified）

- 后端此前已实现但前端不可达，本阶段恢复入口：
  - 14 个内置预设（自然通透、柔光人像、精修人像、胶片、电影感、夜景、黑白……），每个带说明/适用/不适用
  - 自定义预设保存/重命名/删除/复制/导入/导出（JSON）
  - **缩略图来自当前照片的真实渲染**（`preset_previews`，240px，同一管线）
  - 预设只保存调色子集，不含人脸身份/蒙版/路径，旧项目兼容
- 前端：新增「滤镜预设」入口渲染 `PresetPanel`（分类 tab、缩略图、应用、保存当前为预设、导入导出）。
- 测试：预设模块单测 `>=12 个内置预设且参数互不雷同`、`不含对象数据`；`cargo test --lib` 693 passed。
- 限制：预设缩略图为当前照片的 240px 真实渲染（不是固定样张库）；UI 未做人工点检（无真人盲评）。
- **真实照片样张**（任务书「预设必须有真实照片样张」）：`src-tauri/tests/stage5_evidence.rs` 用两张真人照（`normal-frontal-01-rainer`、`normal-frontal-15-beer`）× 9 款内置预设渲染 18 张「原图 | 预设」2 联图，输出到 `docs/assets/ai_suite/stage5/preset_<key>_<photo>_orig_vs_preset.png`；warnings 全为 0（预设中的美肤模板均成功匹配到人脸）。

## 5. 统一管线与一致性

- 所有阶段都在 `image_engine/pipeline.rs` 的同一管线内，预览（`Preview{max_edge:1800}`）与导出（`Export`）共用；阶段顺序：修复 → 人物/身材 → 美肤 → 补光 → 天空 → AI 追色 → 局部调整 → 暗角/细节 → 编码。
- 预览与导出的分辨率敏感参数已按图像宽度归一（阶段 1 修复的 clamp 放宽），但仍存在 1600px 标定的质量指标差异，详见阶段 1/3 报告。

## 6. 功能矩阵更新（`docs/AI_SUITE_V1_AUDIT.md`）

| # | 功能 | 阶段 5 后状态 | 说明 |
|---|------|--------------|------|
| 8 | 智能调色 | Partial | 专业影调/色彩/HSL 全参数真实生效 + 统计式「智能建议」；非语义 AI |
| 9 | 局部调色 | Partial | 五类选区真实执行；主体/背景需手动主体蒙版 |
| 10 | AI 追色 2.0 | Partial | LAB 统计匹配 + 肤色/高光保护；非生成式模型、非语义分层 |
| 11 | 滤镜预设 | Partial（后端 Verified） | 14 内置预设 + 自定义管理 + 真实渲染缩略图；UI 未人工点检 |

## 7. 测试与回归

- `cargo test --lib`：693 passed / 3 ignored
- 新增集成测试：`local_adjust_layers` 7、`local_adjust_subject` 5、`color_match_pipeline` 5、`color_match_visuals` 1、`stage5_evidence` 5（预设 18 张/智能调色/三类局部/主体+背景局部/分屏+差异图，约 220s）
- 前端 `pnpm exec tsc --noEmit` 通过；`npx vitest run` 191 passed / 1 skipped
- 未做：人工视觉盲评（必须真人完成）；对比图为 440px 裁切、1:1 像素对照，未做 100% 屏幕像素级逐点核验。

## 8. 未解决与下一步

- 智能调色/追色均为统计方法，不具备语义理解；要真正做到「AI 调色」需引入许可明确的模型（目前网络受限、许可待核验）。
- 阶段 6（工作流）：批量处理、前后对比、参数复制、预设管理、性能优化。
