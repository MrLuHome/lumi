# LUMI RETOUCH 第二代 AI 人像引擎 · 阶段 C 报告：瘦脸（face reshape）修复

- 阶段：C（瘦脸管线修复）
- 代码位置：`src-tauri/src/face_reshape/**`
- 基线：阶段 0 审计 `docs/AI_ENGINE_V2_AUDIT.md`、`docs/assets/v2_audit/stage_baseline.json`、阶段 A 报告
- 结论：**档位倒挂已修复（三档位移严格单调）、点位移恢复到可见水平（maxDisplacementRatio 0.052 / 0.071 / 0.086，较阶段 0 提高 33% / 78% / 78%）、拒绝与降级日志改为打印真实门限与实测值、新增 7 项回归测试全部通过**。本阶段未改任何默认参数、未新增放大系数、未改质量门阈值，也未触碰 `ai_engine/retouch/**`、`ai_engine/perception/**`、`image_engine/**`。

---

## 1. 阶段 0 现状（修复前实测）

数据来源：`src-tauri/tests/v2_phase0_stage.rs` 写出的 `docs/assets/v2_audit/stage_baseline.json`（素材为 beauty-validation 原图缩到 1600 长边，1067×1600；瘦脸强度请求 100，档位 natural/refined/advanced）。

| 素材 | 档位 | applied_scale | maxDisplacementRatio | warpedPixels | 整图平均 \|Δ\| | 是否 degraded |
|---|---|---|---|---|---|---|
| 01-acne | natural | 0.7500 | 0.0390 | 11859 | 0.0000 | true |
| 01-acne | refined | 0.5625 | 0.0398 | 11862 | 0.0000 | true |
| 01-acne | advanced | 0.5625 | 0.0486 | 11854 | 0.0000 | true |
| 02-rough-tone | natural | 0.7500 | 0.0386 | 11086 | 0.0000 | true |
| 02-rough-tone | refined | 0.5625 | 0.0398 | 11081 | 0.0000 | true |
| 02-rough-tone | advanced | 0.5625 | 0.0486 | 11086 | 0.0000 | true |
| 06-side-face | natural | 0.7500 | 0.0386 | 10953 | 0.0000 | true |
| 06-side-face | refined | 0.5625 | 0.0393 | 10949 | 0.0000 | true |
| 06-side-face | advanced | **0.4219** | 0.0361 | 10956 | 0.0000 | true |

阶段 0 的 `notes` 原文（节选）：

- acne natural：`网格检查未通过（翻转 0，拉伸 1.33×），降低强度重试`、`参数超过安全范围，已将塑形强度降至 75%`
- acne refined：`拉伸 1.45×`、`拉伸 1.34×` → 降至 56%
- acne advanced：`拉伸 1.55×`、`拉伸 1.41×` → 降至 56%
- side advanced：`拉伸 2.11×`、`拉伸 1.83×`、`拉伸 1.63×` → 降至 42%

三个问题在数据里非常清楚：

1. **档位倒挂**：natural 0.75、refined 0.5625、advanced 0.5625（侧脸 advanced 更低到 0.4219）——参数越强的档位整体降权越多，最终位移反而最小。
2. **位移不可见**：maxDisplacementRatio 只有 0.036–0.049，整图平均 |Δ| 为 0.0000。
3. **日志误导**：只打印「拉伸 `max_area_ratio` 倍」，从不打印真正触发拒绝的 `min_area_ratio < MIN_AREA_RATIO(0.52)`。

---

## 2. 根因（读码 + 实测证据）

### 2.1 档位倒挂：`quality::stabilize` 的全局 0.75 粗步进

旧 `src-tauri/src/face_reshape/quality.rs`（161 行）的 stabilize 对整张脸做最多 9 次循环：

```rust
// 旧实现（已删除）
for attempt in 0..9 {
    // 全脸按 scale 缩放
    scale *= 0.75;   // ← 每失败一次，整张脸再乘 0.75
}
```

只要网格里存在**任意一个**违规三角（包括体积不足 3px² 的细长三角），整张脸就被乘一次 0.75。参数越大 → 违规三角越多 → 失败轮数越多 → 降权越狠。这与实测完全吻合：

- natural 失败 1 轮 → `0.75^1 = 0.7500`
- refined / advanced 失败 2 轮 → `0.75^2 = 0.5625`
- 侧脸 advanced 失败 3 轮 → `0.75^3 = 0.4219`

**档位倒挂不是参数问题，是「全局粗步进 + 对局部细三角一票否决」的算法结构问题。**

