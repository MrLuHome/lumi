# LUMI RETOUCH — AI 算法审计复核报告（Audit Review）

> 复核日期：2026-12-07
> 分支：`s1-perception-runtime`
> 对照基准：[AI_ALGORITHM_AUDIT.md](file:///Users/lu/Documents/lumi人像/docs/AI_ALGORITHM_AUDIT.md)
> 复核结论：5 项核心缺陷全部基于源码行号与调用链 **已确认存在（CONFIRMED）**。

---

## 1. `skin_engine.rs` 中 `radius` 与 Halo `padding` 不匹配

- **结论**：**已确认存在（CONFIRMED）**
- **源码位置**：
  - [skin_engine.rs#L103](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/skin_engine.rs#L103)：`let radius = ((mw as f32 * 0.02).round() as u32).clamp(3, 96);`
  - [skin_engine.rs#L266-L268](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/skin_engine.rs#L266-L268)：`let pad = (radius * 2 + 4).min(40);`
  - [frequency.rs#L27](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/frequency.rs#L27)：`let pad = (radius * 2 + 4).min(40);`
  - [frequency.rs#L158](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/frequency.rs#L158)：`even_low_frequency_padded` 内部 `radius = ((roi_w as f32 * 0.04).round() as u32).clamp(6, 160)`
- **实际调用链**：
  `pipeline::apply_beauty` → `retouch::apply_face_retouch` → `skin_engine::run_skin_retouch` → `skin_engine::split_planes` → `RgbPlanes::from_image_padded(image, mask, pad)` → `guided_filter(..., radius, eps)` + `even_low_frequency_padded(...)`。
- **问题影响**：
  - 引导滤波嵌套两次盒式均值，像素支持半径为 `2 * radius`。当人脸 ROI 宽度 `mw >= 900`（`radius >= 18`，例如 1600px+ 预览中的大特写或 40MP 导出）时，所需 Halo `2 * radius + 4 >= 40`，但 `pad` 被 `.min(40)` 硬截断。
  - 在 40MP 导出（`radius` 可达 `96`）时，所需 Halo 为 `196px`，实际只有 `40px`，导致 ROI 边缘在引导滤波与 `even_low` 阶段读取边缘复制填充而非真实邻域像素，出现边界与全图滤波不一致及潜在矩形接缝。
  - 原有单测（[skin_engine.rs#L529](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/skin_engine.rs#L529)、[#L586](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/skin_engine.rs#L586)）仅测试了 `radius = 6`（`pad = 16 < 40`），未能暴露该截断。

---

## 2. `pipeline.rs` 中 `Clarity` / `Sharpness` 对皮肤区域全图锐化

- **结论**：**已确认存在（CONFIRMED）**
- **源码位置**：
  - [pipeline.rs#L441-L451](file:///Users/lu/Documents/lumi人像/src-tauri/src/image_engine/pipeline.rs#L441-L451)：`Clarity` 与 `Sharpness` 直接调用 `detail::unsharp_mask`。
  - [detail.rs#L5-L20](file:///Users/lu/Documents/lumi人像/src-tauri/src/image_engine/operations/detail.rs#L5-L20)：`unsharp_mask` 对全图所有像素 `(x, y)` 均等施加 `original + detail * amount`。
- **实际调用链**：
  `render_with_report` → `apply_beauty`（`0.24..0.50` 平滑皮肤）→ `apply_face_reshape`（`0.52`）→ `GradePlan::apply`（`0.60`）→ `detail::unsharp_mask`（`0.68 Clarity` / `0.76 Sharpness`）。
- **问题影响**：
  - 用户同时开启磨皮与清晰度/锐化时，`unsharp_mask` 无差别放大已磨皮区域的残余毛孔与噪点，直接抵消磨皮效果；而若简单对整张人脸衰减锐化，又会连带把眼睛、睫毛、眉毛、嘴唇一并变糊。

---

## 3. `FaceReshape` 前后 `FaceFrame`、`SkinMask`、`ColorMatch` 坐标一致性

- **结论**：**已确认存在（CONFIRMED）**
- **源码位置**：
  - [pipeline.rs#L406-L435](file:///Users/lu/Documents/lumi人像/src-tauri/src/image_engine/pipeline.rs#L406-L435)：`apply_face_reshape(&mut output, faces, &params.reshape, cancel)` 变形 `output` 像素，但 `faces: &[FaceFrame]` 为不可变引用，未生成变形后的坐标视图。
  - [pipeline.rs#L462-L484](file:///Users/lu/Documents/lumi人像/src-tauri/src/image_engine/pipeline.rs#L462-L484)：`ColorMatch`（`protect_skin == true`）使用变形前的 `face` 调用 `build_skin_mask(&output, face, &params.manual_mask)`。
- **实际调用链**：
  `apply_beauty`（按变形前 `faces` 构建并写入 `perception` / `face_parsing` LRU 缓存）→ `apply_face_reshape`（改变 `output` 像素几何位置）→ `ColorMatch`（拿旧 `face` 调 `build_skin_mask`）。
- **问题影响**：
  - 当 `FaceReshape` 产生明显位移（瘦脸/大眼/小鼻/微笑）时，下游任何基于 `faces` 构建的保护蒙版（`ColorMatch` 肤色保护、或 Phase A2 的皮肤锐化保护）都会与变形后的实际五官/脸缘位置发生错位。
  - 此外，由于 `perception::parse_cached` 以 `(image_fingerprint, face_geometry)` 为 key，变形后 `output` 的像素已变但若 `geometry` 仍用旧框，也会导致 ROI 与特征坐标不匹配。

---

## 4. MediaPipe 478 点是否真正用于眼睛、眉毛、嘴唇、脸缘保护

- **结论**：**已确认未接入（CONFIRMED NOT USED）**
- **源码位置**：
  - [skin_segmentation/mod.rs#L465-L508](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/skin_segmentation/mod.rs#L465-L508)：`feature_protection` 只接收 `geometry: &FaceGeometry`（5 点锚点），用 4 组固定比例的几何 `ellipse(...)` 排除眼/眉/嘴/鼻。
  - [lip_exclusion.rs#L19-L50](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/lip_exclusion.rs#L19-L50)：`LipBand` 仅使用 `FaceGeometry::mouth` 两个嘴角点构造旋转矩形带。
  - 全仓库 grep `\.dense` 证实：`FaceFrame.dense` 仅在 `face_reshape/face_mesh.rs`、`face_intelligence/` 中被消费，`ai_engine/skin_segmentation/` 与 `ai_engine/retouch/` **完全未读取 `FaceFrame.dense`**。
- **问题影响**：
  - 尽管 S1.3 已在主链路接入 MediaPipe Face Landmarker（478 点，含 `LeftEye`、`RightEye`、`LeftEyebrow`、`RightEyebrow`、`OuterLips`、`InnerLips`、`FaceContour`），磨皮的五官保护与脸缘约束仍停留在 5 点几何椭圆近似，侧脸、张嘴、仰俯角时容易误磨唇部/眼周或误排脸颊皮肤。

---

## 5. 当前磨皮链路调用关系与强度变化

- **结论**：**已确认存在（CONFIRMED）**
- **源码位置**：[skin_engine.rs#L65-L217](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/skin_engine.rs#L65-L217)、[bilateral_grid.rs#L61-L89](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/bilateral_grid.rs#L61-L89)、[adaptive.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/adaptive.rs)、[quality_gate.rs](file:///Users/lu/Documents/lumi人像/src-tauri/src/ai_engine/retouch/quality_gate.rs)。
- **实际调用链与强度变换**：
  1. `FrequencySplit`（`skin_engine.rs:107-127`）：对带 Halo 的 ROI 做 Guided Filter，再以 `high_keep = (0.815 + 0.20*(t-0.5) + 0.10*(d-0.3) - 0.42*(s-0.5)).clamp(0.10, 0.95)` 重组。
  2. `BilateralGrid`（`skin_engine.rs:131-140`）：在已重组的 `rgb` 上叠加 `1..3` 级双边网格平滑（内部 `invert_strength_for_two_passes` 做双 pass 反解）。
  3. `Adaptive`（`skin_engine.rs:155-176`）：按局部粗糙度与颈部/下颌线权重将 `rgb` 向 `orig_rgb` 线性回混。
  4. `QualityGate`（`skin_engine.rs:183-187`）：若局部高频能量比降幅过大，按 `24×24` 平滑恢复图将最多 50% 差分还原回原图。
  5. `Fusion`（`skin_engine.rs:206-217`）：以 `process_w = mask.alpha * edge_keep` 写回 `Image16`。
- **问题影响**：
  - 双重平滑 + 两重回退导致调参高度耦合（五处权重共同决定净效果），同时产生双倍滤波耗时；在 Phase A 保持稳定基线后，应在 Phase C 收敛为单核保边平滑。
