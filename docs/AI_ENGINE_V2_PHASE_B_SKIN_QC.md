# LUMI RETOUCH 第二代 — 阶段 B 剩余部分：皮肤质量重建报告（过度平滑 / 眼周 / 嘴部 / over_smooth_risk）

- 负责人：phase-b-skin（子任务）
- 日期：2026-12-01
- 数据来源：全部数字来自可重跑的 `cargo test`（1600px 预览素材 + 真实 ONNX 推理 + 真实渲染管线），无手填数字。
- 素材：`src-tauri/tests/fixtures/v2_preview/*.jpg`（1600px 预览，解码后工作图 1066×1600，带 EXIF 方向；由 `beauty-validation/` 的 40MP 原图生成）。**因机器 16GB 且 swap 接近耗尽，本阶段不使用 40MP 原图。**

---

## 1. 结论摘要

| 问题 | 修复前（阶段 0 实测） | 修复后（本阶段实测） |
|---|---|---|
| 过度平滑（仅磨皮 72/55/28 皮肤区高频保留率） | 0.467–0.504 | **0.637–0.659（平均 0.649）**，进入 0.55–0.75 目标区间 |
| 三档纹理区分（自然/精修/高级，同输入同素材） | 0.474/0.439/0.415（acne）… 自然档最低差 0.035 | **0.688/0.629/0.593**（acne）… 自然档差 0.096，四素材全部自然 > 精修 > 高级 |
| 眼周效果（眼下局部 \|ΔRGB\|） | 0.0204–0.0340（全皮肤口径 0.0010–0.0018，被稀释） | **0.0276–0.0425**，黑眼圈 L* 间隙缩小 2.87–4.57，局部对比度下降 4–9%，无过曝 |
| 嘴部误纳入（两嘴角有效权重） | mask 0.75–0.92 / 处理权重 0.58–0.85 | **mask 0.000 / 处理权重 0.000**（下巴、人中保留率 1.000） |
| over_smooth_risk | 18 次真实渲染全部 **0.000**（恒 0 假指标） | 好皮肤原图 **0.000**；真实三档 0.142–0.430；合成 8px 过度磨皮 **0.907–1.000**；随强度单调上升 |

- 改动核心：磨皮改的是**频率分离后的高频回注比例**（`skin_engine.rs:82`），不是 guided 半径或融合比例；眼周修的是**脸颊参考亮度被眼下暗区污染 + L* 空间提亮系数**（`eyes.rs:45,73-78,187`）；嘴部用**5 点嘴角构造的几何唇带**在 `apply_face_retouch` 入口过滤整张蒙版（`lip_exclusion.rs`、`mod.rs:91-92`）；over_smooth_risk 按任务要求**新建 `retouch/report.rs`**，并明确标注「结构代理指标，非视觉质量」。
- 未改任何禁止文件：`blemish.rs`、`perception/**`、`face_reshape/**`、`image_engine/**`、`src/**` 均未改动。

---

## 2. 阶段 0 基线（改前，`docs/assets/v2_audit/*.json`）

### 2.1 分阶段贡献（3 素材 × 1600px，皮肤蒙版内，只开一个阶段）

| 阶段 | acne keep / Δ | rough keep / Δ | side keep / Δ |
|---|---|---|---|
| skin_only(72/55/28) | 0.5037 / 0.0233 | 0.4672 / 0.0276 | 0.4778 / 0.0281 |
| blemish_only(90/60/35) | 1.0000 / 0.0011 | 1.0021 / 0.0013 | 0.9886 / 0.0020 |
| tone_only | 0.9091 / 0.0537 | 0.9398 / 0.0648 | 0.9427 / 0.0643 |
| eyes_only(90/70) | 0.9651 / 0.0010 | 0.9779 / 0.0018 | 0.9808 / 0.0018 |
| all_advanced | 0.4246 / 0.0553 | 0.4376 / 0.0687 | 0.4406 / 0.0690 |

> keep = 皮肤区高频（4 邻域拉普拉斯）能量保留率（比率）；Δ = 皮肤区平均 |ΔRGB|（0–1 绝对差值，非比例）

### 2.2 三档（`beauty_baseline.json`，6 素材，真实 AI 建议 + 前端 `slim.ts` 口径）

