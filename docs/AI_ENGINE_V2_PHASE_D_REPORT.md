# 阶段 D 报告：瘦身保护（衣服 / 背景 / 头发）

> 分支：`main`（阶段 A 基线提交 `85f1d47`；写作期间工作区 HEAD 已被其他阶段推进到 `340206c`，本阶段改动未提交）
> 日期：2026-12-01
> 范围：P1「瘦身（body reshape）的衣服 / 背景 / 头发保护」——只改 `src-tauri/src/ai_engine/body/**` + 新增测试 + 本报告 + `docs/assets/v2_phase_d/`。
> 复用的感知层：阶段 A 交付的 `lumi_retouch_lib::ai_engine::perception::{parse_cached, Parsing}`（6 类人像语义分割 + 内容指纹缓存）。

## 0. 结论先行

1. 瘦身位移场在**语义上被按区域锁定**：衣服 / 背景 / 头发像素的位移从「旧路径的 1–3px 平均、最高 16.5px」压到 **精确 0.000px**（16 张真实素材的位移场统计全为 0；其中 7 张端到端输出 16bit 像素级全等），同时人体可动区（身体皮肤 + others）仍有 **6.1–9.9px** 的可测位移——瘦身没有被整体关掉。
2. 结构伪影度量（衣服/背景区域梯度相对变化）从旧路径的 **0.006–0.54** 降到 **0.00000**，变化像素占比 0。背景直线、衣服纹理/拉链/印花的「拉弯 / 鬼影」在这条生成链路上被消除。
3. 防护是**硬锁定**（1.6 个网格单元膨胀 + 网格空间羽化），不是软权重：锁定像素的双线性采样 4 个角点全部清零，所以位移是 0 而不是「接近 0」。
4. 保护依赖阶段 A 解析，**解析 ROI 只有「头到上胸」**（本批素材仅占整图 0.27%–2.70%）。ROI 之外退回旧的 Alpha 轮廓门控——这是本阶段最大的限制，见 §9。
5. `pipeline.rs:145` 的调用签名**未变**，保护在 `body::apply_body` 内部自动启用（解析结果进程级缓存）。无需 lead 改管线即可生效。

## 1. 现状（阶段 0 审计数据 + 读码确认）

阶段 0 审计（`docs/AI_ENGINE_V2_AUDIT.md`）对瘦身的结论在本次读码中逐条确认：

| 现状 | 证据（文件:行号） | 后果 |
|---|---|---|
| 人物蒙版 = 纯手绘笔触，无 AI 人物分割 | `src-tauri/src/ai_engine/segmentation/mod.rs:148`（`build_manual_mask`）；同文件 `:133` note「AI 人物分割未启用：仓库内没有经过再分发审查的权重」 | 蒙版边缘 = 笔刷边缘，背景/衣服只要在笔刷内都会被当作人体 |
| 姿态模型未启用，结构点靠 alpha 水平投影 | `src-tauri/src/ai_engine/body/analysis.rs:123`、`:302`（`pose_model_available: false`）、`body/pose.rs`（`capability()` 恒 false） | 腰/胯/腿的分区是高度比例推测，不是关键点 |
| 衣服保护区为空，不伪造 | `src-tauri/src/ai_engine/body/analysis.rs:74`、`:271`（note「衣服保护区为空：无已验证分割权重，不伪造」） | 没有衣服保护；`analysis.rs` 里两个保护函数（`background_protection`/`body_edge_protection`）**只有单测、无生产调用** |
| 位移场只按 Alpha 轮廓门控（紧贴人物的 2 个网格单元会被带着一起动） | `src-tauri/src/ai_engine/body/deformation.rs:50`、`:300` `gate_by_alpha`；`:31` 注释「轮廓带需要把紧贴人物的背景一起带着移动，否则边缘只能移动不到 1px」 | 这是背景墙/衣服边缘被拉弯的直接原因 |
| 瘦身是「轮廓级」而非语义级 | `src-tauri/src/ai_engine/body/ai_slim.rs:115`（「轮廓级瘦身，非姿态模型驱动」） | 拉伸发生在整条轮廓带，不做语义区分 |
| 人脸由 FaceGuard 保护 | `src-tauri/src/ai_engine/body/constraints.rs`（`FaceGuard::from_faces`/`weight`） | 脸不动，但脸周围（头发/衣服/背景）没有任何保护 |

