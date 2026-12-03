# Skin Engine V3.0 磨皮专项 · 阶段 0 基线审计

- 基线 commit：`1a622af`（main，工作区在审计开始时干净）
- 审计方式：只读读码 + 真实照片实测（1600px 预览，`src-tauri/tests/skin_v3_audit.rs` 的 4 个测试可复跑）
- 素材：`beauty-validation/` 经 `sips` 生成到 `src-tauri/tests/fixtures/v2_preview/` 的 1600px 预览（原始 7728×5152）
- 100% 局部图：`docs/assets/skin_v3_audit/{acne,rough,good}_{cheek_l,cheek_r,forehead,nose,eye,mouth}_orig_nat_ref_adv.png`（每条 800×200：原图｜自然｜精修｜高级）
- 审计辅助子代理（各自只读）：网格/频率/融合链路、蒙版/五官保护、参数链/质量报告

审计结论先行：**当前磨皮在算法正确性、参数语义、质量闭环三方面都存在结构性问题，不能靠调参达到「专业级」；其中 4 个 P0 已用代码与实测双重确认。**

---

## 1. 完整调用链（含参数流）

```
UI 一键：OneClickPanel.tsx:395-441（档位 natural/refined/advanced + 整体强度 0-100，默认 100）
  → slim.ts:941-1019 buildOneClickPlan
       ITEM_PROFILE.skin = {skinSmooth:70, texture:55, detail:28}      slim.ts:374-375
       MODE_FACTOR.skin = {0.45, 0.70, 1.00}                           slim.ts:418-422
       severity = 0.85 + 0.3*clamp(suggested/AI_SUGGEST_CAP)           slim.ts:884-887
       overall  = strength/100                                         slim.ts:943
       target   = peak * factor * severity * overall                   slim.ts:919-920
  → capBeauty 夹紧（skinSmooth≤85 / texture≤80 / detail≤45）            slim.ts:384-397
  → EditParams（camelCase）→ params.rs:115-147 BeautyParams{skin_smooth,texture,detail,…}
  → render_preview / export_image（render.rs:167-265 / 284-378）
  → pipeline::render_with_report（pipeline.rs:103）
  → wants_beauty 门控（pipeline.rs:221-225；:228-231 无人脸时 warning 并跳过，不整图兜底）
  → apply_beauty（pipeline.rs:321-400）
       逐脸：face_beauty_match().filter(enabled) → build_skin_mask（失败则 continue）
             → FaceGeometry::from_face → apply_ownership（多脸重叠）
             → apply_face_retouch（retouch/mod.rs:57-123）
  → run_skin_retouch（retouch/skin_engine.rs:35-129）
       strength = max(face.skin_smooth, params.skin_smooth legacy)/100      :43
       texture_protect::build_texture_protection（五官椭圆 × 强边缘）        texture_protect.rs:18-131
       process_w = skin_alpha × protect                                    texture_protect.rs:134-140
       split_planes：padded guided filter（radius=2%ROI宽, eps=f(texture)）  skin_engine.rs:151-216
       even_low_frequency_padded（radius=4%ROI宽, 强度 0.7·toneEven·m·0.55）frequency.rs:131-187
       rgb = low + high*high_keep                                          skin_engine.rs:82-90
       bilateral_grid_smooth（sigma_s/sigma_r/levels/detail 由 texture/detail/strength 决定）
                                                                           skin_engine.rs:94-101
       quality::evaluate（只写入报告，不影响像素）                          skin_engine.rs:106-113
       fusion::fuse（weight=process_w, strength=1.0）                       skin_engine.rs:116-129
  → tone::even_skin_tone（tone_even 第二次作用）                           retouch/mod.rs:120
  → eyes::treat_eye_area                                                   retouch/mod.rs:121
  → 渲染末尾 clarity/sharpness unsharp（pipeline.rs:292-305）
```

关键事实（均来自读码）：

| 参数 | 进入点 | 说明 |
|---|---|---|
| 面部 `skin_smooth` | `skin_engine.rs:43`（与 legacy 取 max）→ 归一化为 s | 进 grid 强度、high_keep、params |
| 全局 `params.skin_smooth`（legacy） | `pipeline.rs:392` 以 `legacy_strength` 传入 | 仅参与 max，不相乘；但一键路径不清零 legacy（`slim.ts:1121-1180`），旧项目可能顶掉档位 |
| `texture` | ①eps `skin_engine.rs:70` ②high_keep `:82` ③grid sigma_r `bilateral_grid.rs:62` ④detail_threshold `:66` ⑤keep_floor `:69` | 五处、方向不统一（见 §4 P1-3） |
| `detail` | ①high_keep `:82` ②detail_threshold `bilateral_grid.rs:66` | detail↑→回注门槛↑→回注↓→**更平滑**（方向反） |
| `tone_even` | ①`skin_engine.rs:71` ②`tone.rs:88-90` | 两处独立作用 |
| 融合强度 | `fusion.rs:93` `w=weight*strength`，调用处固定 `strength=1.0` | 无二次乘 |