| 素材 | 自然 keep | 精修 keep | 高级 keep | over_smooth_risk | protected_leak |
|---|---|---|---|---|---|
| acne（smooth 31.99） | 0.4744 | 0.4391 | 0.4145 | 0.000 | 0.500 |
| rough_tone（33.24） | 0.4743 | 0.4467 | 0.4323 | 0.000 | 0.500 |
| good_skin（32.64） | 0.4949 | 0.4639 | 0.4412 | 0.000 | 0.500 |
| uneven_tone（32.10） | 0.4804 | 0.4458 | 0.4229 | 0.000 | 0.500 |
| backlight（32.79） | 0.5020 | 0.4766 | 0.4622 | 0.000 | 0.500 |
| side_face（33.37） | 0.4828 | 0.4550 | 0.4392 | 0.000 | 0.500 |

其他基线事实：两嘴角平均蒙版权重 `maskAlphaAtMouth` = 0.8865 / 0.7950 / 0.8370 / 0.8814 / 0.7488 / 0.8817（范围 0.75–0.89）；眼/鼻 0.000；eyeDistance 41.68–57.50px；skinMaskCoverage 0.379–0.465；baseHF 0.0288–0.0411。

---

## 3. 根因

### 3.1 过度平滑 → 高频回注比例过低（非半径、非融合比例）

`src-tauri/src/ai_engine/retouch/skin_engine.rs` 的磨皮流程是：frequency split（guided filter 取低频）→ `rgb = low + high * high_keep` → 双边网格平滑 → fusion。半径 `clamp(mw*0.02, 3, 20)` 与融合比例 `fusion::fuse(process_w)` 在阶段 0 就合理，问题在：

- 改前 `skin_engine.rs:74-78`：`high_keep = (0.18 + 0.42*texture/100 + 0.15*detail/100 - 0.12*strength).clamp(0.10, 0.85)`。
- 默认档 72/55/28、strength=0.72 → **high_keep ≈ 0.367**，即只有 37% 高频被还回皮肤，随后双边网格再平滑一次 → 外部实测 keep 0.47–0.50。
- 参数灵敏度实测也印证：texture 0→100 时外部 keep 单调升（0.58→0.65），说明「还多少高频」是主控点；detail 0→100 几乎无影响。
- 另：蒙版在皮肤区 `texture_protect::build_texture_protection` 的保护值≈`feature_protection`（五区外为 1.0），未对脸颊纹理形成额外保护，也没有抵消。

### 3.2 眼周几乎无效 → 参考亮度污染 + 提亮量纲/系数（含「0.001–0.002」的口径失真）

`src-tauri/src/ai_engine/retouch/eyes.rs` 黑眼圈分支三处缺陷叠加：

1. **脸颊参考亮度被眼下暗区污染**：`cheek_reference_luma()`（改前 `eyes.rs:177-208`）采样 `u.abs()∈(0.30,0.75)`、`v∈(0.20,0.75)`，与眼下遮罩区 `v∈(0.30±0.20)` 大面积重叠 → 参考值被拉低。实测参考 L* 与眼下 L* 间隙 10.85–22.85，平均 lift 仅 2.9–4.4 L*。
2. **比较/提亮量纲不一致**：改前 `eyes.rs:73` 用 `cheek_luma*100.0`（sRGB 亮度×100）与 `lab[0]`（Lab L*）比较。实测二者差异仅 2–4%（如 49.91 vs 48.24），**不是** 3–4 倍的量纲错，但确实应统一到 L*。
3. **系数偏小**：`lift = gap * 0.45 * amount * weight`，且无上限，实际每像素只提亮约 3–4 L*。

关于「眼周 Δ=0.001–0.002」：这是**全皮肤平均**口径的稀释结果。眼下受影响像素仅 651–1053px，占皮肤 ROI 有效像素约 5–8%；改前眼下局部 |ΔRGB| 实测就有 0.0204–0.0340、局部 luma +0.0201–0.0335。本阶段新增局部指标，不再用全皮肤平均值冒充「眼周无效/有效」。

### 3.3 嘴部误纳入 → 几何保护椭圆兜不住嘴角，且 6 类分割把唇判成皮肤

两层根因（后者在禁改的 `skin_segmentation/**` 内，本阶段只能在 retouch 侧兜底）：

