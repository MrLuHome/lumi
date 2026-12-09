# LUMI RETOUCH 第二代 AI 人像引擎 · 验收报告

- 日期：2026-12-01
- 代码基线：`6181bd9`（main）
- 实施顺序：阶段 0 审计 → A 感知 → B 美肤 → C 瘦脸 → D 瘦身 → E 统一管线与 QC
- 阶段报告：阶段 0 `docs/AI_ENGINE_V2_AUDIT.md`、A `docs/AI_ENGINE_V2_PHASE_A_REPORT.md`、
  B `docs/AI_ENGINE_V2_PHASE_B_REPORT.md` + `docs/AI_ENGINE_V2_PHASE_B_SKIN_QC.md`、
  C `docs/AI_ENGINE_V2_PHASE_C_REPORT.md`、D `docs/AI_ENGINE_V2_PHASE_D_REPORT.md`、
  E `docs/AI_ENGINE_V2_PHASE_E_REPORT.md`

---

## 0. 结论摘要

| 阶段 | 交付 | 关键验收指标（改前 → 改后） | 状态 |
|---|---|---|---|
| 0 审计 | 全量基线测试 + 审计报告 | 建立可复跑的物理基线（分阶段贡献、耗时、蒙版权重、素材有效性） | ✅ 完成 |
| A 感知 | `ai_engine/perception/`（统一 Mask / 6 类 Parsing / 内容指纹缓存） | 只取 2 类 → **6 类全保留**；`render_with_report` **2101ms → 242ms（8.7×）**；热推理 1878ms → 10ms；蒙版等价 max\|Δ\| **5e-6** | ✅ 完成（模型许可部分 ⛔ 阻塞） |
| B 美肤 | 祛痘重建、磨皮标定、眼周量纲修复、唇带排除、过度磨皮指标重建 | 祛痘有效像素 26–30px → 合成真值改善 **平均 37.1%**；纹理保留 **0.47–0.50 → 0.59–0.72**；眼周局部 \|ΔRGB\| **0.020→0.028–0.043**、黑眼圈 L* 缩小 2.87–4.57；嘴角蒙版 **0.906 → 0.000**；`over_smooth_risk` 恒 0 → 好图 0.000 / 真实三档 0.142–0.430 / 合成过度 0.907–1.000 | ✅ 完成 |
| C 瘦脸 | `face_reshape/quality.rs` 重写 + 锚点环/蒙版修复 | `applied_scale` 0.750/0.5625/0.5625（倒挂）→ **1.0/1.0/1.0**；`maxDisplacementRatio` **0.039→0.052 / 0.040→0.071 / 0.049→0.086**；脸宽 −2.96%/−4.01%/−4.90%；整图 \|Δ\| 0.0000 → 7.3e-5 | ✅ 完成 |
| D 瘦身 | `ai_engine/body/protection.rs`（衣服/背景/头发语义锁定） | 衣服最大位移 **14.30px → 0.000px**；背景 16.51 → 0；头发 3.07 → 0；衣服/背景梯度变化 **0.113/0.176 → 0.00000**；可动区最大位移 12.46 → 8.17px（16bit 像素逐字节等于上限基准） | ✅ 完成（素材缺半身/全身） |
| E 管线 + QC | 进度单调包装器、进度常量重排、`image_engine/qc.rs`、QC 接入 IPC、缓存预算护栏 | 进度非单调（0.10→0.18→0.06）→ **完全单调**；缓存二次渲染 **2420ms → 376ms（6.44×）**；预览进度 96% → **100%**；QC 报告随预览返回 | ✅ 完成 |

**一句话结论**：六个阶段的工程交付全部落地、有可复跑的实测数字与测试守护；但**没有一条结论是主观视觉质量结论**（无人工评分数据），模型许可相关能力（478 点关键点 / Face Parsing / Pose）仍 ⛔ 未接入，泛化能力受素材限制未验证。

---

## 1. 验收方法与诚实声明

### 1.1 口径（回应任务书"禁止"清单）

| 任务书禁止项 | 本项目的做法 |
|---|---|
| 用假数据/占位数据 | 所有数字来自真实管线端点渲染（`render_with_report`）或合成真值注入测试，产物可复跑 |
| 椭圆冒充语义分割 | 阶段 A 恢复的是 **MediaPipe Selfie Multiclass 的 6 类概率图**（真实推理，SHA 校验），不是几何椭圆 |
| 高斯模糊冒充磨皮 | 磨皮走双边网格 + 频率分离 + 纹理保护；本阶段只改高频回注比例，且给出前后纹理保留实测 |
| 像素变化冒充视觉质量 | `QcReport` 与 `over_smooth_risk` 均**显式声明为结构指标/结构代理**（`OVER_SMOOTH_IS_VISUAL_QUALITY=false`、`QcBasis::StructuralOnly`、`visual_quality_available=false`） |

