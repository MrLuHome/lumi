# 一键精修配方重标定（对齐最新精简版引擎与蒙版）

> 日期：2026-12-03
> 对应任务书：阶段 5「一键精修整合」的配方复标定（用户 12-03 指令："一键精修也要改成最新的精简版本的技术"）。
> 代码：`src/state/slim.ts`（`MODE_FACTOR`）、`src/state/slim.test.ts`、
> `src-tauri/tests/one_click_calibration.rs`（新增量测）、`src-tauri/tests/stage5_oneclick.rs`（同步配方）。
> 证据图：`docs/assets/ai_engine/stage5/one_click_calibration/`（本地生成，未入库）。

## 0. 结论（先看这个）

1. 一键精修的**引擎链路本来就已是最新**：前端 `OneClickPanel` → `detect_faces` → `analyze_beauty`
   → `analyze_retouch` → `buildOneClickPlan`(纯 TS 配方) → `applyExternalParams` → `render_preview`
   → `pipeline::render_with_report`，和手动六项共用同一条 V2 管线；生产代码里所有蒙版都来自
   `build_skin_mask`（`src-tauri/src/image_engine/pipeline.rs:355/476/621`、
   `src-tauri/src/commands/beauty.rs:112/197`、`src-tauri/src/ai_engine/segmentation/engine.rs:303`），
   不存在旁路旧蒙版/旧算法。
2. 真正没跟上的只有**配方标定**：阶段 2 蒙版 ROI 展宽 + 分区细化后，`coverage_scale` 不再因为
   覆盖率低而自动降级（本次实测 5 张全部 =1.000），同一 `skinSmooth` 实际磨得更重。改前实测
   高级档纹理保留仅 0.544–0.577、`over_smooth_risk` 0.618–0.707，明显超过
   `AI_ENGINE_V2_PHASE_B_REPORT.md` §6.1 的高级档锚（keep 0.62–0.65 / risk ≤0.43）。
3. 本次重标定只收紧一键精修的皮肤档位增益：`MODE_FACTOR.skin` 精修 0.70→**0.65**、高级 1.00→**0.80**
   （自然 0.45 不变；blemish/eyes/tone 保持 0.45/0.70/1.00；`TEXTURE_PROTECTION_KEYS`
   仍固定满档不随档位缩放）。手动六项滑块路径、磨皮/瘦脸/瘦身算法、管线顺序均未改。
4. 改后实测（同一 5 张真实照片，severity=1.0）：精修档 keep 均值 0.644→**0.660**；
   高级档 keep 均值 0.559→**0.601**、risk 均值 0.667→**0.570**；唇部/头发误处理 Δ 仍全为 0。
   视觉抽查 `rough-texture-09`、`glasses-frontal-11` 三档 4 连图：保留毛孔/额头纹/眉毛，无塑料感，
   脸颊与发际之间无硬接缝（ROI 展宽后的收益）。

## 1. 一键精修链路现状（审计结论）

- 前端唯一入口 `src/components/slim/OneClickPanel.tsx`（`src/App.tsx:643` 挂载），
  头注释明确"零新增 Rust 命令"：检测预热用 `detect_faces`，美肤分析用 `analyze_beauty`（①②③④），
  调光/调色分析用 `analyze_retouch(standard)`（⑤⑥），计划由 TS `buildOneClickPlan` 合成，
  写入 `applyExternalParams`（一条撤销记录）。
- 后端渲染走 `src-tauri/src/commands/render.rs:186 render_preview` →
  `src-tauri/src/image_engine/pipeline.rs:125 render_with_report`，一键与手动完全同一管线。
- `build_skin_mask` 生产调用点（`pipeline.rs:355` 提亮、`pipeline.rs:476` 调色、`pipeline.rs:621` 美肤，
  以及阶段任务/预览可视化）全部走本轮阶段 2 已修好的 ROI + 分区细化版本。
- 结论：本次不需要改 Rust 引擎；需要的是把「一键配方」按新引擎的**实际强度**重新标定。

## 2. 量测方法

新增 `src-tauri/tests/one_click_calibration.rs`（release 约 12s）：

