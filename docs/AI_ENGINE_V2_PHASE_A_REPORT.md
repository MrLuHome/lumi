# AI_ENGINE_V2 · 阶段 A 交付报告（人像感知引擎）

**阶段：** A（部分完成 —— 零新模型范围已交付，新模型范围被许可与工具链阻塞）
**起始 HEAD：** `20adf0b`（阶段 0 审计基线）
**日期：** 2026-12-01
**原则：** 不伪造、不空接口、不把「模型登记」当「已实现」

---

## 一、本阶段做了什么（一句话）

> 把**已经在跑、但算了就丢**的那部分模型能力接了出来：同一个 MediaPipe 模型本来就能区分
> 皮肤/头发/衣服/背景，历史代码只取了皮肤两通道；恢复全部 6 类后，头发、衣服、背景保护
> 第一次有了**真实数据来源**，同时用内容指纹缓存把重复推理干掉，渲染路径快 **8.7 倍**。

---

## 二、真实性能结果（核心收益）

`v2_phase0_timing`，1600px 预览、单脸、40MP 原图，debug 构建：

| 指标 | 阶段 0（改造前） | 阶段 A（改造后） | 变化 |
|---|---|---|---|
| 皮肤 ONNX 推理（热） | **1,878 ms** | **10 ms** | **−99.5%** |
| 整条 `render_with_report` | **2,101 ms** | **242 ms** | **8.7×** |
| 其中真正的磨皮算子 | ≈ 223 ms | ≈ 232 ms | 不变 |
| 解码 40MP JPEG | 8,940 ms | 8,991 ms | 不变（另一问题，见 §7） |

**含义**：拖动滑块从「2.1 秒一次」变成「0.24 秒一次」。这是「准实时预览」从不可能变为可能的前提。

---

## 三、能力交付明细

### 3.1 统一蒙版数据结构（任务书 §4.5）

`src-tauri/src/ai_engine/perception/mask.rs`（新增，~380 行）

- `Mask { x0, y0, width, height, alpha }`：全仓唯一区域类型。
- **坐标系规范写进文档注释**：只允许「图像素坐标 + ROI 矩形 + `0..1` alpha」；
  禁止「归一化坐标 alpha」这种历史歧义。
- 提供：`at`（全图坐标）/ `at_local` / `iter` / `coverage` / `active_pixels` /
  `feathered`（可分离 box 近似高斯，O(w·h)）/ `union` / `exclude` / `to_full` / `from_full`。
- 健壮性：`from_alpha` 长度不符时补齐而非 panic；`clamped` 把 NaN/Inf 归零。

### 3.2 人类解析 Provider（任务书 §4.3，**已交付**）

`src-tauri/src/ai_engine/perception/human_parsing.rs`（新增，~250 行）

MediaPipe Selfie Multiclass 的 6 类语义被完整接出：

| 类别 | 语义 | 阶段 0 状态 | 阶段 A 状态 |
|---|---|---|---|
| 0 | background | 计算后丢弃 | ✅ `Parsing.background` |
| 1 | hair | 计算后丢弃 | ✅ `Parsing.hair` |
| 2 | body-skin | 使用（并入皮肤） | ✅ `Parsing.body_skin` |
| 3 | face-skin | 使用（并入皮肤） | ✅ `Parsing.face_skin` |
| 4 | clothes | 计算后丢弃 | ✅ `Parsing.clothes` |
| 5 | others | 计算后丢弃 | ✅ `Parsing.others` |

派生能力：
- `Parsing::skin()` = `p(face-skin) + p(body-skin)`，**与旧 `skin_alpha_from_probs` 数值等价**。
- `Parsing::non_skin_protection()` = `1 − (hair + clothes + background)`，可直接当保护因子。
- `Parsing::coverage_report()` = 各类占比 + 置信度，供审计与质量门。

**真实照片实测（1200px 预览，4 张）**：

| 样本 | ROI | 置信度 | 脸皮肤 | 身体皮肤 | 头发 | 衣服 | 背景 | 皮肤/头发重叠率 |
|---|---|---|---|---|---|---|---|---|
| acne | 100×174 | 0.499 | 0.446 | 0.056 | 0.205 | 0.230 | 0.000 | **0.000** |
| rough_tone | 101×170 | 0.439 | 0.417 | 0.020 | 0.499 | 0.030 | 0.015 | **0.000** |
| good_skin | 124×205 | 0.436 | 0.396 | 0.037 | 0.467 | 0.045 | 0.028 | **0.000** |
| side_face | 102×170 | 0.420 | 0.397 | 0.020 | 0.493 | 0.044 | 0.026 | **0.000** |

