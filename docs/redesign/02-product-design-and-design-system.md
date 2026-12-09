# LUMI RETOUCH 2.0 产品设计与 Design System 规范

> 阶段 1 交付物 · 面向专业商业级 AI 人像修图桌面软件

---

## 一、产品定位与核心体验

**核心理念**：让普通用户无需理解「频率分离、Mask、关键点」即可一键获得自然高级的人像成片；同时让专业摄影师与修图师能够精准掌控 **Skin Details（皮肤质感）**、**Face Reshape（面部塑形）**、**Body Shape（身材塑形）** 与 **Tone & Color（光影色彩）** 的每一个参数。

### 双工作模式（Dual-Mode Studio）

1. **智能精修模式（Smart Retouch）—— 默认入口**
   - 导入照片后，AI 自动识别人脸与人体轮廓，并按需分析肤质与光影。
   - 提供三种经过审美调校的风格档位：**自然清透 (Natural)**、**质感精修 (Refined)**、**商业高级 (Editorial)**。
   - 单一主控滑块「整体精修强度（0–100%）」联动皮肤、面部轮廓与光影平衡，用户所见即所得。
   - 内置「一键对比原图（按住空格 / 分屏拖动）」与「快速导出」。

2. **专业精修模式（Pro Studio）**
   - 围绕三大核心 AI 能力 + 基础影调构建清晰的工作流：
     - **Skin Details（皮肤细节）**：AI 磨皮（`retouch_generator.onnx`）、纹理保护与细节保留、AI 祛痘祛斑（`local_detection` + `local_inpainting` + Heal v4）、肤色均匀、去黑眼圈/法令纹/抬头纹、局部明暗（眼周提亮/牙齿美白）。
     - **Face Reshape（面部塑形）**：瘦脸、下颌线、颧骨、脸宽、脸长、左右对称平衡（严格遵循后端 `reshape_capability()` 真实能力，不展示未实现空壳滑块），支持手动推拉液化笔触。
     - **Body Shape（身材塑形）**：AI 一键美体（基于 MediaPipe Pose + 主体蒙版）、手动全身/局部调整（瘦身、腰线、肩颈、手臂、腿型）与人体轮廓保护。
     - **Tone & Color（光影与色彩）**：曝光/对比度/高光/阴影/色温/色调、AI 智能调色建议、LUT 调色、RAW 显影直通。

---

## 二、信息架构与页面结构

```mermaid
flowchart TB
    App["LUMI RETOUCH 2.0 Studio"] --> TopBar["极简顶部栏 (52px): 品牌 · 项目/导入 · 模式切换 [智能精修 | 专业精修] · 撤销/重做 · 导出"]
    App --> MainBody["主工作区 (Flex Row)"]
    MainBody --> Filmstrip["左侧胶片库 (可折叠, 200px): 照片导入/拖拽 · 缩略图流 · AI 状态角标 · 批量入口"]
    MainBody --> Canvas["中央主画布 (视觉中心, Flex 1): 高清预览 · 60fps 缩放/平移 · 分屏/按住对比 · 人脸切换角标 · 底部浮动控制条"]
    MainBody --> Inspector["右侧精修面板 (320px)"]
    Inspector --> SmartMode["智能精修: 风格档位卡片 · 主强度滑块 · 皮肤/轮廓/光影快捷微调 · AI 诊断摘要"]
    Inspector --> ProMode["专业精修: 分段标签 [皮肤 | 面部 | 身材 | 色彩] · 折叠手风琴参数组 · 局部画笔工具"]
    App --> Drawers["按需抽屉/模态: 批量导出队列 · RAW 显影面板 · AI 模型中心"]
```

### 核心交互流程（Core Workflow）

```mermaid
flowchart LR
    Import["1. 拖拽/点击导入照片"] --> Detect["2. 后台异步 AI 感知 (人脸/姿态/肤质)"]
    Detect --> Smart["3. 默认进入「智能精修」"]
    Smart -->|"普通用户"| OneClick["选择风格 + 一键应用 → 拖动主强度"]
    Smart -->|"专业用户"| Pro["切换「专业精修」微调 Skin/Face/Body"]
    OneClick --> Compare["4. 空格键 / 分屏滑块实时对比原图"]
    Pro --> Compare
    Compare --> Export["5. 一键导出成片 / 批量导出"]
```

---

## 三、LUMI 2.0 Design System（Obsidian & Warm Gold）

### 3.1 色彩体系（Color Tokens）
面向人像色彩判断的 **中性深空黑（Neutral Obsidian）** 影棚基调，避免偏色干扰肤色判断；品牌强调色采用 **香槟暖金（Champagne Gold）**。

- `--bg-void`: `#090A0C`（画布最深背景）
- `--bg-surface-1`: `#111317`（侧栏、顶部栏主底色）
- `--bg-surface-2`: `#181B20`（卡片、参数组容器）
- `--bg-surface-3`: `#21252C`（悬停态、激活态控件底色）
- `--border-subtle`: `rgba(255, 255, 255, 0.06)`
- `--border-default`: `rgba(255, 255, 255, 0.11)`
- `--border-focus`: `rgba(226, 184, 120, 0.55)`
- `--text-primary`: `#F3F5F8`
- `--text-secondary`: `#A6B0BE`
- `--text-muted`: `#6B7482`
- `--accent-gold`: `#E2B878`（主强调色）
- `--accent-gold-hover`: `#ECC993`
- `--accent-gold-soft`: `rgba(226, 184, 120, 0.14)`
- `--status-success`: `#6BCB9B`
- `--status-warning`: `#E5A95E`
- `--status-danger`: `#E87166`

### 3.2 字体与排版（Typography）
- **UI 字体**：`-apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", "PingFang SC", sans-serif`
- **数值等宽字体**：`"SF Mono", "JetBrains Mono", ui-monospace, monospace`（所有参数读数强制 `font-variant-numeric: tabular-nums`，拖动滑块时数字不跳动）
- **字号层级**：`11px`（辅助标签/角标）、`12px`（参数名/控件）、`13px`（正文/按钮）、`14px`（模块标题）、`16px`（抽屉主标题）

### 3.3 间距与圆角（Spacing & Radius）
- **4px 基准栅格**：`4px / 8px / 12px / 16px / 20px / 24px`
- **统一圆角**：
  - `--radius-xs`: `4px`（小标签、徽章）
  - `--radius-sm`: `6px`（按钮、输入框、滑块轨道）
  - `--radius-md`: `10px`（卡片、分段控制器、浮动 HUD）
  - `--radius-lg`: `14px`（模态框、主操作区）
  - `--radius-pill`: `9999px`（胶囊切换器）

### 3.4 专业画布交互规范
- **自适应居中**：保留最小 `24px` 安全边距，图片周围无多余边框装饰，仅通过柔和投影突出主体。
- **对比模式**：
  - 按住 `Space`（或点击 HUD 对比按钮）瞬时切换原图/成片。
  - **左右分屏对比（Split Wipe）**：平滑垂直分割线 + 可拖拽中心手柄。
  - **并排对比（Side-by-Side）** 与 **差异检查（Difference）**。
- **缩放与平移**：滚轮/双指缩放（10% – 400%）、`Fit`（适合窗口）、`100%`（1:1 像素检视）、拖拽平移。
- **非阻塞进度反馈**：画布底部或顶部微光进度条指示 AI 感知与高清渲染，不弹窗打断用户操作。