- 镜像 `slim.ts` 的一键写入公式：`值 = ITEM_PROFILE[key] × MODE_FACTOR[档位][项] × severity × overall`，
  severity 固定 1.0、overall 固定 100%；`texture/detail` 不乘档位（与 `TEXTURE_PROTECTION_KEYS` 一致）；
  不含 ⑤⑥ 调光调色和瘦脸/瘦身（本次标定对象是①②③④，任务书的六项精简口径不变）。
- 5 张真实照片：`skin-v3/real/normal-frontal-15-beer.jpg`、`glasses-frontal-11-bangladesh.jpg`、
  `rough-texture-09-cheroot.jpg`、`skintone-african-13-williamstitt.jpg`、`ai-suite/teeth_smile_01.jpg`；
  YuNet 检测 + `is_trustworthy_detection` 过滤；`fit_within(1600)` 预览尺寸。
- 每张渲染三档，记录 `FaceRetouchReport` 的 `skin_keep_ratio`（纹理保留）、`over_smooth_risk`、
  `skin_mean_delta`、`skin_coverage`/`coverage_scale`、`fused_pixels`、`blemish_*`、`texture_recovered`；
  另用 `perception::face_parsing::parse_face_cached` 生成唇/头发 mask 计平均 |Δ|（防"磨到嘴/头发"）。
- 输出对比图：`{stem}_before.png`、`{stem}_{mode}_after.png`、`{stem}_4up.png`（原图|自然|精修|高级，
  每格 720 宽）。

## 3. 改前实测（MODE_FACTOR 精修 0.70 / 高级 1.00）

| 照片 | 档 | 皮肤像素 | 覆盖率 | coverage_scale | keep | meanΔ | over_smooth | 纹理回注 px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| normal-frontal-15 | 自然 | 287,105 | 0.370 | 1.000 | 0.717 | 0.0073 | 0.298 | 0 |
| | 精修 | 287,105 | 0.370 | 1.000 | 0.637 | 0.0116 | 0.482 | 30 |
| | 高级 | 287,105 | 0.370 | 1.000 | 0.561 | 0.0167 | 0.658 | 116,912 |
| glasses-frontal-11 | 自然 | 676,329 | 0.510 | 1.000 | 0.725 | 0.0050 | 0.290 | 0 |
| | 精修 | 676,329 | 0.510 | 1.000 | 0.637 | 0.0078 | 0.492 | 0 |
| | 高级 | 676,329 | 0.510 | 1.000 | 0.544 | 0.0111 | 0.707 | 173,510 |
| teeth_smile_01 | 自然 | 89,144 | 0.406 | 1.000 | 0.766 | 0.0057 | 0.188 | 0 |
| | 精修 | 89,144 | 0.406 | 1.000 | 0.681 | 0.0096 | 0.381 | 0 |
| | 高级 | 89,144 | 0.406 | 1.000 | 0.577 | 0.0151 | 0.618 | 11,886 |
| rough-texture-09 | 自然 | 1,126,068 | 0.574 | 1.000 | 0.711 | 0.0144 | 0.317 | 0 |
| | 精修 | 1,126,068 | 0.574 | 1.000 | 0.644 | 0.0218 | 0.474 | 0 |
| | 高级 | 1,126,068 | 0.574 | 1.000 | 0.568 | 0.0312 | 0.654 | 402,234 |
| skintone-african-13 | 自然 | 708,677 | 0.449 | 1.000 | 0.701 | 0.0098 | 0.338 | 0 |
| | 精修 | 708,677 | 0.449 | 1.000 | 0.622 | 0.0155 | 0.520 | 1,220 |
| | 高级 | 708,677 | 0.449 | 1.000 | 0.547 | 0.0224 | 0.698 | 270,718 |

唇部 Δ、头发 Δ 全部 = 0（阶段 2 的蒙版细化已生效）。三档均值：

| 档 | keep 均值 | over_smooth 均值 | meanΔ 均值 |
| --- | ---: | ---: | ---: |
| 自然 | 0.724 | 0.286 | 0.0084 |
| 精修 | 0.644 | 0.470 | 0.0133 |
| 高级 | **0.559** | **0.667** | 0.0193 |