蒙版可视化（人工已检查）：`docs/assets/v2_phase_a/{sample}_{0..6}_*.png`
—— 头发蒙版能分出粉色假发的发丝与轮廓；皮肤蒙版覆盖脸颊/额头/颈部；
衣服蒙版落在白色裙装上。**这不是椭圆，是真实语义分割。**

6 类主导像素数实测：`[22485, 24765, 2153, 7280, 8285, 568]` —— **6 个通道全部有主导像素**，
证明输出布局（NCHW，`class*65536+pixel`）解析正确，没有「某类恒为 0」的伪通道。

### 3.3 感知缓存（任务书 §4.5 + §10.2）

`src-tauri/src/ai_engine/perception/cache.rs`（新增，~300 行）

- **键 = 内容指纹**，不是路径：图像尺寸 + 人脸几何（量化到 1/16 px）+ ROI 下采样像素 FNV-1a + 采样数。
  - 好处 1：同一路径换图不会错误命中。
  - 好处 2：算法层不需要知道文件路径/会话状态。
  - 好处 3：手动蒙版在模型**之后**才叠加，因此不影响模型输出，无需进键。
- LRU + **字节预算**（默认 64 MB；单张 `Parsing` ≈ 6 × ROI × 4B）。
- 统计接口 `stats() -> (hits, misses, bytes, entries)` 供后续接 UI/诊断。

实测：冷 1,903 ms → 热 **0 ms**；换一张照片**不会**命中（断言 `hits` 不增加）。

### 3.4 皮肤蒙版改造（等价替换，不是重写）

`skin_segmentation/onnx.rs`：
- `run_segmentation` 改为返回**全部 6 类 softmax 概率**（NCHW）。
- 新增 `RawParsing`（概率 + 裁剪几何）与 `infer_raw`；裁剪参数与概率一起返回，
  保证任何调用方把 256×256 映射回原图都用同一套几何，不会互相错位。
- 新增 `class_alpha_roi`，按 ROI 双线性铺开某一类。
- 6 个类别常量公开（`CLASS_BACKGROUND` / `CLASS_HAIR` / `CLASS_BODY_SKIN` /
  `CLASS_FACE_SKIN` / `CLASS_CLOTHES` / `CLASS_OTHERS`）。
- 旧 `infer` 保留，行为不变（供回归对照）。

`skin_segmentation/mod.rs`：
- `build_skin_mask` 改为走 `perception::parse_cached`，再经 `feature_protection` →
  `fuse_alpha` → `finalize_mask`，与旧路径**逐像素等价**。

**等价性实测**：`max_diff = 0.000005`，`mean_diff = 0.00000006`，ROI 完全一致。
（等价性是硬要求：缓存改造不允许改变任何渲染结果。）

---

## 四、修改文件清单

### 新增

| 文件 | 行数 | 内容 |
|---|---|---|
| `src-tauri/src/ai_engine/perception/mask.rs` | ~380 | 统一 Mask + 7 个单测 |
| `src-tauri/src/ai_engine/perception/human_parsing.rs` | ~250 | 6 类解析 + 3 个单测 |
| `src-tauri/src/ai_engine/perception/cache.rs` | ~300 | 内容指纹缓存 + 5 个单测 |
| `src-tauri/src/ai_engine/perception/mod.rs` | ~45 | 出口与 `parse_cached` |
| `src-tauri/tests/v2_phase_a_perception.rs` | ~250 | 4 个集成验收测试 |
| `docs/AI_ENGINE_V2_PHASE_A_REPORT.md` | 本文件 | 阶段报告 |

### 修改（全部为增量，无删除）

| 文件 | 改动 |
|---|---|
| `src-tauri/src/ai_engine/mod.rs` | `+ pub mod perception;` |
| `src-tauri/src/ai_engine/skin_segmentation/onnx.rs` | 公开 6 类常量；`run_segmentation` 返回全概率；新增 `RawParsing` / `infer_raw` / `class_alpha_roi` / `sample_prob_at` |
| `src-tauri/src/ai_engine/skin_segmentation/mod.rs` | `face_bbox` → `pub(crate)`；`build_skin_mask` 走缓存解析；新增 `skin_mask_from_parsing` |

**未改动**：`pipeline.rs`、`retouch/*`、`face_reshape/*`、`state/editorStore.ts`、任何 UI、任何参数默认值、`slim.ts` 的 `ITEM_PROFILE`。
——严格遵守「阶段 A 不改 UI、不加滑块、不调默认档位」。

---

## 五、测试结果