---

## 2. 实测数据（`cargo test --test skin_v3_audit -- --nocapture`，1600px 预览，5 个真实样本）

### 2.1 强度响应（只开磨皮，texture=55 detail=28；指标：蒙版内平均 |ΔRGB|、keep1 = 尺度1高频保留、keep4 = 4×降采样后高频保留）

| s | ΔRGB | keep1 | keep4 |
|---|---|---|---|
| 20 | 0.0059–0.0075 | 0.743–0.763 | 0.836–0.854 |
| 35 | 0.0098–0.0120 | 0.694–0.715 | — |
| 50 | 0.0138–0.0165 | 0.657–0.676 | — |
| 65 | 0.0184–0.0218 | 0.633–0.653 | — |
| 80 | 0.0215–0.0252 | 0.620–0.647 | — |
| 100 | 0.0249–0.0289 | 0.612–0.642 | 0.681–0.720 |

**结论**：前 20% 强度就丢掉 24–26% 高频，剩下 80% 只再丢 9–11%（响应严重饱和）；ΔRGB 绝对值 ≈6/255，肉眼几乎不可见。

### 2.2 三档（自然 31.5 / 精修 49 / 高级 70 的 skinSmooth）

> 2026-12-03 注：一键精修配方随后按新蒙版重标定（`MODE_FACTOR.skin` 精修 0.70→0.65、
> 高级 1.00→0.80，skinSmooth 变为 31.5 / 45.5 / 56），本节保留当时引擎标定记录，
> 见 [`AI_ENGINE_ONE_CLICK_CALIBRATION.md`](AI_ENGINE_ONE_CLICK_CALIBRATION.md)。

| 档 | ΔRGB | keep1 | keep4 |
|---|---|---|---|
| natural | 0.0088–0.0109 | 0.706–0.727 | 0.793–0.817 |
| refined | 0.0135–0.0162 | 0.659–0.679 | 0.740–0.771 |
| advanced | 0.0195–0.0230 | 0.627–0.651 | 0.696–0.737 |

**结论**：单调但差异窄（natural→advanced keep1 仅 8pp、Δ 约 2.2×），自然档基本不可见；三档只改强度，不改保护/区域策略（见 P1-3）。

### 2.3 texture / detail 响应面（acne 样本，s=70）

| texture | 0 | 30 | 55 | 80 | 100 |
|---|---|---|---|---|---|
| keep1 | 0.719 | 0.672 | 0.641 | 0.668 | 0.705 |

→ **U 形非单调**：eps 随 texture↑而**降低**（更保边→可磨的高频变少=更保护）与 high_keep 随 texture↑而**升高**（更保护）两条通路对抗，中间出现极小值。

| detail | 0 | 28 | 60 | 100 |
|---|---|---|---|---|
| keep1 | 0.719 | 0.696 | 0.669 | 0.630 |

→ **detail 越大越平滑**，与「细节保留」的命名/直觉相反。

### 2.4 保护区（眼/嘴椭圆）与耗时

- 眼区 Δ 0.0000–0.0002、嘴区 Δ 0.0000–0.0001 → 无泄漏（但眼周美化由 `eyes.rs` 单独负责，不在磨皮内）。
- 单脸 1600px debug 渲染 150–370ms（含解码除外）。

---

## 3. 质量报告现状（先看已接通的部分）

- `QualityReport` 由 `quality::evaluate` 在 `skin_engine.rs:106-113` 生成，只进 `FaceRetouchReport` → `QcReport`（`qc.rs`）。
- **前端断链**：`render.rs:129` 返回 `qc` → `usePreviewRenderer.ts:98-105` 未传 → `editorStore.ts:488-496` 无 qc 字段 → `src/components|hooks|state` 全仓 grep `qc` 零命中。UI 上看不到任何质量数据。
- `quality_blocks`（`skin_engine.rs:249-251`，阈值 `over_smooth_risk>=1.0 || protected_leak>=1.0`）**生产代码零调用**，只有测试引用；且真实分布 risk 0.14–0.47、protected_leak 恒 0.5，按现阈值永不可触发。
- 导出路径 `render_with_progress`（`pipeline.rs:78-87`）把 report 整个丢弃 → 导出无任何质量记录。
- 指标自述「结构性代理，非视觉质量」（`report.rs:59` `OVER_SMOOTH_IS_VISUAL_QUALITY=false`；`qc.rs:139-152` `basis=StructuralOnly`）——诚实，但也没有替代度量。

