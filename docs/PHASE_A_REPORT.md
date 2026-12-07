# LUMI RETOUCH — Phase A 实施报告与后续原型验证计划

> 日期：2026-12-07
> 分支：`s1-perception-runtime`
> 复核依据：[AI_ALGORITHM_AUDIT_REVIEW.md](file:///Users/lu/Documents/lumi人像/docs/AI_ALGORITHM_AUDIT_REVIEW.md)

---

## 一、Phase A 实施摘要

| 任务 | 解决的问题 | 核心改动 | 状态 |
|---|---|---|---|
| **A1. 修复 Halo** | 大尺寸 ROI 下 `radius` 放大到 `96` 时 `pad` 被 `40` / `64` 硬截断 | 提升 `MAX_HALO_PAD = 200`，按 `max(2*radius+4, even_radius)` 动态分配 Halo；新增 `radius=36`（`pad=76`）大半径全图对照单测 | ✅ |
| **A2. 皮肤保护锐化** | `Clarity` / `Sharpness` 全图 `unsharp_mask` 放大已磨皮皮肤毛孔与噪点 | 新增 `detail::unsharp_mask_with_skin_protect`，仅对已磨皮皮肤区衰减锐化增量（`gain = 1 - 0.85 * protect`），眼/眉/唇/背景/衣服保持 100% 锐度 | ✅ |
| **A3. 478 点五官保护** | `feature_protection` 与 `LipBand` 仅依赖 5 点几何椭圆/矩形近似 | 新增 `feature_protection_with_dense`，基于 MediaPipe 478 点 `LeftEye / RightEye / LeftEyebrow / RightEyebrow / OuterLips / InnerLips / FaceContour` 有符号距离生成连续软蒙版；无 `dense` 时完整保留 5 点 `LipBand` 回退 | ✅ |
| **A4. 塑形后坐标一致性** | `FaceReshape` 变形图像后，下游 `Clarity`/`Sharpness` 与 `ColorMatch` 仍用旧人脸坐标 | 新增 `face_reshape::apply_face_reshape_aligned` 在同一稳定 `ControlMesh` 上将 `FaceFrame`（5 点、`DenseFace`、`bbox`）前向映射到变形后坐标系，供下游消费 | ✅ |

---

## 二、修改文件与删除文件清单

### 修改文件
- [src-tauri/src/ai_engine/retouch/filter.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/filter.rs)：新增 `MAX_HALO_PAD = 200`，解除 `from_image_padded` 原 `64` 像素硬截断。
- [src-tauri/src/ai_engine/retouch/frequency.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/frequency.rs)：`split` 改用 `MAX_HALO_PAD` 替代 `.min(40)`。
- [src-tauri/src/ai_engine/retouch/skin_engine.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/skin_engine.rs)：`split_planes` 按 `max(2*radius+4, even_radius)` 分配 Halo；新增 `split_planes_large_radius_halo_matches_full_frame`。
- [src-tauri/src/image_engine/operations/detail.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/image_engine/operations/detail.rs)：新增 `unsharp_mask_with_skin_protect`。
- [src-tauri/src/ai_engine/skin_segmentation/mod.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/skin_segmentation/mod.rs)：新增 `feature_protection_with_dense`、`has_dense_lip_protection`、多边形排序与有符号距离软羽化，并接入 `build_skin_mask`。
- [src-tauri/src/ai_engine/retouch/mod.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/mod.rs)：新增 `apply_face_retouch_with_options`，当 `SkinMask` 已含 478 点唇部排除时跳过粗 `LipBand`（无 `dense` 时保留回退）。
- [src-tauri/src/face_reshape/mod.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/face_reshape/mod.rs)：新增 `apply_face_reshape_aligned` 与网格重心坐标前向映射。
- [src-tauri/src/image_engine/pipeline.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/image_engine/pipeline.rs)：串接 `active_faces` 塑形后同步、A2 皮肤保护锐化、`ColorMatch` 坐标对齐及进度单调排序。

### 新增文件
- [docs/AI_ALGORITHM_AUDIT_REVIEW.md](file:///Users/lu/Documents/lumi人像/docs/AI_ALGORITHM_AUDIT_REVIEW.md)：5 项审计结论源码级复核报告。
- [docs/PHASE_A_REPORT.md](file:///Users/lu/Documents/lumi人像/docs/PHASE_A_REPORT.md)：本报告及 Phase B/C/D 原型计划。
- [src-tauri/tests/phase_a_foundation.rs](file:///Users/lu/Documents/lumi人像/src-tauri/tests/phase_a_foundation.rs)：Phase A 验收测试与真实照片对比生成。

### 删除文件
- **无**（严格遵守「不得删除尚未被替代的旧生产模块」，`LipBand` 与 5 点 `feature_protection` 均保留为兼容回退）。

---

## 三、测试结果与真实照片对比数据

### 1. 代码质量与单元测试
- `cargo fmt --manifest-path src-tauri/Cargo.toml`：通过
- `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings`：通过（exit 0，0 warnings）
- `cargo test --manifest-path src-tauri/Cargo.toml --test phase_a_foundation -- --nocapture`：**4 passed, 0 failed**

### 2. 真实照片前后对比（`test-artifacts/phase_a/`）
测试配置：`skin_smooth = 55`, `clarity = 35`, `sharpness = 35`, `face.slim = 40`（`1280` 长边）：

| 样本 | 分辨率 | 耗时 | `blockiness_ratio` | `introduced_edge_pixels` | 警告 | 前后对比产物 |
|---|---|---|---|---|---|---|
| `normal-frontal-01-rainer` | `853×1280` | `27.8s`（debug，含初次模型加载） | `0.997` | `0` | `[]` | `test-artifacts/phase_a/normal-frontal-01-rainer_{before,after}.png` |
| `03-good-skin_DSCF0055` | `853×1280` | `10.2s`（debug） | `0.994` | `0` | `[]` | `test-artifacts/phase_a/03-good-skin_DSCF0055_{before,after}.png` |
| `06-side-face_DSCF0052` | `853×1280` | `9.9s`（debug） | `0.988` | `0` | `[]` | `test-artifacts/phase_a/06-side-face_DSCF0052_{before,after}.png` |

---

## 四、Phase B / C / D 独立算法原型验证计划

> 严格原则：各原型先在独立测试入口与同一组真实照片上完成量化对比与人工视觉验收，**未验证达标前不接入生产管线**。

### Phase B 原型：祛痘（低频修复 + Patch 高频纹理移植）
- **独立入口**：`src-tauri/tests/proto_blemish_patch.rs`（不改动现有 `blemish.rs` 生产路径）。
- **对比样本**：`test-assets/skin-v3/real/` 痘印组 + `03-good-skin_DSCF0055` + `06-side-face_DSCF0052`（含雀斑/黑痣负样本）。
- **核心对比指标**：
  - 合成/真实痘印修复前后色彩距离改善率（目标 `> 40%`）；
  - 修复区高频毛孔保留率（3×3 Laplacian 能量与邻域健康皮肤比值 `0.70–1.15`，消除平块感）；
  - 痣/雀斑误伤率（`< 0.004`）；
  - 1600px / 4K 单脸耗时与峰值内存。
- **License**：纯自研 Rust 图像处理（参考 Telea 2004 / Criminisi 2004 公开数学原理，无第三方代码/权重引入）。

### Phase C 原型：磨皮（统一色彩空间 + 单一主平滑核 + 高频纹理保护）
- **独立入口**：`src-tauri/tests/proto_retouch_ycbcr.rs`（对比现行 `FrequencySplit + BilateralGrid` 双核路径）。
- **对比样本**：与 Phase B 同一组真实人像（正脸、侧脸、粗糙、顺滑、逆光、高对比发丝）。
- **核心对比指标**：
  - 皮肤高频纹理保留率（`0.55–0.75`）、低频斑驳均匀度、色度漂移 `ΔE`；
  - 眼/眉/唇高频泄漏率（`< 0.02`）、`blockiness_ratio` 与 Halo 接缝扫描；
  - 对比现行双核路径的耗时与峰值 RSS（目标耗时降低 `≥ 40%`）。
- **License**：纯自研 Rust（参考 Paris & Durand 2009 双边网格 / Gastal & Oliveira 2011 Domain Transform 公开数学）。

### Phase D 原型：瘦脸（MLS Similarity/Rigid + Jacobian 折叠检测 + Bicubic/Catmull-Rom）
- **独立入口**：`src-tauri/tests/proto_reshape_mls.rs`（对比现行 Delaunay + 双线性路径）。
- **对比样本**：与 Phase B/C 同一组真实人像（正脸、大角度侧脸、大眼、微笑、多人）。
- **核心对比指标**：
  - 位移场 Jacobian 行列式最小值（确保 `det(J) > 0.25`，无局部折叠/翻转）；
  - 双线性 vs Catmull-Rom/Bicubic 重采样在睫毛/发丝/下颌线边缘的锐度保持（Laplacian 能量比）；
  - 大眼/瘦脸各档位单调性（消除 Delaunay 局部降权倒挂）；
  - 478 点 `FaceContour` 外围背景静止度（背景最大像素变化 `= 0`）；
  - 1600px / 4K 耗时与内存峰值。
- **License**：独立 Rust 实现 Schaefer 2006 MLS 论文公式（无 GPL/AGPL/MPL 传染依赖）。