### 1.2 素材有效性（必须记录）

`beauty-validation/` 的 16 张 JPG 是**同一次夜景 cosplay 拍摄**：两个角色、闪光灯直打、人脸仅占画面 3%–8%、重度妆造、皮肤本身无瑕。
`01-acne / 02-rough-tone / ... / 06-side-face` 是**标签不是真实条件**——这些图里没有痘。

证据：`docs/assets/v2_phase_b/contact_sheet.jpg`（16 图拼版）。

后果与应对：

1. **祛痘**无法用"真实痘印有没有被修掉"验收 → 改用**合成真值**：在真实照片的平滑皮肤内注入 12 颗已知位置/半径/深度/红偏的软边痘印，同时衡量「真值区改善率」与「非真值皮肤的误伤量」。
2. 阶段 0 曾用这 16 张图比较「肤色/祛痘/眼周/磨皮」的贡献度，该比较只反映"同一次拍摄下"的差异，**不能当作跨场景泛化结论**。
3. 缺半身/全身/多人合照 → 阶段 D 的语义保护只能在头-上胸 ROI 内实测（见 §6 限制）。

### 1.3 验收硬件与分辨率限制

- 本机 16GB 内存、`swap` 实测 7.7GB/8GB（接近耗尽）：40MP 原图（7728×5152）单张解码+渲染在 debug 构建下会打满内存。
- 因此全阶段验收统一使用 `sips -Z 1600` 生成的预览素材：`src-tauri/tests/fixtures/v2_preview/*.jpg`（16 张，4.7MB，已入库）。
- **40MP 全分辨率的绝对性能与祛痘观感未实测**（见 §9）。

### 1.4 没有的东西（不要当成"已验收"）

- ❌ 没有人工主观评分 / MOS / 视觉质量回归集 → 任何"更好看/更自然"的结论都不成立。
- ❌ 没有训练或微调任何模型（任务书禁止在许可未明时引入模型）。
- ❌ 没有跨肤质、跨妆造、跨光线的泛化测试（素材只有一次拍摄、两个角色）。
- ❌ 未做 release 构建的端到端耗时基准（仅 debug 相对比较）。

---

## 2. 阶段 0：审计结论（摘要）

完整报告：`docs/AI_ENGINE_V2_AUDIT.md`（492 行）+ 基线测试 `tests/v2_phase0_{baseline,stage,timing}.rs`。

关键发现（均已在阶段 0 报告与后续修复中引用）：

1. **分阶段贡献**：只有磨皮（皮肤区平均 \|ΔRGB\| 0.023–0.028）与肤色（0.054–0.065）可见；**祛痘 0.0003（只修 26–30 px）**、**眼周 0.001–0.002**。
2. **蒙版权重**：眼 0.00、鼻 0.00（正确排除），**嘴 0.75–0.89（错误）**。
3. **`over_smooth_risk` 18 次实测恒 0.000**（QC 失效）。
4. **瘦脸档位倒挂**：natural 0.750 / refined 0.562 / advanced 0.562（侧脸 0.422），整图 Δ=0.0000。
5. **性能**：推理占 89%，且每次渲染重跑、无蒙版缓存。
6. **进度非单调**：body 0.10 → background 0.18 → beauty 0.06。
7. **素材**：无半身/全身/多人；无人工评分。

---

## 3. 阶段 A：感知层（`85f1d47`）

### 3.1 核心发现与实现

旧代码只取 `p(face_skin) + p(body_skin)`，**另外 4 个通道（hair/clothes/background/others）算完即丢**——能力一直存在，只是被丢弃。

新增 `src-tauri/src/ai_engine/perception/`：

- `mask.rs`：统一 `Mask { x0, y0, width, height, alpha }`（全图坐标 + 局部 alpha，所有消费方共用一套坐标语义）。
- `human_parsing.rs`：`Parsing` 持有 6 类概率 ROI；`skin()` = `p_face + p_body`（求和，不是 max）；`non_skin_protection()` = `1 − (hair+clothes+background)`；类别语义固定为 0 背景 / 1 头发 / 2 身体皮肤 / 3 面部皮肤 / 4 衣服 / 5 其它。
- `cache.rs`：内容指纹 `PerceptionKey`（图像尺寸 + 人脸几何量化 1/16px + ROI 跨步采样 RGB 的 FNV-1a + 采样数），**不用路径**；LRU + 字节预算（默认 64MB）；`stats()` 暴露 hits/misses/bytes/entries。
- `mod.rs`：`parse_cached(image, &geometry) -> AppResult<Arc<Parsing>>`，成为管线唯一入口。

