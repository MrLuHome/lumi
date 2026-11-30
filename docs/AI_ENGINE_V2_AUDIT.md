# AI_ENGINE_V2 · 阶段 0 审计与技术基线报告

**项目：** LUMI RETOUCH
**任务代号：** LUMI AI PORTRAIT ENGINE V2
**审计对象：** 分支 `main`，HEAD `20adf0b`（2026-11-30 19:11:47）
**工作区：** 除本次新增的审计测试与报告外无改动
**审计性质：** 只读审计 + 新增可重复基线测试；未改动任何生产代码
**日期：** 2026-11-30

> 本报告所有结论均基于**当前 HEAD 的实测**，不使用历史审计结论作为事实依据。
> 关键结论附 file:line、实测数值或渲染产物路径。凡未验证的推断均标注「推测」。

---

## 〇、执行摘要

用一句话概括当前状态：

> **引擎骨架是专业的，感知层是缺失的，质量控制是不可信的。**

三条最关键的实测证据：

1. **「美颜」的实际视觉改善主要来自「提亮/肤色」，不是磨皮和祛痘。**
   分阶段实测（3 张真实照片、同一皮肤蒙版）：肤色阶段皮肤区 Δ=0.054~0.065，磨皮阶段只有 0.023~0.028，**祛痘阶段仅 0.0003（修复 26~30 个像素）**，眼周阶段 0.001~0.002。
   而磨皮阶段把皮肤高频纹理抹掉了 **50%**（keep=0.47~0.50）——**代价最大的阶段，产出最小的可见改善。**

2. **「瘦脸」被质量门反复腰斩，且档位越高压得越狠。**
   实测 applied_scale：自然 0.750 / 精致 0.562 / 高级 0.562（侧脸高级仅 0.422）。
   真实最大位移只有脸宽的 **3.6%~4.9%**，整图平均变化 **≈0.0000**（四舍五入后为 0）。
   质量门的失败原因被日志掩盖：日志只打印「拉伸 1.33×」（阈值 1.80，未超标），实际触发的是**三角形面积压缩低于下限 0.52**，而该数值从未被打印。

3. **推理被重复执行，且没有任何蒙版缓存。**
   一次 1600px 预览渲染 = 2101 ms，其中**皮肤 ONNX 推理占 1878 ms（89%）**，而真正的磨皮算子只有 223 ms。拖动任一滑块都会重跑一次完整分割。（debug 构建实测，见 §7.6）

同时必须承认：**这个代码库的工程诚实度很高**——多处主动写明「不伪造」「无已验证权重」。这不是缺陷，反而是我们判断能力边界的可靠依据。

---

## 一、当前架构图

```
┌──────────────────────────── 前端 React 19 + Zustand ────────────────────────────┐
│  App.tsx ── TopBar / LibraryRail / CanvasStage / StatusBar                        │
│  右栏（当前唯一可达编辑入口）：                                                     │
│    slim/OneClickPanel   一键精修（natural/refined/advanced）                       │
│    slim/ManualPanel     手动八项（六项美肤 + 瘦脸 + 瘦身）                          │
│    slim/AdvancedSettings 画笔 / 修复点 / 旧调整清理 / 导出设置                       │
│  state/editorStore.ts  300 个成员（参数、历史、每照片状态、渲染状态）                 │
│  state/slim.ts         ITEM_PROFILE → BeautyParams 映射、一键计划合成               │
│  lib/backend.ts        86 个 IPC wrapper                                          │
└───────────────────────────────────┬──────────────────────────────────────────────┘
                                    │ Tauri invoke（85 个命令，约 57 个前端不可达）
┌───────────────────────────────────▼──────────────────────────────────────────────┐
│                        Rust 后端（src-tauri，49,323 行）                            │
│                                                                                   │
│  commands/render.rs    render_preview / export_image                              │
│    └─ state::ImageCache（LRU + 1GB 预算）  └─ RenderCache（160MB 预览缓存）          │
│                                                                                   │
│  image_engine/pipeline.rs::render_with_report  ← 唯一渲染真源                       │
│    ① params.is_neutral() → 直接返回原图                                            │
│    ② 人物蒙版（body/background/subjectMask）                                        │
│    ③ body::apply_body        ④ background::apply_background                        │
│    ⑤ apply_beauty（逐脸）                                                          │
│         build_skin_mask ──► ONNX Selfie Multiclass 256×256（每次渲染重跑）           │
│           ├─ blemish::repair_blemishes                                             │
│           ├─ skin_engine::run_skin_retouch（双边网格 + 频率分离 + 纹理保护 + 融合）    │
│           ├─ tone（肤色）                                                          │
│           └─ eyes（眼周）                                                          │
│    ⑥ face_reshape::apply_face_reshape（warp_mesh + 质量门 stabilize）               │
│    ⑦ grade::GradePlan（hsl / curves / lut / 基础影调）                              │
│    ⑧ clarity → sharpness → grain → vignette                                        │
│    ⑨ 编码 JPEG/PNG data URL                                                        │
│                                                                                   │
│  感知与模型：                                                                       │
│    ai/face.rs + ai_engine/model_registry（SHA256 + 许可闸门）                       │
│      └─ YuNet 2023mar (228 KB) ── 5 点关键点检测                                   │
│    ai_engine/skin_segmentation/onnx.rs                                             │
│      └─ MediaPipe Selfie Multiclass (16 MB) ── 0背景/1头发/2身体皮肤/3脸皮肤/4衣服/5其他 │
│    ai_engine/segmentation/manual.rs  ← 人物蒙版 = 纯手绘笔触，无模型                  │
│    ai_engine/body/analysis.rs        ← 人体结构 = alpha 轮廓推导，pose 未启用         │
└───────────────────────────────────────────────────────────────────────────────────┘
```

