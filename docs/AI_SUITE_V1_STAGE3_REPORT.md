# LUMI RETOUCH · 14 项能力建设 · 阶段 3 报告（人像美化）

- 提交：`be2befe`（后端：中性灰磨皮 / 牙齿美白 / 四种补光）、`28f9c3e`（前端人像美化面板）、+ 本报告提交（牙齿门控收紧与真实照片取证）
- 报告日期：2026-12-01

## 1. 范围与结果

| 功能 | 状态 | 真实实现 | 说明 |
|---|---|---|---|
| ⑤ AI 补光（4 模式） | Partial | ✅ `ai_engine/retouch/relight.rs` | 自然/戏剧/柔光/逆光；高光保护，**四种模式都接皮肤蒙版做肤色保护**（检测到人脸时），逆光额外做主体/背景分离 |
| ⑦ 中性灰磨皮 | Partial（磨皮本体 Verified） | ✅ `ai_engine/retouch/neutral_gray.rs` + 复用 Skin Engine V3 | 低频匀化 + 高频保留，非全脸滤镜 |
| ⑭ 牙齿美白 | Partial | ✅ `ai_engine/retouch/teeth.rs` | 几何+颜色+连通结构三层门控，只美白可信连通域 |

参数：`EditParams.neutral_gray`、`teeth_whiten`、`relight_mode`、`relight_amount`（serde 默认 0/自然模式，旧工程文件兼容）；`is_neutral()` 纳入这些字段，为 0 时管线完全跳过（默认行为不变）。

## 2. 算法与保护

### 2.1 中性灰磨皮（`neutral_gray.rs`）

- 蒙版 ROI 亮度 → 大半径盒滤波得低频 → 目标灰度 = 蒙版内低频均值；
- `correction = (target - low) * 0.65 * strength`，限幅 ±0.12；近高光 `smoothstep(0.90,0.97)` 软衰减、Y≥0.97 或 ≤0.02 跳过；
- 只加低频修正、不动高频结构；按 `SkinMask.alpha` 混合写回，蒙版外逐像素不变。
- 限制：仍是「低频均值匀化」的近似中性灰，没有 dodge&burn 式的局部减淡加深。

### 2.2 牙齿美白（`teeth.rs`）

- 几何：由两嘴角构造旋转唇带（基础半宽 `TEETH_HALF_WIDTH=0.09` 眼距，须 `0.25..=1.6` 眼距）；
  **自适应加宽**：窄带检测失败时依次尝试 `0.12`、`0.15` 眼距（仍小于唇带 0.16），用同一套颜色/结构门限再判一次——
  露牙较多的笑容里牙齿垂直范围会超出窄带，只在几何上放宽、门限不放宽，命中后报告注明「搜索带已加宽」；
- 颜色：YCbCr 候选（Y≥0.32、饱和度≤0.16、Cr≤0.56、Cb≥0.38）；
- 结构：4 邻域连通域 → 面积 ≥ max(12, 带面积 2%)、沿嘴角方向延展 ≥ 带长 32%、面积 ≤ 带 80%（超大为白口罩/遮挡物，跳过）、最大连通域均值 luma ≥ 0.40、饱和度 ≤ 0.16；
- 美白：降黄（Cb 向 0.5 收 50%）、降红（Cr 收 35%）、轻微提亮 `+0.10·(1-Y)`，高光 Y≥0.96 跳过，1px 羽化；
- 无检测结果时**图像不变**，返回 `detected=false` + 真实原因（未识别 / 候选过大 / 亮度不足）。

### 2.3 四种补光（`relight.rs`）

- 自然：`0.14·(1-Y)²` 提阴影；
- 戏剧：`0.55·(key-0.5)`，key=0.55·global_key+0.45·face_key（左上亮、右下暗）。**本轮修正**：早期版本 `0.22` 幅度 + 皮肤限幅 `0.06` 会把方向性明暗压到几乎不可见（用户看到的是「四个模式差不多」）；现在幅度 0.55、戏剧光皮肤限幅 0.14/非皮肤 0.26，且 key 用「整图坐标 + 皮肤 bbox 坐标」混合——近景人像以前者跨过脸的变化太小、纯 bbox 又会让背景出现平台；
- 柔光：向 0.5 收（降对比），±0.14 限幅；
- 逆光：背景 `0.12·(1-Y)` 提亮，皮肤区仅 `0.02·(1-Y)` 且皮肤 delta 再 ×0.5；
- 保护：Y≥0.96 跳过、结果 ≤0.99、皮肤像素限幅 0.06、非皮肤 0.14。