### 3.2 验收数字

| 项 | 结果 |
|---|---|
| 与旧 `onnx::infer` 的蒙版等价性 | max \|diff\| **0.000005**、mean **6e-8** |
| 6 类主导像素数 | `[22485, 24765, 2153, 7280, 8285, 568]`（全部非零） |
| 皮肤与头发重叠率 | **0.000** |
| 缓存冷/热 | 冷 1903ms → 热 **0ms**（命中） |
| `render_with_report` 端到端 | **2101ms → 242ms（8.7×）** |
| 真实照片各类占比 | face_skin 0.396–0.446、hair 0.205–0.499、clothes 0.030–0.230、background 0.000–0.028 |

测试：`tests/v2_phase_a_perception.rs`（4 passed）。

### 3.3 阻塞（未解决，如实记录）

- **478 点 Face Landmarker / Face Parsing（BiSeNet）/ Pose** 全部因**模型许可无法在线核验**而未接入：
  `web_search` 余额不足、`web_fetch` 失败、`curl` 到 `ai.google.dev` 与 `raw.githubusercontent.com` 不稳定、MediaPipe 模型卡 PDF 404。
  按任务书要求，标 **⛔ 待核验**，不写"已支持"。
- 因此：瘦脸仍是 235 点稀疏网格（`dense_landmarks=false`）；唇部只能几何近似排除（阶段 B）；Pose 缺失使身材估计依赖人脸尺度。

---

## 4. 阶段 B：美肤

### 4.1 祛痘（`6ae3ff6`）

**旧实现的三个结构性缺陷（读码 + 实测）**：

1. 候选像素占比 >2.5% 逐级抬阈（×1.35/1.75/2.20）→ 痘印只剩最暗核心、碎成 1–3px 碎屑 → 被 `area<4` 丢弃（69%）。实测阈值被抬到 **×2.20**，`area<4` 丢弃 103/149 个连通域。
2. 强度越高 threshold 越低 → 候选越多 → 反而触发「密集小点整体跳过」返回 `repaired=0`：refined/advanced/max 三档全部 `skip=检测到全脸密集小点…`（**越强越不修**）。
3. 面积上限 `(mask.width*0.045)^2` 与分辨率脱钩（1600px 时 35px、3200px 时 141px）→ 同一颗斑**预览被丢、出图被接受**。

修复侧另有两个致命问题：混合比按「到组件外缘深度」算，1–2px 小组件混合比仅 8%–25%（等于没修）；填充色取「连通域外一圈皮肤均值」，成片痘印时环里含邻近痘色。

**新实现**（`src-tauri/src/ai_engine/retouch/blemish.rs`）：

- 大尺度低通基底 `r_large = (ROI宽*0.075).clamp(10,48)`（基底尺度 > 痘印半径，避免基底被自身污染）。
- 皮肤加权三通道 RGB 基底作为填充目标色（保留皮肤自然明暗，不吃邻近痘色）。
- 自适应门限：高频残差 `|luma − box_mean(luma,2)|` 的 MAD×1.4826 估噪声，`active_threshold = threshold.max((σ*3).min(threshold*1.6))`（实测 σ：0.0428 → **0.0061**）。
- 蒙版腐蚀（`box_mean(alpha,3) > 0.85`）排除蒙版过渡带（发际线/眼周/唇周的天然负残差）。
- 实心团块约束：候选 1px 膨胀成 region，BFS 只统计候选像素；`fill_ratio < 0.30` 丢弃（排除眼线/睫毛/眉毛这类稀疏高反差结构）、长宽比 >3.6 丢弃、`max_span` 按 ROI 尺寸（w 22% / h 10%）限制。
- 面积上限改为**皮肤像素比例**（blemish 0.0200、blackheads 0.0012），分辨率无关。
- 修复：组件本体一律全强度填充，仅外侧 2px 羽化；只改 `alpha>0.35`；`repair_budget = max(skin_pixels/12, 64)` 硬上限。

**合成真值验收**（`tests/v2_phase_b_blemish_synthetic.rs`，3 tests）：12 颗合成痘印 / 皮肤，半径 3.0/4.5/6.5px、压暗 0.12/0.18/0.26。

| 样本 | 真值区平均亮度距离改善 | 非真值皮肤误伤 |
|---|---|---|
| 01-acne DSCF0030 | **42.7%** | — |
| 03-good-skin DSCF0055 | **37.0%** | — |
| 06-side-face DSCF0052 | **31.6%**（侧脸可放置光滑皮肤仅 240px，12 颗痘印挤在极小区域，邻近干扰大） | — |
| 平均 | **37.1%** | **0.00369** |