**模型数量：2 个。**（任务书 Phase A 要求的 Face Landmarker / BiSeNet Face Parsing / Pose / 人体分割 均**不存在**。）

---

## 二、当前已有模型清单与真实加载状态

| # | 模型 | 文件 | 大小 | 登记的 SHA256 | 真实加载状态 | 实际使用位置 |
|---|---|---|---|---|---|---|
| 1 | YuNet 2023mar（人脸检测 + 5 点） | `resources/models/yunet/face_detection_yunet_2023mar.onnx` | 228 KB | `8f2383e4…52fa4`（MIT） | ✅ **真实加载并推理** | `ai/face.rs` → `commands/faces.rs::detect_faces` → `FaceRepository`；被 `pipeline` 通过 `FaceFrame` 使用 |
| 2 | MediaPipe Selfie Multiclass 256×256（皮肤语义分割） | `resources/models/skin/selfie_multiclass_256x256.onnx` | 16 MB | `485774fe…07587`（Apache-2.0，**训练数据许可 Unverified**） | ✅ **真实加载并推理**（含 SHA256 校验 + tract 编译 + plan 缓存） | `ai_engine/skin_segmentation/onnx.rs` → `build_skin_mask` → 每次渲染逐脸调用 |
| — | 人脸密集关键点（478 点） | 无 | — | — | ❌ **不存在** | `face_reshape` 的 LEVEL 3 门控恒锁死，`dense_landmarks` 恒 false |
| — | 人脸语义解析（BiSeNet 等） | 无 | — | — | ❌ **不存在** | 皮肤区域只能靠 Selfie Multiclass 的二分类皮肤图 + 几何椭圆兜底 |
| — | 人体姿态（Pose） | 无 | — | — | ❌ **不存在** | `body/analysis.rs:123` 硬编码 `pose_model_available: false` |
| — | 人体/人像分割 | 无 | — | — | ❌ **不存在**（登记表刻意留空） | `segmentation/manual.rs`：人物蒙版 100% 由用户手绘笔触生成 |
| — | 衣服分割 / 保护 | 无 | — | — | ❌ **不存在** | `body/analysis.rs:74` 注释「无分割模型时为空」；`:271` 运行时写入 note「衣服保护区为空：无已验证分割权重，不伪造」 |

**逐条核实方式**：`find src-tauri/resources -type f` 只有 2 个 ONNX；`model_registry/builtin.rs` 只登记 2 条；`cargo test --test one_click_regression` 断言 `model::status(None).available == true` 且 `onnx::last_failure().is_none()`（本次基线测试中皮肤蒙版输出眼/鼻为黑洞、脸缘贴合轮廓，证明走的是模型分支而非几何兜底）。

### 2.1 模型加载机制（现状良好，可保留）

- SHA256 流式校验在真正加载时执行一次（`onnx.rs:132-137`），不放在状态查询里。
- tract 编译后的 plan 用 `OnceLock` 缓存（`onnx.rs:44`），不重复编译。
- 失败原因写入 `LAST_FAILURE`，UI 可查（`skinModelStatus`）。
- 加载失败时**静默回退几何蒙版**（`mod.rs:78-87`）——这是效果不稳的隐患之一（见 §7.5）。

---

## 三、每项功能的真实执行路径

