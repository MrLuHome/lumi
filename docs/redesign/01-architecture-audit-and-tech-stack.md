# LUMI 2.0 底层架构审计与技术选型报告

> 阶段 0 & 阶段 1 交付物 · 分支 `feature/lumi-2.0-redesign` · 基线提交 `f244f13`

---

## 一、底层架构审计报告

### 1.1 审计结论总览

经过对 `src-tauri/src/`（Rust 核心）、`perception_worker/`（冻结 CPython MediaPipe Worker）、`src-tauri/resources/models/` 与 `src/`（旧版前端）的逐项代码审计与编译测试验证：
- **Rust 编译**：`cargo check` 通过。
- **Rust 单元测试**：`cargo test --lib` 共 **768 项通过 / 0 失败 / 3 忽略**（含 ONNX `retouch_generator.onnx`、`local_detection.onnx` + `local_inpainting.onnx`、`gpu_grade_matches_cpu`、RAW 解码、Project 持久化等真实测试）。
- **前端基线**：`pnpm typecheck` 与 `pnpm test` 通过（20 文件 / 225 用例通过）。

### 1.2 可保留模块清单（Verified & Retained）

| 模块路径 | 核心能力 | 审计结论 | 保留策略 |
| --- | --- | --- | --- |
| `src-tauri/src/image_engine/` | 16-bit 内部缓冲、解码/编码、预览缩放、导出、ChangeSet/Project 持久化、取消令牌、内存预算、QC/伪影扫描 | **保留** | 接口稳定，完整保留；不改变 `.lumi` 项目结构 |
| `src-tauri/src/image_engine/raw/` | LibRaw FFI、Bayer/X-Trans 去马赛克、线性显影 | **保留** | 完整保留 RAW 管线与 `raw_capabilities` |
| `src-tauri/src/color_management/` | `lcms2` ICC 色彩管理、显示校样、16-bit TIFF、Lab 转换 | **保留** | 完整保留 |
| `src-tauri/src/gpu/` | `wgpu` 30.0.2 计算管线 + WGSL 着色器（curve/detail/exposure/grade） | **保留** | 完整保留，CPU/GPU 自动切换与基准测试 |
| `src-tauri/src/ai_engine/inference/` | `ort` 2.0.0-rc.15（macOS CoreML / Windows DirectML）+ `tract-onnx` CPU 回退 | **保留** | 统一推理运行时，动态库随包加载 |
| `src-tauri/src/ai_engine/retouch/` | `skin_onnx.rs`（`retouch_generator.onnx` 51MB）、`blemish_onnx.rs`（`local_detection` 69MB + `local_inpainting` 138MB）、Heal v4、频率分离、双边网格、中性灰、眼/牙/补光 | **保留** | 真实 AI 推理已验证通过，核心资产 |
| `src-tauri/src/ai_engine/perception/` & `perception_worker/` | BiSeNet `faceparser.onnx`（51MB，19 类）、MediaPipe `face_landmarker.task`（3.6MB，478 点）、`pose_landmarker_full.task`（9.0MB） | **保留** | 离线隔离 worker + 纯 Rust ORT 推理，总模型与运行时体积 ~518MB（远低于 3GB 上限） |
| `src-tauri/src/face_reshape/` & `ai_engine/body/` | 轮廓分析、三角剖分变形、安全边界约束、一键瘦脸/瘦身计划 | **保留** | 保留底层算法与 `capability()` 真实边界上报 |
| `src-tauri/src/commands/` | Tauri IPC 命令层（60+ 命令，含异步任务与进度事件） | **保留** | 保持后端稳定接口，前端通过服务适配层消费 |
| `src/state/params.ts`, `src/state/project.ts` | `EditParams` 契约、ChangeSet diff 构造、Project 序列化 | **保留（迁移复用）** | 确保 `.lumi` 项目文件与 Rust 后端 100% 兼容 |

### 1.3 应淘汰模块清单（Deprecated & Replaced）