1. `src-tauri/src/ai_engine/skin_segmentation/mod.rs:372-378` 的五官保护椭圆：嘴部椭圆半径 (0.44, 0.24)，以两嘴角中点为圆心；YuNet 5 点的嘴角在局部坐标 |u|≈0.5–0.6，落在椭圆边界 d≈0.96 → 保护权重仅≈0.06（接近不保护）。
2. 模型侧：Selfie Multiclass 6 类分割把唇部判为 face-skin（实测 Parsing face_skin≈0.916–0.920），阶段 A 已如实声明「6 类人像分割不是 Face Parsing，分不出唇/眼睑」。
3. 复核发现：**唇中心（mouth_center / upper_lip / lower_lip）原始蒙版 alpha 本来就是 0.000**，阶段 0 报的「嘴 0.75–0.89」实际是两个**嘴角** landmark 的蒙版均值；嘴角 mask 0.743–0.919、`process_with_skin` 后处理权重 0.58–0.85 → 被磨的是嘴角。

### 3.4 over_smooth_risk 恒 0 → 旧实现是二值阈值 + 阈值远低于引擎内部 keep

旧代码位置：`src-tauri/src/ai_engine/retouch/quality.rs:82-94`（`QualityReport::summarize`）：

```
if skin.pixels == 0 { 0.0 }
else if skin.texture_keep_ratio < 0.25 { 1.0 }
else if skin.texture_keep_ratio < 0.45 { 0.5 }
else { 0.0 }
```

恒 0 原因：`quality::evaluate` 的内部 keep（软 alpha 加权、尺度 1 梯度、融合前）在全部 18 次真实渲染中实测 0.57–0.86，**永远 ≥0.45** → 恒落入 else 分支 → 0.0。此外：
- 只有两个二值台阶、没有连续风险，也没有多尺度；
- `skin_engine.rs:249` 的 `quality_blocks` 要求 `over_smooth_risk >= 1.0`，因此风险即使偶发 0.5 也从不阻断；
- 报告里的 over_smooth_risk 只是 `out.quality.over_smooth_risk` 的透传（字段 `retouch/mod.rs:48`，透传 `retouch/mod.rs:113`）。

---

## 4. 改动清单（文件:行号）

| 文件 | 改动 | 关键行 |
|---|---|---|
| `src-tauri/src/ai_engine/retouch/report.rs`（**新增**） | `over_smooth_risk` 的新定义：两尺度纹理保留 → 连续风险；常量、注释、6 个单测 | `:50` `OVER_SMOOTH_KEEP_HEALTHY=0.86`；`:52` `OVER_SMOOTH_KEEP_RISKY=0.42`；`:54` `OVER_SMOOTH_SCALE1_WEIGHT=0.75`；`:59` `OVER_SMOOTH_IS_VISUAL_QUALITY=false`；`:62` `blended_texture_keep`；`:78` `over_smooth_risk`；`:92` `over_smooth_risk_note` |
| `src-tauri/src/ai_engine/retouch/quality.rs` | 删除旧二值阈值分支，改为调用 report；import | `:36`；`:84-93`（`:88` 调用） |
| `src-tauri/src/ai_engine/retouch/skin_engine.rs` | 高频回注比例公式重建（唯一磨皮改动点） | `:76-86`（`:82` 起） |
| `src-tauri/src/ai_engine/retouch/lip_exclusion.rs`（**新增**） | 5 点几何唇带：`from_geometry` / `lip_weight` / `process_weight` / `lip_soft_weight` / `exclude_lips_from_mask`；5 个单测 | `:58`、`:83`、`:93`、`:107`、`:131`；常量 `:37-41` |
| `src-tauri/src/ai_engine/retouch/mod.rs` | 声明新模块；在 `apply_face_retouch` 入口过滤唇部蒙版（blemish 仍用原蒙版） | `:12`、`:14`、`:91-92` |
| `src-tauri/src/ai_engine/retouch/eyes.rs` | 脸颊参考改为 L* 且排除眼下区；黑眼圈在 L* 空间提亮，系数 0.45→0.70、上限 12 L* | `:42-46`、`:73-78`、`:187` |
| `src-tauri/tests/v2_phase_b_skin_quality.rs`（**新增**） | 6 个验收测试 t1–t6，全部含 PRINT 打印实测数据 | `t1:361`、`t2:397`、`t3:454`、`t4:627`、`t5:721`、`tier_beauty_phase0:829`、`t6:887` |
| `docs/AI_ENGINE_V2_PHASE_B_SKIN_QC.md`（本文） | 报告 | — |

磨皮新公式（`skin_engine.rs:82`，改前对比见 §3.1）：

