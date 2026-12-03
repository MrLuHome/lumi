# Skin Engine V3.0 实现报告

> 本报告记录 SKIN ENGINE V3.0 专项（阶段 0–3）的**实际实现**：改了哪些文件、为什么、
> 算法是什么、实测数据是什么。视觉验收结论与素材限制见 `SKIN_ENGINE_V3_VISUAL_QA.md`；
> 性能与内存见 `SKIN_ENGINE_V3_PERFORMANCE.md`；问题清单见 `SKIN_ENGINE_V3_AUDIT.md`。
>
> **状态声明**：算法与指标（结构代理）已按本报告实测；**没有进行人工视觉盲评**，
> 因此不得宣称 V3.0 已通过专业视觉验收（详见 Visual QA 报告）。

## 0. 基线与范围

- 基线：`1a622af`（V2 阶段 0–E 全部完成后的 HEAD）
- 范围：仅磨皮（`ai_engine/retouch/*`、`ai_engine/skin_segmentation/*` 的磨皮相关部分）；
  未动 UI、未动参数命名、未动瘦脸/瘦身、未动非磨皮算子。
- 本轮共改动 8 个源文件、新增 3 个模块 / 4 个测试文件（详见 §2 与 §7）。

## 1. 完整调用链（与审计一致）

```
OneClickPanel.tsx（档位 + 强度）
  → slim.ts buildOneClickPlan（ITEM_PROFILE × MODE_FACTOR × severity × strength/100）
  → IPC EditParams（camelCase）
  → pipeline.rs render_with_report
      → apply_beauty（逐脸）
          → build_skin_mask（分割模型 → Parsing → feature_protection → geometry_alpha → fuse_alpha）
          → apply_face_retouch
              → blemish::repair_blemishes（阶段 B，本轮未改）
              → lip_exclusion（唇带剔除）
              → skin_engine::run_skin_retouch   ← 本轮主战场
                  → texture_protect（蒙版高管保护）
                  → split_planes（引导滤波频率分离，含真实 halo）
                  → bilateral_grid_smooth（多尺度边缘感知平滑）
                  → adaptive（阶段 2：区域/纹理自适应衰减）
                  → quality_gate（阶段 3：过度平滑检测 + 局部纹理恢复）
                  → quality::evaluate（结构代理指标）
                  → fusion::fuse（按 process_w 回写全图）
              → tone::even_skin_tone / eyes::treat_eye_area
```

## 2. 阶段 1：算法正确性修复

### 2.1 移除双边网格的「强度双计效」（关键）

**问题**：`bilateral_grid.rs` level0 连续两次 `grid_pass` 都用满强度
`value = src + (smoothed-src)*strength`，端到端有效强度为 `2s − s²`（s=0.7 时 1.19×，
s=0.3 时 1.51×），导致强度—效果曲线非线性、三档被压缩。

**修复**：新增 `pub(crate) fn invert_strength_for_two_passes(strength) = 1 - sqrt(1 - s)`，
level0 两遍都使用它；粗层第二遍由「满 `params.strength`」改为 `strength_level` 并同样反解。
细节层不再乘 `blend = m`（蒙版在最终 fusion 施加一次即可）。

**验证**：强度扫描恢复单调（§5.1）；`invert_strength_for_two_passes` 有单测。

### 2.1b 高频回注基准同步下调（0.84 → 0.815）

去掉 2s−s² 放大后，产品默认档（自然）的端到端变化下降约 11%，`one_click_regression`
的「皮肤区应有肉眼可辨变化（mean_delta > 0.01）」在默认参数下实测 0.0098 而失败。
这不是靠调默认参数掩盖：原因是旧放大掩盖了 `high_keep` 基准定得偏高（0.84）。
把基准降到 0.815（其余斜率不变），由「多回注一点高频」补偿被去掉的放大，
使默认档重新达到 V2 已有的可见度标准，同时保持三档单调（§5.2）。

### 2.2 移除蒙版/保护的「二次计入」

**问题**：`texture_protect::build_texture_protection` 又乘了一次 `feature_protection`，
而皮肤蒙版（`skin_mask_from_parsing`）已经乘过 → 五官区实际权重 ≈ `skin × feature²`，
保护过度、羽化区被压成 0；`bilateral_grid` 细节层又乘 `m²`。

**修复**：`texture_protect` 只保留「强边缘保护 `edge_keep` + ROI 边界 ring」；
细节层满量回注。**代价**：眼/嘴区 Δ 从 ~0.0000 升到 0.0004–0.0023（仍远低于可见阈值）。