| 功能 | 真实执行路径 | 是否进入渲染 | 验证状态 |
|---|---|---|---|
| 人脸检测 | `detect_faces` → YuNet → `FaceRepository`（按路径缓存） | ✅ | **已实现且已验证** |
| 人脸稠密关键点 | ❌ 无模型；`face_mesh.rs` 用 5 点 + 几何模板生成 235 控制点 | ✅ 但基于 5 点 | **只有接口/门控**（实测 `source="yunet-5"`, `dense_landmarks=false`） |
| 皮肤蒙版 | `build_skin_mask` → ONNX 256×256 → 上采样到脸部 bbox → `finalize_mask` 羽化 | ✅ | **已实现且已验证**（但有缺陷，见 §7.3） |
| 人物蒙版 | `build_subject_mask` → `manual::build_manual_mask`（**仅用户笔触**）→ 可选 `hair::apply_hair_detail` | ✅ | **已实现但依赖手工**（无自动分割） |
| 人体结构 | `analyze_body(alpha, w, h, faces)` → 由 alpha 轮廓推 13 个「姿态关键点」 | ✅ | **已实现但为轮廓近似**（`source: "silhouette"`, `pose_model_available: false`） |
| 磨皮 | `skin_engine::run_skin_retouch`：双边网格 splat + 频率分离 + 纹理保护 + 融合 | ✅ | **已实现且已验证**（有过度平滑问题） |
| 祛痘 | `blemish::repair_blemishes` | ✅ 但近乎无效 | **已实现但未充分验证**（实测 26~30 px） |
| 肤色 | tone 阶段（LAB / 线性化处理） | ✅ | **已实现且已验证**（是可见改善的主要来源） |
| 眼周 | `eyes.rs` | ✅ 但近乎无效 | **已实现但未充分验证**（Δ=0.001~0.002） |
| 瘦脸 | `plan_face_slim` → `FaceReshape` → `apply_face_reshape` → `warp::warp_mesh` + `quality::stabilize` | ✅ | **已实现但效果被质量门压制**（实测 applied_scale 0.42~0.75） |
| 瘦身 | `plan_body_slim` → `body::apply_body`（依赖手绘人物蒙版） | ✅ | **已实现但不可独立验证**（无全身素材、无自动分割） |
| 背景替换 | `background::apply_background` | ✅ | **已实现但 UI 不可达** |
| HSL / 曲线 / LUT | `grade::GradePlan` | ✅ | **已实现但 UI 不可达**（僵尸参数，仅旧项目文件可携带） |
| 局部修复（Inpainting/LaMa） | ❌ | — | **尚未实现** |
| Face Parsing（五官分区） | ❌ | — | **尚未实现** |

---

## 四、能力状态矩阵（任务书 §3.2 要求的口径）

### ✅ 已实现且已验证

- YuNet 人脸检测（真实模型 + SHA 校验 + 缓存）
- Selfie Multiclass 皮肤语义分割（真实 ONNX 推理，实测眼/鼻被正确排除）
- 双边网格 + 频率分离磨皮核心（S1 重写，有 587 个 lib 测试覆盖）
- 肤色/影调处理（tone + grade）
- 非破坏编辑 + 撤销/重做 + 项目持久化（changeset + revision 冲突保护）
- 原子导出（临时文件 + rename，拒绝覆盖原图）
- 预览/导出同一管线

### ⚠️ 已实现但未充分验证

- **祛痘**：实测只修复 26~30 像素，对真实痘印几乎无感知
- **眼周**：Δ=0.001~0.002，肉眼不可见
- **瘦脸**：真实位移 3.6%~4.9%，且被质量门腰斩、档位倒挂
- **瘦身**：完全依赖手绘蒙版，无全身素材可验证
- **质量控制**：`over_smooth_risk` 在实测中**恒为 0.000**，而同期高频纹理被抹掉 50% —— 评估器不可信
- G16 验收：只断言「三角未翻转 + 变化比例在区间」，**不证明视觉质量**

### 🔲 只有接口 / 模型登记 / 门控

- **LEVEL 3 稠密关键点**：`face_reshape` 的 `level3_gate` 恒 locked，`push_dense_points` 调用次数为 0
- 模型注册表 `Registry` / `snapshot` / `model_status` 命令（前端零调用）
- GPU 引擎（`src/gpu/`，从未被 pipeline 调用）

### ❌ 尚未实现

- 人脸 478 点密集关键点（Face Landmarker）
- 人脸语义解析（BiSeNet Face Parsing）——无法把额头/脸颊/鼻子/嘴唇分区独立处理
- 人体姿态（Pose）
- 自动人像/人体分割（人物蒙版只能手绘）
- 衣服分割与保护
- 密集关键点驱动的面部网格（当前是 5 点 + 几何模板）
- MLS / ARAP 局部变形（当前是三角网格 warp）
- Dodge & Burn
- 局部 Inpainting
- 真实照片人工评分体系

---

## 五、已有算法的优缺点

| 模块 | 优点 | 缺点 |
|---|---|---|
| `skin_engine`（双边网格 + 频率分离） | 结构专业：splat→blur→slice→频率分离→纹理保护→融合，质量指标齐全；有 587 测试 | **过度平滑**（高频 keep 0.42~0.50）；无五官分区，眼线/眉毛在皮肤蒙版内会被一起抹；`over_smooth_risk` 与实际脱节 |
| `blemish` | 有跳过原因、有置信度、不硬修 | **检出率极低**（26~30 px）；对 cosplay 浓妆/痘印几乎无响应 |
| `tone` | 是当前唯一产生可见改善的阶段；高频保留 0.91~0.94 | 容易被当成「美颜」的全部；本质是整体提亮/校色，不解决皮肤质地 |
| `warp_mesh` | 有 pristine 快照防自污染（S1.2.2 修复）、双线性采样、边界 clamp | 网格来自 5 点几何模板；无 MLS/ARAP；质量门降权策略导致档位倒挂 |
| `quality::stabilize` | 有翻转/面积/位移三重检查、最多 9 次回退 | **日志只报拉伸不报面积压缩**，掩盖真实失败原因；0.75 步进太粗 |
| `analyze_body` | 诚实标注 `silhouette` 来源、不伪造骨架 | 无姿态模型、无衣服保护、依赖手绘 alpha |
| `model_registry` | SHA256 + 许可闸门 + 契约校验，工程规范 | Registry/snapshot 层无消费者 |
| 管线 | 单一真源、非破坏、可取消、有进度 | 进度值非单调（见 §7.7）；蒙版无缓存 |