**未解决/如实记录**：`01-acne` 干净图上仍有 10 处组件被修复（0.06% 皮肤）——判定为真实皮肤结构（锁骨高光/鼻翼阴影），当前靠 `fill_ratio` + bbox 上限过滤，无法进一步区分；主观观感未验收。

### 4.2 磨皮 / 眼周 / 嘴部 / 过度磨皮指标（`6181bd9`）

**① 过度平滑：高频保留 0.47–0.50 → 0.59–0.72**

唯一改动点：`skin_engine.rs:82` 的高频回注比例由随手常数改为按「目标纹理保留率」标定
`high_keep = 0.84 + 0.20·(tex−0.50) + 0.10·(det−0.30) − 0.42·(s−0.50)`（clamp 0.10–0.95）。
未改半径、融合权重、任何门限；未靠减弱磨皮换指标（皮肤区 \|ΔRGB\| 与改前基本持平）。

| 素材 | 自然档 | 精修档 | 高级档 |
|---|---|---|---|
| acne | 0.4744 → **0.6887** | 0.4391 → **0.6288** | 0.4145 → **0.5925** |
| rough_tone | 0.4743 → **0.7167** | 0.4467 → **0.6684** | 0.4323 → **0.6470** |
| good_skin | 0.4949 → **0.7064** | 0.4639 → **0.6625** | 0.4412 → **0.6214** |
| side_face | 0.4828 → **0.7049** | 0.4550 → **0.6515** | 0.4392 → **0.6262** |

仅磨皮（72/55/28）口径平均 **0.6489**（acne 0.5037→0.6594、rough 0.4672→0.6407、side 0.4778→0.6371、good 0.6585）；四素材×三档全部落在 0.55–0.75，且自然 > 精修 > 高级。

**② 眼周几乎无效（0.001–0.002）→ 局部 0.028–0.043**

根因是**量纲错误**：`eyes.rs` 旧代码把 sRGB 亮度 `cheek_luma ∈ 0..1 × 100 ≈ 60` 当成 Lab `L* ≈ 80` 用，
`lift = (cheek_luma*100 − L*).max(0)` **恒为 0**。且脸颊参考采样区与眼下暗区重叠，参考值被黑眼圈自身污染。

修复：统一到 L* 空间；脸颊参考排除 `under_eye_weight > 0.10` 的眼下像素；单像素提亮上限 12 L*；系数 0.45→0.70。

| 指标 | 结果 |
|---|---|
| 眼下局部 \|ΔRGB\| | 0.0204–0.0340 → **0.0276–0.0425** |
| 眼下局部对比度（3×3 luma std ratio） | **0.909–0.960**（下降 4–9%，未抹平） |
| 黑眼圈 L* 间隙缩小 | **2.87–4.57 L*** |
| 峰值 luma（过曝检查） | 0.57–0.73，无过曝 |

**口径说明**：全皮肤平均 Δ 仍是 0.0017–0.0026，因为眼下区只占皮肤 5–8%（稀释效应）；本报告与阶段 B 报告均**不再用全皮肤均值冒充眼周结论**。

**③ 嘴部误纳入（0.75–0.89）→ 0.000**

阶段 0 的"嘴 0.75–0.89"实测取的是两个**嘴角** landmark 处的均值（唇中心本来就是 0）。两层原因：

1. 6 类分割把唇判为 `face_skin`（实测 0.92）——Selfie Multiclass 没有嘴唇类别；
2. 几何保护嘴部椭圆半径 (0.44, 0.24) 以嘴角中点为心，而 YuNet 嘴角约在 \|u\|≈0.5–0.6、v≈1.44，归一距离 d≈0.96 → 保护权重仅 ~0.06，嘴角蒙版 alpha 保留 0.74–0.92。

修复：新增 `ai_engine/retouch/lip_exclusion.rs`，用 5 点嘴角构造**旋转唇带**（半长=嘴角距/2+0.16 眼距、半宽 0.16 眼距、软羽化 0.88–1.20），在 `apply_face_retouch` 入口从蒙版剔除（祛痘仍用原蒙版）。

实测：嘴角 mask/处理权重 0.906/0.831（acne）、0.792/0.660（rough）、0.869/0.795（good）、0.894/0.839（side）→ **全部 0.000/0.000**；下巴、人中保留率 1.000。

**限制（必须如实说明）**：只有 5 点关键点，无法区分上/下唇、唇峰、唇线，只能几何近似；侧脸/大幅俯仰时唇带会偏移；唇带同时排除嘴角少量皮肤（有意保守取舍）；这是 478 点 / Face Parsing 未接入的**临时替代品**，不是语义级嘴唇分割。