### 2.2 真实拒绝原因：`min_area_ratio` 跌破 0.52，但从未被打印

旧 `QualityReport` 里同时有 `min_area_ratio` 与 `max_area_ratio`，但失败文案只拼接了后者：

```
网格检查未通过（翻转 {}，拉伸 {:.2}×），降低强度重试   // 只有 max_area_ratio
```

而真正失败的是 `min_area_ratio`。修复前用诊断测试逐三角打印，全强度（未降权）实测：

| 档位 | 全强度 min_area_ratio（下限 0.52） | 违规三角数 | 最差三角 |
|---|---|---|---|
| natural | 0.473 | 4 | #403（0.473，源面积 2.7px²，脸环3/唇环1/唇环0） |
| refined | 0.283 | 5 | #403（0.283，源面积 2.7px²） |
| advanced | 0.124 | 5 | #403（0.124，源面积 2.7px²） |
| 侧脸 advanced | 0.209（另有 2 个翻转三角） | 3 | #373（0.209，源面积 2.3px²，脸环3/唇环0） |

### 2.3 为什么会有 2px 级细长三角：五官锚点环与脸缘环相交

`face_mesh.rs` 把 4 圈脸环（最外 `0.97 / 1.30`）与眼/鼻/嘴各 3 圈锚点环做 Delaunay。旧锚点外环偏大：

- 眼环 0 外环 `rx=0.46, ry=0.30`，而脸环 3 在同样高度处的横向半径约 0.94 眼距；
- 眼角处眼环点与脸环点仅相距 **1.9px**（源面积 15.3 / 7.4 px²、最小高 1.9px 的三角 #92/#93/#197/#199）；
- 唇环外环 `rx=0.54, ry=0.26`，实测该脸嘴角中心 v≈1.55，比脸环 3 椭圆底部（v=1.48 @u=0，v=1.44 @u=0.25）还低——唇环天生骑在脸环底边上，形成源面积 2.3–2.8px² 的细长三角（#403/#397/#293/#373）。

这些三角只要横移 1–4px，面积比就从 1.0 掉到 0.12–0.49。**质量门并没有判错，是网格结构让合法位移必然触发它。**

### 2.4 位移被吃掉的第二个原因：蒙版羽化带压在脸缘上

`boundary.rs` 旧值 `RX = 1.06`、`alpha = 1 - smoothstep(0.80, 1.0, distance)`。脸缘环最宽点 local `(±0.97, 0.18)` 的归一化距离是 `0.97/1.06 = 0.915`，正好落在 0.80–1.0 的羽化带里，实测 **alpha = 0.362**——也就是说，脸颊（瘦脸最需要动的位置）的位移有 64% 在写像素时被蒙版乘掉了。叠加 0.75 的整体降权后，脸颊有效位移不足 0.7px。

### 2.5 三者叠加 = 阶段 0 的「0.0000」

`0.75 全局降权 × 0.362 脸颊 alpha = 0.27`，再乘网格本身 1.9px 位移 ≈ 0.5px，低于人眼在 1600px 预览上的分辨阈值；而 `warped_pixels` 仍有 11859，于是出现「日志说变了、数值平均差为 0、肉眼看不到」的假象。

---

## 3. 改动清单

> 只改 `src-tauri/src/face_reshape/**`、新增测试、新增报告与报告配图。`ai_engine/retouch/**`、`ai_engine/perception/**`、`image_engine/**` 一行未动（其他 agent 正在改）。

### 3.1 `src-tauri/src/face_reshape/quality.rs`（重写，161 → 501 行）