---

## 4. 根因清单

### P0-1 双边网格 level0 连续两次满强度 → 强度 2s−s² 非线性放大
- 位置：`bilateral_grid.rs:205-231`（level0 两次 `grid_pass`，均为 `params.strength`）；粗层第二 pass 也满强度（`:268-281`，而第一 pass 用 `strength*16/(level+levels+15)`，注释「弱强度起步…第二 pass 满强度」自相矛盾）。
- 公式：单 pass `x'=(1-s)x+sG(x)`，连续两次 ⇒ 有效混合 `s_eff=1-(1-s)²=2s-s²`。三档 0.315/0.49/0.70 → 实际 0.531/0.740/0.910（+69%/+51%/+30%），三档比例从 2.22× 压到 1.71×。
- 影响：自然档偏「糊」、高级档接近饱和、任何线性强度假设（QC/预设）失真。
- 修法：反解 `s2 = 1-sqrt(1-s)` 后两遍都用 s2（端到端恢复线性）；粗层第二 pass 用 `strength_level` 而非满强度。

### P0-2 蒙版/五官保护被二次计入（m² + feature²）
- 位置：`bilateral_grid.rs:330` `blend=m` 后 `fusion.rs:93` 又用同一 `process_w` 融合（网格分量 ∝ m²）；`process_w` 本身已含五官保护：`skin_segmentation/mod.rs:104-109`（`model_alpha=raw*protect`）、`:214-239`（几何路径 `region*protect*chroma`），`texture_protect.rs:29,113-114,134-140` 再乘一次 `feature_protection` ⇒ `process_w ≈ skin × feature²`。
- 影响：羽化区实际磨皮量只有名义值的 9–25%；眼/唇/下颌过渡带被平方收窄 → 「磨不到」的窄缝或硬边；`process_coverage` 与真实效果不可比。
- 修法：蒙版只在融合阶段施加一次（网格细节层 `blend=1.0`，splat 仍用皮肤权重以避免头发/背景污染）；`texture_protect` 去掉重复的 `feature_protection` 因子。

### P0-3 质量报告闭环断裂
- 见 §3：前端不接 qc、`quality_blocks` 无调用、导出丢弃 report。→ 过度磨皮/保护泄漏在 UI 与流程上都不可见，「可验证」目标不成立。

### P0-4 三档标定口径互相矛盾
- `skin_engine.rs:73-79` 注释目标 keep 0.70/0.62/0.55；`report.rs:104-120` 标定表 keep 0.87/0.75/0.73；`qc.rs:266-274` 写真实 risk 0.14–0.43（keep 0.67–0.80）；任务书实测 risk 0.14–0.47。四套数不能同时成立 → 无法逐档验收。

### P1-1 分辨率一致性断裂（预览「刚好」、导出偏锐）
- `skin_engine.rs:69` `radius=round(mw*0.02).clamp(3,20)`、`frequency.rs` even `radius=clamp(0.04*roi_w,6,40)`、`skin_engine.rs:95` `sigma_s*=(mw/260).clamp(0.75,4.0)` —— 三处在 ROI 宽 >~1000px 后全部饱和；40MP 时有效比例只有预览的 56%–64%。`detail_threshold`（`bilateral_grid.rs:66`）是绝对亮度差，高分辨率下毛孔对比更大 → 回注更多 → 更少磨。
- 代码注释（`skin_engine.rs:93`）承诺「1800/3200/全尺寸观感一致」，与实现矛盾。

### P1-2 低频被 3–4 条路径重复平滑，且被 clarity/sharpness 反向抵消
- guided low（`skin_engine.rs`）→ even_low（`frequency.rs`）→ grid level0×2 + 每级粗层×2 → 渲染末尾 clarity unsharp（`pipeline.rs:296-300`，半径 min(w,h)/160）与 sharpness（`:302-305`，半径 1）把高频加回；`tone_even` 也两处作用。

### P1-3 texture/detail 语义分散、三档保护零差异
- texture 五处作用方向不统一（eps↓保护↑ 与 detail_threshold↑保护↓ 对抗，实测响应面 U 形）；`detail` 方向反直觉。
- `slim.ts:448-453,919` 使三档 `texture=58.5`、`detail=32.2` 完全相同 → advanced 只是「更用力磨」，保护不增 → 塑料感。