| 套件 | 结果 |
|---|---|
| `cargo test --lib` | **603 passed, 0 failed, 3 ignored**（阶段 0 为 589，+14 新增） |
| `vitest` | **190 passed, 1 skipped** |
| `tsc --noEmit` | 通过 |
| `v2_phase_a_perception`（新） | **4/4 passed** |
| `one_click_regression` | **4/4 passed**（含视觉断言：skin_keep_ratio / mean_delta / warped_pixels / applied_scale） |
| `slim_items` / `beauty_skin_model` / `g13_slim_algorithms` | 8 / 5 / 12 passed |
| `v2_phase0_baseline` / `v2_phase0_stage` / `v2_phase0_timing` | 保持通过（基线未回归） |

新增单测覆盖：坐标语义（全图 vs 局部）、长度不符不 panic、NaN 归零、羽化扩散、
`exclude` 扣减、`to_full`/`from_full` 往返、皮肤求和语义、非皮肤保护方向、
指纹稳定性/图像敏感/几何敏感、缓存命中与统计、不同图不误命中。

---

## 六、算法说明（本阶段涉及的三处）

### 6.1 6 类概率跨类归一化

模型输出 `[1,6,256,256]` **logits**（NCHW），图内 6 个 Softmax 都在 ViT 注意力内部，
类别维必须在外部做。逐像素沿 class 求 max → 减 max 求 exp → 归一化。
索引按 `class*65536 + pixel`（**不是** `pixel*6+class`；历史曾因此得到恒定 1/3 的伪蒙版）。
本阶段不改这段数学，只把结果从「只取 2 类」改为「保留 6 类」。

### 6.2 概率图 → ROI 的映射

裁剪框 = 人脸 bbox 较长边 ×1.5 的方形，居中；映射 `source = (global − crop_origin)/crop_side × 256`，
双线性采样并 clamp 到 `[0,255]`。**裁剪几何与概率一起返回**（`RawParsing`），
任何新增 provider 复用同一套参数，避免各自算一遍导致蒙版错位。

### 6.3 内容指纹

FNV-1a 64 位，输入依次为：图像宽高 → 人脸几何 5 个量化标量（origin.x/y、eye_distance、
axis_x.x/y，量化到 1/16 px）→ ROI 内跨步采样像素 RGB（每通道取高 8 位）→ 采样数。
跨步 = `max(1, ROI宽/48)`，60×90 级别的 ROI 约采 2–4k 像素，耗时可忽略。

**为什么不用路径**：同路径换图会命中旧蒙版 → 用户看到「磨皮蒙在别人脸上」；
这是比「缓存不命中」严重得多的事故。内容寻址从根本上排除该风险。

---

## 七、已知问题清单（本阶段**未解决**，如实记录）

| # | 问题 | 状态 | 归属 |
|---|---|---|---|
| 1 | **478 点人脸密集关键点缺失** | ⛔ 阻塞：需要新模型 + 许可裁决 + 转换链路 | Phase A2（未完成） |
| 2 | **人脸语义解析（五官分区）缺失** | ⛔ 阻塞：同上 | Phase A4（未完成） |
| 3 | **人体姿态（Pose）缺失** | ⛔ 阻塞：同上 | Phase D 前置 |
| 4 | 背景通道只在裁剪框内有效 | 已记录：1.5× 脸框内常无背景，`coverage=0` 属正常，不是 bug | 需全图分割模型才能做背景分离 |
| 5 | 解码 40MP JPEG 仍需 8.9s（debug） | 未优化：属独立问题（可加降采样解码） | 性能专项 |
| 6 | 瘦脸质量门档位倒挂、公交日志掩盖 min_area | 未动（Phase C） | Phase C |
| 7 | 祛痘仍只修复 ~30 像素 | 未动（Phase B） | Phase B |
| 8 | `over_smooth_risk` 恒 0 | 未动（Phase E） | Phase E |
| 9 | 感知缓存未接 UI/诊断面板 | 仅有 `stats()` | 可随手做 |
| 10 | debug 构建测速，release 未测 | 需补 | 见 §8 |

---

## 八、下一阶段依赖与阻塞（必须由主理人裁决）

### 8.1 阻塞点 1：新模型许可（**硬阻塞**）

本环境**无法完成在线许可核验**：`web_search` 不可用（API 余额），`web_fetch` 连接失败，
`curl` 对 `ai.google.dev` / `raw.githubusercontent.com` 不稳定，MediaPipe 模型卡 PDF 返回 404。
因此按任务书 §9.1「不清楚的项目必须明确标记为待核验，不得直接假定可以商用」：

| 候选 | 代码许可 | 权重许可 | 训练数据许可 | 结论 |
|---|---|---|---|---|
| MediaPipe Face Landmarker | 待核验 | 待核验 | **待核验** | ⛔ 不得接入 |
| BiSeNet Face Parsing | 待核验 | 待核验 | 待核验 | ⛔ 不得接入 |
| MediaPipe Pose | 待核验 | 待核验 | **待核验** | ⛔ 不得接入 |