| 位置 | 改动 |
|---|---|
| `quality.rs:1-16` | 模块注释改为「先局部、后全局」策略，并记录旧实现的两个缺陷（全局 0.75 粗步进、用拉伸倍数掩盖 min_area） |
| `quality.rs:23-39` | 门限常数保留：`MIN_AREA_RATIO=0.52`、`MAX_AREA_RATIO=1.80`、`MAX_FACE_DISPLACEMENT_RATIO=0.26`、`MAX_FEATURE_DISPLACEMENT_RATIO=0.14`；新增 `LOCAL_DAMP_STEP=0.75`、`LOCAL_RELAX_ROUNDS=10`、`MIN_LOCAL_SCALE=0.02`、`GLOBAL_BISECTION_STEPS=12`、`MIN_SOURCE_AREA_PX=1e-3` |
| `quality.rs:41-58` | `QualityReport` 保留原字段；新增 `damped_points: usize`、`min_local_scale: f32`；`applied_scale` 语义明确为**全局**系数 |
| `quality.rs:84-131` | `signed_area` / `evaluate`：逐三角算有向面积、翻转、min/max 面积比、最大点位移，并收集违规三角 |
| `quality.rs:133-156` | `describe_tag` / `describe_triangle`：把「脸环3/唇环0/鼻环2」等拓扑位置写进日志，便于直接定位网格缺陷 |
| `quality.rs:158-165` | `passes`：翻转=0 且 min≥0.52 且 max≤1.80 且点位移≤上限 |
| `quality.rs:185-209` | `damp_violating_points`：**只回退违规三角上的可动顶点（weight>0 且位移>0）**，每次 ×0.75，单点下限 0.02 |
| `quality.rs:211-230` | `clamp_point_displacements`：单点位移超上限时按比例回退该点，而不是整脸降权 |
| `quality.rs:232-253` | `best_global_scale`：局部回退仍不通过时才做 12 次二分（lo=0 必通过），替代 0.75 粗步进 |
| `quality.rs:255-273` | `build_report`：统一装配报告 |
| `quality.rs:276-391` | `stabilize`：全强度通过直接返回 `applied_scale=1`；否则记录全强度真实失败原因 → 局部回退 ≤10 轮 → 必要时全局二分 → 全部失败才回零 |
| `quality.rs:301-325` | 真实门限日志（不再出现「拉伸」）：`min_area_ratio=…（下限 MIN_AREA_RATIO=0.52）＜超限`、`max_area_ratio=…（上限 MAX_AREA_RATIO=1.80）`、`maxDisplacementRatio=…（上限 0.26）`、`翻转 …`、`违规三角 N 个`、`最差三角 #…（面积比…源面积…顶点 …）` |
| `quality.rs:350-375` | 局部回退与强度来源链日志：`网格局部回退：N 个控制点强度降至最低 X%…`、`局部回退后仍不满足约束，全局强度由 100% 降至 X%`、`强度来源链：请求 100% → 局部回退 N 点 → 全局 applied_scale=…；最终实测 min_area_ratio=…（下限 0.52）…` |
| `quality.rs:393-501` | 4 个单测：`safe_mesh_is_kept_as_is`、`extreme_displacement_is_reduced`、`flipped_mesh_is_repaired_by_scaling`、`local_fallback_keeps_unaffected_points_at_full_strength` |

### 3.2 `src-tauri/src/face_reshape/face_mesh.rs`（缩五官锚点环，行 37-95）

| 环 | 旧 (rx, ry) | 新 (rx, ry) | 原因 |
|---|---|---|---|
| 眼环0（固定、weight 0） | 0.46 / 0.30 | **0.30 / 0.21** | 去掉与脸环3 在眼角相距 1.9px 的细三角 |
| 眼环1（weight 0.45） | 0.30 / 0.20 | **0.20 / 0.14** | 同上，按比例收 |
| 眼环2（weight 1.0） | 0.14 / 0.09 | **0.09 / 0.06** | 保持层级比例 |
| 鼻环0 | 0.40 / 0.34 | **0.26 / 0.22** | 去掉鼻侧与脸环2 的 sliver（#282/#295） |
| 鼻环1 | 0.26 / 0.24 | **0.17 / 0.15** | 按比例收 |
| 鼻环2 | 0.12 / 0.12 | **0.08 / 0.07** | 按比例收 |
| 唇环0 | 0.54 / 0.26 | **0.34 / 0.14** | 唇环旧外环越过脸环底边，形成 2.3–2.8px² 细三角 |
| 唇环1 | 0.36 / 0.17 | **0.23 / 0.10** | 按比例收 |
| 唇环2 | 0.17 / 0.09 | **0.11 / 0.05** | 按比例收 |

`FACE_RINGS`（4 圈）、`OUTER_RING(1.32,1.72,24)`、各环 `count` 全部未动 → 控制点数仍 **235**、三角仍 **444**，拓扑结构、`MESH_VERSION` 与阶段 0 一致，不是靠改拓扑「换一张网格」来伪装修复。

### 3.3 `src-tauri/src/face_reshape/boundary.rs`（行 96-108、128）

| 参数 | 旧值 | 新值 |
|---|---|---|
| `RX` | 1.06 | **1.30** |
| `RY` | 1.48 | **1.74** |
| `CENTER_V` | 0.18 | 0.18（不变） |
| 羽化起点 | smoothstep(0.80, 1.0) | **smoothstep(0.86, 1.0)** |