## 2. 根因（为什么只加 Alpha 门控不够）

`deformation::build_field` 的位移来源有三类：轮廓形变（`apply_shape`）、腿部拉长（`apply_legs`）、锚点/笔刷（`apply_anchors`/`apply_strokes`），最后统一被 `gate_by_alpha` 门控——**门控只看「这里有没有人」，不看「这里是人还是衣服/背景」**。因此：

- **背景**：人物边缘外侧 2 个网格单元被 `gate_by_alpha` 主动赋予位移。墙面、门窗、地砖在人体轮廓附近被拉弯，最刺眼的伪影来自这里（本批素材旧路径背景平均 0.99px、最大 16.51px）。
- **衣服**：衣摆、袖口、拉链、裙纱与人体边缘在同一轮廓带内。本批素材旧路径衣服平均 1.69px、最大 14.30px。
- **头发**：轮廓带内的发丝随面颊/颈部轮廓被拉扯（旧路径平均 3.07px）。
- **软权重不够**：直线对 0.1px 级位移就敏感。因此本阶段没有采用「权重 0.2 的软衰减」，而是**硬锁定**（见 §3）。

## 3. 方案设计

### 3.1 保护语义

逐像素（解析 ROI 内）：

```
锁定强度 lock = max(clothes, background, hair, 1 - (body_skin + others))
可动权重 movable = 1 - lock
```

- `body_skin + others` = 躯干与四肢（可动区）。`face_skin` **不算可动**（脸由 FaceGuard 负责，这里也一起锁，双重保护一致）。
- 阶段 A 的 `Parsing::non_skin_protection()` 语义是「1 = 皮肤侧」，本模块直接取**各类别 Mask 的原值**，不依赖该聚合函数，避免语义混淆。

### 3.2 硬锁定（保证位移精确为 0，而不是接近 0）

1. 对 `lock` 做可分离最大值滤波（半径 `reach = ceil(1.6 × 网格单元)`，1600px 图上约 11px），把锁定区向外膨胀；
2. 网格顶点落入膨胀后的锁定区 → 该顶点 `movable = 0`；
3. 双线性插值下 1 个像素受 4 个网格角点影响，角点到像素的最远距离 ≈ 1.41 个单元；半径取 1.6 单元保证 4 个角点**全部**清零 ⇒ 锁定像素位移**精确 0**。

### 3.3 羽化过渡

硬锁定会在保护边界产生位移硬跳变（折叠/锯齿风险）。因此在网格空间对 `movable` 做 `FEATHER_PASSES = 2` 次 `[1,2,1]/4` 平滑（每轮后强制锁定顶点回 0），得到约 1.5 个网格单元的过渡带。保护边界外扩的代价在 §9 说明。

### 3.4 位置与顺序

`deformation::build_field_with_protection` 在 `gate_by_alpha` + `clamp_magnitude` **之后**调用 `protection.apply(&mut field)`：
- 保护必须在轮廓门控之后，否则门控会把已清零的顶点重新放大；
- 保护只清零已有位移，不引入新位移，因此不会破坏 `clamp_magnitude` 的最大位移约束。

### 3.5 启用条件（自动路径）

`apply_body` 保持原签名，内部：
- 有人脸（`!faces.is_empty()`）**且**有 `enabled && is_active()` 的身材对象**且**有人物蒙版覆盖 → 取第一张可用人脸构造 `FaceGeometry` → `perception::parse_cached`（内容指纹缓存）→ 构造保护；
- 解析失败 → 回退旧行为并在 `BodyReport.notes` 写明「衣服/背景/头发保护未启用：…；本次仅使用人物轮廓门控」；
- 否则完全旧行为（不产生告警，例如 `g13` 合成测试传 `&[]` faces）。

同时新增 `apply_body_protected(..., parsing: Option<&Parsing>, ...)`：给「管线里已经做过解析」的调用点复用，避免重复推理（解析本身仍走缓存）。

## 4. 改动清单

### 4.1 新增文件