```
high_keep = (0.84 + 0.20*(texture/100-0.50) + 0.10*(detail/100-0.30) - 0.42*(strength-0.50)).clamp(0.10, 0.95)
```

选择依据：外部 keep 对基线的灵敏度实测约 +0.38/1.0，base 0.18→0.84、strength 斜率 0.12→0.42 使默认档 keep 落在 0.55–0.75 中部、且三档拉开 ≈0.05/档。**没有改 guided 半径（3–20px）、没有改融合比例、没有降强度**。

眼周新实现（`eyes.rs`）：`cheek_reference_lstar()` 仍采样脸颊两侧（u.abs 0.30–0.75、v 0.20–0.75、alpha>0.6），但排除 `under_eye_weight>0.10` 的眼下像素，返回 L* 均值（fallback 65.0）；提亮 `lift = (cheek_lstar - lab[0]).max(0).min(12.0) * 0.70 * amount * weight`。

嘴部新实现：`apply_face_retouch` 入口 `mask = lip_exclusion::exclude_lips_from_mask(mask, geometry)`（`mod.rs:91-92`），唇带 = 两嘴角连线方向 ±(半唇长+0.16 眼距)、半宽 0.16 眼距，`lip = 1 - smoothstep(0.88,1.20,t)`，输出权重 1−lip。嘴角 t≈0.72 → 0；下巴/人中 t≥1.8 → 1。注意：blemish 用原始蒙版（不碰 lead 的文件），磨皮/肤色/眼周用过滤后蒙版。

over_smooth_risk 新定义（`report.rs`）：

```
keep1   = skin.texture_keep_ratio        // 原始梯度尺度
keep2   = skin.texture_keep_ratio2       // 2× 降采样尺度
keep    = 0.75*keep1 + 0.25*keep2
risk    = clamp((0.86 - keep) / (0.86 - 0.42), 0, 1)   // 0.86 = 好皮肤健康线，0.42 = 结构性纹理抹平线
note    = risk>=0.75 → 「过度磨皮高风险（结构代理指标，非视觉质量）」；risk>=0.40 → 「纹理保留偏低」
```

阈值标定：identity（原图 vs 原图）keep=1.000 → risk 0；真实三档内部 keep 0.66–0.79 → 0.14–0.47；合成 8px 盒式模糊（纹理被结构性抹平）blended keep 0.41–0.46 → 0.91–1.00。**注意：本指标是结构代理，不是视觉质量结论**（无人工评分、无感知标定），已在模块文档、`OVER_SMOOTH_IS_VISUAL_QUALITY=false` 与 note 文案中三重声明。

---

## 5. 修复前后实测对照

### 5.1 纹理保留率：同素材、同参数（t6，与 `beauty_baseline.json` 完全同输入；1600px 预览）

| 素材 | 档位 | 改前 keep | 改后 keep | 改后内部 keep | 改前 Δ | 改后 Δ | 改后 risk |
|---|---|---|---|---|---|---|---|
| acne | 自然 | 0.4744 | **0.6887** | 0.7856 | 0.0284 | 0.0288 | 0.150 |
| acne | 精修 | 0.4391 | **0.6288** | 0.7212 | 0.0434 | 0.0441 | 0.296 |
| acne | 高级 | 0.4145 | **0.5925** | 0.6677 | 0.0616 | 0.0620 | 0.422 |
| rough_tone | 自然 | 0.4743 | **0.7167** | 0.7822 | 0.0348 | 0.0346 | 0.156 |
| rough_tone | 精修 | 0.4467 | **0.6684** | 0.7167 | 0.0533 | 0.0535 | 0.304 |
| rough_tone | 高级 | 0.4323 | **0.6470** | 0.6615 | 0.0769 | 0.0766 | 0.430 |
| good_skin | 自然 | 0.4949 | **0.7064** | 0.7878 | 0.0292 | 0.0308 | 0.142 |
| good_skin | 精修 | 0.4639 | **0.6625** | 0.7296 | 0.0439 | 0.0438 | 0.274 |
| good_skin | 高级 | 0.4412 | **0.6214** | 0.6785 | 0.0620 | 0.0627 | 0.390 |
| side_face | 自然 | 0.4828 | **0.7049** | 0.7825 | 0.0350 | 0.0339 | 0.157 |
| side_face | 精修 | 0.4550 | **0.6515** | 0.7175 | 0.0533 | 0.0519 | 0.305 |
| side_face | 高级 | 0.4392 | **0.6262** | 0.6630 | 0.0770 | 0.0752 | 0.430 |