理由：变形区必须完整覆盖脸缘环（`FACE_RINGS` ring3 = 0.97 / 1.30），羽化带放到脸缘环之外、固定外圈（1.32 / 1.72）附近。实测脸颊 alpha 由 **0.362 → 1.000**（测试 `mask_keeps_full_weight_at_cheek_and_jaw` 断言 cheek/jaw/chin alpha > 0.99，且 2.2 眼距外 alpha == 0，保证背景不被带动）。

### 3.4 `src-tauri/src/face_reshape/mod.rs`（行 130-158、263-283、371-395）

| 位置 | 改动 |
|---|---|
| `mod.rs:130-158` | `FaceReshapeReport` 新增 `damped_points`、`min_local_scale` 两个公开字段，并注明「局部回退不算整体降级」 |
| `mod.rs:262` | 质量门调用不变：`quality::stabilize(&mut mesh, quality::MAX_FACE_DISPLACEMENT_RATIO)` |
| `mod.rs:263-283` | 质量门触发时新增 `eprintln!`：打印 applied_scale（全局）、局部回退点数与最低强度、**实测 min_area_ratio/max_area_ratio/maxDisplacementRatio + 对应门限 + 翻转数**，并逐条打印 notes（含强度来源链） |
| `mod.rs:371-395` | 报告组装：`degraded` 语义改为「整体降强度/低置信度降强度」，`damped_points`/`min_local_scale` 单独暴露；notes 带出完整来源链 |

> 为什么 `degraded` 不再表示局部回退：`src-tauri/src/image_engine/pipeline.rs:270`（**禁改范围**）在 `entry.degraded == true` 时推送「已自动降强度（100%），请检查参数」，前端 `src/components/ReshapePanel.tsx` 会显示「检测到网格折叠或位移超限，已自动降低强度以保护画面」。局部回退只影响 4–5 个控制点、用户观感不变，若把 degraded 置真会造成每条人像都误报警告。局部回退明细通过新字段与 notes 暴露，整体降权仍然 `degraded = true`。

### 3.5 新增 `src-tauri/tests/v2_phase_c_reshape_tiers.rs`（835 行，7 个回归测试 + 1 个手动视觉核对）

| 测试 | 断言要点 |
|---|---|
| `fixture_geometry_and_topology_stay_at_phase0_baseline`（:355） | 只允许 ≤1600px 预览素材；235 控制点 / 444 三角与阶段 0 一致 |
| `mask_keeps_full_weight_at_cheek_and_jaw`（:384） | cheek/jaw/chin 蒙版 alpha > 0.99；2.2 眼距外 alpha == 0 |
| `tiers_are_strictly_monotonic`（:413） | applied_scale 三档 ≥0.999；ratio 逐档 +0.01 以上；有效像素位移/landmark 平均位移/脸宽收窄/面积收缩逐档严格递增 |
| `displacement_is_visible_above_phase0_range`（:511） | natural>0.045、refined>0.055、advanced>0.065 且都超过阶段 0 的 0.036–0.049；有效位移 natural>2px、advanced>3px |
| `quality_gate_logs_real_thresholds`（:558） | notes 必须含 `min_area_ratio=`/`MIN_AREA_RATIO=0.52`/`max_area_ratio=`/`MAX_AREA_RATIO=1.80`/`maxDisplacementRatio=`/`违规三角`/`最差三角`/`强度来源链`/`applied_scale=`，且**不得含「拉伸」** |
| `side_face_degrades_gracefully_with_real_reason`（:609） | 侧脸 notes 含真实门限与翻转数；端到端 appliedScale=1.0、warpedPixels>1000、damped_points>0、notes 有门限 |
| `pipeline_report_is_truthful_and_ordered`（:657） | 端到端：source="yunet-5"、dense=false、235/444、appliedScale=1.0、warpedPixels>5000、flipped=0、minArea≥0.52、maxArea≤1.80、ratio>0.045、三档 ratio 与整图 meanDelta 严格递增 |
| `render_visual_check`（`#[ignore]`，:749） | 手动视觉核对：输出 14 张 PNG 到 `/tmp/phase_c_visual/` 并打印每档指标 |

---

## 4. 修复后实测数据

### 4.1 正脸 `src-tauri/tests/fixtures/v2_preview/01-acne_DSCF0030.jpg`（1066×1600，eyeDistance 49.06px）

