# LUMI RETOUCH · AI 修图 V1 人工视觉验收手册（Review Kit）

> 目的：把「人工视觉验收」变成可执行、可记录、可复跑的流程。
> **本文件不是验收结论**，它只提供素材、观察要点与记录表；验收结论必须由真人完成并签字/记录。
> 生成时间：2026-12-02 · 对应提交：`e0989c3`（统一伪影扫描接入管线）

---

## 1. 为什么需要人工验收

自动化测试只能证明：

- 算法真实执行（不是空按钮）；
- 选区外像素不变（逐像素断言）；
- 预览/导出同管线、同参数一致；
- 结构性指标在合理范围（例如伪影扫描：新增强边、8px 块状比、过度抹平比例）。

**不能证明**：

- 效果是否「好看 / 自然 / 专业」；
- 是否出现肉眼可见但结构指标不敏感的伪影（色带、光晕、纹理断裂）；
- 大面积修复/天空替换在真实构图下是否可接受。

任务书明确要求：不能只用合成图验收，且不允许把「测试通过」当成「视觉合格」。因此需要真人按下面的流程逐项看。

---

## 2. 素材与生成（本地）

素材入库策略：`test-assets/` 与 `docs/assets/` 都在 `.gitignore` 中，**不入版本库**。

| 素材 | 位置 | 来源/许可 |
|------|------|-----------|
| 真实人像 16 张 | `test-assets/skin-v3/real/` | `docs/SKIN_ENGINE_V3_IMAGE_SOURCES.md`（逐张署名/许可/SHA256） |
| AI 修复场景 7 张 | `test-assets/ai-suite/` | `test-assets/ai-suite/SOURCES.md`（Wikimedia Commons，逐张署名/许可/SHA256） |
| 磨皮预览基线 16 张 | `src-tauri/tests/fixtures/v2_preview/` | 已入库（仅预览尺寸，供测试） |

重建对比图（会写入 `docs/assets/ai_suite/`）：

```bash
cd src-tauri
cargo test --test stage2_visuals        # 去路人/祛纹身/去胡渣/消除穿帮（真实照片）
cargo test --test stage3_visuals        # 中性灰磨皮 / 四种补光（真实照片，耗时约 200s）
cargo test --test teeth_real_case       # 牙齿美白（真实露牙照，秒级）
cargo test --test sky_stage4_visuals    # 天空替换（真实照片）
cargo test --test stage5_evidence       # 局部调色/追色/预设/对比（真实照片）
```

素材缺失时测试会打印「跳过」而不是伪造结果——这时请按 `SOURCES.md` 的下载地址先补齐素材。

---

## 3. 统一观察方法

1. **先看整图**：在应用里按 100% 预览，确认构图、曝光、肤色没有整体跑偏。
2. **再放大 100%（必要时 200%）看交界**：
   - 天空与树枝/头发/建筑交界；
   - 修复选区边缘（是否出现硬边、色块、纹理方向不一致）；
   - 主体/背景不同曝光时的轮廓；
   - 牙齿与唇/牙龈交界；
   - 磨皮区域的毛孔/皱纹是否被抹平。
3. **对比三态**：原图（按住对比键）→ 当前效果 → 分屏/差异图。差异图只表示「哪里变了」，不代表「变好」。
4. **看警告**：预览下方警告区必须逐条读（例如「边缘风险 33%，请放大检查」「选区较大，效果有限」「未检测到牙齿」）。**警告不是失败**，但出现警告时必须人工确认是否可接受。
5. **重复性**：同一张图预览与导出（原尺寸 PNG/TIFF）在 100% 下对比，不应出现新的接缝或色偏。

### 结构指标（可参考，不替代肉眼）

预览/导出返回的 `artifacts`（`basis = structuralOnly`）：

| 指标 | 含义 | 参考阈值 |
|------|------|----------|
| `introducedEdgePixels` / `maxIntroducedGradient` | 输入平滑、输出出现强梯度的像素（疑似接缝） | 羽化类操作通常应为 0 |
| `blockinessRatio` | 8px 块边界与块内梯度比 | ≤ 1.35 为正常 |
| `flattenedRatio` | 输入有纹理、输出纹理几乎消失的比例 | 磨皮/修复时升高属预期，但需肉眼确认不「糊」 |

> 指标按 1600px 预览标定。大图导出时数值会有差异，只作趋势参考。

---

## 4. 逐项验收记录表（请真人填写）

填写方式：每项在「正常 / 困难 / 失败」三列各看一遍，填 `通过` / `有条件通过（写明条件）` / `不通过（写明现象）`。
证据文件路径均相对仓库根目录；`…` 表示完整文件名见同目录 `ls`。

### 一、AI 智能修复