---

## 六、可以复用的模块（Phase A/B/C 直接站在上面）

1. **模型接入基础设施**：`model_registry`（SHA/许可/契约）+ `onnx.rs`（加载、编译缓存、失败记录）、`inference/`（TensorSpec、后端抽象）。**接新模型不需要重造轮子。**
2. **`Image16` + 缓冲区工具**：16-bit 内部表示、`fit_within`、ROI、`ensure_reasonable_size`。
3. **渲染管线骨架**：`render_with_report` 的取消令牌、进度回调、`PipelineReport` 结构。
4. **非破坏编辑与持久化**：`EditParams` / changeset / revision / 原子保存。Phase A 的感知结果应按同样思路做**派生缓存**而非改参数结构。
5. **磨皮核心 `skin_engine`**：双边网格/频率分离/纹理保护的数学骨架可保留，需要的是**更好的蒙版 + 更准的保护权重 + 质量阈值重标定**，而不是推倒重写。
6. **`FaceFrame` / `FaceGeometry` / `FaceRepository`**：坐标系与缓存机制可复用，Phase A 只需扩展字段容纳密集关键点。
7. **诊断测试脚手架**：`s1_2_diagnostics.rs`、`one_click_regression.rs` 的「缺素材即 panic，不静默假绿」约定值得沿用。
8. **`CancelToken` + 进度 + 超时隔离（`probe.rs` 子进程）**。

---

## 七、核心问题与根因（附实测证据）

### 7.1 【P0】「美颜效果不明显」——真因：可见改善几乎全部来自提亮，磨皮/祛痘没有产出

**实测**（同一张图、同一蒙版，只开一个阶段；`docs/assets/v2_audit/stage_baseline.json`）：

| 阶段 | 皮肤区平均 \|ΔRGB\| | 高频保留 | 说明 |
|---|---|---|---|
| 仅磨皮（smooth=72/tex=55/detail=28） | 0.0233 ~ 0.0281 | 0.467 ~ 0.504 | 抹掉一半纹理，颜色只变 2.3~2.8% |
| 仅祛痘（blemish=90/spots=60/blackheads=35） | **0.0003 ~ 0.0004** | 0.990 | 修复 26~30 像素 ≈ 无 |
| 仅肤色（whitening=50/toneEven=65/dullness=45/redness=40） | **0.0537 ~ 0.0648** | 0.909 ~ 0.943 | **唯一可见的阶段** |
| 仅眼周 | 0.0010 ~ 0.0018 | 0.965 ~ 0.981 | 不可见 |
| 全开（高级） | 0.0547 ~ 0.0680 | 0.419 ~ 0.441 | ≈ 肤色阶段 + 磨皮的纹理损失 |

**根因链**：
1. `tone` 阶段贡献了几乎全部可见变化 → 用户感知到的「修图」= 提亮。
2. `blemish` 检出/修复量级只有几十像素（`blemishRepaired` 5~37），对真实痘印无效。
3. `skin_engine` 付出的代价（高频 −50%）与产出（均值 −2.5%）严重不匹配。
4. 默认档位是**自然档**（`defaultOneClick`：`mode="natural"`, `strength=100`），其 `skinSmooth` 只有 **31.99~33.37**（满档剖面 70 × 0.45 × severity）。

**结论**：不是「滤镜参数不够大」，而是**磨皮与祛痘这两个真正决定皮肤质感的阶段本身不产生有效产出**。加大参数只会让「提亮更明显 + 更糊」。

### 7.2 【P0】「磨皮缺乏真实质感」——真因：无五官分区 + 过度平滑 + 质量评估器失效

**实测证据**：

| 项 | 数值 | 判读 |
|---|---|---|
| 自然档高频保留 | 0.474 ~ 0.502 | 默认档位就已抹掉约 50% 皮肤纹理 |
| 眼/鼻处蒙版权重 | **0.00 / 0.00** | ✅ 眼鼻被正确排除 |
| **嘴（嘴角）蒙版权重** | **0.75 ~ 0.89** | ⚠️ 唇部区域几乎被当皮肤处理 |
| `over_smooth_risk` | **0.000（全部样本全部档位）** | ❌ 纹理掉一半却报「零风险」——评估器失效 |

**视觉证据**：`docs/assets/v2_audit/acne_crop_original.png` vs `acne_crop_advanced.png`
—— 黑色眼线（位于上眼睑，落在皮肤蒙版内）被明显磨淡，眉毛边界软化，唇部质感改变。