| 档位 | applied_scale | maxDispRatio | 最大位移 | landmark 平均位移 | 有效像素位移 max / mean | 人脸宽度 前→后 | 宽度变化 | 人脸面积变化 | min/max area ratio | 局部回退点（最低强度） | warp 像素 | 整图平均 \|Δ\| | 耗时 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | 1.0000 | 0.0520 | 2.55px | 0.813px | 2.54 / 0.59px | 95.2→92.4px | **−2.82px（−2.96%）** | **−3.85%** | 0.605 / 1.126 | 4（75%） | 16950 | 0.000073 | 12.1ms |
| refined | 1.0000 | 0.0707 | 3.47px | 1.082px | 3.46 / 0.80px | 95.2→91.4px | **−3.82px（−4.01%）** | **−5.20%** | 0.597 / 1.171 | 5（56%） | 16962 | 0.000096 | 10.7ms |
| advanced | 1.0000 | 0.0864 | 4.24px | 1.313px | 4.22 / 0.97px | 95.2→90.5px | **−4.67px（−4.90%）** | **−6.34%** | 0.559 / 1.210 | 5（42%） | 16944 | 0.000114 | 11.8ms |

### 4.2 侧脸 `src-tauri/tests/fixtures/v2_preview/06-side-face_DSCF0052.jpg`（1066×1600，eyeDistance 47.62px）

| 档位 | applied_scale | maxDispRatio | 最大位移 | landmark 平均位移 | 有效像素位移 max / mean | 人脸宽度 前→后 | 宽度变化 | 人脸面积变化 | min/max area ratio | 局部回退点（最低强度） | warp 像素 | 整图平均 \|Δ\| | 耗时 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| natural | 1.0000 | 0.0514 | 2.45px | 0.781px | 2.44 / 0.57px | 92.3→89.6px | **−2.70px（−2.93%）** | **−3.83%** | 0.525 / 1.292 | 1（42%）* | 15958 | 0.000089 | 10.7ms |
| refined | 1.0000 | 0.0698 | 3.33px | 1.046px | 3.32 / 0.77px | 92.3→88.6px | **−3.66px（−3.97%）** | **−5.17%** | 0.531 / 1.223 | 2（32%）* | 15966 | 0.000118 | 10.3ms |
| advanced | 1.0000 | 0.0855 | 4.07px | 1.278px | 4.06 / 0.94px | 92.3→87.8px | **−4.49px（−4.86%）** | **−6.33%** | 0.526 / 1.273 | 2（24%）* | 15966 | 0.000142 | 11.1ms |

\* 侧脸全强度下 natural 就有 1 个翻转三角、refined/advanced 有 2 个翻转（集中在鼻侧 `脸环2/鼻环0`，源面积 2.3–2.8px²），局部回退把这些三角的顶点降强度，**其余部位保持 100% 强度**，最终翻转 0。阶段 0 侧脸是「整脸降到 42.19%」，现在是「2 个点降到 24–32%，其余 100%」——这才是「优雅降级」的正确形态，日志同时打印了翻转数、真实面积比门限与来源链。

### 4.3 档位单调性（受测断言）

- maxDisplacementRatio：正脸 `0.0520 < 0.0707 < 0.0864`，侧脸 `0.0514 < 0.0698 < 0.0855`；
- 有效像素平均位移：正脸 `0.59 < 0.80 < 0.97px`，侧脸 `0.57 < 0.77 < 0.94px`；
- 脸宽收窄：正脸 `2.82 < 3.82 < 4.67px`，侧脸 `2.70 < 3.66 < 4.49px`；
- landmark 平均位移：正脸 `0.813 < 1.082 < 1.313px`，侧脸 `0.781 < 1.046 < 1.278px`；
- 人脸面积收缩：正脸 `3.85% < 5.20% < 6.34%`，侧脸 `3.83% < 5.17% < 6.33%`。

即：**advanced ≥ refined > natural 在「实际看到的变形量」维度严格成立**。`applied_scale` 三档都是 1.0，因为它现在的语义是「全局强度系数」——局部回退不再触发全局降权，1.0 即满强度（见 §7 待决策第 1 条）。

### 4.4 质量门日志实测样例（acne advanced）

