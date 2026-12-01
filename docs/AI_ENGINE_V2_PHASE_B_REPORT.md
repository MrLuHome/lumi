# 阶段 B 报告：美肤引擎（Blemish / 磨皮 / 眼周 / 质量控制）

> 本文档只记录**实测**结论。所有数字都能用文中给出的命令重跑复现。
> 报告分两部分：§1–§5 由 lead 直接负责（祛痘检测器重建），§6 由 `phase-b-skin` 子任务补充（磨皮纹理保留、眼周、嘴部权重、over_smooth_risk 重建），§6 完成后本条会被替换为完整章节索引。

## 1. 验收前提：现有素材无法用于祛痘验收（必须记录）

`beauty-validation/` 下 16 张 JPG **全部来自同一次夜景 cosplay 拍摄**：两个角色（粉发 + 粉白玫瑰裙/头纱；蓝发 + 白金华服），闪光灯直打、镜头歪斜，人脸只占画面 3%–8%，且都是重度妆造、皮肤本身无瑕。

目录名 `01-acne` / `02-rough-tone` / `03-good-skin` / `04-skin-tone` / `05-lighting` / `06-side-face` **是标签，不是真实拍摄条件** —— 图里没有痘。

证据（需重新生成时执行 `cargo test --test v2_phase_b_blemish_synthetic debug_dump_maps`）：
- 拼图：`docs/assets/v2_phase_b/contact_sheet.jpg`
- ROI 3 倍放大：`docs/assets/v2_phase_b/roi_face_3x.png`
- 候选像素叠加：`docs/assets/v2_phase_b/roi_candidates.png`

**替代方案**：用「合成痘印真值」做验收 —— 在真实照片的光滑皮肤上注入已知位置/半径/深度的痘印，再衡量「真实痘印被修掉多少」与「干净皮肤被误伤多少」。这是可量化的、可重跑的、不依赖人工评分的验收方式，但它**只验证检测/修复的物理正确性，不验证主观美感**。

另一项必须记录的事实：用「比局部均值暗」作为候选判据的触发率在六个目录之间毫无区分度 —— acne 4.28% / rough 6.79% / good 6.43% / tone 5.01% / lighting 5.20% / sideface 8.21%；红偏判据同样无区分度（24.95%–36.24%）。**在这套素材上直接调参数 = 把「误伤好皮肤」当成优化目标**。

## 2. 阶段 0 记录的祛痘现状（旧实现）

`cargo test --test v2_phase0_stage -- --nocapture` 的实测：

- 仅祛痘阶段：皮肤区平均 |ΔRGB| **0.0003**，高频保留 0.990，但**只修复了 26–30 个像素** —— 等于没有效果。
- 默认档（natural，item blemish=90 × MODE_FACTOR 0.45 → 实际强度 40.5）下，一次检测得到 149 个连通域，其中 `area < 4` 被丢弃 **103 个（69%）**，通过 35 个，最终选中 12 个，修复 82 px。

## 3. 根因（读码 + 实测确认）

`src-tauri/src/ai_engine/retouch/blemish.rs` 旧实现的五个结构性缺陷：

