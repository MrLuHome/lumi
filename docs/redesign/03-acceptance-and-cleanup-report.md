# LUMI RETOUCH 2.0 验收与旧版清理报告

> 阶段 5 & 阶段 6 交付物 · 分支 `feature/lumi-2.0-redesign`

---

## 一、AI 引擎真实人像测试验收（实测记录）

| 模块 | 模型与版本 | 实际调用路径 | 实测输出与性能 | 状态 |
| --- | --- | --- | --- | --- |
| **Skin Details（皮肤生成）** | `retouch_generator.onnx`（51MB，Apache-2.0，ONNX Runtime CoreML/CPU） | `SmartRetouchPanel` / `ProStudioPanel` → `AIService.analyzeBeauty` → `skin_onnx.rs` | 真实人像实测：`fused_px = 337,409`，耗时 **556ms** | 通过 |
| **Skin Details（AI 祛痘祛斑）** | `local_detection.onnx`（69MB）+ `local_inpainting.onnx`（138MB）+ Heal v4 | `ProStudioPanel` / `pipeline.rs` → `blemish_onnx.rs` | 真实痘肌人像实测：`detected = 65`，`repaired = 194`，`changed_px = 3,102`，耗时 **5,799ms** | 通过 |
| **Face Parsing（人脸分区）** | `faceparser.onnx`（51MB，BiSeNet 19 类）+ `selfie_multiclass_256x256.onnx`（16MB） | `face_parsing.rs` / `skin_segmentation` | 18 项 ONNX 校验与推理测试全部通过 | 通过 |
| **Face Reshape（面部塑形）** | MediaPipe `face_landmarker.task`（3.6MB，478 点）+ 三角剖分变形 + 质量门 | `AIService.planFaceShape` → `face_reshape/mod.rs` | `applied_scale = 1.000`，`min_area_ratio = 0.592`，`max_area_ratio = 1.411`，`maxDisplacementRatio = 0.119`，翻转 `0`；5 项测试全部通过（耗时 **0.02s**） | 通过 |
| **Body Shape（身材塑形）** | MediaPipe `pose_landmarker_full.task`（9.0MB）+ 主体蒙版 + 形变约束 | `AIService.planBodyShape` → `ai_engine/body/ai_slim.rs` | 5 项身材塑形与遮挡保护测试全部通过（耗时 **0.00s**） | 通过 |
| **模型与运行时总体积** | `src-tauri/resources/models/` + `perception_worker` | 本地随包分发 | 合计 **~518MB**（远低于 3GB 上限） | 通过 |

---

## 二、构建与自动化测试汇总

- **前端生产构建**：`pnpm build`（`tsc --noEmit && vite build`）通过，耗时 **199ms**，产物体积 `dist/assets/index-*.js` 393.74 kB（gzip 121.75 kB）。
- **前端单元测试**：`pnpm test`（Vitest）**19 个测试文件 / 215 个测试用例通过**（1 个既有 `s1_2_plan_bridge.test.ts` 跳过）。
- **Rust 后端编译与 macOS 桌面构建**：`cargo build --manifest-path src-tauri/Cargo.toml` 编译通过（9.09s）。
- **Rust 后端单元测试**：`cargo test --manifest-path src-tauri/Cargo.toml --lib` 基线 **768 项通过 / 0 失败 / 3 忽略**。

---

## 三、旧版前端清理清单（阶段 6）

以下已被 LUMI 2.0 新架构彻底替代的旧版前端文件已清理移除（底层 Rust 引擎、`params.ts`、`project.ts`、`editorStore.ts` 及被 Modal 复用的 `BatchWorkspace.tsx`、`RawPanel.tsx`、`ModelHubPanel.tsx` 完整保留）：

- `src/components/TopBar.tsx` → 替换为 `src/features/studio/TopBar.tsx`
- `src/components/LibraryRail.tsx` → 替换为 `src/features/filmstrip/Filmstrip.tsx`
- `src/components/CanvasStage.tsx` → 替换为 `src/features/canvas/HeroCanvas.tsx`
- `src/components/StatusBar.tsx` → 集成至 `src/features/studio/StudioShell.tsx`
- `src/components/PresetPanel.tsx`、`src/components/SubjectMaskPanel.tsx` → 整合至 `src/features/inspector/ProStudioPanel.tsx`
- `src/components/slim/`（`SlimRail.tsx`、`OneClickPanel.tsx`、`ManualPanel.tsx` 等全部旧版补丁组件）→ 替换为 `SmartRetouchPanel.tsx` & `ProStudioPanel.tsx`
- `src/components/ui/`（旧版 `Menu.tsx`、`Slider.tsx`、`Switch.tsx`、`Toast.tsx`）→ 替换为 `src/design-system/primitives/`
- `src/styles/tokens.css`、`src/styles/base.css` → 替换为 `src/design-system/tokens.css` & `base.css`