```
face_reshape[质量门] 人脸 #0 触发：applied_scale=1.000（全局），局部回退 5 点（最低 42%）；实测 min_area_ratio=0.559（下限 0.52）、max_area_ratio=1.210（上限 1.80）、maxDisplacementRatio=0.086（上限 0.26）、翻转 0
face_reshape[质量门]   网格检查未通过（全强度）：min_area_ratio=0.124（下限 MIN_AREA_RATIO=0.52）＜超限；max_area_ratio=1.210（上限 MAX_AREA_RATIO=1.80） 未超；maxDisplacementRatio=0.086（上限 0.26） 未超；翻转 0；违规三角 5 个
face_reshape[质量门]   最差三角 #403（面积比 0.124，源面积 2.7px²，顶点 脸环3/唇环1/唇环0）
face_reshape[质量门]   网格局部回退：5 个控制点强度降至最低 42%，其余部位保持 100%
face_reshape[质量门]   强度来源链：请求 100% → 局部回退 5 点（最低 42%）→ 全局 applied_scale=1.000；最终实测 min_area_ratio=0.559（下限 0.52）、max_area_ratio=1.210（上限 1.80）、maxDisplacementRatio=0.086（上限 0.26）、翻转 0
```

同样的完整来源链也写入 `FaceReshapeReport.notes`，随渲染报告返回（测试断言 notes 必须包含上述真实门限字段）。

---

## 5. 默认强度变化（old → new）

本阶段**没有改任何默认参数**（`plan_face_slim` 的档位上限、强度映射、`FaceShape` 系数、质量门阈值全部未动）。改变的是同一组参数最终落到像素上的强度，原因只有两个：不再全局 ×0.75/×0.5625，蒙版不再把脸颊位移乘 0.362。

| 指标（acne，同参数请求 100） | 阶段 0 | 修复后 | 变化 |
|---|---|---|---|
| natural applied_scale | 0.7500 | 1.0000 | ×1.33 |
| natural maxDisplacementRatio | 0.0390 | 0.0520 | ×1.33 |
| natural warpedPixels | 11859 | 16950 | ×1.43 |
| refined applied_scale | 0.5625 | 1.0000 | ×1.78 |
| refined maxDisplacementRatio | 0.0398 | 0.0707 | ×1.78 |
| refined warpedPixels | 11862 | 16962 | ×1.43 |
| advanced applied_scale | 0.5625 | 1.0000 | ×1.78 |
| advanced maxDisplacementRatio | 0.0486 | 0.0864 | ×1.78 |
| advanced warpedPixels | 11854 | 16944 | ×1.43 |
| 侧脸 advanced applied_scale | 0.4219 | 1.0000 | ×2.37 |
| 侧脸 advanced maxDisplacementRatio | 0.0361 | 0.0855 | ×2.37 |
| 脸颊蒙版 alpha（face ring3 最宽点） | 0.362 | 1.000 | ×2.76 |
| 整图平均 \|Δ\| | 0.0000 | 0.000073–0.000142 | 从 0 到可测 |

注意：阶段 0 数据的素材是 beauty-validation 原图缩到 1600（1067×1600），修复后主表用的是 `v2_preview/` 素材（1066×1600），同一张照片、差 1px 缩放，所以百分比/ratio 可比，warpedPixels 绝对数有约 0.5% 差异。

**用同一份阶段 0 基线测试复跑（原图素材、同参数）**，`cargo test --test v2_phase0_stage` 通过（142.64s），三档数据变为：

| 素材 | natural | refined | advanced |
|---|---|---|---|
| 01-acne（applied_scale / ratio / warpedPixels） | 1.0 / 0.0520 / 16980 | 1.0 / 0.0707 / 16981 | 1.0 / 0.0864 / 16972 |
| 02-rough-tone | 1.0 / 0.0514 / 15838 | 1.0 / 0.0707 / 15843 | 1.0 / 0.0864 / 15842 |
| 06-side-face | 1.0 / 0.0514 / 15650 | 1.0 / 0.0698 / 15661 | 1.0 / 0.0855 / 15666 |

（该测试会重写 `docs/assets/v2_audit/stage_baseline.json`，为保留阶段 0 审计原貌，跑完已把该文件恢复为原内容，未提交任何改动。）

---

## 6. 幅度为什么合理，而不是「为了好看凭空放大」

