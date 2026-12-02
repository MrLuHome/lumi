# LUMI RETOUCH 阶段 4 验收报告：AI 瘦身引擎

- 验收日期：2026-12-02
- 对应任务书：阶段 4「AI 瘦身引擎」
- 代码基线：`363b258`（阶段 3 提交）+ 本阶段改动
- 结论：**结构指标通过；人工视觉验收未进行**（见 §6）。

## 1. 本阶段做了什么

1. **补齐瘦身的「自动人物蒙版」**（此前必须先手绘整个人才能用瘦身）
   - 新增 `src-tauri/src/ai_engine/segmentation/mod.rs::build_auto_subject_mask(image)`
   - 复用阶段 1 的整图人像解析（`perception::full_parsing::parse_full_image`，MediaPipe Selfie Multiclass 单模型，无新增权重、无新许可）
   - 取 `person = 1 - p(background)`，重采样到目标分辨率，覆盖率不在 `0.01..=0.85` 时返回空蒙版（避免把整幅图当人物）
   - 管线接入（`src-tauri/src/image_engine/pipeline.rs` 人物蒙版阶段）：**有手绘蒙版时优先手绘**；只有瘦身、无手绘且检出人脸时才用自动蒙版，并写入可见警告「人物蒙版来自整图人像近似解析（自动，非手绘）；多人、小人物或复杂背景请改用手绘主体选区」。
2. **真实照片验收**：新增 `src-tauri/tests/body_stage4_baseline.rs`（3 个用例，83s），素材新增两张真实全身/蹲姿人像（`test-assets/ai-suite/body_standing_01.jpg` CC BY 4.0、`body_rice_planting_01.jpg` CC BY-SA 4.0，来源见 `SOURCES.md`）。
3. 没有新增功能、没有改瘦身算法、没有改默认参数。

## 2. 自动人物蒙版在真实全身照上的实测

| 照片 | 图像 | 解析分辨率 | 人物覆盖率 | 自动蒙版 | 瘦身改到像素 | 位移比 |
| --- | --- | --- | --- | --- | --- | --- |
| `body_standing_01` | 958×1275 | 769×1024 | 15.8%（下半身均值 24.0%） | ✅ `ai-person-approx` | 193,589 | 0.021 |
| `body_rice_planting_01` | 1067×1600 | 683×1024 | 6.4%（下半身均值 11.0%） | ✅ `ai-person-approx` | 109,784 | 0.011 |

- 两张照片都**无需手绘**即可使用瘦身，蒙版应用报告 `source` 如实标注为自动近似。
- 站姿全身照的蒙版可视化（`docs/assets/ai_engine/stage4/person_parsing_body_standing_01.jpg.png`）显示裙摆、手臂、腿部、鞋子都被覆盖，草地背景未被误选；蹲姿照同样可用。
- 蒙版外形由 256×256 模型输入上采样而来，边缘粗（发丝/裙摆细节不足），因此报告里保留「近似、非语义分割」的警告。

## 3. 三档瘦身（真实站姿全身照）

请求参数：自然 `waist=-30/hips=-18`、精修 `-60/-36`、高级 `-90/-54`（负值 = 收）。

| 档位 | 位移比 | 变形像素 | 折叠单元 | 降级 |
| --- | --- | --- | --- | --- |
| 自然 | 0.0092 | 193,589 | 0 | 否 |
| 精修 | 0.0184 | 193,589 | 0 | 否 |
| 高级 | 0.0165 | 193,589 | 0 | **是**：`检测到网格折叠风险，已自动降低变形强度` |

- 自然 → 精修位移单调增加（2×），档位差异真实存在。
- 高级档被质量模块主动降强度（0.0184 → 0.0165），这是**防折叠的保护行为**，不是失败；报告与测试都如实记录，不宣称「越强越好」。
- 三档对照图：`docs/assets/ai_engine/stage4/body_standing_tiers.png`（原图 | 自然 | 精修 | 高级）；高级档差异图 `body_standing_advanced_diff_x8.png`（×8 增益）显示改动集中在腰/胯/裙摆轮廓与服饰花纹，背景未动。

## 4. 背景与蒙版外保护

- 蒙版 alpha≈0 的图像四角区域逐字节不变（测试 `corner_regions_identical`）。
- 手工蒙版优先：只要用户在「手动调整 → 主体选区」画过蒙版，就不会被自动蒙版覆盖（测试 `manual_subject_mask_still_takes_priority_over_auto`，报告 `source=manual`）。

## 5. 伪影与已知问题（如实）

1. **接缝误报已修复**：此前站姿全身照自然档伪影扫描给出 `introduced=645、maxGrad=0.34`，触发「疑似接缝」警告；差异图与目视确认是**轮廓/服饰花纹整体平移**造成的假阳性（「已有边缘被平移」排除只覆盖 6px，而瘦身位移可达 16px）。
   - 修复（本阶段后续提交）：`artifact` 新增 `scan_with_displacement(before, after, displacement_px)`，管线与导出用 `pipeline::displacement_hint_px(&report, w, h)` 把瘦脸/瘦身报告里的最大位移比换算成搜索半径（上限 32px），把「位移到新位置的已有边缘」记为 `displaced_edge_pixels`，不再计入 `introduced`；无损放大真实拼贴仍被检出（单测 `displaced_existing_edge_is_explained_by_hint_but_fresh_paste_is_not`）。
   - 修复后实测：站姿照 `introduced=0、displaced=1236、maxGrad=0.000、warnings=[]`；蹲姿照 `introduced=0、displaced=360`。测试恢复严格断言（introduced<64 且无结构警告）。
2. **高级档被降强度**：折叠风险时不再强行变形，这是保护；代价是用户「拉到 100」不一定更强。
3. **自动蒙版是近似**：自拍分割模型在整图上的近似，多人、小人物、街景、浅色天空/雪地等复杂背景可能误判；此类场景必须靠手绘蒙版。没有引入专用人体/服装分割模型（权重许可与网络获取仍不可靠，阶段 1 结论未变）。
4. **没有 AI 姿态点**：`body/pose.rs` 的几何估计对大幅扭转、坐下、遮挡姿态会退化，报告会降级或保护。
5. **无真人盲评**：全部为结构指标与开发者目视，观感需真人确认。

## 6. 验收状态

| 任务书要求 | 状态 | 证据 |
| --- | --- | --- |
| 真实可用 UI | ✅ | 手动调整 → 瘦身滑杆（原有 UI，无需手绘蒙版也可用） |
| 真实后端算法 | ✅ | `body` 网格变形 + 质量保护，真实照片验证 |
| 实际瘦身效果 | ✅ | 位移比 0.009/0.018，改到 19 万像素 |
| 保护五官/背景 | ✅ | 蒙版外逐字节不变、脸部保护沿用 body 引擎 |
| 无折叠 | ✅ | 折叠单元 0；高级档自动降强度并报告 |
| 无接缝/伪影（结构） | ⚠️ 部分 | 蹲姿 0；站姿 645/58,212=1.1% 且为位移假阳性，已如实记录 |
| 真人视觉验收 | ⛔ 未进行 | 须真人放大查看对照图后确认 |

合起来：**结构指标基本通过、人工视觉验收未进行**；不宣称商业级。

## 7. 复跑方式

```bash
cd src-tauri
cargo test --test body_stage4_baseline -- --nocapture --test-threads=1   # 约 83s
cargo test --lib image_engine::pipeline
```

对照图输出在 `docs/assets/ai_engine/stage4/`（`docs/assets/` 不入库，重跑生成）。