**根因链**：
1. 皮肤蒙版只有「皮肤/非皮肤」二分类（Selfie Multiclass 语义 0/1/2/3/4/5，但下游只取皮肤通道），**没有五官分区**，睫毛、眼线、眉毛、唇纹只要落在皮肤像素上就一起被平滑。
2. 蒙版来自 **256×256** 推理再上采样（`onnx.rs:35 INPUT_SIDE=256`），边缘精度不足以区分眼睑/唇线这种细结构。
3. 双边网格的「纹理保护」参数在默认档位反而高于平滑参数（natural: texture 53.9 vs smooth 32.0），但因二者作用于不同项，**没有形成「平滑强、保护也强」的合力**，实际表现是「纹理掉了、改善没出来」。
4. `over_smooth_risk` 恒 0 说明质量评估的输入或阈值有问题，无法作为自动降强度的依据（§7.8）。

### 7.3 【P0】「瘦脸不自然/无效果」——真因：5 点模板网格 + 质量门腰斩 + 档位倒挂

**实测**（`docs/assets/v2_audit/stage_baseline.json`）：

| 样本 | 档位 | 控制点 | 三角 | 翻转 | 最大位移比 | **实际 applied_scale** | 降级 | dense | 整图平均Δ |
|---|---|---|---|---|---|---|---|---|---|
| acne | natural | 235 | 444 | 0 | 0.039 | **0.750** | true | false | 0.0000 |
| acne | refined | 235 | 444 | 0 | 0.040 | **0.562** | true | false | 0.0000 |
| acne | advanced | 235 | 444 | 0 | 0.049 | **0.562** | true | false | 0.0000 |
| side_face | natural | 235 | 444 | 0 | 0.039 | **0.750** | true | false | 0.0000 |
| side_face | advanced | 235 | 444 | 0 | 0.036 | **0.422** | true | false | 0.0000 |

**根因链**：
1. **没有密集关键点**：`source="yunet-5"`、`dense_landmarks=false`。235 个控制点全部由 5 点 + 几何模板推导，无法对应真实颧骨/下颌角。
2. **质量门反复降权**：每次校验失败 `scale *= 0.75`（`quality.rs:78`），0.75/0.5625/0.4219 正是实测值。
3. **失败原因被掩盖**：日志只打印 `拉伸 {max_ratio}×`（实测 1.33~2.11，阈值 `MAX_AREA_RATIO=1.80`），而自然档 1.33 根本没超拉伸阈值——真正失败的是 `min_ratio < MIN_AREA_RATIO(0.52)`（三角形被压扁），**该数值从不打印**。
4. **档位倒挂**：参数越强 → 模板网格压缩越狠 → 触发更多次降权 → advanced(0.562) 的实际强度反而低于 natural(0.750)。三档最终位移只差 0.039 vs 0.049（26%），远小于参数 2.2 倍的差距。
5. **整图平均Δ=0.0000**：瘦脸在 1600px 上四舍五入后等于「什么都没做」。

### 7.4 【P1】「瘦身扭曲背景」——真因：无自动人像分割、无姿态、无衣服保护

**实测证据（代码自述，非推测）**：
- `segmentation/mod.rs:148`：人物蒙版 = `manual::build_manual_mask`，**只有用户手绘笔触**，无任何模型推理。
- `body/analysis.rs:123`：`pose_model_available: false`，结构来源恒为 `"silhouette"`。
- `body/analysis.rs:74`：「衣服保护：无分割模型时为空」；`:271` 运行时写入「衣服保护区为空：无已验证分割权重，不伪造」。
- `body/ai_slim.rs:115`：「轮廓级瘦身，非姿态模型驱动」。

**根因链**：
1. 背景保护依赖「前景/背景分离」，而分离质量 = 手绘笔触精度 → 笔触外的背景会被一起形变。
2. 没有姿态关键点 → 腰部/胯部/腿部位置全靠 alpha 轮廓的水平投影推测，姿态一变就错。
3. 没有衣服蒙版 → 衣服边缘（衣摆、袖口）跟着身体一起弯。
4. **当前无全身/半身测试素材**（`beauty-validation/` 48 张全为 40MP 头肩人像），该项**无法在本仓库内验证**。

### 7.5 【P1】模型失败时静默回退几何蒙版

`skin_segmentation/mod.rs:78-87`：ONNX 失败 → `eprintln!` → 回退 `build_mask_from_geometry`（椭圆渐变）。UI 上**没有任何提示**，用户只会觉得「这次修得不一样」。
这是「不同照片效果缺乏稳定性」的直接技术原因之一。

### 7.6 【P0-性能】每次渲染重复执行 ONNX 推理，无可复用蒙版

**实测**（`v2_phase0_timing`，debug 构建，1600px 预览，单脸，40MP 原图）：

| 阶段 | 耗时 |
|---|---|
| 解码 40MP JPEG | 8,940 ms |
| YuNet 人脸检测 | 1,575 ms |
| **皮肤 ONNX 推理（冷，含 plan 编译）** | **3,467 ms** |
| **皮肤 ONNX 推理（热）** | **1,878 ms** |
| 整条 `render_with_report` | 2,101 ms |
| 其中真正的磨皮算子 | ≈ 223 ms |
| 蒙版覆盖率 | 46.5% |