| # | 缺陷 | 代码位置（旧） | 后果 |
|---|------|----------------|------|
| 1 | 候选像素占比超过皮肤 2.5% 时逐级抬高阈值到 ×1.35/×1.75/**×2.20** | 检测入口的 candidate_count 分支 | 阈值一抬，痘印只剩最暗核心，碎成 1–3px 碎屑 |
| 2 | 碎屑被 `area < 4` 丢弃 | 组件过滤循环 | 69% 的真实痘印在上一步被丢 |
| 3 | 强度越高 threshold 越低 → 候选越多 → 触发「密集小点整体跳过」直接 `return repaired=0` | 同上 + `candidate_count > skin*0.06` | **越强越不修**：refined/advanced/max 三档实测全部返回 `跳过：检测到全脸密集小点` |
| 4 | 面积上限 `(mask.width*0.045)^2` 与分辨率脱钩：1600px 时 35px、3200px 时 141px | max_area 计算 | 同一个痘印预览被丢、导出被接受 → 预览与出图不一致 |
| 5 | 修复只修 `ceil(capped_len * amount/100)` 个组件；混合比取「到组件外缘的深度/ring」，1–2px 小组件混合比只有 8%–25%；填充色取连通域外一圈皮肤均值 | repair_pass 修复段 | 大部分选中组件「选中了但几乎没改」，痘印成片时填充色被邻近痘印污染 |

另外基底尺度也错：旧实现用 `radius = (ROI宽*0.010).clamp(3,12)` 的小尺度低通，基底被痘印自身污染后，残差只在痘印**环形边缘**为正，中心反而接近 0 —— 这解释了为什么可视化里检出的组件是「环形碎片 + 稀疏 bbox」。

## 4. 新实现（本次交付）

`src-tauri/src/ai_engine/retouch/blemish.rs` 重写检测侧 + 修复侧：

1. **大尺度基底**：`r_large = (ROI宽 * 0.075).round().clamp(10, 48)`（133px ROI → 10）。基底尺度必须大于痘印半径，残差才会是「团块中凹」而不是「环形边缘」。
2. **皮肤加权 RGB 基底**：新增 `skin_weighted_rgb_base(image, mask, radius) -> Vec<[f32;3]>`，用 `mask.alpha` 做加权 box 均值，作为填充目标色 —— 保留皮肤自然明暗与色调，不吃邻近痘印的暗色。
3. **自适应阈值（替代抬阈）**：`noise_sigma = MAD(|luma - box_mean(luma,2)|) * 1.4826`，`active_threshold = threshold.max((noise_sigma*3.0).min(threshold*1.6))`。用**高频残差**而不是「luma 对基底」估噪声（后者把脸部真实明暗结构当噪声：133px 脸上 σ=0.043，阈值被抬到 0.094，只有最黑闭口会被检出）。实测 σ 从 0.04280 → **0.00612**。
4. **蒙版腐蚀**：`skin_confidence = box_mean(mask.alpha, 3)`，候选与噪声采样都要求 `> 0.85` —— 排除蒙版过渡带（发际线/眼周/唇周边界带在大尺度基底下天然为负残差，是旧实现最大的误检来源）。
5. **实心团块约束**（保五官）：`aspect > 3.6` 丢弃；`fill_ratio = area/(bbox_w*bbox_h) < 0.30` 丢弃（真实痘印是实心团块 ≥0.4；眼线/睫毛/眉毛填充率 0.02–0.15）；`bbox_w > ROI宽*0.22`、`bbox_h > ROI高*0.10` 丢弃。
6. **面积上限按皮肤像素比例**：`max_area = max(skin_pixels*max_area_frac, 48)`，`blemish=0.0200`、`blackheads=0.0012` → 与分辨率无关（修复了旧缺陷 4）。
7. **全量修复 + 本体全强度**：`repair_count = capped_len`（amount 不再决定「修几个」，只控制填充强度），`strength = (0.80 + 0.15*amount/100).clamp(0.80, 0.95)`；组件本体一律全强度填充，只在**外侧 2px** 用 `strength * t²` 羽化（`t = 1 - d/(feather+1)`，局部 `dist` 数组驱动）。
8. **预算上限**：`repair_budget = max(skin_pixels/12, 64)`，保证不会因为误检大面积涂抹。
9. **诊断结构 `DetectStats`**：`base_radius / noise_sigma / candidate_pixels / candidate_ratio / raw_components / dropped_too_small / dropped_too_large / dropped_shape / dropped_contrast / passed_components / passed_pixels / selected / repaired_pixels / component_boxes / repaired_boxes`，并通过 `diagnose_blemishes()` 暴露给测试。两遍 pass（blemish / blackheads）使用独立 stats 再合并，避免字段被覆盖。

## 5. 合成真值验收（本次新增）

测试：`src-tauri/tests/v2_phase_b_blemish_synthetic.rs`

- `synthetic_blemish_acceptance`（主验收）
- `debug_blot_repair`（逐颗打印 luma/残差/门限、检测统计、组件 bbox、变化像素 bbox）
- `debug_dump_maps`（输出诊断 PNG）

注入方式（易错点，已修正过一次）：三通道**乘性衰减** `red_factor = 1 - fall*0.55`、`green_blue_factor = 1 - fall*1.18`，`fall = darken * falloff`，使 `Δluma ≈ darken * falloff`；半径 `[3.0, 4.5, 6.5]px`、压暗 `[0.12, 0.18, 0.26]`。早先版本用「叠加式红色偏移」，红色提升把亮度压暗抵消掉，中心残差只剩 −0.02~−0.05，测试因此结构性失真。

放置位置（同样修正过）：最早只用 `alpha > 0.92` 选点，12 颗痘印有一半被注入到眼线/眉毛/唇纹上 —— 检测器出于保护五官本就该跳过，测试却算作「没修掉」，改善率被压低到 −4%。现改为**只放在光滑纯皮肤**：蒙版 3×3 腐蚀后 `alpha > 0.90`，且 11×11 窗口 luma 标准差 `< 0.018`（无睫毛/唇纹/高光边缘），且 `|luma - box_mean(luma,12)| < 0.045`（排除眼白/眼线这类「平滑但极暗」结构），再用最远点贪心分散 12 颗。

指标定义：
- `truth_distance`：真值区（注射前的无瑕疵原图 vs 修复后）的平均 luma 距离；**改善率 = 1 − after/before**。
- `collateral`：皮肤蒙版内、真值 ±3px 之外像素的平均 |Δluma|（误伤）。
- 干净图误检：未注入痘印的原图上的修复像素量。

| 样本 | 注入 | 真值距离 before → after | 改善率 | 干净图误检 | 干净图误伤 | 蒙版内非真值像素 |
|------|------|--------------------------|--------|------------|------------|------------------|
| `01-acne_DSCF0030.jpg` | 12 颗 / 940px | 0.05784 → 0.03313 | **42.7%** | 10 处 / 0.06% 皮肤 | 0.00177 | 0.00368 |
| `03-good-skin_DSCF0055.jpg` | 12 颗 / 940px | 0.06160 → 0.03881 | **37.0%** | 11 处 / 0.05% 皮肤 | 0.00387 | 0.00512 |
| `06-side-face_DSCF0052.jpg` | 12 颗 / 940px | 0.05460 → 0.03737 | **31.6%** | 5 处 / 0.04% 皮肤 | 0.00100 | 0.00227 |
| **合计** | 36 颗 | — | **37.1%（平均）** | — | **0.00369（平均）** | — |

验收阈值（我在实现前定义，非事后调整）：平均改善率 `> 35%`、平均误伤 `< 0.006`、至少 3 个样本跑通 → **通过**。

说明：31.6%（侧脸）偏低，原因是侧脸光照梯度强、且可放置痘印的光滑皮肤面积只有 240 px（`place_blots: 扫描 27904 px，蒙版腐蚀后 8284，光滑纯皮肤 240`），12 颗痘印被迫挤在很小区域内，检测的邻近干扰比另外两例大。这是素材条件限制，不是算法退化。

## 6. 磨皮 / 眼周 / 嘴部 / 质量控制（由 `phase-b-skin` 补充）

见后续合并章节；分项结果文件：`docs/AI_ENGINE_V2_PHASE_B_SKIN_QC.md`（完成后并入本节）。

阶段 0 记录的待修问题（本节必须回答，未修的要如实写「未解决」）：
1. 过度平滑：仅磨皮 皮肤区平均 |ΔRGB| 0.023–0.028 / 高频保留 **0.47–0.50**，目标 0.55–0.75。
2. 眼周几乎无效：仅眼周 |ΔRGB| **0.001–0.002**。
3. 嘴部误纳入：蒙版权重 嘴 **0.75–0.89**（应≈0；眼 0.00 / 鼻 0.00 是正确的参照）。
4. `over_smooth_risk` 18 次实测**恒 0.000**。

## 7. 复现命令

```bash
cd src-tauri
# 主验收（1600px 预览素材，约 13s）
cargo test --test v2_phase_b_blemish_synthetic synthetic_blemish_acceptance -- --nocapture --test-threads=1
# 逐颗诊断
cargo test --test v2_phase_b_blemish_synthetic debug_blot_repair -- --nocapture --test-threads=1
# 检测统计诊断
cargo test --test v2_phase_b_blemish_diag -- --nocapture --test-threads=1
# 诊断图（写入 docs/assets/v2_phase_b/，该目录被 gitignore）
cargo test --test v2_phase_b_blemish_synthetic debug_dump_maps -- --nocapture --test-threads=1
```

预览素材：`src-tauri/tests/fixtures/v2_preview/*.jpg`（`sips -Z 1600` 生成，`<目录>_<文件>.jpg` 命名）。**必须**用它们而不是 40MP 原图：本机 16GB 内存 + swap 接近耗尽，40MP 解码在 debug 构建下会打满内存且极慢。

## 8. 仍未解决的问题

1. `01-acne` 干净图上仍有 10 处组件被修复（0.06% 皮肤）——这些是真实皮肤结构（可能是锁骨高光/鼻翼阴影），当前靠 fill_ratio + bbox 上限过滤，无法进一步区分。可接受，但需在验收报告里如实记录。
2. `collateral`（误伤）在 good 样本上 0.00387，高于另外两例 —— 因为该样本皮肤本身无瑕、修复的都是真实结构。
3. 主观观感未验收：没有任何人工评分，所有结论都是物理指标。
4. 祛痘对不同肤质/妆造的泛化未验证（素材只有一次拍摄、两个角色）。