| 文件 | 行数 | 内容 |
|---|---|---|
| `src-tauri/src/ai_engine/body/protection.rs` | 418 | 保护权重构造与位移场锁定。`LOCK_CONF=0.5`:46、`LOCK_REACH_CELLS=1.6`:48、`FEATHER_PASSES=2`:50、`ProtectionStats`:54、`BodyProtection`:72、`from_parsing`:89（逐像素 lock/movable、覆盖率统计）、`roi`:159、`reach`:164、`weight_at`:171、`locked_at`:186、`apply`:193（顶点硬锁定 + 网格羽化）、`lock_near`:235、`dilate_max`:264、`blur_grid`:303；单测 3 个（`:374` 衣服像素零位移、`:393` ROI 外不动、`:405` 覆盖率统计）。文件头 `:1-47` 写明「为什么硬锁定」「双线性角点论证」「诚实边界」。 |
| `src-tauri/tests/v2_phase_d_body_protection.rs` | 1037 | 真实素材验收测试 + 可视化生成 + CSV。阈值 `:47-55`、`disp_stats`:170、`gradient_change`:218、`movable_anchor`:279、`test_adjust`:361（极限瘦身参数 + 锚点）、`protection_panel`:451、`displacement_panel`:471、`roi_zoom_panel`:504、测试主体 `:595`、`write_metrics_csv`:983。 |
| `docs/assets/v2_phase_d/` | — | 4 张可视素材 × 5 张 PNG（原图/保护/位移/三栏对比/ROI 放大）+ `metrics.csv` + `README.md`。 |

### 4.2 修改文件

| 文件:行号 | 改动 |
|---|---|
| `src-tauri/src/ai_engine/body/mod.rs:14` | `pub mod protection;` |
| `src-tauri/src/ai_engine/body/mod.rs:26-30` | 新增 `FaceGeometry`、`perception::{self, Parsing}`、`build_field_with_protection`、`BodyProtection` 的 import |
| `src-tauri/src/ai_engine/body/mod.rs:82-90` | `apply_body` 文档补充阶段 D 自动解析说明，**签名不变** |
| `src-tauri/src/ai_engine/body/mod.rs:90-124` | `apply_body`：自动尝试保护；失败回退并在 notes 说明 → 委托 `apply_body_inner` |
| `src-tauri/src/ai_engine/body/mod.rs:127-153` | 新增 `apply_body_protected`（显式传入 `Option<&Parsing>`，给 lead/管线复用） |
| `src-tauri/src/ai_engine/body/mod.rs:156-189` | `try_parse_protection`：启用条件 + `FaceGeometry` + `parse_cached` + `BodyProtection` |
| `src-tauri/src/ai_engine/body/mod.rs:191-232` | `apply_body_inner`：原实现迁入；`build_field` → `build_field_with_protection`；fallback note 写入报告 |
| `src-tauri/src/ai_engine/body/deformation.rs:20-27` | `build_field` 保持原签名，委托 `build_field_with_protection(..., None)`（行为与阶段 0 完全一致） |
| `src-tauri/src/ai_engine/body/deformation.rs:35-57` | 新增 `build_field_with_protection`：在 `gate_by_alpha` + `clamp_magnitude` 之后 `protection.apply(&mut field)` |

**没有改动**：`src-tauri/src/image_engine/pipeline.rs`（`git status` 里的改动属于其他 agent）、`ai_engine/perception/**`、`ai_engine/retouch/**`、`face_reshape/**`；未改 `BodyReport` 结构（前端 TS 类型无需同步）；未 commit / 未 add。

## 5. 实测数据

### 5.1 测试口径

- 素材：`src-tauri/tests/fixtures/v2_preview/*.jpg`，**16 张 1600px 预览**（由 40MP beauty-validation 降采样），不是 40MP 原图。
- 每张：YuNet 真人脸检测 → `FaceGeometry` → `perception::parse_cached` 得 6 类语义 → 构造保护。
- 旧路径 = `build_field`（阶段 0 行为，仅 Alpha 轮廓门控）；新路径 = `build_field_with_protection`（带保护），**同一组极限瘦身参数**：
  `shape={waist:-80, hips:-60, arms:-70, shoulders:-40, thighs:-40, calves:-30, legs:-20}` + 一个可动区锚点（`dx=0.012` 归一化 ≈19px）。
- 「衣服/背景/头发区域」= 解析 Mask 概率 > 0.5 的像素；位移采样为网格双线性场，单位 px。
- 伪影度量 = 变形前后**梯度幅值相对变化** `Σ|Δ梯度| / Σ梯度`（中心差分，仅统计该区域像素）与「梯度明显变化（>1/255）」的像素占比。
- 端到端 = 直接调 `body::apply_body`（含自动解析路径），检查 16bit 输出在衣服/背景像素上**全等**（最大通道差 = 0）。