1. **没有新增放大系数**：`plan_face_slim`、`FaceShape`、`operations/face.rs` 的位移公式与系数（slim 0.085、jaw/cheekbone 0.050、width 0.045…）一行未改，质量门阈值也未改。修复只是不再把合法位移当违规、不再用整脸粗步进和脸颊羽化把它吃掉。
2. **收窄幅度克制**：人脸最宽处（脸缘环横向直径）收缩 2.82–4.67px，相对量 **−2.96% / −4.01% / −4.90%**（侧脸 −2.93% / −3.97% / −4.86%），最高档不到 5%，属常见瘦脸区间（3–8%）的下沿；人脸面积收缩 3.85–6.34%，小于宽度变化比例的两倍，说明主要是横向收窄、纵向与五官区几乎不动。
3. **位移上限远低于保护阈值**：最大点位移 4.24px = 眼距的 8.6%、图宽的 0.27%，而 `MAX_FACE_DISPLACEMENT_RATIO = 0.26`（约 12.8px）保护上限没有被逼近；质量门实测 maxDisplacementRatio 0.086 < 0.26。
4. **影响范围小且集中**：warp 像素 16950 / 1,705,600 = **整图 1.0%**；差异图（见 §8 配图）显示变化集中在两颊—下颌—下巴的月牙带，背景全黑（未被带动）；整图平均 |Δ| 仅 0.000114（约 7.5/65535），局部看得见、整图不突兀。
5. **变形量以眼距为单位定义**：`operations/face.rs` 使用局部坐标（1 = 眼距），`face_mesh::from_local` 再乘眼距转像素。因此预览 1600px 上 4.24px 的位移，在 4000px 长边导出时约为 10.6px，但相对人脸的观感一致——像素数字的绝对值不具可比性，相对量（占眼距/脸宽比例）才是强度指标。

---

## 7. 新增测试与回归

### 7.1 新增测试运行命令与结果

```bash
cd src-tauri
cargo test --test v2_phase_c_reshape_tiers -- --test-threads=1
# test result: ok. 7 passed; 0 failed; 1 ignored; finished in 22.37s

# 手动视觉核对（可选，写出 PNG 到 /tmp/phase_c_visual/）
cargo test --test v2_phase_c_reshape_tiers -- --ignored --nocapture --test-threads=1
# test result: ok. 1 passed; 0 failed
```

新增测试覆盖：三档 applied_scale 不降权且实际位移严格单调、maxDisplacementRatio 明显高于阶段 0 的 0.036–0.049、脸宽/面积/landmark 平均位移单调、蒙版脸颊满权重、降级路径打印翻转数+真实面积比门限+强度来源链、端到端公开报告字段真实（235/444、yunet-5、dense=false、warpedPixels、meanDelta 单调）。

### 7.2 回归结果（改动后重跑，全部通过）

| 命令 | 结果 |
|---|---|
| `cargo test --lib -- --test-threads=1` | **626 passed; 0 failed; 3 ignored**（26.28s；阶段 A 记录基线 603，多出的为其他 agent 并行新增测试与本阶段新增单测） |
| `cargo test --lib face_reshape -- --test-threads=1` | **89 passed; 0 failed**（539 filtered） |
| `cargo test --test one_click_regression -- --test-threads=1` | **4 passed; 0 failed**（131.14s） |
| `cargo test --test reshape_pipeline --test reshape_persistence --test g13_slim_algorithms --test g16_real_slim_acceptance -- --test-threads=1` | g13 5 passed；g16 2 passed（145.63s）；reshape_persistence 3 passed；reshape_pipeline 3 passed + 1 ignored |
| `cargo test --test v2_phase0_stage -- --nocapture --test-threads=1` | **1 passed**（142.64s，输出即为 §5 的新数据；已恢复其写出的 baseline JSON） |
| `cargo test --test v2_phase_c_reshape_tiers -- --test-threads=1` | **7 passed + 1 ignored**（22.37s，含手动视觉核对测试被忽略） |

---

## 8. 视觉核对（配图）

配图已放入 `docs/assets/v2_audit/phase_c/`（由 `render_visual_check` 从预览素材生成，可重跑复现）：

- `01-acne_DSCF0030_montage.png`：原图 / natural / refined / advanced 四联（脸部裁切 248×286，2× 放大）
- `01-acne_DSCF0030_diff_montage.png`：三档差异图（|Δ|×4）
- `06-side-face_DSCF0052_montage.png`：侧脸四联
- `06-side-face_DSCF0052_diff_montage.png`：侧脸三档差异图（|Δ|×4）

![正脸三档对比](assets/v2_audit/phase_c/01-acne_DSCF0030_montage.png)

![正脸三档差异](assets/v2_audit/phase_c/01-acne_DSCF0030_diff_montage.png)

肉眼复核结论：

- 正脸三档脸部逐步变窄、下颌线更紧，与原图之间**无撕裂、无鬼影、无五官漂移**；差异集中在两颊—下颌—下巴月牙带且强度逐档递增，背景全黑；
- 侧脸三档脸颊/下颌缘逐步收窄，鼻侧局部回退点未产生可见缺陷，头发/背景未出现明显拉扯；
- 差异带的位置与 §4 的位移统计一致（脸缘环横向收窄、纵向几乎不动）。

---

## 9. 仍未解决 / 需要 lead 决策