需要主理人裁决的问题（与阶段 0 §13 一致）：
**是否允许以「Unverified + 如实标注」方式随包**（与当前 Selfie Multiclass 同口径）？
若不接受，则必须换成许可链路完全清晰的替代模型，Phase A 剩余部分需要重新选型。

### 8.2 阻塞点 2：转换工具链

| 路线 | 现状 | 说明 |
|---|---|---|
| TFLite → ONNX（`tf2onnx`） | ❌ 未安装 | 需 `pip install tf2onnx` + tensorflow，体积大（>500MB） |
| **直接用 `tract-tflite` 加载 TFLite** | ⏳ 未验证 | MediaPipe 官方只发 TFLite；tract 有独立 `tract-tflite` crate，**若可用则完全跳过转换**。这是推荐路线，需先验证该 crate 能加载 Face Landmarker 的 opset |
| Python `onnx` | ✅ 已安装 1.23.2 | 可用于转换后的图元校验 |

> 建议 Phase A2 第一步先花半天验证 `tract-tflite` 能否跑通 Face Landmarker；
> 能跑通则整条链路不需要 tensorflow。

### 8.3 阻塞点 3：缺测试素材（影响 Phase C/D 验收，不阻塞 A）

- 半身/全身照：**0 张**（现有 48 张全为 40MP 头肩构图）
- 多人合照：**0 张**
- 戴眼镜 / 大幅低头 / 不同肤色对照组：未系统覆盖

### 8.4 本阶段遗留、可在 Phase A 收尾时补的

1. **release 基准**：`cargo test --release --test v2_phase0_timing`，确认缓存收益在 release 下仍成立。
2. 感知结果接入渲染报告/诊断面板（`stats()` 已有，只差 UI）。
3. 用 `non_skin_protection()` 替换/加强 `feature_protection` 的边界处理，并**用真实照片量化**是否改善发际线处的磨皮溢出（需先有视觉评分才能判断，不能凭感觉改）。
4. 把 `Parsing` 暴露给 Phase D 的衣服保护（当前只交付数据结构，未改 `body` 行为 —— 因为 Phase D 是 P1，不在本次范围）。

---

## 九、Git 提交记录

| 项 | 内容 |
|---|---|
| 父提交 | `20adf0b4e919aa292ab3da8a82f0311939108d8f` |
| 本阶段提交 | 见 `git log -1`（提交信息：`feat(perception): 阶段 A 感知层——恢复 6 类语义分割并加入感知缓存`） |
| 变更规模 | 新增 5 个 Rust 文件 + 1 个测试文件 + 1 份文档；修改 3 个 Rust 文件（纯增量） |
| 生产行为变化 | 仅「皮肤蒙版来源改为缓存解析」，数值等价（max_diff 5e-6）；**渲染像素结果不变** |
| 性能变化 | `render_with_report` 2101 ms → 242 ms |

---

## 十、结论与建议

**阶段 A 在「不引入未经许可模型」的前提下，能做的都做了，且拿到两个硬收益：**

1. **8.7 倍渲染加速**（重复推理被彻底消除）——这是后续所有「实时预览」承诺的前提。
2. **头发/衣服/背景第一次有了真实蒙版**——Phase B 的发际线保护、Phase D 的衣服保护不再需要「不伪造」的空数组。

**但任务书 §4.1/§4.2/§4.4 的核心诉求（478 点、五官语义分区、Pose）仍未实现**，
且不是工程量问题，而是**许可与选型决策问题**。在没有裁决前继续写代码，只会在
错误模型上堆积不可用的实现——正是任务书 §14.2 明令禁止的事。

**建议下一步（二选一，请主理人裁决）：**

- **路线甲（推荐）**：批准「Unverified + 如实标注」口径 → 我先验证 `tract-tflite`，
  跑通 Face Landmarker，再进 Phase B；同时立项补齐半身/全身/多人素材。
- **路线乙**：不接受 Unverified → 先做「许可完全清晰模型」的选型调研（离线可用、
  允许商用、训练数据可追溯），这会把 Phase A 推迟 3–5 天，但避免返工。

无论哪条路线，**Phase B（美肤）可以在现有 6 类蒙版上先开工**，因为它依赖的是
「皮肤区域 + 五官保护」，而五官分区的缺失可以用「不做面部语义，只做区域级保护」的方式绕开——
但这会限制「嘴唇/眼睑精细保护」的上限，需在 Phase B 报告中如实标注。