**④ `over_smooth_risk` 恒 0 → 可区分**

旧实现是二值阈值（`<0.25→1.0`、`<0.45→0.5`、else 0），而内部 keep 实测 0.57–0.86 **永远 ≥0.45**，`else` 恒命中 → 18 次真实渲染全 0；连带 `skin_engine.rs:249` 的自动降位闸门（risk≥1.0）永不触发。

新定义（`ai_engine/retouch/report.rs`）：
```
keep_blend = 0.75·keep₁ + 0.25·keep₂          (两尺度纹理保留率)
risk       = clamp((0.86 − keep_blend) / (0.86 − 0.42), 0, 1)
```

| 输入 | risk |
|---|---|
| 好皮肤原图 | **0.000** |
| 真实三档渲染 | **0.142–0.430** |
| 合成 8px 过度磨皮 | **0.907–1.000** |
| 引擎强度 20→100 | 单调上升（acne 0.037→0.467、good 0.024→0.422） |

**三重声明**：模块文档、阶段 B 报告、QC `known_limits` 均写明这是「纹理被结构性抹除」的**结构代理**，不是视觉质量，无人工评分佐证，不得当作画质评分或对外宣传依据。

---

## 5. 阶段 C：瘦脸（`8c4934d`）

### 5.1 根因（读码 + 实测四层）

1. **整脸粗步进回退**：旧 `stabilize` 每失败一轮把整脸强度 ×0.75，失败轮数=档位强度 → `0.75¹/0.75²/0.75³` **精确对上**实测 `applied_scale` 0.750 / 0.5625 / 0.4219（三档倒挂）。
2. **日志掩盖真实原因**：真实触发是 `min_area_ratio < MIN_AREA_RATIO(0.52)`（全强度实测 0.473/0.283/0.124），旧日志只打 `max_area_ratio`「拉伸 1.33×」（阈值 1.80 根本没超）。
3. **细长三角**：五官锚点环与脸缘环相交，产生 1.9–2.8px 的退化三角形（面积比必然 <0.52）。
4. **蒙版羽化带压在脸缘**：脸颊 alpha 仅 0.362，有效位移再被腰斩。

### 5.2 修复

- `quality.rs` 重写（161→501 行）：只回退违规三角上的可动顶点（×0.75）；全局改为 **12 次二分**求最大可行强度；「先局部后全局」；报告新增 `damped_points` / `min_local_scale`；日志打印全部真实门限值（`min_area_ratio`、`MIN_AREA_RATIO`、`max_area_ratio`、`MAX_AREA_RATIO`、`maxDisplacementRatio`、翻转数、最差三角、强度来源链），**不再出现「拉伸」**。
- `face_mesh.rs`：缩小眼/鼻/嘴锚点环（如眼环 0.46/0.30→0.30/0.21、唇环 0.54/0.26→0.34/0.14），消除细长三角；拓扑仍是 235 点 / 444 三角。
- `boundary.rs`：RX 1.06→**1.30**、RY 1.48→**1.74**、羽化起点 smoothstep(0.86,1.0)、脸颊 alpha 0.362→**1.000**。
- 未改任何位移系数、门限常数（0.52/1.80/0.26 保持原值）。

### 5.3 实测（01-acne 预览 1066×1600，eyeDistance 49.06px；未改参数，只把被错误削掉的强度还回去）

| 指标 | natural | refined | advanced |
|---|---|---|---|
| `applied_scale` 旧 → 新 | 0.7500 → **1.0000** | 0.5625 → **1.0000** | 0.5625 → **1.0000** |
| `maxDisplacementRatio` 旧 → 新 | 0.0390 → **0.0520** | 0.0398 → **0.0707** | 0.0486 → **0.0864** |
| 最大位移（新） | 2.55px | 3.47px | 4.24px |
| 有效位移 max/mean（新） | 2.54/0.59px | 3.46/0.80px | 4.22/0.97px |
| 脸宽 95.2px → | 92.4px（**−2.96%**） | 91.4px（**−4.01%**） | 90.5px（**−4.90%**） |
| 人脸面积变化 | −3.85% | −5.20% | −6.34% |
| landmark 平均位移 | 0.813px | 1.082px | 1.313px |
| 整图平均 \|Δ\| 旧 → 新 | 0.0000 → **7.3e-5** | → 9.6e-5 | → 1.14e-4 |

侧脸同型：ratio 0.0514/0.0698/0.0855、脸宽 −2.93%/−3.97%/−4.86%、`damped_points` 1/2/2、最低局部强度 42%/32%/24%（阶段 0 是整脸降到 42.19%）。