### 2.3 分辨率一致性

`skin_engine.rs`：引导滤波半径 `clamp(3,20)` → `clamp(3,96)`；
`grid_params.sigma_s` 分辨率缩放上限 4.0 → 9.0；`frequency.rs` 两处 even 半径上限 160。
解决「1600 预览刚好、40MP 导出偏锐」的饱和问题。

### 2.4 ROI 边界接缝

`skin_segmentation::finalize_mask` 增加 ROI 边界 2px 线性收敛到 0（仅对不贴图像边的方向），
消除 ONNX 蒙版 bbox 边界处磨皮硬边。

### 2.5 注释方向修正

`smoothing.rs:30`（旧注释方向与实现相反）修正，避免后续误读。

## 3. 阶段 2：区域 / 纹理自适应磨皮

### 3.1 新模块 `ai_engine/retouch/adaptive.rs`

- 输入：处理前 ROI 亮度平面 + 皮肤蒙版 + `FaceGeometry` + 强度；
- 计算：`hp = |luma - box_mean(luma, 3)|`，`rough = box_mean(hp, 6)`（局部粗糙度）；
- 映射：`texture = smoothstep(texture_low, texture_high, rough)`（**绝对阈值**，
  16OOpx 口径：0.008 / 0.045）；
- 区域：`v > 1.45` 进入颈部/下颌线 → 因子 × `1 - 0.35`；
- 输出：每像素衰减因子 `factor = floor + (1-floor)·texture`，
  `floor = (0.63 + 0.27·s).clamp(0.63, 0.90)`（自然 0.715 / 精修 0.762 / 高级 0.819）；
  基线不能再低：本项目素材皮肤本身光滑，floor 过低会把默认档衰减到不可测（实测过
  0.65 时端到端 meanΔ 仅 0.0095，低于产品回归的 0.010 可见度标准）；
- 空蒙版 → 全 1（不静默关闭磨皮）。

### 3.2 接入 `skin_engine`

处理后的差分按因子线性混合回原图：
`out = orig + (processed − orig) × factor`。
这保证「粗糙区域全量磨、已光滑区域少磨、颈部降权」，不改变滤波核、不引入新伪影源，
并且不会与本轮的质量门互相打架（质量门只兜底「磨过头」）。

### 3.3 为什么用绝对阈值而不是「相对人脸中位数」

相对中位数无法区分「整张脸都粗糙」与「整张脸都干净」（比值都 ≈ 1）：前者需要用力磨，
后者需要收手。绝对阈值能区分；已知局限是依赖分辨率/锐化程度（阶段 5 记录，
24/40MP 需按 ROI 尺寸归一化 —— 见 Performance 报告 §4 风险项）。

## 4. 阶段 3：质量检测与局部降级

### 4.1 新模块 `ai_engine/retouch/quality_gate.rs`

连续「纹理恢复图」：`e_before = box_mean(|luma−3×3mean|, 10)`，`e_after` 同理；
`ratio = e_after/e_before`；仅对「原本有纹理（`e_before>0.010`）且皮肤 alpha>0.5」的像素，
`recovery = (1 − smoothstep(0.25, 0.55, ratio)) × 0.5`；恢复图再按纹理能量做连续加权、
24px 均值平滑（无块状接缝）。施加：`out = orig + (processed−orig)×(1−recovery)`。

### 4.2 质量门阈值可触发

`skin_engine::quality_blocks` 旧阈值 `>=1.0` 实测永不触发（risk 最高 0.42–0.64）。
标定为 `over_smooth_risk >= 0.75 || protected_leak >= 0.25`（risk 0.75 对应 keep≈0.51），
并新增 `quality_gate_threshold_is_reachable` 单测。触发时 `apply_face_retouch`
在 `FaceRetouchReport.notes` 写入质量门信息（生产链路可见）。

### 4.3 报告字段

`FaceRetouchReport` 新增 `texture_recovered: usize`、`mean_recovery: f32`
（serde camelCase，前端可选择性消费）。

**实测**：极端参数（强度 100 / texture 0 / detail 0）在真实照片上触发
`texture_recovered = 2041–2160 px`，`mean_recovery = 0.066–0.071`；
正常三档（31.5 / 49）触发 0 px（不误降级）。

## 5. 实测数据（1600px 预览，5 张真实照片）