结论：四素材 × 三档全部落进 0.55–0.75；自然 > 精修 > 高级，自然−高级差 0.043–0.096；**整体变化量（Δ）与阶段 0 基本持平**（自然档 Δ 0.0284→0.0288 等），说明不是靠减弱磨皮换指标，而是把被抹掉的高频还回来。

### 5.2 仅磨皮 72/55/28（t1，与 `stage_baseline.json` 的 skin_only 同参数）

| 素材 | 改前 keep | 改后 keep | 改前 Δ | 改后 Δ | 改后内部 keep | 改后 risk |
|---|---|---|---|---|---|---|
| acne | 0.5037 | 0.6594 | 0.0233 | 0.01975 | 0.6787 | 0.398 |
| rough_tone | 0.4672 | 0.6407 | 0.0276 | 0.02308 | 0.6759 | 0.398 |
| good_skin | （阶段 0 无此样参数值） | 0.6585 | — | 0.01982 | 0.6921 | 0.361 |
| side_face | 0.4778 | 0.6371 | 0.0281 | 0.02285 | 0.6772 | 0.399 |

平均 keep = **0.6489**（改前 0.467–0.504 → 目标区间 0.55–0.75 ✓）。

### 5.3 眼周（t3，eyes_only = dark_circles 90 / eye_lines 70；眼下 = `under_eye_weight>0.15` 区域）

| 素材 | 改前眼下局部 Δ | 改后眼下局部 Δ | 改后 luma 增益 | 黑眼圈 L* 间隙缩小 | 眼下局部对比度（3×3std） | 峰值 luma（过曝检查） | 全皮肤 Δ（口径稀释） | 眼环细纹 keep |
|---|---|---|---|---|---|---|---|---|
| acne | 0.0204–0.0340（4 素材范围） | **0.0363** | +0.0367 | −3.84 L* | 0.03832→0.03625（ratio 0.946） | 0.632 | 0.00166 | 0.9737 |
| rough_tone | 同上 | **0.0425** | +0.0432 | −4.57 L* | 0.03202→0.02909（ratio 0.909） | 0.602 | 0.00256 | 0.9699 |
| good_skin | 同上 | **0.0276** | +0.0274 | −2.87 L* | 0.03230→0.03054（ratio 0.945） | 0.726 | 0.00172 | 0.9702 |
| side_face | 同上 | **0.0406** | +0.0412 | −4.51 L* | 0.02753→0.02642（ratio 0.960） | 0.571 | 0.00252 | 0.9717 |

- 改后眼下局部 Δ 比改前提升约 25–35%；提亮量控制在 ≤12 L*，峰值 luma 0.57–0.73 无过曝。
- 局部对比度（眼下 3×3 亮度标准差均值）下降 4–9%（ratio 0.909–0.960）：黑眼圈明暗结构被削弱，但没有被压平成死板区域（若 ratio 过低反而说明提亮过度/发灰）。
- 全皮肤平均 Δ 仍只有 0.0017–0.0026（眼下区只占皮肤 5–8%），**这是口径稀释，不是无效**；报告与测试一律使用局部指标。
- 眼部细纹：眼环区域拉普拉斯 keep 0.970–0.974（≈3% 高频被平滑），`clean` 但弱，见 §7 限制。

### 5.4 嘴部（t4，两嘴角 landmark）

| 素材 | 改前 mask / 处理权重 | 改后 mask / 处理权重 | 改后下巴保留率 | 改后人中保留率 |
|---|---|---|---|---|
| acne | 0.906 / 0.831 | **0.000 / 0.000** | 1.000 | 1.000 |
| rough_tone | 0.792 / 0.660 | **0.000 / 0.000** | 1.000 | 1.000 |
| good_skin | 0.869 / 0.795 | **0.000 / 0.000** | 1.000 | 1.000 |
| side_face | 0.894 / 0.839 | **0.000 / 0.000** | 1.000 | 1.000 |

阶段 0 `beauty_baseline.json` 的 `maskAlphaAtMouth` = 0.8865 / 0.7950 / 0.8370 / 0.8814 / 0.7488 / 0.8817（6 素材 0.75–0.89），与本次复核一致。任务目标「嘴部权重 0.75–0.89 → 接近 0」达成。

### 5.5 over_smooth_risk（t5）