### 5.2 逐样本：解析 ROI 与区域统计

| 素材 | 解析 ROI（x,y×w×h） | ROI 占整图 | 置信度 | 衣服占比 | 背景占比 | 头发占比 | 可动占比 | 可测锚点间距 |
|---|---|---|---|---|---|---|---|---|
| 01-acne_DSCF0030 | 393 , 407 , 133 , 231 | 1.80% | 0.497 | 0.380 | 0.000 | 0.087 | 0.057 | 18.0 |
| 01-acne_DSCF0031 | 384 , 410 , 132 , 226 | 1.75% | 0.514 | 0.308 | 0.000 | 0.122 | 0.054 | 17.0 |
| 02-rough-tone_DSCF0053 | 371 , 412 , 133 , 224 | 1.75% | 0.443 | 0.028 | 0.013 | 0.497 | 0.018 | none |
| 02-rough-tone_DSCF0054 | 337 , 357 , 158 , 268 | 2.48% | 0.378 | 0.057 | 0.056 | 0.490 | 0.025 | 17.0 |
| 03-good-skin_DSCF0055 | 404 , 389 , 166 , 277 | 2.70% | 0.421 | 0.049 | 0.035 | 0.476 | 0.036 | 17.0 |
| 03-good-skin_DSCF0057 | 399 , 387 , 166 , 277 | 2.70% | 0.430 | 0.052 | 0.030 | 0.462 | 0.041 | 17.0 |
| 03-good-skin_DSCF0064 | 327 , 367 , 137 , 239 | 1.92% | 0.436 | 0.000 | 0.038 | 0.467 | 0.033 | none |
| 04-skin-tone_DSCF0029 | 409 , 471 , 123 , 208 | 1.50% | 0.487 | 0.394 | 0.000 | 0.080 | 0.055 | 15.0 |
| 04-skin-tone_DSCF0049 | 165 , 0 , 107 , 168 | 1.05% | 0.437 | 0.197 | 0.021 | 0.282 | 0.088 | none |
| 04-skin-tone_DSCF0139 | 733 , 364 , 54 , 85 | 0.27% | 0.397 | 0.130 | 0.002 | 0.419 | 0.023 | none |
| 05-lighting_DSCF0060 | 418 , 405 , 116 , 198 | 1.35% | 0.427 | 0.000 | 0.040 | 0.513 | 0.034 | none |
| 05-lighting_DSCF0061 | 421 , 411 , 105 , 180 | 1.11% | 0.469 | 0.000 | 0.029 | 0.479 | 0.006 | none |
| 05-lighting_DSCF0069 | 320 , 444 , 114 , 190 | 1.27% | 0.428 | 0.002 | 0.065 | 0.483 | 0.023 | none |
| 06-side-face_DSCF0052 | 358 , 418 , 138 , 228 | 1.84% | 0.411 | 0.048 | 0.028 | 0.498 | 0.022 | 16.0 |
| 06-side-face_DSCF0067 | 341 , 462 , 119 , 195 | 1.36% | 0.446 | 0.000 | 0.061 | 0.469 | 0.021 | none |
| 06-side-face_DSCF0107 | 532 , 602 , 97 , 165 | 0.94% | 0.402 | 0.000 | 0.118 | 0.412 | 0.061 | none |

（`可测锚点间距` = 可动区离最近锁定像素最远的点与锁定区的 Chebyshev 距离（px）；`none` = ROI 内没有离锁定区足够远的可动点，该样本不参与「可测位移」统计。）

### 5.3 逐样本：位移（px，旧路径 → 新路径）