**根因**：`pipeline.rs:314` 的 `build_skin_mask` 在每次渲染内联调用，`skin_segmentation` 内**没有任何蒙版缓存**（plan 有缓存，推理结果没有）。
**后果**：拖动滑块 = 每帧重跑 1.9s 推理。→ **不可能实时预览**，也会让所有「准实时」承诺落空。

> 注：以上为 debug 构建。release 会显著更快，但**结构性重复推理问题与构建类型无关**。Phase A 必须补 release 基准。

### 7.7 【P1】渲染进度条会回退

`pipeline.rs` 中：身材 0.10（`:144`）→ 背景 0.18（`:175`）→ **美肤 0.06（`:199/202`）** → 塑形 0.38 → 调色 0.42。
当同时启用身材/背景与美肤时，进度会从 0.18 跳回 0.06，UI 进度条倒退。
（因为美肤代码块物理位置在后，但进度常量按「美肤最先」写。）

### 7.8 【P0】质量控制不可信

- `over_smooth_risk` 在 18 次实测中**全部为 0.000**，同期高频纹理损失 50%+。
- `protected_leak` 同样为 0。
- 现有测试的唯一「质量」断言是 `skin_keep_ratio < 0.88` 与 `skin_mean_delta > 0.01`（`one_click_regression.rs:179-186`）——**只证明「有变化」，不证明「变好」**，正是任务书点名要废弃的做法。
- G16 只断言「三角未翻转 + 变化比例 ∈ (0,0.5)」。

---

## 八、测试基线（本阶段建立的资产）

### 8.1 新增可重复基线（3 个文件，均为只读 + 输出到 gitignore 目录）

| 文件 | 作用 | 运行 |
|---|---|---|
| `src-tauri/tests/v2_phase0_baseline.rs` | 6 张真实照片 × 3 档位：实测皮肤 Δ、高频保留、蒙版覆盖率、五官处蒙版权重、过磨风险；输出原图/三档/差异热力图/放大裁剪 | `cargo test --test v2_phase0_baseline -- --nocapture` |
| `src-tauri/tests/v2_phase0_stage.rs` | 3 张照片：分阶段贡献（磨皮/祛痘/肤色/眼周/全开）+ 瘦脸三档（控制点/翻转/位移比/降权/日志） | `cargo test --test v2_phase0_stage -- --nocapture` |
| `src-tauri/tests/v2_phase0_timing.rs` | 端到端分段耗时 | `cargo test --test v2_phase0_timing -- --nocapture` |

**产物**：`docs/assets/v2_audit/`（64 MB，已 gitignore）
- `beauty_baseline.json` / `stage_baseline.json` —— 数值基线
- `{sample}_{original,natural,refined,advanced}.png` —— 逐档结果
- `{sample}_{natural,refined,advanced}_diff.png` —— 差异热力图（×8 增益）
- `{sample}_crop_{original,advanced}.png` —— 256px 放大对比
- `{sample}_skinmask.png` —— 皮肤蒙版可视化
- `{sample}_slim_{natural,refined,advanced}.png` —— 瘦脸结果

**基线约定**：缺素材即 panic（不静默跳过），保证「绿 = 真的跑了」。

### 8.2 现有测试运行结果（回归基线）

| 套件 | 结果 |
|---|---|
| `cargo test --lib` | **587 passed, 0 failed, 3 ignored** |
| `pnpm test`（vitest） | **135 passed, 1 skipped** |
| `npx tsc --noEmit` | 通过 |
| `cargo check`（默认 / --no-default-features） | 通过，0 error |

### 8.3 素材覆盖缺口（任务书 §12.1 要求 vs 现状）

| 要求 | 现状 |
|---|---|
| ≥50 张真实人像 | 16 张原始（48 个文件含派生图），6 类场景 |
| 不同脸型/肤色/年龄/光照/清晰度 | 部分覆盖（06-side-face / 05-lighting / 04-skin-tone 等） |
| 正脸 / 侧脸 | ✅ 有 |
| **半身照 / 全身照** | ❌ **无**（全部 7728×5152 头肩构图） |
| **多人合照** | ❌ **无** |
| 不同服装 / 不同背景 | 部分 |
| 人工评分记录 | ❌ 无 |

→ **Phase D（瘦身）在补齐素材前无法验收；Phase C 的多人脸分支无法验证。**

---

## 九、必须重构 / 需要新增的模块