| # | 功能 | 正常场景 | 困难场景 | 失败场景 | 自动指标证据 | 人工结论 |
|---|------|----------|----------|----------|--------------|----------|
| 1 | 去路人 | 小路人 + 重复纹理背景（`stage2/clutter_object_01_*`、`stage2/street_scene_01_passerby_plain_wall_*`） | 人群/复杂结构背景（`stage2/passerby_street_01_passerby_*`） | 大面积选区（应明确提示效果有限） | `repair_service`、`repair_pipeline`、`stage2_visuals` |  |
| 2 | 祛纹身 | 小面积纹身 + 皮肤 | 大面积背部纹身（`stage2/tattoo_back_01_tattoo_*`，预期不可交付） | 纹理复杂区域 | 同上 + `large_tattoo_region_carries_honest_limitation_note` |  |
| 3 | 去胡渣 | 小面积胡渣 | 大面积胡渣/嘴唇附近（`stage2/bearded_man_01_beard_*`，预期不可交付） | 眼镜/遮挡 | 同上 |  |
| 4 | 消除穿帮 | 海滩小杂物（`stage2/clutter_object_01_object_*`） | 渔具/绳索复杂背景（`stage2/street_scene_01_*`） | 大面积 | `stage2_visuals` |  |
| 5 | AI 补光 | 自然光人像（`stage3/*_relight_natural.png`） | 强逆光/戏剧光（`stage3/*_relight_dramatic.png`、`_backlight.png`） | 高光过曝/皮肤大面积反光 | `stage3_beauty`、`stage3_visuals` |  |
| 6 | 换天空 | 海岛日落（`stage4/sky_island_dusk_01_sky_sunset.png`） | 树枝/建筑遮挡（`stage4/sky_trees_01_sky_*.png`、`stage4/street_scene_01_sky_sunset.png`） | 室内浅色墙面（`stage4/cafe_interior_01_sky_sunset.png`，应拒绝或强警告） | `sky_stage4`(7)、`sky_stage4_visuals` |  |

### 二、专业人像与色彩

| # | 功能 | 正常场景 | 困难场景 | 失败场景 | 自动指标证据 | 人工结论 |
|---|------|----------|----------|----------|--------------|----------|
| 7 | 中性灰磨皮 | 正常光人像（`stage3/*_neutralgray.png`） | 强光/粗糙皮肤/侧脸 | 闭眼/遮挡/小脸 | `skin_v3_*`、`stage3_beauty` |  |
| 8 | 智能调色 | 正常曝光（`stage5/smartcolor_*`） | 欠曝/高反差 | 极端偏色 | `color_suggest` 单测、`stage5_evidence` |  |
| 9 | 局部调色 | 画笔/线性/径向（`stage5/local_{brush,linear,radial}_*`）；主体/背景（`stage5/local_subject_background_*`） | 主体与背景曝光差大（看羽化交界） | 无主体蒙版（应有如实提示） | `local_adjust_layers`(7)、`local_adjust_subject`(5) |  |
| 10 | AI 追色 2.0 | 暖调参考（`stage5/rainer_warm_smile_colormatch.png`） | 参考图与目标肤色差异大 | 参考图不可用（应提示） | `color_match_pipeline`(5) |  |
| 11 | 滤镜预设 | 九款预设（`stage5/preset_*_orig_vs_preset.png` ×18） | 深肤色/高光 | 极端曝光 | `stage5_evidence` |  |
| 12 | 批量处理 | 10+ 张混合尺寸（看进度/取消/失败重试/结果清单/逐张定位） | 中途取消、单张失败 | 输出目录不可写（应报错不中断） | 后端 14 单测、`file_ops`(2) |  |
| 13 | 前后对比 | 按住看原图 | 分屏滑块 | 差异图（注意：只表示变化量） | `compareModes` 单测、`compare_*.png` |  |
| 14 | 牙齿美白 | 真实露牙（`stage3/teeth_real/teeth_smile_01_teeth.png`） | 阴影下牙齿/微笑幅度大 | 闭口/口罩（应跳过并说明） | `teeth_real_case`、`teeth` 单测 4 |  |

---

## 5. 结论与记录的落地方式

建议把每项结论填进上表，并在提交信息或 issue 中写：

```
验收人：____  日期：____
通过项：1,5,7,11,12,13
有条件通过：6（树枝场景需放大检查）、9（主体蒙版靠手绘）
不通过：2,3（大面积无模型时不可交付，符合当前产品文案，不代表缺陷）
备注：……
```

在得到真人结论之前，项目状态必须保持为：

> **工程交付完成；人工视觉验收未进行。**
> 14 项能力中 2 项 Verified（批量处理、前后对比），12 项 Partial（真实执行；受「无许可模型」与「人工验收未做」限制）。

——不得以任何自动测试或结构指标替代这一结论。