| 素材 | 衣服 mean（旧→新） | 衣服 max（旧→新） | 背景 mean（旧→新） | 背景 max（旧→新） | 头发 mean（旧→新） | 可动区 max（旧→新） |
|---|---|---|---|---|---|---|
| 01-acne_DSCF0030 | 2.94 → 0.00 | 14.30 → 0.00 | —（无背景像素） | — | 3.70 → 0.00 | 12.41 → 6.96 |
| 01-acne_DSCF0031 | 3.02 → 0.00 | 14.08 → 0.00 | —（无背景像素） | — | 3.20 → 0.00 | 12.30 → 9.37 |
| 02-rough-tone_DSCF0053 | 1.01 → 0.00 | 4.54 → 0.00 | 0.67 → 0.00 | 5.47 → 0.00 | 3.45 → 0.00 | 1.25 → 0.79 |
| 02-rough-tone_DSCF0054 | 1.69 → 0.00 | 9.53 → 0.00 | 0.89 → 0.00 | 16.51 → 0.00 | 3.91 → 0.00 | 12.36 → 6.75 |
| 03-good-skin_DSCF0055 | 1.73 → 0.00 | 10.67 → 0.00 | 0.96 → 0.00 | 15.11 → 0.00 | 4.18 → 0.00 | 12.48 → 8.53 |
| 03-good-skin_DSCF0057 | 1.66 → 0.00 | 10.18 → 0.00 | 0.70 → 0.00 | 14.01 → 0.00 | 4.21 → 0.00 | 12.54 → 9.86 |
| 03-good-skin_DSCF0064 | 1.23 → 0.00 | 1.24 → 0.00 | 0.71 → 0.00 | 12.53 → 0.00 | 3.55 → 0.00 | 4.50 → 0.76 |
| 04-skin-tone_DSCF0029 | 2.78 → 0.00 | 12.96 → 0.00 | —（无背景像素） | — | 2.86 → 0.00 | 12.58 → 6.13 |
| 04-skin-tone_DSCF0049 | 1.34 → 0.00 | 9.50 → 0.00 | 4.50 → 0.00 | 11.06 → 0.00 | 1.96 → 0.00 | 9.31 → 0.00 |
| 04-skin-tone_DSCF0139 | 0.00 → 0.00 | 0.00 → 0.00 | 0.00 → 0.00 | 0.00 → 0.00 | 0.00 → 0.00 | 0.00 → 0.00 |
| 05-lighting_DSCF0060 | —（无衣服像素） | — | 0.76 → 0.00 | 11.41 → 0.00 | 3.08 → 0.00 | 1.83 → 0.13 |
| 05-lighting_DSCF0061 | —（无衣服像素） | — | 0.49 → 0.00 | 6.36 → 0.00 | 2.87 → 0.00 | 1.00 → 0.00 |
| 05-lighting_DSCF0069 | 1.04 → 0.00 | 1.06 → 0.00 | 0.74 → 0.00 | 10.21 → 0.00 | 2.81 → 0.00 | 1.06 → 0.00 |
| 06-side-face_DSCF0052 | 1.89 → 0.00 | 11.20 → 0.00 | 0.50 → 0.00 | 9.08 → 0.00 | 3.53 → 0.00 | 12.52 → 9.58 |
| 06-side-face_DSCF0067 | —（无衣服像素） | — | 1.45 → 0.00 | 12.46 → 0.00 | 3.05 → 0.00 | 1.13 → 0.00 |
| 06-side-face_DSCF0107 | —（无衣服像素） | — | 0.45 → 0.00 | 10.08 → 0.00 | 2.76 → 0.00 | 5.69 → 0.00 |

### 5.4 逐样本：结构伪影与端到端（梯度相对变化，旧 → 新）

| 素材 | 衣服梯度相对变化（旧→新） | 背景梯度相对变化（旧→新） | 新场中梯度变化像素占比（衣/背） | 端到端 |
|---|---|---|---|---|
| 01-acne_DSCF0030 | 0.12150 → 0.00000 | — | 0.00000 / 0.00000 | affected=30723 folded=0 clothesDiff=0 bgDiff=0 |
| 01-acne_DSCF0031 | 0.10708 → 0.00000 | — | 0.00000 / 0.00000 | affected=29832 folded=0 clothesDiff=0 bgDiff=0 |
| 02-rough-tone_DSCF0053 | 0.13287 → 0.00000 | 0.30607 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 02-rough-tone_DSCF0054 | 0.15813 → 0.00000 | 0.20144 → 0.00000 | 0.00000 / 0.00000 | affected=39991 folded=0 clothesDiff=0 bgDiff=0 |
| 03-good-skin_DSCF0055 | 0.09827 → 0.00000 | 0.18529 → 0.00000 | 0.00000 / 0.00000 | affected=44369 folded=0 clothesDiff=0 bgDiff=0 |
| 03-good-skin_DSCF0057 | 0.25696 → 0.00000 | 0.20474 → 0.00000 | 0.00000 / 0.00000 | affected=44586 folded=0 clothesDiff=0 bgDiff=0 |
| 03-good-skin_DSCF0064 | 0.00599 → 0.00000 | 0.31792 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 04-skin-tone_DSCF0029 | 0.13051 → 0.00000 | — | 0.00000 / 0.00000 | affected=25584 folded=0 clothesDiff=0 bgDiff=0 |
| 04-skin-tone_DSCF0049 | 0.53849 → 0.00000 | 0.42387 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 04-skin-tone_DSCF0139 | 0.00000 → 0.00000 | 0.00000 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 05-lighting_DSCF0060 | — | 0.12715 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 05-lighting_DSCF0061 | — | 0.08020 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 05-lighting_DSCF0069 | 0.03458 → 0.00000 | 0.17739 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 06-side-face_DSCF0052 | 0.22641 → 0.00000 | 0.33957 → 0.00000 | 0.00000 / 0.00000 | affected=30578 folded=0 clothesDiff=0 bgDiff=0 |
| 06-side-face_DSCF0067 | — | 0.35324 → 0.00000 | 0.00000 / 0.00000 | skipped |
| 06-side-face_DSCF0107 | — | 0.09252 → 0.00000 | 0.00000 / 0.00000 | skipped |