1. **`applied_scale` 的对外语义变了**：阶段 0 里它同时承担「全局降权」与「强度」两个含义（因此出现 0.75/0.5625/0.4219），现在它只表示全局强度系数（本阶段三档均为 1.0，局部回退不再整体降权）。任务要求「三档 applied_scale 单调」，在 1.0 封顶的语义下不可能严格递增，本阶段用 maxDisplacementRatio / 有效像素位移 / 脸宽变化 / landmark 平均位移证明档位单调（§4.3）。若 lead 要求 `applied_scale` 本身逐档递增，需要重新定义该字段（例如改为「有效强度 = 全局 × 局部加权」或新增 `effectiveStrength` 字段），这会影响前端展示与命令层契约，本阶段未擅自改。
2. **局部回退对用户不可见**：由于 `degraded` 语义调整为只表示整体降权，`src-tauri/src/image_engine/pipeline.rs:270`（禁改范围）的「已自动降强度」警告与 `src/components/ReshapePanel.tsx` 的提示不会因局部回退出现。局部回退明细目前只出现在 `FaceReshapeReport.dampedPoints/minLocalScale/notes` 与 `eprintln!` 日志中。是否要在前端展示「个别点位已回退」需要 lead 决定并改前端/管道（本阶段未动禁改范围）。
3. **稠密关键点仍缺失**（`denseLandmarks=false`、235 点/444 三角）：质量门的正确形态依赖网格质量，而 5 点模板网格在嘴角/鼻侧天生存在 2–3px 细长三角。本阶段通过缩锚点环把违规三角从「眼角 1.9px sliver」压到「嘴周/鼻侧少量 2–3px² sliver」，并靠局部回退兜底（4–5 点、最低 42%；侧脸 1–2 点、最低 24%）。**根治需要稠密关键点或网格拓扑重构（增加锚点间距约束/三角形质量约束），不在本阶段范围。**
4. **侧脸没有走「低置信度」降级路径**：`06-side-face` 的 YuNet score 0.900，`contour.confidence=0.900`、`allow_aggressive=true`，`plan_face_slim` 未触发低置信度降级；侧脸的「优雅降级」实际由质量门局部回退完成（全强度有 1–2 个翻转三角）。若希望侧脸更保守（例如整体降 10–20%），需要加强 `contour.rs` 的侧脸启发式（当前仅按嘴中心/眼中心横向偏移 ×0.85 记 note），本阶段未改。
5. **质量门阈值未做主观调参**：`MIN_AREA_RATIO=0.52` / `MAX_AREA_RATIO=1.80` 沿用旧值未动。是否要放宽到 0.45（减少局部回退点）或收紧到 0.55（更保守）需要视觉 A/B 与产品决策；本阶段选择「阈值不动、只修错误降权」，避免把两件事混在一起。
6. **完整回归未跑全量 integration 套件**：受 16GB/swap 与并发编译限制，只跑了上述与瘦脸相关的子集 + 全 lib + one_click_regression；`tests/` 下其他与 reshape 无关的集成测试未逐一重跑。另：并发 agent 期间曾出现 `retouch/report.rs` 未注册 module 导致的 E0432 编译阻塞（非本阶段改动），已在其修复后正常编译。
7. **报告配图是 PNG 截图级证据**：`docs/assets/v2_audit/phase_c/` 下 4 张对比图由测试生成；diff 为 |Δ|×4 线性放大，仅用于观察分布，不代表色调。

---

## 10. 文件清单

修改（均在允许范围内）：

- `src-tauri/src/face_reshape/quality.rs`（重写，161→501 行）
- `src-tauri/src/face_reshape/face_mesh.rs`（行 37-95，五官锚点环缩小）
- `src-tauri/src/face_reshape/boundary.rs`（行 96-108、128，变形区/羽化带扩大）
- `src-tauri/src/face_reshape/mod.rs`（行 130-158、263-283、371-395，真实门限日志 + 局部回退字段 + degraded 语义）

新增：

- `src-tauri/tests/v2_phase_c_reshape_tiers.rs`（7 个回归测试 + 1 个 `#[ignore]` 视觉核对）
- `docs/AI_ENGINE_V2_PHASE_C_REPORT.md`（本文件）
- `docs/assets/v2_audit/phase_c/*.png`（4 张对比图，测试生成）

未改动（明确保护）：`src-tauri/src/ai_engine/retouch/**`、`src-tauri/src/ai_engine/perception/**`、`src-tauri/src/image_engine/**`、前端代码、默认参数/预设值、质量门阈值。