| 模块路径 | 问题诊断 | 淘汰策略 |
| --- | --- | --- |
| `src/App.tsx`（648 行） | 混杂 `LegacyHost` 临时壳、全局快捷键、直接 IPC 调用与状态订阅 | 阶段 2-3 替换为全新 `StudioShell` |
| `src/components/slim/SlimRail.tsx`, `OneClickPanel.tsx`, `ManualPanel.tsx` | 旧版补丁式精简界面，入口割裂，包含大量临时提示与历史包袱 | 替换为 LUMI 2.0 双模式工作台（Smart Retouch / Pro Studio） |
| `src/components/CanvasStage.tsx`（974 行） | 单文件耦合图像展示、差异计算、笔刷绘制、缩放平移与人脸框 | 拆分为模块化 `CanvasViewport` + `CompareOverlay` + `FaceOverlay` + `MaskBrushLayer` |
| `src/components/TopBar.tsx`, `LibraryRail.tsx`, `StatusBar.tsx`, `PresetPanel.tsx`, `SubjectMaskPanel.tsx`, `RawPanel.tsx`, `ModelHubPanel.tsx`, `BatchWorkspace.tsx` | 视觉风格陈旧（线框杂乱、弹窗/跳转提示多、控件非统一设计系统） | 阶段 3-5 全部按 LUMI 2.0 Design System 重写，阶段 6 清理旧文件 |
| `src/styles/app.css`, `base.css`, `tokens.css` | 局部堆叠样式，缺乏统一设计令牌与交互动效规范 | 替换为 `src/design-system/` 完整样式体系 |

---

## 二、LUMI 2.0 技术选型报告

| 维度 | 原技术 | 新技术 / 架构方案 | 替换原因 | 性能影响 | 兼容性 | 依赖体积 | 维护成本 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **前端框架** | React 19.3 + TS 5.9 + Vite 8.3 | **保留 React 19.3 + TS 5.9 + Vite 8.3** | 已是最新稳定版本，Concurrent 特性与 Vite 8 构建速度极佳，无需无谓迁移框架 | 零额外开销，冷启动 < 300ms | macOS WebKit / Windows WebView2 原生兼容 | 0 新增 | 低（团队与生态成熟） |
| **状态管理** | Zustand 5.1（单体 `editorStore` 混杂 UI/持久化） | **Zustand 5.1 分层 Slice 架构**（`librarySlice` / `retouchSlice` / `viewportSlice` / `taskSlice`） | 解决旧版单文件 store 耦合严重、细粒度订阅易触发重渲染的问题 | 精准原子订阅，避免画布卡顿 | 100% 兼容 | 0 新增 | 低 |
| **服务适配层** | UI 直接调用 `src/lib/backend.ts` 散装函数 | **领域服务层 `src/services/`**（Project / Image / AIAnalysis / Retouch / Preview / Export / Model / Batch） | 解耦 UI 与 Tauri IPC，统一异步取消、进度追踪与错误映射 | 请求去重与节流更可控 | 支持桌面端 Tauri 与浏览器预览降级 | 0 新增 | 低，边界清晰 |
| **UI 组件与设计系统** | 手写散落 CSS + 简陋 `components/ui/` | **LUMI 2.0 自研 Design System**（CSS Custom Properties + 无障碍原子组件 + `lucide-react` 图标） | 专业修图软件需要极致的暗色影棚对比度、自定义 Precision Slider 与零多余依赖 | 纯 CSS 变量 + GPU 合成动画，无运行时 CSS-in-JS 开销 | 全平台一致 | 0 新增 | 低，完全自主可控 |
| **画布渲染与对比** | 单体 `CanvasStage.tsx` DOM + 同步 `Canvas2D` | **分层画布引擎**（GPU `transform: translate3d/scale` 60fps 缩放平移 + 分割线对比 + 差异热图 + 缩放指示器） | 旧版缩放/对比/笔刷耦合，大尺寸预览易闪烁；分层渲染保证 60fps 交互流畅度 | 预览与缩放完全不阻塞主线程 | 支持高 DPI (Retina 2x/3x) | 0 新增 | 中，模块职责单一 |
| **AI 模型与推理** | Rust `ort` + CoreML/DirectML + MediaPipe Worker | **保持 Rust `ort` + CoreML/DirectML + MediaPipe Worker** | 已实测通过真实人像推理，体积 ~518MB < 3GB，无需额外引入重型前端推理 | 后台线程池异步推理 + 实时进度事件 | macOS / Windows 均已配置 | ~518MB（< 3GB 限制） | 低 |