| 输入 | 改前 | 改后 risk | 改后内部 keep1（合成模糊行给 尺度1/尺度2/blended） |
|---|---|---|---|
| 好皮肤原图 identity | 0.000 | **0.000** | 1.0000 / 1.0000 / 1.0000 |
| acne 强度 20 | 0.000 | 0.037 | 0.8352 / — / — |
| acne 强度 40 | 0.000 | 0.214 | 0.7579 |
| acne 强度 60 | 0.000 | 0.352 | 0.6987 |
| acne 强度 72 | 0.000 | 0.398 | 0.6787 |
| acne 强度 90 | 0.000 | 0.446 | 0.6583 |
| acne 强度 100 | 0.000 | 0.467 | 0.6491 |
| good_skin 强度 20→100 | 0.000 | 0.024 → 0.422 | 0.8405 → 0.6647（单调） |
| 合成 8px 盒式过度磨皮（acne） | 0.000 | **1.000** | 0.3937 / 0.4593 / 0.4101 |
| 合成 8px 盒式过度磨皮（good） | 0.000 | **0.907** | 0.4415 / 0.5193 / 0.4609 |

- 改前：6 素材 × 3 档共 18 次真实渲染，`beauty_baseline.json` 全部 0.000（恒 0 假指标）。
- 改后：好皮肤原图 = 0，真实三档 = 0.142–0.430（自然 < 精修 < 高级，随强度单调），合成过度磨皮 = 0.907–1.000（高风险）。
- 单调性说明：外部高频 keep 在强度 >60 后饱和（强度只作用于高频回注，而后段双边网格/融合已到极限），因此风险使用**内部两尺度 keep**；在 tex/detail 固定时对强度严格单调（t5 断言「最高−最低 ≥0.20、全程不下降」）。

---

## 6. 新增测试与回归

新测试文件：`src-tauri/tests/v2_phase_b_skin_quality.rs`（约 880 行）。

| 测试 | 断言 | 是否通过 |
|---|---|---|
| `t1_texture_retention_in_target_band` | 仅磨皮 72/55/28 的 4 素材外部 keep ∈[0.55,0.75]，且 Δ>0.01 | ✅ |
| `t2_three_tiers_are_distinct` | 自然>精修+0.010、精修>高级+0.005、自然−高级≥0.030；自然档∈[0.60,0.75]、高级档∈[0.52,0.68]；risk 自然+0.08<高级 | ✅ |
| `t3_eye_area_has_visible_effect` | 眼下局部 Δ≥0.025 且 luma 增益≥0.02、黑眼圈间隙缩小≥1.5 L*、局部对比度 ratio≤1.01、峰值 luma≤0.99（无过曝）、眼环细纹 keep<0.995、全皮肤 Δ>0.001（链路真实执行） | ✅ |
| `t4_mouth_weight_excluded` | 两嘴角 mask/处理权重<0.05；下巴/人中保留率>0.80；修复前嘴角≥0.50/0.40（证明复现了阶段 0 缺陷） | ✅ |
| `t5_over_smooth_risk_discriminates` | identity risk<0.05；引擎强度 20→100 风险单调不降且最高−最低≥0.20；8px 合成模糊 risk≥0.85 且高于引擎最大风险；note 标注「结构代理」 | ✅ |
| `t6_phase0_baseline_inputs_comparison` | 与阶段 0 完全同输入（真实 AI 建议）三档 keep∈[0.55,0.75] | ✅ |

命令与结果（均在本机 16GB、`--test-threads=1` 下实跑）：

```
cargo test --test v2_phase_b_skin_quality -- --test-threads=1
→ 6 passed; 0 failed; 0 ignored; finished in 63.83s（首次完整运行为 69.89s）

cargo test --lib -- --test-threads=1
→ 626 passed; 0 failed; 3 ignored; finished in 27.57s
   （阶段 A 基线 603；本次新增 11 个单测：report.rs 6 个 + lip_exclusion.rs 5 个）

cargo test --test one_click_regression -- --test-threads=1
→ 4 passed; 0 failed; finished in 100.08s
```

复现单测数据（不带 `--nocapture` 时看不到表，需要）：

```
cargo test --test v2_phase_b_skin_quality -- --nocapture --test-threads=1
```

---

## 7. 未解决项与限制（如实说明）

