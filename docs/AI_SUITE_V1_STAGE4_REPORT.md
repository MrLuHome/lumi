# 阶段 4 报告：天空处理（换天空）

日期：2026-12-02
基线：`c5f46fe`（阶段 3 收尾）之后的阶段 4 改动
范围：阶段 4「天空处理」——天空选区、六种预设、自定义天空素材、边缘融合、环境光协调。

## 1. 结论（先说清楚边界）

**本阶段交付的是「没有天空分割模型时的真实降级实现」，不是 AI 语义分割。**

- 真实执行：选区、替换、羽化、环境光协调全部在统一渲染管线里逐像素执行，预览与导出共用同一路径。
- 诚实标注：管线报告 `mode="gradient"`、`provider="gradient"`，warnings 固定包含「不是 AI 语义分割」；UI 面板有同样的红字说明。
- 已可用：地平线明确、天空面积占比不低的真实照片（实测 `sky_island_dusk_01.jpg` 天空覆盖率 44.1%，替换后岛屿剪影完整、水面前景未被误改）。
- 强遮挡（裸枝、电线切碎天空）：主检测（顶边种子连通域）在裸枝照片上只得到 0.01% 覆盖率，会完全漏检；为此新增「颜色+边缘辅助候选」兜底（`detect_sky_occluded`，仍是启发式、不是 AI），裸枝照片覆盖率提升到 **69.6%**、整片天空被替换、枝条保留为剪影；报告 `mode="occluded"` 且警告「不是 AI 语义分割、细枝可能被替换、请人工检查」。细枝边缘仍可能有轻微残影，未做 matting。

因此功能矩阵中第 6 项从 `Missing` 改为 **`Partial`**，不是 `Verified`。

## 2. 审计结论（为什么不是模型路线）

| 检查 | 结论 |
| --- | --- |
| 仓库现有天空模型 | 无。`resources/models` 只有 YuNet 与 MediaPipe Selfie Multiclass；`SegTask::Sky` 在阶段 1 就如实标为不可用 |
| 推理后端契约 | `tract-onnx` CPU-only，只接受单输入 F32 NCHW 固定 shape（`ai_engine/inference/cpu_tract.rs:67-73`），主流天空分割模型多为动态分辨率/双输入 |
| 模型许可证 | SkySA / SegFormer-ADE / SkySeg-ONNX 等要么 provenance 不明，要么是 NVIDIA 自定义许可；AGPL/非商业/研究限制一律不引入（任务书第五节） |
| 下载可行性 | HF / hf-mirror 在本机网络下反复超时/连接重置；不能把「运行时自动下载」当默认能力 |
| 结论 | 阶段 4 先交付可插拔的真实降级实现，模型路径留好、默认不联网；不拿 HSV 阈值冒充 AI，也不拿合成天空冒充实景素材 |

## 3. 实现

### 3.1 后端

| 文件 | 内容 |
| --- | --- |
| `src-tauri/src/ai_engine/sky/mod.rs`（新增） | `SkyParams` 消费 + `detect_sky` + `apply_sky` + 预设色表 + 自定义素材缓存 |
| `src-tauri/src/image_engine/params.rs` | `SkyPresetKind`（Original/Sunset/Blue/Overcast/Golden/Night/Custom）、`SkyParams{enabled,preset,customImage,horizonOffset,featherPx,lightHarmonize,strength}`、`EditParams.sky`、clamp 与 `is_active()` |
| `src-tauri/src/image_engine/pipeline.rs` | 补光之后新增「天空替换」阶段（进度 0.53），报告写入 `PipelineReport.sky`；自定义素材经 `load_custom_sky`（按路径+大小+mtime 缓存，64MB 预算）加载 |
| `src-tauri/src/commands/sky.rs`（新增） | `import_sky_image(data_url)`：解码 data URL → 校验尺寸/大小 → 长边压到 2560 → 存到应用数据目录 `sky-assets/`，返回本地路径（参数里只存路径，不进历史快照） |
| `src-tauri/src/lib.rs` | 注册 `import_sky_image` 命令 |

**选区算法（gradient 模式，明确不是 AI）**：

1. 逐像素计算亮度与 5×5 低通，得到「高频纹理」；
2. 候选条件：偏上位置（+连通增长）、亮度足够、纹理低、颜色偏蓝或低饱和；
3. 从图像顶边取种子做 4 邻域连通域，取最大连通域为天空；
4. 逐列取天空底边得到地平线（中位数）；`horizonOffset` 用腐蚀/膨胀近似（不是矩阵重算）；
5. 边缘按 `featherPx` 羽化，并在合成时用「原像素天空相似度」做软混合，缓解硬边；
6. 合成：预设为垂直渐变（top→horizon→haze），自定义素材按 cover 缩放居中裁切；
7. 环境光协调：非天空区域按天空平均色做轻微染色，高光与肤色像素降权保护（`lightHarmonize=0` 时完全不改主体）。