## 3. 真实照片验证

### 3.1 自动化测试

| 测试 | 结果 |
|---|---|
| `cargo test --test stage3_beauty`（5 项，真实照片+YuNet） | ✅ 5 passed |
| `cargo test --lib retouch::neutral_gray/teeth/relight`（13 个单测） | ✅ 13 passed |
| `cargo test --test stage3_visuals`（6 张真实素材取证） | ✅ passed（199 s） |
| `cargo test --test teeth_real_case`（真实露牙案例） | ✅ passed |
| 前端 `tsc --noEmit` / `vitest` / `pnpm build` | ✅ 通过 / 191 passed / 成功 |

### 3.2 真实照片数据

**中性灰**（`test-assets/ai-suite` 5 张有脸照片）：`executed=true`，处理像素 3,099 / 3,645 / 1,444 / 6,524 / 356,824（`bearded_man_01` 半侧脸最大）。肉眼：低频匀化可见、胡须/皮肤纹理保留。

**补光**（同 6 张真实照片，四模式 70 强度）：全图处理像素 ≈ 图幅；早期 natural/dramatic/soft 不经过皮肤蒙版（`skinΔ=0.0000`）。**本轮修正**：任务书要求「补光必须保护肤色」，管线现在在检测到人脸时为四种模式都提供皮肤蒙版（走感知缓存，若美肤阶段已算过同一张脸则命中缓存）；自然/柔光/逆光皮肤单次修正限幅 0.06，戏剧光 0.14（否则方向性明暗会被压没）。实测 skinΔ：natural 0.020–0.040、dramatic 0.027–0.097（cafe/passerby 背景占比高时更大）、soft 0.025–0.057、backlight 0.005–0.008（主体几乎不动）。`stage3_beauty` 断言 natural 的 `skin_mean_delta ∈ (0, 0.06]` 且不出现「未提供皮肤蒙版」降级提示。

**牙齿**：
- 5 张 ai-suite 照片全部闭口 → `detected=false`，原因如实返回（其中 passerby 白口罩 → 「候选区域过大」），**无假阳性美白**；
- 追加真实露牙素材 `test-assets/ai-suite/teeth_smile_01.jpg`（Wikimedia Commons `File:Young_men_smiling_with_teeth,_studio_portrait.jpg`，Knopik-som，CC BY-SA 4.0；本地缩放至 1099×1600）：`detected=true`、`whitened=621 px`、`meanΔ=0.0266`、嘴角外侧亮度差 **0.0000**；
- 证据图：`docs/assets/ai_suite/stage3/teeth_real/teeth_smile_01_teeth.png`（左原图/右美白后）——真实照片上牙齿去黄变白、唇与牙龈不变。

### 3.3 真实困难场景取证（`stage3_failure_scenarios`）

| 场景 | 素材 | 实测 |
|---|---|---|
| 戴眼镜（正脸） | `glasses-frontal-11-bangladesh.jpg` | 覆盖率 0.624；中性灰 60 执行；牙齿未检出→如实跳过；结构扫描 introduced=0、blockiness=1.005；**镜框未被破坏** |
| 戴眼镜（老人、低覆盖率） | `glasses-elderly-16-rooster.jpg` | 覆盖率 **0.279** → 自动降级到位 0.969，notes 写明「皮肤区域占比较低（28%，可能侧脸或遮挡）：美肤强度已自动降为 97%」；牙齿未检出→跳过；introduced=0、blockiness=0.994 |
| 强光 | `hardlight-06-rice.jpg` | 自然补光 60：高光保护像素 **27,171**、皮肤区平均变化 0.026；中性灰 40；introduced=0、blockiness=1.004、无接缝警告 |
| 暗光侧脸 | `lowlight-profile-12-gnuckx.jpg` | 磨皮 60 + 逆光补光 50：高光保护 21、皮肤区变化仅 **0.0032**；introduced=0、blockiness=1.002 |