### P1-4 保护掩码不含滑杆
- `texture_protect.rs:18-30` 签名无 `BeautyParams`，`edge_keep=1-0.9*smoothstep(0.08,0.30,edge)` 是硬编码绝对梯度阈值 → 分辨率/噪声漂移，`texture` 无法改变保护范围。

### P2 级
- P2-1 ONNX 蒙版路径 ROI 边界无 fade（`finalize_mask` 只羽化、不把 ROI 边界归零；`fusion` 只写 ROI 内）→ 颈底/衣领处可能硬接缝；几何回退路径无此问题。
- P2-2 `smoothing.rs:30` 注释与公式方向相反（易被后续「修复」成反向）。
- P2-3 `texture_protect` 不含 `BeautyParams`、`params_from_strength` 与 `grid_params.strength=strength` 冗余赋值（`:94-96`）、`frequency.rs` 两套 even 实现并存。
- P2-4 曲面/曲线无保护上限：局部 |Δ| 无限幅 → 高对比痘印/阴影区可能被磨平；低对比区无「不额外磨」的下限。
- P2-5 可达 UI 不能单独调 texture/detail（独立滑块只在死代码 `BeautyPanel.tsx:405-407`）。
- P2-6 blemish 用未剔除嘴唇的原始蒙版（`retouch/mod.rs:91-92` 先 lip_exclusion 再跑 skin_engine，但 blemish 在剔除前执行）→ 文档与实现不一致。

---

## 5. 与「专业级磨皮」的差距（算法层）

1. **缺真正的多尺度分层**：现在是「guided 低频 + 单层网格多级」，微观纹理/中尺度粗糙/低频肤质没有独立通道与独立策略；高低频分离用同一半径 `2% ROI宽`，与图像分辨率强耦合。
2. **无区域自适应**：全脸同一强度，脸颊/额头/鼻翼/下颌/颈部的粗糙度差异与风险差异不利用（蒙版内几何信息已有）。
3. **无局部失败检测与降级**：QC 指标只在最后算一次、只报告不动作。
4. **无真实验收素材**：`beauty-validation/` 16 张是同一次夜景 cosplay（重度妆造、无痘、脸占 3–8%），不能作为视觉验收；`v3-photos` 子代理正在补真实照片。
5. **无人工视觉验收记录**：V2 报告里所有「专业级」表述都必须撤回或标注为结构性验证。

---

## 6. 阶段 1 修复项（正确性优先，不改整体结构）

1. 反解双边网格强度（P0-1）：level0 两次 pass 都用 `s_eff=1-sqrt(1-s)`；粗层第二 pass 用 `strength_level`；补单测锁定「端到端有效强度 == s」。
2. 蒙版只施加一次（P0-2）：`bilateral_grid` 细节层 `blend=1.0`（splat 仍用皮肤权重）；`texture_protect` 去掉重复 `feature_protection`；补单测：alpha 斜坡下输出应为 `dst + m(grid-dst)`。
3. 分辨率归一化（P1-1）：三处 clamp 上界改为随 ROI/长边比例（如 `clamp(3, 20*(长边/1800))`）或去掉上界；`detail_threshold` 按局部对比归一化；补单测：同一归一化 ROI 在 400/800/1600 宽度下参数与 `mw` 比值一致。
4. 低频路径去重（P1-2）：`even_low` 只保留色调项；`tone_even` 只作用一处；clarity/sharpness 在皮肤蒙版内按 `(1-m)*…` 衰减（仅当 beauty 生效时）。
5. `finalize_mask` 加 ROI 边界 ramp 到 0（P2-1）。
6. `smoothing.rs` 注释修正（P2-2）。

## 7. 阶段 2 专业磨皮核心（方向）

**三层职责分离**：
- L-micro（微观纹理，≈1–3px）：保留/恢复毛孔与纹路——高频回注，`keep` 由区域纹理强度自适应（干净皮肤 keep≈1，粗糙皮肤按强度降低）。
- L-meso（中尺度粗糙，≈4–12px）：边缘感知双边网格做主平滑；sigma_r 决定「哪些差异算粗糙」，并设局部 |Δ| 限幅防止磨平高对比结构。
- L-tone（低频肤质，>12px）：肤色均匀/油光衰减，只在低对比、无阴影区域作用。