对照 V2 阶段 B 锚（旧蒙版口径）：自然 0.70–0.72 / 精修 0.65–0.67 / **高级 0.62–0.65**，
risk 真实三档 0.142–0.430。自然档吻合、精修接近，**高级档明显过磨**。

**机制**：旧蒙版覆盖率低（多人/小脸/侧脸）时 `retouch/mod.rs::coverage_scale()` 会把
`skin_smooth 等字段乘 0.55–1.0` 降级（`SKIN_COVERAGE_HEALTHY=0.30`）；阶段 2 蒙版 ROI 展宽 +
分区细化后覆盖率升到 0.37–0.57，`coverage_scale` 恒为 1.0，安全阀不再起作用——旧系数是
"在会降级的前提下"标定的，所以高档在新蒙版上超调。

## 4. 本次修改

| 项 | 改前 | 改后 | 说明 |
| --- | ---: | ---: | --- |
| `MODE_FACTOR.natural.skin` | 0.45 | 0.45 | 不变；三个皮肤类字段按 45% 剖面写入 |
| `MODE_FACTOR.refined.skin` | 0.70 | **0.65** | skinSmooth 49→45.5（severity=1） |
| `MODE_FACTOR.advanced.skin` | 1.00 | **0.80** | skinSmooth 70→56（severity=1），高级仍明显强于精修 |
| `blemish/eyes/tone` 档位 | 0.45/0.70/1.00 | 不变 | 这三项不贡献纹理保留压力，实测无超调 |
| `TEXTURE_PROTECTION_KEYS` | 固定满档 | 不变 | 高档不抬高 texture/detail，避免抵消磨皮 |
| 手动六项路径 | — | 不变 | `writeSixItem` 仍是 profile×强度/100，滑块口径不受影响 |
| 一键精修默认参数/管线顺序 | — | 不变 | 无新功能、无默认开关变化 |

同步修正的维护性改动：

- `src-tauri/tests/stage5_oneclick.rs::natural_beauty()` 原按旧剖面写成
  skinSmooth 32 / texture 58.5 / detail 32.2 / toneEven 22.5 / whitening 18 / redness 22.5，
  与现行 `slim.ts` 不一致；现同步为 `ITEM_PROFILE × 0.45`（31.5/55/28/40.5/27/15.75/29.25/22.5/18
  + darkCircles 40.5/eyeLines 31.5/dullness 20.25），并在测试的本地检测里补上
  `is_trustworthy_detection`，与应用层过滤保持一致（本次素材可信，不影响断言）。

## 5. 改后实测（MODE_FACTOR 精修 0.65 / 高级 0.80）

| 照片 | 档 | 皮肤像素 | 覆盖率 | keep | meanΔ | over_smooth | blemish 修复 | 纹理回注 px |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| normal-frontal-15 | 自然 | 287,105 | 0.370 | 0.717 | 0.0073 | 0.298 | 81/81 | 0 |
| | 精修 | 287,105 | 0.370 | 0.652 | 0.0107 | 0.446 | 83/83 | 0 |
| | 高级 | 287,105 | 0.370 | 0.596 | 0.0134 | 0.575 | 78/78 | 28,324 |
| glasses-frontal-11 | 自然 | 676,329 | 0.510 | 0.725 | 0.0050 | 0.290 | 199/235 | 0 |
| | 精修 | 676,329 | 0.510 | 0.654 | 0.0072 | 0.452 | 199/270 | 0 |
| | 高级 | 676,329 | 0.510 | 0.591 | 0.0090 | 0.600 | 214/282 | 29,678 |
| teeth_smile_01 | 自然 | 89,144 | 0.406 | 0.766 | 0.0057 | 0.188 | 20/20 | 0 |
| | 精修 | 89,144 | 0.406 | 0.698 | 0.0087 | 0.343 | 24/24 | 0 |
| | 高级 | 89,144 | 0.406 | 0.637 | 0.0115 | 0.482 | 28/28 | 3 |
| rough-texture-09 | 自然 | 1,126,068 | 0.574 | 0.711 | 0.0144 | 0.317 | 216/1141 | 0 |
| | 精修 | 1,126,068 | 0.574 | 0.657 | 0.0202 | 0.443 | 216/1108 | 0 |
| | 高级 | 1,126,068 | 0.574 | 0.602 | 0.0253 | 0.574 | 216/1114 | 72,059 |
| skintone-african-13 | 自然 | 708,677 | 0.449 | 0.701 | 0.0098 | 0.338 | 216/625 | 0 |
| | 精修 | 708,677 | 0.449 | 0.637 | 0.0143 | 0.484 | 216/631 | 0 |
| | 高级 | 708,677 | 0.449 | 0.581 | 0.0179 | 0.619 | 216/640 | 71,550 |