### 5.5 聚合

| 指标 | 旧路径（无保护） | 新路径（保护） | 阈值 | 结论 |
|---|---|---|---|---|
| 衣服区域平均位移（12 个有衣服像素样本） | 1.69px | **0.000px** | < 0.3px | 通过（最大 0.000px） |
| 衣服区域最大位移 | 均值 8.27px / 单张最大 14.30px | **0.000px** | < 0.5px | 通过 |
| 背景区域平均位移（13 个有背景像素样本） | 0.99px | **0.000px** | < 0.3px | 通过 |
| 背景区域最大位移 | 均值 10.33px / 单张最大 16.51px | **0.000px** | < 0.5px | 通过 |
| 头发区域平均位移（16 张） | 3.07px | **0.000px** | < 0.3px | 通过 |
| 可动区平均位移（16 张） | 3.14px | 0.29px | — | 保护后仍在动 |
| 可动区最大位移（16 张均值 / 7 个可测样本均值） | 7.06px / 12.46px | 3.68px / **8.17px**（range 6.13–9.86px） | > 1px | 通过（7/7） |
| 衣服区域梯度相对变化 | 0.11317 | **0.00000** | ≤ 0.002 | 通过 |
| 背景区域梯度相对变化 | 0.17559 | **0.00000** | ≤ 0.002 | 通过 |
| 新场中梯度变化像素占比（衣/背） | — | 0.00000 / 0.00000 | ≤ 0.002 | 通过 |
| 端到端影响像素 | — | 25,584–44,586（7 张，均值 35,095） | > 0 | 通过 |
| 端到端折叠单元 | — | 0 | = 0 | 通过 |

### 5.6 解析成本与覆盖率

| 指标 | 数值 |
|---|---|
| 解析 ROI 占整图面积 | 0.27% – 2.70%（均值 1.61%） |
| 首图解析耗时（含 ONNX 冷加载） | 4909ms |
| 其余图解析耗时 | 2059–4909ms |
| 缓存命中耗时（同图第二次） | 0ms（内容指纹命中，未重复推理） |
| ROI 最紧 | `04-skin-tone_DSCF0139`：54×85（0.27%），`analyze` 找不到连续轮廓（bodyRows=0） |
| ROI 最大 | `03-good-skin_DSCF0055/0057`：166×277（2.70%） |

### 5.7 可视化

`docs/assets/v2_phase_d/`（对 4 张可视素材生成）：

- `01-acne_DSCF0030_compare.png`、`02-rough-tone_DSCF0054_compare.png`、`04-skin-tone_DSCF0029_compare.png`、`06-side-face_DSCF0052_compare.png`：**原图 | 保护权重图 | 位移场热力图** 三栏。
- 保护图颜色：**红 = 锁定（衣服/背景/头发）**、**绿 = 可动（body_skin + others）**、**灰 = 解析 ROI 外**、**黄框 = 解析 ROI 边界**。
- 位移热力图：深蓝 = 0，颜色 = 位移大小（已做 sqrt 压缩，0.5px 的小位移也可见）；热区集中在可动皮肤与锚点。
- `*_roi_zoom.png`：ROI 裁剪 3× 最近邻放大的三栏（全图上 ROI 只有 1–3%，必须放大才能看清保护边界）。
- `metrics.csv`：本文表格的原始数据；`README.md`：图例说明。

