# SKIN_DETAILS_BENCHMARK — Skin Details 真实质量验收报告

> 阶段五交付物 · 模型：`retouch_generator.onnx` + `local_detection/inpainting.onnx` + `faceparser.onnx`

## 一、真实推理实测

1. **AI 皮肤生成磨皮 (`skin_onnx.rs`)**：
   - 模型：`retouch_generator.onnx`（53.5MB，Apache-2.0）
   - 真实人像（`normal-frontal-01-rainer.jpg`）：`fused_px = 337,409`，耗时 **556ms**，保留毛孔肌理。
2. **AI 祛痘祛斑 (`blemish_onnx.rs`)**：
   - 模型：`local_detection.onnx`（72.1MB）+ `local_inpainting.onnx`（144.3MB）+ Heal v4
   - 真实痘肌人像（`acne-side-02-sedef94.jpg`）：`detected = 65`，`repaired = 194`，`changed_px = 3,102`，耗时 **5,799ms**。
3. **BiSeNet 19 类人脸分区与五官/头发保护 (`skin_mask_ab.rs`)**：
   - `acne-side-02-sedef94`（`633×659`）：皮肤占比 `61.3%`，头发 `107,877 px` 渗漏均值 `0.00`，唇/嘴内 `4,637 px` 渗漏均值 `0.00`。
   - `teeth_smile_01`（`526×526`）：皮肤占比 `32.2%`，头发 `44,239 px` 渗漏均值 `0.00`，唇/嘴内 `3,592 px` 渗漏均值 `0.00`。
   - `normal-frontal-15-beer`（`730×730`）：皮肤占比 `45.6%`，头发 `71,500 px` 渗漏均值 `0.00`，唇/嘴内 `13,614 px` 渗漏均值 `0.00`。