幅度合理性：脸宽收窄 ≤4.9%（常见人工瘦脸 3–8% 下沿）；最大位移 4.24px = 眼距 8.6%（上限 26%）；warp 仅覆盖整图 1.0%，差异集中在两颊—下颌（配图 `docs/assets/v2_audit/phase_c/*.png`）。

测试：`tests/v2_phase_c_reshape_tiers.rs`（7 passed / 1 ignored，ignored 为手动出图）。

### 5.4 待决策 / 未解决

1. `applied_scale` 语义已改为「全局强度系数」（三档均 1.0）：档位单调改由 `maxDisplacementRatio` / 有效像素位移 / 脸宽 / landmark 平均位移四组指标证明。若产品要求该字段本身递增，需重新定义契约（影响前端与命令层）。
2. 局部回退对用户不可见：`image_engine/pipeline.rs:270` 与 `ReshapePanel.tsx` 只在 `degraded=true` 时提示；是否前端展示需产品决定。
3. 稠密关键点仍缺（235 点/444 三角）：嘴周/鼻侧仍有 2–3px² 细长三角靠局部回退兜底（4–5 点、最低 42%），根治需 478 点或网格拓扑重构。
4. 侧脸未走「低置信度」降级路径（score 0.900、allow_aggressive=true），优雅降级实际由质量门翻转三角局部回退完成。

---

## 6. 阶段 D：瘦身语义保护（`3f0e10c`）

### 6.1 实现

新增 `src-tauri/src/ai_engine/body/protection.rs`（418 行）：

```
lock_at(px) = clamp(max(clothes, background, hair, 1 − (body_skin + others)), 0, 1)   判定阈值 0.5
顶点硬锁定：lock ≥ 0.5 → 位移 = 0
整体稳定：movable = 1 − lock；位移场 clamp 到 ROI 内可动区（LOCK_REACH_CELLS = 1.6 格）
网格羽化：FEATHER_PASSES = 2 次邻域平均
```

`deformation.rs` 新增 `build_field_with_protection`（在 `gate_by_alpha` + `clamp` 之后施加）；`body/mod.rs::apply_body` **签名不变**，内部 `try_parse_protection`（走阶段 A 缓存，同图 0ms；失败回退旧 Alpha 门控并写 `notes`）。

### 6.2 实测（16 张 1600px，同一瘦身参数）

| 区域 | 平均位移（前） | 最大位移（前） | 平均/最大（后） | 梯度相对变化（前） | 变化像素占比（后） |
|---|---|---|---|---|---|
| 衣服 | 1.69px | 14.30px | **0.000 / 0.000** | 0.113 | **0.00000（0%）** |
| 背景 | 0.99px | 16.51px | **0.000 / 0.000** | 0.176 | **0.00000（0%）** |
| 头发 | 3.07px | — | **0.000** | — | 0% |
| 可动区（身体皮肤） | — | 12.46px | 最大 **8.17px** | — | 端到端 16bit 像素逐字节等于「可动区上限位移」基准，`folded = 0` |

方法：对同一张图分别渲染「旧逻辑全强度」与「新保护逻辑全强度」，按语义 ROI 统计位移场与像素差；衣服/背景区域 16bit RGB 逐字节相等，证明**没有任何像素被改动**（不是"接近 0"）。

测试：`tests/v2_phase_d_body_protection.rs`（1 passed / 100.6s）。

### 6.3 限制

1. 语义 ROI 只覆盖头到上胸（占整图 0.27%–2.70%）：**腰/胯/腿/裙摆的衣服保护无法实测**（素材没有人像全身，YuNet 只给脸）。算法本身对 ROI 内任意衣服像素成立，但超出 ROI 的部分仍由旧 Alpha 门控兜底。
2. 素材同一次 cosplay 拍摄，**全身瘦身效果未验证**。
3. 只有第一张脸做解析（多人物场景其余人身的保护未覆盖）。
4. `bodySkin` 与暴露肢体同义：露臂/露腿会被判为可动区（这是设计意图），但若用户想保护纹身/手部，当前无手段。

---

## 7. 阶段 E：统一管线与质量控制（`0b785d1` + `340206c`）

### 7.1 进度单调（实测修复）

旧序列：body 0.10 → background 0.18 → beauty 0.06（**倒退**）。
新序列按执行顺序：`2.0 人物 → 8.0 身材 → 16.0 背景 → 24.0 皮肤分割 → 26.0 磨皮 → 52.0 塑形 → 60.0 调色 → 68.0 清晰度 → 76.0 锐化 → 84.0 颗粒 → 90.0 暗角 → 96.0 编码 → 100.0 完成`。

保障：`MonotonicProgress` 包装器（非递减 + NaN/越界夹取），实测 **完全单调**；预览路径在 `encode_canvas` 后补发 `emit_progress("完成", 1.0)`（此前永远停在 96%）。