**质量与降级**：报告包含 `applied/mode/provider/preset/skyPixels/horizonY/edgeFeatherPx/harmonized/customImageUsed/warnings/notes`；自定义素材缺失或解码失败时回退「日落」渐变并写 warning，不静默失败。

### 3.2 前端

| 文件 | 内容 |
| --- | --- |
| `src/components/slim/SkyPanel.tsx`（新增） | 六档预设色卡（日落/晴空/阴天/黄金时刻/夜空/雷雨）+ 自定义素材（`<input type=file>` → dataURL → `import_sky_image`）、替换强度/地平线偏移/边缘羽化/环境光协调滑杆、还原原天空、渲染状态与 warnings；**「查看选区」按钮**：真实调用 `detect_sky` 生成蒙版叠加图（候选区染青、地平线橙线、显示覆盖率与候选模式），用户在替换前可确认选区；面板顶部固定红字说明「不是 AI 语义分割」 |
| `src/state/params.ts` | `SkyPresetKind`、`SKY_PRESETS`、`SkyParams`、`EditParams.sky`、默认值、normalize/clamp、参与 `activeParamCount` |
| `src/lib/backend.ts` | `importSkyImage(dataUrl)` 包装（浏览器模式显式报错） |
| `src/types.ts` | `SkyReport` 接口 + `RenderResult.sky` |
| `src/state/editorStore.ts` / `components/TopBar.tsx` / `App.tsx` | 新增「光影与天空」入口与面板渲染 |
| `src/styles/app.css` | `.sky-*` 样式 |

## 4. 测试与证据

### 4.1 自动化测试（全部通过）

| 测试 | 覆盖 |
| --- | --- |
| `cargo test --lib sky::`（4） | 合成蓝天绿地上检测、应用预设并保护地面、Custom 缺素材回退+警告、0 强度恒等 |
| `cargo test --test sky_stage4`（6） | 真实管线内替换且地面逐像素不变、报告明确 `mode="gradient"` 且 warning 含「不是 AI」、Custom 回退、关闭时恒等/无报告、强遮挡兜底（裸枝 coverage>5%、枝条暗部保留>70%、`mode="occluded"` 且 warning 含「强遮挡/不是 AI」）、真实照片（street/passerby/cafe）检测流程不伪造 AI |
| `cargo test --test sky_stage4_visuals`（1） | 真实照片生成前后对比图（见下） |
| `cargo test --lib`（全量） | 见最终回归数字 |
| `pnpm exec tsc --noEmit` / `npx vitest run` | 类型与前端测试同上 |

### 4.2 真实照片取证（`docs/assets/ai_suite/stage4/`，本地生成、不进版本库）

| 素材 | 天空覆盖 | 结果 |
| --- | --- | --- |
| `sky_island_dusk_01.jpg`（1920×1200，CC BY-SA 4.0） | **44.1%**，地平线 y=455 | **成功**：天空换为日落渐变；岛屿/树木剪影边缘自然；水面前景未被替换（环境光协调轻微染色）。见 `sky_island_dusk_01_sky_sunset.png`（左原图 / 右效果） |
| `sky_trees_01.jpg`（1920×2560，CC BY-SA 4.0，裸枝剪影） | **69.6%**（`mode="occluded"`） | **强遮挡兜底生效**：颜色+边缘辅助候选覆盖整片天空并替换成日落渐变，枝条保留剪影、无横向接缝；报告与 UI 明示「不是 AI 语义分割、请人工检查」。见 `sky_trees_01_sky_sunset.png` |
| `street_scene_01.jpg` | 0.37% | 只有顶部一条天空被替换；报告诚实标注 |
| `cafe_interior_01.jpg` | 1.11% | 室内高亮区域被误判成天空候选的边缘情况；已如实记录 |

素材来源与许可见 `test-assets/ai-suite/SOURCES.md`（CC BY-SA 4.0，仅本地测试与文档取证，不随产品分发）。

### 4.3 强遮挡兜底（`mode="occluded"`）