1. **over_smooth_risk 只是结构代理，不是视觉质量**。没有人工评分/感知标定；阈值 0.86 / 0.42 依据「identity=1.0、真实三档 0.66–0.79、合成结构性抹平 0.41–0.46」标定，换素材/换分辨率可能有 ±0.1 级偏移。已在 `report.rs` 模块文档、`OVER_SMOOTH_IS_VISUAL_QUALITY=false`、note 文案三重声明；不得用于对外宣称「肤质评分」。
2. **`quality_blocks` 阻断阈值未变**（`skin_engine.rs:249` 仍要求 `over_smooth_risk>=1.0`）。真实照片改后风险最高 0.47，不会触发阻断；若 lead 希望 0.75 即阻断/重试，需要单独决策改该阈值（本阶段为保持行为稳定未动）。`protected_leak` 在真实渲染仍恒 0.5（本次不在范围内，建议后续单独处理）。
3. **texture 参数语义冲突**：`texture=0` 时引导滤波 eps 从 0.004 升到 0.024（`skin_engine.rs:72`），低频更接近原图，导致极端参数 (smooth=100, texture=0, detail=0) 的内部 keep（0.7675）反而高于 (100,55,28)（0.6491）。因此「极端参数 = 高风险」不成立，t5 用「固定 tex/det 的强度扫描 + 合成模糊」证明单调性；若要修，需要拆分 texture 的「回注比例」与「eps 平滑」两种语义，属于参数模型重构，需 lead 决策。
4. **眼周受 5 点几何限制**：无 478 点/无 Face Parsing（许可待核验），眼下区域只有椭圆先验，眼袋形态、泪沟、眼睑边界无法精确定位；黑眼圈处理仍要求蒙版 alpha>0.02，被 6 类模型判为非皮肤的眼下像素不会被处理（实际覆盖 651–1053px）；提亮用加法（非颜色迁移），深色黑眼圈只能部分减淡；细纹处理较弱（眼环 keep≈0.97）。侧脸、浓妆、戴眼镜素材未单独验证。
5. **嘴部受 5 点几何限制**：唇带是几何近似，无法区分唇线/唇峰/唇色；张嘴笑时嘴角坐标本身有误差，跨度检查（0.25–1.6 眼距）只能挡住明显错点；几何兜底不改变 `skin_segmentation` 产出的原始蒙版（该模块禁改），因此直接消费 `build_skin_mask` 的其它调用方仍会看到嘴角 0.74–0.92 —— 本阶段通过 `apply_face_retouch` 入口统一过滤解决渲染链路，建议后续把唇带保护并入 `skin_segmentation`（需 lead 扩权）。
6. **口径限制**：预览素材 1600px、人脸很小（eyeDistance 41.7–57.5px），眼周区域约 20–40px，局部指标有噪声；40MP 原图因内存/swap 未使用，全分辨率下的数值需 lead 在充足内存环境复测。外部「高频保留率」用 4 邻域拉普拉斯（阶段 0 同口径），与内部 `quality` 的梯度口径不同（内部系统性高 0.06–0.14），报告已分列两个口径，不混用。
7. **与阶段 E 的接口**：`src-tauri/src/image_engine/qc.rs:270` 的注释仍描述「over_smooth_risk 是透传值…不能用于区分过度磨皮」，该文件属 image_engine（本阶段禁改），其单测只验证透传/分类不会失败；建议 lead 协调阶段 E 更新注释与分类口径。
8. 阶段 0 的 `blemish_only`（修 9–11 个痘，Δ 0.0011–0.0020、keep 0.99）不在本阶段范围，仍由 lead 的 `blemish.rs` 负责。

---

## 8. 改动文件与工作区状态（供 lead 汇总）

- 修改：`src-tauri/src/ai_engine/retouch/quality.rs`、`skin_engine.rs`、`eyes.rs`、`mod.rs`
- 新增：`src-tauri/src/ai_engine/retouch/report.rs`、`src-tauri/src/ai_engine/retouch/lip_exclusion.rs`、`src-tauri/tests/v2_phase_b_skin_quality.rs`、`docs/AI_ENGINE_V2_PHASE_B_SKIN_QC.md`
- 未触碰：`retouch/blemish.rs`、`ai_engine/perception/**`、`face_reshape/**`、`image_engine/**`、`src/**`（前端）；未执行任何 git 写操作（他人阶段 C/D/E 的改动已由各自提交，工作区当前只含本任务改动）。
- 临时诊断测试 `src-tauri/tests/v2_phase_b_skin_diag.rs` 已删除（其标定数据已全部并入本报告与 `report.rs` 模块文档）。