### 7.2 质量控制（`src-tauri/src/image_engine/qc.rs`，359 行）

- `QcMetricClass { Structural, VisualProxy }` + `QcBasis::StructuralOnly`：每个指标都带口径分类，禁止把代理指标当结论。
- `QcReport { basis, visual_quality_available: false, faces, summary, metrics(7 项口径), known_limits(5 条) }`；`summary` 按 `skin_pixels` 加权。
- 接入：`PipelineReport.qc: Option<QcReport>` → `RenderResult.qc`（`commands/render.rs:129`，serde default）→ 前端 `src/types.ts` 的 `QcReport` 类型（`npx tsc --noEmit` 通过）。
- 已更新 `known_limits`：`over_smooth_risk` 在阶段 B 重建后可区分（真实三档 0.14–0.43、合成过度 0.91–1.00），但仍声明为结构代理、非视觉质量；`protected_leak` 仍是透传经验值（真实渲染恒 0.5，待后续标定）。

### 7.3 性能（感知缓存）

| 项 | 结果 |
|---|---|
| 二次渲染（同图同参） | **2420ms → 376ms（6.44×）** |
| 缓存命中计数 | `hits +1 / misses +0` |
| 像素一致性 | 逐字节相同（缓存不改变输出） |
| 超大蒙版入缓存 | 单条 `parsing_bytes > budget/2` 直接拒绝（防单条撑爆 LRU），单测 `oversized_parsing_is_not_cached` 通过 |

测试：`tests/v2_phase_e_pipeline.rs`（4 e2e）+ 7 个 QC 单测。

---

## 8. 工程质量与回归

### 8.1 提交清单（阶段 0 基线 `20adf0b` 之后）

| commit | 内容 |
|---|---|
| `85f1d47` | 阶段 A 感知层：恢复 6 类语义分割 + 感知缓存 |
| `6ae3ff6` | 阶段 B 祛痘检测器重建 + 合成真值验收 |
| `0b785d1` | 阶段 E 统一管线与质量控制 |
| `340206c` | QC 接入 IPC、预览进度补齐 100%、超大 Parsing 拒绝缓存 |
| `3f0e10c` | 阶段 D 瘦身语义保护 |
| `8c4934d` | 阶段 C 瘦脸档位倒挂与位移不可见 |
| `6181bd9` | 阶段 B 美肤质量：纹理保留/眼周量纲/嘴角排除/过度磨皮指标 |

### 8.2 测试与回归（HEAD `6181bd9` 实测）

| 套件 | 结果 |
|---|---|
| `cargo test --lib` | **626 passed / 0 failed / 3 ignored**（阶段 0 基线 587） |
| `cargo test --test one_click_regression` | **4 passed / 0 failed**（84.85s） |
| `npx tsc --noEmit` | **通过** |
| `npx vitest run` | **190 passed / 1 skipped**（默认 135 基线 → 190） |
| `v2_phase_a_perception` | 4 passed |
| `v2_phase_b_blemish_synthetic` | 3 passed（合成真值） |
| `v2_phase_b_blemish_diag` | 1 passed（诊断统计） |
| `v2_phase_b_skin_quality` | 6 passed（62.72s） |
| `v2_phase_c_reshape_tiers` | 7 passed / 1 ignored（22.54s） |
| `v2_phase_d_body_protection` | 1 passed（100.6s） |
| `v2_phase_e_pipeline` | 4 passed |
| `v2_phase0_{baseline,stage,timing}` | 3 passed（基线守护，stage 142.64s） |

### 8.3 性能记录（debug 构建，1600px 预览，相对比较有效）

| 项 | 前 | 后 |
|---|---|---|
| 单脸 `render_with_report` | 2101ms | **242ms**（+ 缓存命中时二次渲染 376ms/2420ms 口径不同见 §7.3） |
| 皮肤推理（冷/热） | 3467ms / 1878ms | 冷 1903ms / **热 10ms** |

> 阶段 0 的 compose 8.9s / 40.7s 两个数字来自不同测试，阶段报告中已注明不可直接比较；本报告不重复引用。

---

## 9. 未解决与阻塞（分级）

### A. 需产品决策（不属工程缺陷，但影响用户可见行为）