| 优先级 | 模块 | 现状 | 目标 |
|---|---|---|---|
| P0 | 人脸密集关键点 Provider | 无（5 点模板） | `perception/face_landmark.rs` + 478 点模型（Phase A） |
| P0 | 人脸语义解析 Provider | 无 | `perception/face_parsing.rs`（BiSeNet 等），产出额头/脸颊/眼/眉/唇/发分区（Phase A） |
| P0 | 五官保护蒙版 | 仅眼/鼻为 0，唇 0.75~0.89 | 由 Face Parsing 生成硬保护 + 羽化过渡（Phase A/B） |
| P0 | 蒙版缓存层 | 无（每帧重跑） | 按 (照片, 分辨率, 检测版本) 缓存感知结果，Phase A 必做 |
| P0 | 质量评估器 | `over_smooth_risk` 恒 0 | 重建为多指标（纹理保留/边缘/色偏/连续性）+ 实测标定（Phase E，贯穿） |
| P0 | 祛痘检测 | 26~30 px | 局部瑕疵检测 + 局部修复（Phase B） |
| P0 | 瘦脸网格 | 5 点几何模板 | 密集关键点驱动 + MLS/ARAP 局部变形 + 分区域控制（Phase C） |
| P0 | 瘦脸质量门 | 步进 0.75、日志掩盖真因 | 细化回退 + 报告 min_area/max_area + 保证档位单调（Phase C） |
| P1 | 人体姿态 Provider | 无 | Pose 关键点 + 置信度（Phase D） |
| P1 | 人体/衣服分割 | 纯手绘 + 空保护 | 模型分割 + 衣服保护蒙版（Phase D） |
| P1 | 背景保护锚点 | 依赖手绘 | 结构感知变形 + 背景约束（Phase D） |
| P1 | 进度值 | 非单调 | 修正为单调（可随手修） |
| P2 | GPU / Registry / 死面板 | 无消费者 | 不属本任务书范围，建议另行清理 |

---

## 十、推荐的新架构与实施顺序（Phase A 方案）

### 10.1 目标架构（增量式，不推翻现有骨架）

```
新增：src-tauri/src/ai_engine/perception/
  ├── mod.rs              统一出入口
  ├── face_landmark.rs    FaceLandmarkProvider  → 478 点 + blendshape + 置信度
  ├── face_parsing.rs     FaceParsingProvider   → 分区蒙版（额/颊/眼/眉/唇/发/耳）
  ├── human_parsing.rs    HumanParsingProvider  → 人像/人体/衣服分割
  ├── pose.rs             PoseProvider          → 33 点姿态 + 置信度
  ├── mask.rs             统一 MaskSet 数据结构（分辨率/坐标系/置信度/羽化）
  └── cache.rs            感知结果缓存（key = 照片哈希 + 边长 + provider 版本）

改动（保持 API 兼容）：
  ai_engine/skin_segmentation/  改为「FaceParsing + Selfie Multiclass」融合，输出分区蒙版
  image_engine/pipeline.rs      在 apply_beauty 前取缓存感知结果；进度值单调化
  face_reshape/                 网格来源改为 dense provider；保留 warp 与质量门骨架
  ai_engine/body/               结构来源从 silhouette 升级为 pose（无模型时仍如实降级）
```

**不动的部分**：`Image16`、`render_with_report` 骨架、`EditParams`/changeset/持久化、`model_registry`、导出链、撤销/重做。

### 10.2 Phase A 实施步骤（可直接执行）

| 步 | 任务 | 产出 | 验收 |
|---|---|---|---|
| A0 | **补 release 基准**：`cargo test --release --test v2_phase0_timing`，记录真实性能 | release 基准数字 | 有可比对的 release 基线 |
| A1 | 许可审计：MediaPipe Face Landmarker / BiSeNet / Pose 的**代码+权重+训练数据**三重许可 | `docs/AI_MODEL_LICENSE_AUDIT.md` | 每个模型三列结论：允许/待核验/禁止 |
| A2 | 模型接入：`perception/face_landmark.rs` + 模型登记（SHA/契约/许可） | 可加载并输出 478 点 | 在 6 类真实照片上输出关键点可视化，人工检查正脸/侧脸/低头 |
| A3 | 统一 `MaskSet` + 坐标系规范（全图归一化 / 像素 / ROI） | `perception/mask.rs` | 单测：三种坐标互转不丢精度；缓存 key 稳定 |
| A4 | Face Parsing 接入，输出 6 分区蒙版 | `perception/face_parsing.rs` | 眼/眉/唇/发区在真实照片上被正确分离（输出 PNG 人工检查） |
| A5 | 感知缓存层 | `perception/cache.rs` | 同一照片连续两次渲染，第二次**不再跑 ONNX**（用计时断言） |
| A6 | 接入皮肤蒙版（不启用新算法，只换蒙版来源） | 皮肤蒙版的五官分区 | 回归：现有 587 + 135 测试全绿；`over_smooth_risk` 重新标定 |
| A7 | 感知结果可视化调试工具 | 开发者开关输出各 provider 蒙版 | 可一键导出全部分区蒙版 |

### 10.3 Phase A 明确不做的事

- 不改 UI 布局、不加滑块、不调默认档位（避免「用参数冒充修复」）
- 不动 `slim.ts` 的 ITEM_PROFILE 数值
- 不重写 `skin_engine`
- 不动瘦脸/瘦身算法本身（那是 Phase C/D）

### 10.4 Phase A 的验收口径（预先声明，避免事后自我说服）