输出：`docs/assets/ai_suite/stage3/failure/<name>_orig_vs_effect.png`（本地生成，`docs/assets/` 不进版本库）。
本轮同时修正一处文案 bug：覆盖率降级 note 曾输出「28%%」（格式串 `%%` 与参数同时用），已改为「28%」。

## 4. 已知限制 / 未验证

1. 牙齿识别基于 YuNet 5 点关键点 + 颜色/连通域，不是语义分割；自适应加宽只是让「露牙多」不被几何漏掉，
   不能解决歪嘴/大幅侧脸/假牙金属反光；闭口强高光（唇线高光）在极端情况下可能被误检（早期实测 51 px、Δluma 0.01，几乎不可见；门控收紧后 ai-suite 5 张已全部正确跳过）。
2. 补光的背景/肤色联动是启发式，没有真实光照方向估计；戏剧光/柔光对背景与皮肤使用同一公式（肤色保护靠蒙版限幅，不是独立光照模型）。戏剧光仍是 2D 方向性明暗（左上亮、右下暗），不能按真实光源重打光；近景人像的可见度已提升但仍是克制风格，不是「电影打光」。
3. 中性灰只做低频均值对齐，无法达到专业 dodge&burn 的中性灰修图级别。
4. **人工视觉验收未进行**：本阶段所有「肉眼」结论来自开发者本人单张对比图查看，不是盲评；不得据此宣称「专业级」「影楼级」效果。
5. 真实照片覆盖：仅 6 张 ai-suite + 16 张 skin-v3 + 1 张牙齿素材，样本量不足以下结论性质量判断。

## 5. 证据文件

- `docs/assets/ai_suite/stage3/<photo>_<effect>.png`：中性灰/牙齿/四模式补光的 2 联对比图（本地生成，`docs/assets/` 不进版本库）
- `docs/assets/ai_suite/stage3/teeth_real/teeth_smile_01_teeth.png`
- `docs/assets/ai_suite/stage3/debug/face*_mouth_x3.png`：嘴部 3 倍放大诊断图

## 置信度降级：侧脸 / 大面积遮挡（回合 20 补）

- 问题：皮肤蒙版覆盖率偏低时（侧脸、头发/口罩/手大面积遮挡），旧逻辑仍按用户强度全量处理，
  容易把脸颊外的头发、背景一起磨掉，且报告里没有任何解释。
- 实现（`src-tauri/src/ai_engine/retouch/mod.rs`）：
  - `skin_coverage = 皮肤像素 / 蒙版 ROI 面积`；`coverage_scale = coverage_scale(coverage)`：
    `coverage ≥ 0.30` → 1.0（行为与之前完全一致）；低于 0.30 时线性降到 0.55（`SKIN_COVERAGE_MIN_SCALE`）。
  - 只降「处理量」（磨皮/祛痘/祛斑/黑头/肤色/美白/泛红/暗沉/黑眼圈/细纹/法令纹、中性灰），
    **不动 `texture`/`detail`**——这两个参数越大越保守，低置信度时降低它们会磨得更狠，方向错误。
  - 报告新增 `skin_coverage`、`coverage_scale`，并把原因写进 `notes`：
    「皮肤区域占比较低（N%，可能侧脸或遮挡）：美肤强度已自动降为 M%」。
- 标定依据（真实素材实测覆盖率）：16 张 1600px 预览 0.42–0.57；Wikimedia 真实人像 0.28–0.93
  （最低为戴眼镜老人 0.279，仅轻微降级 0.97）；人群小脸 0.24–0.28（正确降级）。故阈值取 0.30。
- 测试：`src-tauri/tests/coverage_degradation.rs` 3 项（覆盖率映射边界、降级只降处理量不动保护参数、
  合成低覆盖场景实测处理量更小 + 蒙版外逐像素不变 + 报告如实说明）。
- 回归：`cargo test --lib` 712 passed / 3 ignored；`one_click_regression` 4 passed；`cargo test --test coverage_degradation` 3 passed。
- 边界：覆盖率是结构代理，不能替代「侧脸/遮挡」的语义判断；覆盖率正常的歪脸仍按全强度处理（未做 3D 姿态估计）。