**区域自适应**（用几何 + 蒙版 + 局部粗糙度）：
- 双颊/额头/鼻子/下巴/下颌线/颈部各一组强度系数（鼻翼沟、法令纹、眼周过渡带自动降权）。
- 局部粗糙度估计（ROI 内分块高频能量）：粗糙区允许更多平滑，已光滑区自动收敛（避免「干净皮肤被磨平」）。
- 边界带（蒙版过渡区）单独降权，配合 ROI fade 防止硬边。

**自然融合**：
- 蒙版只在最后融合一次；保护权重 = 蒙版 × 五官 × 强边缘（texture 接入保护掩码，修复 P1-4）。
- 局部差异限幅：`|out - src| ≤ clamp(κ·strength·local_contrast)`，防止高对比区域被抹平。

**三档映射（清晰、连续、可验证）**：
- 目标：干净皮肤 keep≈≥0.98；粗糙/痘痘皮肤 keep 明显更低；natural/refined/advanced 的目标 keep 带互不重叠且间隔可见。
- 三档除强度外还改：保护权重、微/中尺度配比、区域降权策略、局部限幅；不再「高档=更猛的同一滤波」。

**私有验收度量（阶段 2 起使用）**：
- 蒙版内多尺度高频保留比 `retention = high_after/high_before`（排除保护区与边界带）。
- 保护区稳定比 `protected_after_delta/protected_before_delta`（>1 表示保护反被磨）。
- 局部分块 |Δ| 最大值（查硬边/误伤）。
- 与「原图粗糙度 → 处理后粗糙度」的变化量对比干净皮肤，要求区分度 ≥2×（当前实测无可区分性）。

## 8. 阶段 3 质量闭环与局部降级

- `quality_blocks` 阈值按真实分布重定（如 warn ≥0.55、block ≥0.80），接进 `pipeline`：超阈值先降局部强度重融合，再检；仍不合格标记该区域并在报告/warnings 中给出坐标。
- `masked_metrics` 接入 `FaceRetouchReport` 与 `QcReport`，前端 `markRendered` 透出（至少 warnings 链路），导出保留 qc。
- 报告必须区分「结构检测通过 / 待人工视觉验收 / 未验证」，禁止把结构指标当视觉质量。

## 9. 阶段 4/5（待素材与集成）

- 真实照片集 ≥14 场景（正常光/强光/暗光/高纹理/毛孔/痘印/油性/干燥/不同肤色/正面/侧脸/遮挡/眼镜/高分辨率），记录来源与授权；每张输出原图/三档/蒙版/保护图/质量报告 + 100% 局部图。
- 性能：1600/3200/12MP/24MP/40MP 的耗时、峰值内存、缓冲、缓存命中、预览导出一致性、取消后资源释放。

---

## 10. 明确「不改」的点（避免后续误改）

1. `skin_segmentation` 的 `fuse_alpha = max(model, geometry*gate)` 是正确融合（模型健康时不掺几何）。
2. `bilateral_grid` 的 splat 按蒙版 alpha 加权、三线性权重归一化 + 无效节点回退 + 稠密归一化，是模块里做得最正确的部分（有随机蒙版测试）。
3. 面积加权降采样 + Catmull-Rom 上采样（半像素对齐、运行和归一化）数学正确，不产生块状伪影。
4. 高频回注 `out = low + keep*high, keep∈[0,1]` 是凸组合，不会 over-shoot/halo。
5. 预览与导出共用同一 `BeautyParams` 与同一归一化人脸 ROI（`FaceGeometry::from_face` 按尺寸换算）；不一致只来自绝对像素 clamp，不是参数或 ROI 不同。
6. 眼唇被剔除出磨皮蒙版是设计意图（`lip_exclusion.rs:1-38` 有几何理由），问题在「保护被平方计入」而不是「磨不到」。
7. 旧全局 `skin_smooth` 用 max 而非相加是向后兼容设计；真正要处理的是 `tone_even` 两处独立作用。

---

## 11. 不确定项（需实测确认）

1. 双 pass 反解后的真实观感变化（用真实照片三档对比，仍需人工视觉验收）。
2. `m²` 修复后羽化区实际磨皮量是否回到名义值（alpha 斜坡测试）。
3. ONNX 蒙版 ROI 边界接缝可在「颈底+衣领」样本实测。
4. `texture_protect` 梯度阈值 0.08/0.30 在 1800/3200/40MP 下的分布（需直方图）。
5. `parse_cached` 缓存键是否含尺寸、大图是否降采样推理（影响预览/导出蒙版同源）。
6. 真实照片集是否可得、授权是否合规（`v3-photos` 子代理进行中）。