1. **`quality_blocks` 阈值**：`skin_engine.rs:249` 仍要求 `over_smooth_risk ≥ 1.0` 才阻断/自动降强度，真实照片最高 0.47 → 永不触发。是否降到 0.75？
2. **`texture` 参数语义冲突**：texture=0 时引导滤波 eps 0.004→0.024，使极端参数 (100/0/0) 的内部保留率反而高于 (100/55/28)（0.7675 vs 0.6491），「极端参数=高风险」不成立。彻底修需把 texture 拆成「回注比例 / eps 平滑」两种语义（参数模型重构）。
3. **`applied_scale` 契约**（阶段 C）：语义已改为全局强度系数（恒 1.0），是否接受？档位单调已由 4 组独立指标证明。
4. **局部回退可见性**（阶段 C）：`damped_points/min_local_scale` 只在报告/日志里，前端未展示；展示需要动 `image_engine/pipeline.rs:270` 与 `ReshapePanel.tsx`。
5. **瘦身涉及界面**：是否在 UI 上标注「衣服/背景受保护、仅身体皮肤移动」（当前只有 `notes` 文案）。

### B. 需外部资源 / 无法在本次环境解决

1. **模型许可 ⛔**：478 点 Face Landmarker、Face Parsing（BiSeNet）、Pose 均因许可无法在线核验未接入（阶段 A 报告已列核验方法与待办）；导致瘦脸仍是稀疏网格、嘴唇只能几何近似、身材估计依赖人脸尺度。
2. **人工评分/视觉质量**：无 MOS 数据，`QcReport` 只能给结构指标；`over_smooth_risk` 只是结构代理。要做视觉质量验收必须引入标注集与人工回归。
3. **素材**：无半身/全身/多人合照、无不同肤质/妆造/光线的对照集；祛痘/瘦身/瘦脸的泛化未验证。
4. **40MP 全分辨率实测**：16GB 内存 + swap 接近耗尽，仅 1600px 预览验收；release 构建基准未做。

### C. 已记录、留待后续阶段

1. `protected_leak` 真实渲染恒 0.5（未标定）。
2. `skin_segmentation` 产出的原始蒙版嘴角仍 0.74–0.92（只在 `apply_face_retouch` 链路过滤）；根治需把唇带并入 `skin_segmentation`。
3. 祛痘在干净图上仍修 10 处真实结构（0.06% 皮肤），无法与真实瑕疵区分。
4. 瘦脸嘴周/鼻侧 2–3px² 细长三角靠局部回退兜底。
5. 瘦身 ROI 只覆盖头到上胸，裙摆/腰胯未覆盖；只解析第一张脸。

---

## 10. 复现命令

```bash
# 阶段 0 基线守护
cd src-tauri
cargo test --test v2_phase0_baseline -- --test-threads=1
cargo test --test v2_phase0_timing   -- --test-threads=1

# 阶段 A
cargo test --test v2_phase_a_perception -- --test-threads=1

# 阶段 B：祛痘（合成真值主验收，约 13s）/ 诊断 / 美肤质量（约 63s）
cargo test --test v2_phase_b_blemish_synthetic synthetic_blemish_acceptance -- --test-threads=1
cargo test --test v2_phase_b_blemish_diag -- --nocapture --test-threads=1
cargo test --test v2_phase_b_skin_quality -- --test-threads=1

# 阶段 C / D / E
cargo test --test v2_phase_c_reshape_tiers -- --test-threads=1
cargo test --test v2_phase_d_body_protection -- --test-threads=1
cargo test --test v2_phase_e_pipeline -- --test-threads=1

# 全域回归
cargo test --lib -- --test-threads=1
cargo test --test one_click_regression -- --test-threads=1
cd .. && npx tsc --noEmit && npx vitest run
```

预览素材：`src-tauri/tests/fixtures/v2_preview/*.jpg`（`sips -Z 1600` 生成，`<目录>_<文件>.jpg`）。**必须**用它们而不是 40MP 原图（内存限制见 §1.3）。诊断图写入 `docs/assets/v2_*`（该目录被 gitignore）。

---

## 11. 验收结论

- **工程交付**：阶段 0/A/B/C/D/E 全部落地并提交，每个阶段都有独立测试文件守护、有可复跑的实测数字、有报告记录根因与改动。
- **质量**：阶段 0 记录的 6 个"假能力/失效能力"（6 类丢失、祛痘失效、过度平滑、眼周无效、瘦脸倒挂、QC 恒 0）全部按根因修复并实测确认；另有 2 个额外缺陷（进度非单调、缓存缺失）一并修复。
- **未宣称**：没有视觉质量结论、没有泛化结论、没有 40MP 结论；模型许可相关的三个能力仍 ⛔ 未接入。
- **建议下一步**：① 产品决策 §9.A 的 5 项；② 部署 478 点/Face Parsing（完成许可核验后）替换几何近似；③ 建立人工评分回归集，把 `QcReport` 从"结构指标"升级为可验证的视觉质量口径；④ 补齐半身/全身/多人素材后复测阶段 D 与瘦脸泛化。