- 触发条件：主检测（顶边种子 + 连通域）覆盖率 < 0.1%，即「天空被枝条/电线/建筑切碎、顶边没有连续候选」。
- 算法（`ai_engine/sky/mod.rs::detect_sky_occluded`）：全图取「浅色 + 低饱和 + 偏冷/中性 + 非局部高反差」像素 → 逐行覆盖率（5 行滑窗）从顶边向下延伸，允许粗枝造成的低覆盖带穿过（取最后一个覆盖率 ≥15% 的位置，避免横向接缝）→ 候选蒙版膨胀 1px 吞掉枝条边缘亮边 → 交给同一套渐变/自定义天空与环境光协调。
- 实测（`test-assets/ai-suite/sky_trees_01.jpg`，1920×2560 裸枝仰拍，1600px 预览）：覆盖率 **0.696**、`horizon_y=1599`（整幅仰拍天空）、`sky_pixels=1,750,635`、`mode="occluded"`；枝条（暗部）在未开环境光协调时基本逐像素保留（测试断言 >70% 采样暗像素不变）。
- 证据：`docs/assets/ai_suite/stage4/sky_trees_01_sky_sunset.png`（左原图 / 右替换后；本报告作者亲看：整片天空被替换、枝条剪影保留、无横向接缝）。
- 限制：仍是启发式；浅色墙面/雾/雪地在上半幅可能被误判；细枝（1–2px）会被 1px 膨胀吞掉或留下亮边；不做 matting。UI 会显示 `occluded` 对应的红字警告。

### 4.4 边缘局部检查（树枝/发丝/建筑边缘）

任务书要求「树枝、头发、建筑边缘必须进行局部检查」。在没有 matting 模型的前提下，实现两件真实可验证的事：

1. **深色结构保护**：在天空合成循环里，羽化带（`0.05 < alpha < 0.95`）内的像素若原亮度 < 0.28（属于前景轮廓而非天空），按 `1 - smoothstep(0.06, 0.28, luma)` 衰减替换权重，禁止天空色把枝条/电线/窗框提亮，避免浅色光晕。
2. **边缘风险指标 `edge_risk`**：统计羽化带内「原像素偏暗且会被明显替换」的比例，写入 `SkyReport.edge_risk`（0..1）。>0.20 时自动追加警告「边缘风险 N%…请放大检查」，UI 的警告区展示。
   - 实测 `sky_trees_01.jpg`：`edge_risk=0.327`（触发警告）；天空区内原图暗部像素（n=124,571）平均亮度抬升仅 **2.47%**（`lift=0.0247`），枝条剪影基本保持。
3. 单测 `dark_twig_edges_are_protected_and_risk_is_reported`（合成 4px 深色细枝 + 4px 羽化）：细枝三通道最大变化 <0.06、`edge_risk > 0`。
   - 诚实边界：这是「避免把前景提亮」的保护 + 风险提示，不是逐对象边缘抠图；真正的发丝级 matting 仍需模型，未实现也未冒充。

## 5. 已知限制与未完成项

1. **不是 AI 分割**：没有天空模型；强遮挡场景靠「颜色+边缘辅助候选」兜底（裸枝实测覆盖率 69.6%），细枝边缘仍有残影、浅色墙面/雾可能误判；不得对用户宣称「AI 换天空」。
2. **六预设是程序化渐变**，不是实景天空照片；任务书要求的「六种预设」按「六档渐变（日落/晴空/阴天/黄金时刻/夜空/雷雨）+ 自定义素材」实现，素材可从用户本地导入。雷雨预设（2026-12-02 补）为暗色乌云渐变，补足此前只有五档的问题。没有把下载的 CC 素材打进包（授权与体积都不合适）。
3. **地平线偏移是腐蚀/膨胀近似**，不是几何重投影；大角度倾斜地平线的照片偏移后可能残边。
4. **环境光协调是启发式染色**（天空均色 + 高光/肤色降权），没有真实光照方向估计与反射建模。
5. **无逐对象边缘抠图**（树枝/发丝级 matting）；这部分需要模型，当前不实现也不冒充。
6. **自定义素材**只支持本地图片导入；授权责任在用户，UI 未做版权提示（后续可补）。
7. 真实照片集只有 4 张相关素材（其中 1 张成功、1 张失败），不构成完整视觉验收；没有真人盲评。

## 6. 复跑命令

```bash
cd src-tauri
cargo test --lib sky::
cargo test --test sky_stage4
cargo test --test sky_stage4_visuals -- --nocapture
cd ..
pnpm exec tsc --noEmit
npx vitest run
```

## 7. 下阶段（阶段 5）准备

- 色彩系统：智能调色（现有 8 参数硬上限需扩展）、局部调色（`MaskLayer` 已有数据壳但渲染不消费，需 Local Adjustment Engine 接入蒙版层）、AI 追色 2.0（参考图 LAB 匹配 + 光影迁移 + 肤色/高光保护）、九款滤镜预设（需真实照片样张，不能只写名字）。
- 仍待用户拍板：模型与训练数据许可（LaMa/MI-GAN 等）；阶段 5 不依赖新模型即可完成大部分工作。