> 口径：ΔRGB = 皮肤蒙版内平均每通道 |Δ|（0..1）；keep1 = 蒙版内 3×3 尺度高频保留比；
> keep4 = 9×9 尺度；眼区Δ/嘴区Δ 为保护椭圆内平均 |Δ|。全部来自
> `cargo test --test skin_v3_audit`（可复跑，283.7s）。

### 5.1 强度响应（texture=55 detail=28）

| 样本 | s20 Δ/keep1 | s50 | s80 | s100 | 耗时 |
|---|---|---|---|---|---|
| acne | 0.0034 / 0.804 | 0.0085 / 0.706 | 0.0158 / 0.636 | 0.0216 / 0.628 | 193–229ms |
| rough | 0.0041 / 0.819 | 0.0101 / 0.719 | 0.0183 / 0.640 | 0.0243 / 0.625 | 186–220ms |
| good | 0.0038 / 0.818 | 0.0091 / 0.725 | 0.0160 / 0.651 | 0.0213 / 0.637 | 315–382ms |
| side | 0.0043 / 0.818 | 0.0101 / 0.721 | 0.0181 / 0.642 | 0.0240 / 0.628 | 201–249ms |
| light | 0.0042 / 0.817 | 0.0100 / 0.724 | 0.0178 / 0.652 | 0.0237 / 0.643 | 146–188ms |

结论：响应单调、无「2s−s²」式放大；80→100 有饱和（符合双边网格强度上限）；
五样本曲线高度一致 —— 因为本项目可用素材皮肤粗糙度接近，无法体现「粗糙多磨」的差异，
该差异由 `skin_v3_phase2` 的注入对照测试量化（见 §5.3）。

### 5.2 三档（自然 31.5 / 精修 49 / 高级 70）

> 2026-12-03 注：一键精修配方已按新蒙版重标定为 `MODE_FACTOR.skin` 0.45/0.65/0.80
> （skinSmooth 31.5/45.5/56），本节保留当时标定记录，见
> [`AI_ENGINE_ONE_CLICK_CALIBRATION.md`](AI_ENGINE_ONE_CLICK_CALIBRATION.md)。

| 样本 | 自然 Δ/keep1 | 精修 | 高级 |
|---|---|---|---|
| acne | 0.0051 / 0.764 | 0.0083 / 0.709 | 0.0134 / 0.653 |
| rough | 0.0062 / 0.778 | 0.0098 / 0.722 | 0.0158 / 0.659 |
| good | 0.0057 / 0.780 | 0.0088 / 0.728 | 0.0139 / 0.668 |
| side | 0.0063 / 0.779 | 0.0099 / 0.724 | 0.0157 / 0.660 |
| light | 0.0062 / 0.779 | 0.0098 / 0.727 | 0.0154 / 0.669 |

三档 keep1 差 ≈7–5pp、Δ 差 ≈1.6×/1.7×，档位单调且线性可解释；
**自然档 Δ≈0.005（约 1.3/255）在 1600px 上仍偏轻微**，属于「自然档应保守」的设计取舍，
但未达「肉眼明显可辨」——见 Visual QA 的未验证结论。

### 5.3 自适应对照（注入已知粗糙纹理，`skin_v3_phase2`）

在真实照片左脸颊注入 ±0.06 luma 的 2×2 细胞纹理后再测：

- 注入区高频能量 0.0381，磨皮抹除 **0.01093**（相对保留 0.714，Δ 0.01127）；
- 同尺寸干净皮肤区高频 0.0165，被抹除 **0.00320**（相对保留 0.806）；
- → 粗糙区被抹除的高频能量是干净区的 **3.4×**（断言要求 ≥2×），干净区绝对变化 <0.004。
- 三档在注入粗糙区：natural keep=0.781 / Δ0.0164、refined 0.710 / 0.0240、advanced 0.623 / 0.0358。

结论：自适应按局部粗糙度生效，而不是全脸一刀切。

### 5.4 texture / detail 语义（skin_smooth=70，acne）

| texture | detail | keep1 |
|---|---|---|
| 0 | 0 | 0.715 |
| 0 | 100 | 0.616 |
| 30 | 0 | 0.655 |
| 55 | 28 | 0.653 |
| 100 | 0 | 0.732 |
| 100 | 100 | 0.746 |

- texture 仍然**非单调**（0→0.715、55→0.653、100→0.732）：eps 与 high_keep 两条相反通路的
  残留冲突仍在（texture 0→55 反而磨得更多、55→100 才转为保护）→ 未完全解决，见 §6；
  高频端方向正确（texture 100 保留更多纹理）。