![保护与位移场（ROI 放大）](assets/v2_phase_d/04-skin-tone_DSCF0029_roi_zoom.png)

上图（`04-skin-tone_DSCF0029_roi_zoom.png`）：左 = 原图 ROI，中 = 红色（脸/头发/服装）被锁定、绿色（颈部/上胸皮肤）可动，右 = 位移热力图，底部锚点处出现彩色高位移簇（6.1px），其余保护区为 0。

![三栏对比（全图）](assets/v2_phase_d/01-acne_DSCF0030_compare.png)

## 6. 新增测试

- 文件：`src-tauri/tests/v2_phase_d_body_protection.rs`
- 测试：`v2_phase_d_body_protection_on_real_preview`（`:595`）
- 命令：

```bash
cd src-tauri
cargo test --test v2_phase_d_body_protection -- --test-threads=1 --nocapture
```

- 结果：`test result: ok. 1 passed; 0 failed; 0 ignored`，耗时 113.8s（16 张素材：7 张可测位移、7 张端到端；全部断言通过（14 个样本分支的组合））。
- 断言（`:684-820`、`:935-947`）：
  1. 衣服/背景/头发区域平均位移 < 0.3px、衣服/背景最大位移 < 0.5px；
  2. 衣服/背景梯度相对变化 ≤ 0.002，且「梯度明显变化」像素占比 ≤ 0.002；
  3. 旧路径确实产生过位移（衣服均 > 0.1px 且像素数 > 200 时，新 ≤ 旧/5）——证明测的是真实风险，不是空场；
  4. 可测样本：可动区最大位移 ≥ 1px、平均 > 0.05px、且不超过旧路径最大位移（保护没有把瘦身关掉）；
  5. 端到端：`reports[0].notes` 不含「保护未启用」、`folded_cells == 0`、`affected_pixels > 0`、衣服/背景像素 16bit 全等（最大通道差 = 0）；
  6. 全局：可测样本 ≥ 5、端到端样本 ≥ 1（素材不足时测试失败，而不是悄悄跳过）；
- 调试开关：`LUMI_PHASE_D_ONLY=DSCF0049` 只跑单张（单样本时跳过样本数量断言）。
- 复用既有工具：YuNet 检测（`lumi_retouch_lib::ai::FaceEngine`）、`FaceGeometry::from_face`、`decoder::decode`、`buffer::fit_within`、`image_engine::cancel::CancelToken`；可视化用已有 `image` crate（`to_rgba8` 来自 `buffer`），未引入新依赖。

## 7. 回归

| 命令 | 结果 |
|---|---|
| `cargo test --lib ai_engine::body -- --test-threads=1` | **35 passed, 0 failed**（含 `protection` 3 个新单测） |
| `cargo test --test g13_slim_algorithms -- --test-threads=1` | **5 passed, 0 failed**（无 faces 时自动路径不启用，行为与阶段 0 一致） |
| `cargo test --lib -- --test-threads=1`（全量） | 624 passed, **1 failed**, 3 ignored。唯一失败：`ai_engine::retouch::lip_exclusion::tests::rotated_band_follows_tilted_mouth`（`src-tauri/src/ai_engine/retouch/lip_exclusion.rs:284`）。该文件是本工作区**其他 agent 新增的未跟踪文件**（`git status` 显示 `?? src-tauri/src/ai_engine/retouch/lip_exclusion.rs`），与阶段 D 无关；阶段 D 未触碰 `retouch/**`。基线（阶段 A）为 603 passed，当前总数上升来自其他 agent 新增的测试。 |

## 8. 限制与未验证项（必须如实引用）