1. 478 点在 6 类真实照片上人工检查通过（正脸/侧脸/低头/眼镜/不同肤色/不同光照）。
2. 分区蒙版可视化：眼睛、眉毛、嘴唇、头发**不被判为皮肤**（实测量化：这些区域的皮肤权重 < 0.1）。
3. 感知缓存生效：连续两次渲染的第二次不含 ONNX 推理（计时断言）。
4. 现有全部测试不回归。
5. 输出 `docs/AI_ENGINE_V2_PHASE_A_REPORT.md` + 真实照片对比图。

---

## 十一、需要保留的代码（明确不动）

- `image_engine/buffer.rs`、`decoder.rs`、`export.rs`、`pipeline.rs` 骨架
- `state/editorStore.ts` 的非破坏编辑与撤销；`image_engine/changeset.rs` 的 revision/幂等
- `ai_engine/model_registry/`（SHA + 许可 + 契约闸门）——新模型接入直接复用
- `ai_engine/skin_segmentation/onnx.rs` 的加载与 plan 缓存机制
- `ai_engine/retouch/skin_engine.rs` 的双边网格/频率分离数学（换蒙版即可显著改善）
- `face_reshape/warp.rs` 的 pristine 快照防自污染（S1.2.2 的正确修复）
- `CancelToken`、`RenderCache`、`ImageCache` 的预算控制
- `probe.rs` 子进程隔离（RLIMIT_AS/CPU）
- 诊断测试的「缺素材即 panic」约定

---

## 十二、Git 提交记录

| 项 | 内容 |
|---|---|
| 起始 HEAD | `20adf0b4e919aa292ab3da8a82f0311939108d8f`（main，工作区干净） |
| 本阶段新增 | `docs/LEGACY_AND_HISTORY_AUDIT.md`（上一轮技术债审计，未提交）<br>`src-tauri/tests/v2_phase0_baseline.rs`<br>`src-tauri/tests/v2_phase0_stage.rs`<br>`src-tauri/tests/v2_phase0_timing.rs`<br>`docs/AI_ENGINE_V2_AUDIT.md`（本文件） |
| 生产代码改动 | **无** |
| 产物目录 | `docs/assets/v2_audit/`（gitignore，64 MB） |

> 按任务书「阶段 0 不进行大规模重构、不修改无关代码」的要求，本阶段**只新增测试与文档**。
> 建议提交信息：`docs(v2): 阶段 0 审计与技术基线——真实照片实测定位四大效果根因`

---

## 十三、待决事项（需主理人裁决，Phase A 前必须明确）

1. **模型许可**：MediaPipe Face Landmarker 权重为 Apache-2.0，但训练数据（含人脸数据集）授权未披露；BiSeNet 论文代码多为 MIT/非商用混合，需逐仓库核查。**是否允许以「Unverified + 如实标注」方式随包**（与当前 Selfie Multiclass 同口径）？
2. **测试素材**：需要半身/全身照与多人合照各 ≥10 张（合法授权）。在补齐前，Phase D 无法验收、Phase C 的多人分支无法验证。
3. **祛痘路线**：局部 Inpainting（LaMa 类，需评估许可与体积）还是传统局部修复 + 更强检测？（影响 Phase B 工作量与包体）
4. **目标性能**：release 下「拖动滑块到看到结果」的可接受上限是多少 ms？这决定蒙版缓存粒度与是否需要降分辨率感知。
5. **僵尸 UI/参数**（HSL/曲线/LUT/背景，UI 不可达但仍在渲染）：本任务书范围内是否一并处理，还是保持现状等后续？

---

## 附录 A：本次审计的执行命令（可复现）

```bash
cd src-tauri
cargo test --test v2_phase0_baseline -- --nocapture     # 6 照片 × 3 档位，约 289s
cargo test --test v2_phase0_stage    -- --nocapture     # 分阶段 + 瘦脸，约 146s
cargo test --test v2_phase0_timing   -- --nocapture     # 分段耗时，约 37s
cargo test --lib                                        # 587 passed
cd .. && pnpm test && npx tsc --noEmit
```

## 附录 B：审计过程中对既有认知的修正

| 先验说法 | 本次实测结论 |
|---|---|
| 「皮肤蒙版把眼睛当皮肤磨」 | ❌ 修正：眼/鼻权重实测为 **0.00**，被正确排除；**真正的问题是唇部 0.75~0.89** 与「眼线/眉毛落在皮肤区」 |
| 「磨皮不明显」 | ⚠️ 部分修正：磨皮**纹理损失很明显**（−50%），但**颜色/质感改善不明显**（Δ2.5%）；用户说「不明显」指的是后者 |
| 「瘦脸无效果是因为强度不够」 | ❌ 修正：参数足够（高级档写入 70+），是**质量门把强度腰斩且档位倒挂** |
| 「模型没真正加载」 | ❌ 修正：两个模型都**真实加载并推理**，SHA 校验通过，plan 缓存正常 |
| 「美颜靠异步后台任务」 | ❌ 修正：完全同步内联在渲染管线中，每次渲染重跑 |