- detail 在 texture=0 时仍反向（detail 0→100 时 keep1 0.715→0.616），在 texture=55/100 时
  影响很小或方向正确。属于未解决项。

## 6. 未解决 / 明确不做

1. **texture/detail 语义耦合未彻底解耦**（§5.4）：`eps`、`high_keep`、grid `sigma_r`、
   `detail_threshold`、`keep_floor` 五处仍共同响应 texture；detail 在低 texture 下方向相反。
   彻底解法是重写参数映射（不在本轮「只修正确性」范围内），已在审计文档列为 P1。
2. **分辨率一致性只做了上限放宽**：24/40MP 下自适应绝对阈值与 `quality.rs` 常数口径
   （0.86/0.42）仍是 1600px 标定值，跨分辨率不可比。见 Performance §4。
3. **人工视觉验收未做**：可用素材全是同一次夜景 cosplay（重度妆造、皮肤无瑕、
   人脸仅占画面 3–8%），无法代表正常/粗糙/不同肤色/遮挡/眼镜等场景。
   `v3-photos` 子代理尝试获取授权真实人像素材未成功（无外部合法素材来源）。
4. **质量报告前端闭环仍未打通**（审计 P0-3）：`RenderedPreview` 不携带 qc，
   `editorStore` 无 qc 字段；本轮把质量门与恢复统计放进了 `FaceRetouchReport`，
   但 UI 仍不展示。
5. **磨皮上限强度档位（advanced=70）在真实素材上未触发质量门**：风险指标健康
   （risk < 0.5），说明当前不会把好皮肤磨成塑料；但也意味着质量门在正常使用中不触发，
   只在极端参数下生效。

## 7. 改动清单

| 文件 | 类型 | 说明 |
|---|---|---|
| `src-tauri/src/ai_engine/retouch/bilateral_grid.rs` | 改 | 强度反解、粗层/细节层修正 |
| `src-tauri/src/ai_engine/retouch/skin_engine.rs` | 改 | 半径/缩放上限、自适应、质量门、新输出字段 |
| `src-tauri/src/ai_engine/retouch/texture_protect.rs` | 改 | 移除重复 feature 保护，两测试改写 |
| `src-tauri/src/ai_engine/retouch/frequency.rs` | 改 | even 半径上限放宽 |
| `src-tauri/src/ai_engine/retouch/smoothing.rs` | 改 | 注释方向修正 |
| `src-tauri/src/ai_engine/retouch/mod.rs` | 改 | 注册模块、报告字段、质量门 note |
| `src-tauri/src/ai_engine/skin_segmentation/mod.rs` | 改 | ROI 边界 2px 收敛 |
| `src-tauri/src/ai_engine/retouch/adaptive.rs` | 新 | 区域/纹理自适应衰减（3 单测） |
| `src-tauri/src/ai_engine/retouch/quality_gate.rs` | 新 | 过度平滑检测 + 局部纹理恢复（3 单测） |
| `src-tauri/tests/skin_v3_audit.rs` | 新 | 阶段 0/1 审计与对比图（4 test） |
| `src-tauri/tests/skin_v3_phase2.rs` | 新 | 自适应对照验收（2 test） |
| `src-tauri/tests/skin_v3_phase3.rs` | 新 | 质量门触发与报告链路（3 test） |
| `src-tauri/tests/skin_v3_perf.rs` | 新 | 性能/内存测量（2 test） |
| `docs/SKIN_ENGINE_V3_AUDIT.md` | 新 | 阶段 0 审计 |
| `docs/SKIN_ENGINE_V3_IMPLEMENTATION.md` | 新 | 本文件 |
| `docs/SKIN_ENGINE_V3_VISUAL_QA.md` | 新 | 视觉验收（含未验证声明） |
| `docs/SKIN_ENGINE_V3_PERFORMANCE.md` | 新 | 性能/内存 |

## 8. 如何复跑

```bash
cd src-tauri
cargo test --lib                                   # 633 passed / 3 ignored
cargo test --test skin_v3_phase2 -- --nocapture --test-threads=1
cargo test --test skin_v3_phase3 -- --nocapture --test-threads=1
cargo test --test skin_v3_perf   -- --nocapture --test-threads=1
cargo test --test skin_v3_audit  -- --nocapture --test-threads=1   # 约 284s，生成 18 张对比图
```

对比图输出：`docs/assets/skin_v3_audit/*_orig_nat_ref_adv.png`（800×200，四联：
原图 | 自然 | 精修 | 高级），每张对应 100% 局部。