1. **语义 ROI 只覆盖头到上胸**：阶段 A 的解析 ROI = 人脸 1.5 倍框（`skin_segmentation/mod.rs::face_bbox`，人脸上方 1.62 眼距、下方 2.35 眼距）。本批 1600px 素材上 ROI 只占整图 **0.27%–2.70%**。→ 本阶段的「衣服/背景/头发锁定」**只在头肩/上胸范围内生效**；腰、胯、腿、裙摆等区域的衣物保护**无法用现有 ROI 验证**（也没有其他语义来源）。ROI 之外退回旧的 Alpha 轮廓门控。
2. **素材**：16 张预览全部来自**同一次夜景 cosplay 拍摄**（同一场地/灯位/摄影，仅模特与造型不同），人脸宽约 100–200px（占画面 6–12%），没有多人主体合照、没有人工标注的衣服/背景蒙版、没有人工主观评分。素材里确实存在半身/大半身（`01-acne_DSCF0030` 捧花）与全身（`04-skin-tone_DSCF0139` 跪姿）构图，但**解析 ROI 不覆盖腰部以下**，因此这些构图只能用来确认「ROI 覆盖不到全身」这一限制，不能验证全身瘦身效果。
3. **「衣服/背景区域」由模型自己的语义定义**：衣服区域平均位移 = 0 是像素级硬事实（端到端 16bit 全等），不依赖分割正确；但「模型判为衣服的像素」与人工标注是否一致、以及分割边界处（概率 0.3–0.5 的过渡像素）的处理，本阶段未做人工核验。
4. **1600px 预览结论**：40MP 原图上网格单元 `cell=24`、锁定膨胀半径 `reach≈39px`，保护边界相对更「粗」；比例关系一致但未在 40MP 上实测（16GB 内存 + swap 紧张，按任务要求只用预览）。
5. **保护边界副作用**：锁定区外扩约 1.5 个网格单元（1600px 上约 11px），即人体轮廓外 ~11px 的过渡带不允许移动。瘦身边缘位移若需要跨越这段（极限参数下可动区 max ≈12px）可能被推入更内侧的皮肤，属于可接受的取舍；极端参数下仍以 `fold_report` 兜底降强度。
6. **多人照片**：自动路径只解析第一张可用人脸（`try_parse_protection` 的 `find_map`）。背景里有路人（如 `04-skin-tone_DSCF0139`）但没有「多主体合照」→ 多人保护正确性未验证。
7. **ROI 内解析失败**（模型文件缺失/推理报错）会回退旧行为，只在 `BodyReport.notes` 留提示、不阻塞渲染；该回退路径的观感退化未做量化对比。

## 9. Lead 集成建议（不需要现在改 pipeline.rs）

- `src/image_engine/pipeline.rs:145` 已有 `body::apply_body(&mut output, masks, &active, faces, cancel)` 调用 → **本次无需改动即可生效**（自动解析 + 缓存 + 回退）。若阶段 E 正在改该文件，合入时只需保留这一行调用。
- 若想避免 body 阶段重复构造 `Parsing`（或让一个渲染只解析一次），可改调 `body::apply_body_protected(..., parsing: Option<&Parsing>, ...)`；`parsing` 来自 `perception::parse_cached(&output, &FaceGeometry::from_face(...))`。
- 成本：body 阶段第一次会付一次解析（本批首图 4.9s 含 ONNX 冷加载、其余 2.1–2.6s），后续渲染 0ms（进程级内容指纹缓存）。美肤阶段的 `build_skin_mask` 若用同一 `FaceGeometry` 会命中同一缓存键，不重复推理。
- **下一步（层面在 A）**：把 `face_bbox` 的 ROI 从「人脸 1.5 倍框」扩展为「人物 bbox / 全图分块解析」，一旦 `Parsing` 覆盖全身，本阶段的保护代码**无需改动**即可自动覆盖腰/腿（`BodyProtection::from_parsing` 只依赖 `Parsing` 的尺寸与 Mask）。多人场景需要为每个 body 对象传入各自的 `Parsing`（`apply_body_protected` 可扩展成 per-subject）。

## 10. 复现

```bash
cd src-tauri
# 1) 阶段 D 验收（生成 docs/assets/v2_phase_d/ 并断言）
cargo test --test v2_phase_d_body_protection -- --test-threads=1 --nocapture
# 2) 瘦身单测
cargo test --lib ai_engine::body -- --test-threads=1
# 3) 既有瘦身契约
cargo test --test g13_slim_algorithms -- --test-threads=1
```

仓库根由测试内的 `CARGO_MANIFEST_DIR/..` 推导，无需额外环境变量；素材目录是 `src-tauri/tests/fixtures/v2_preview/`。
注意 `docs/assets/` 在 `.gitignore:35` 中被忽略（与阶段 0/A/B 的产物一致），PNG 是本地生成产物，不进 git。