均值对比：

| 档 | keep 改前 → 改后 | over_smooth 改前 → 改后 | meanΔ 改前 → 改后 |
| --- | --- | --- | --- |
| 自然 | 0.724 → 0.724 | 0.286 → 0.286 | 0.0084 → 0.0084 |
| 精修 | 0.644 → **0.660** | 0.470 → **0.434** | 0.0133 → 0.0122 |
| 高级 | 0.559 → **0.601** | 0.667 → **0.570** | 0.0193 → 0.0154 |

- 唇部 Δ、头发 Δ 全部 = 0.0；`coverage_scale` 全部 1.000；皮肤覆盖率、fused 像素与改前一致
  （改档位不改区域）。
- 视觉抽查（4 连图）：
  - `rough-texture-09-cheroot_4up.png`：高级档仍保留额头横纹、眼周纹理与毛孔，无塑料质感；
    面部 / 头发边界干净。
  - `glasses-frontal-11-bangladesh_4up.png`：镜框、眉毛、嘴唇均未被磨糊；脸颊原有高频颗粒保留；
    发际 / 脸颊之间无阶段 2 修复前的竖直接缝。
- `stage5_oneclick`（改后 release 1.7s）：美肤 287,105 px、瘦脸 applied 1.000 / disp 0.0524、
  伪影 introduced=23 / blockiness=1.013 / 无警告；瘦身 affected=193,586、displaced=263、
  blockiness=1.017。三档用例仍全过。

## 6. 仍未闭环 / 已知限制（如实记录）

1. **高级档仍未严格落回旧锚**：改后 keep 0.581–0.637、risk 0.482–0.619，早先 V2 高级档锚是
   keep 0.62–0.65 / risk ≤0.43。两边不可完全同口径：V2 锚是旧蒙版 / 旧区域上测的，`risk` 又由
   两个 keep 分量融合计算；本表 keep 是 `FaceRetouchReport.skin_keep_ratio`。因此本次以"向锚靠拢 +
   肉眼不过塑料"为准，不硬追数字。若人工验收认为高级档仍偏糊，可继续把 `advanced.skin` 降到
   0.75/0.70，或在高级档单独抬高 texture/detail 保护（会牺牲一部分磨皮力度）。
2. **深肤色 + 粗糙皮肤场景余量最小**（skintone-african-13：高级 keep 0.581 / risk 0.619）。
   引擎自身已触发纹理回注（71,550 px），但建议人工视觉验收这一档。
3. **严重度维度未扫**：真实链路 severity∈[0.85,1.15]（`AI_SUGGEST_CAP` 折算），本表固定 1.0；
   即真实高级档实际 skinSmooth ∈[47.6, 64.4]，中位数附近与上表一致。
4. **⑤⑥ 调光调色未本次重标定**：它们不经过磨皮蒙版，且阶段 5 报告中的曝光分层限制
   （`ONE_CLICK_EXPOSURE_LIMIT` 4/6.5/8）仍然有效；本轮只动①②③④皮肤档位。
5. 历史文档中的旧档位数字（`SKIN_ENGINE_V3_AUDIT.md` §2.2、`SKIN_ENGINE_V3_IMPLEMENTATION.md` §5.2
   的 "31.5 / 49 / 70"）保留为当时标定记录，已加注指向本文件。

## 7. 复核命令

```bash
cd src-tauri
cargo test --release --test one_click_calibration -- --nocapture   # 配方三档量测（~12s）
cargo test --release --test stage5_oneclick -- --nocapture         # 一键整合回归（~1.7s）
cd ..
pnpm exec vitest run src/state/slim.test.ts                        # 前端配方契约（50 tests）
pnpm run typecheck                                                 # TS 类型
```
