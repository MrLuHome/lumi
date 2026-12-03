# LUMI RETOUCH

专业 AI 人像修图桌面应用。本地处理、无损对比、统一参数管线，面向摄影后期与影楼工作流。

- 技术栈：Tauri 2 + React 19 + TypeScript + Rust
- 版本：`0.1.0`（1.0 Beta）
- 平台：macOS（Apple Silicon 已验收）；Windows 未验证，暂不发布
- 项目文件：单文件 JSON（`.lumi`），不依赖数据库
- 当前状态：核心引擎阶段 0–6 工程验收完成、自动化测试全绿；**真人视觉盲评尚未进行**（见 `docs/AI_ENGINE_STAGE6_REPORT.md`）

---

## 功能概览

普通界面只保留核心修图链路，其余能力（AI 修复 / 换天空 / 局部调色 / 智能调色 /
滤镜预设 / 主体选区 / 历史面板）暂时从普通界面隐藏，代码与旧项目数据仍保留。

| 入口 | 说明 |
| --- | --- |
| **一键精修** | 自动检测人脸与皮肤分析，按「自然 / 精致 / 高级」三档生成修图计划；可整体调强度，参数仍可手动改，⌘Z 可撤销 |
| **手动调整** | 磨皮美肤、祛痘祛斑、眼睛美化、肤色提亮、光影调整、照片色调，以及瘦脸、瘦身；专业参数收在「高级设置」里 |
| **对比** | 滑块分屏、差异图、按住看原图 |
| **导出** | JPG / PNG / WebP / TIFF；单张原分辨率导出，预览与导出共用同一渲染管线 |
| **项目** | `.lumi` 单文件保存参数、人脸锚点、蒙版与导出设置；可重开恢复 |
| **文件菜单（基础能力）** | 批量处理、RAW 显影、模型状态；不占主界面入口 |

## 能力边界（如实说明）

- 全部处理在本地完成，推理走 CPU（tract-onnx），没有云端服务。
- 随包模型只有两个：**YuNet** 人脸检测（MIT）与 **MediaPipe Selfie Multiclass** 皮肤解析（Apache-2.0，官方未披露训练数据许可，已按 `Unverified` 如实登记）。见 `docs/MODEL_LICENSE_REGISTER.md` 与 `docs/AI_ENGINE_V2_ACCEPTANCE_REPORT.md`。
- 可选增强模型（**不入版本库、不入安装包**）：**BiSeNet 人脸分区**（CelebAMask-HQ 19 类）可由 `scripts/download_optional_models.sh` 下载到 `src-tauri/resources/models/face_parser/`，把磨皮蒙版细化到唇/眉眼/嘴巴内；缺失时自动退化为几何五官椭圆，行为不变。其训练数据为研究用途许可，详见 `docs/AI_ENGINE_STAGE1_AUDIT.md` §6 与 [THIRD_PARTY_LICENSES.md](./THIRD_PARTY_LICENSES.md)。
- 磨皮蒙版 = 语义皮肤先验（MediaPipe）+ 几何/肤色补全 + 可选人脸分区细化；大脸低置信的误检会被判为「未检测到人脸」并跳过，不会围绕误检框磨皮或瘦脸。
- **没有**通过许可审核的人物/天空语义分割、抠图、AI 局部重绘模型。以下能力已从普通界面隐藏，代码与旧项目数据保留：
  - 「AI 修复」是**手动选区** + 传统补丁/扩散修复，不冒充 AI 重绘；
  - 「换天空」是颜色/梯度辅助 + 遮挡兜底，**不是**语义分割；
  - 牙齿美白有几何 + 颜色 + 结构三层门控，未识别就跳过。
- 所有新参数默认关闭（导入照片不会偷偷加效果），默认参数渲染有逐像素恒等护栏测试。
- **人工视觉盲评尚未进行**：结构指标（伪影扫描、纹理保留、选区外像素不变等）已自动化，但「好不好看」必须由人判断，见 `docs/AI_ENGINE_V2_ACCEPTANCE_REPORT.md`。

支持格式：JPEG、PNG、WebP、TIFF（含 EXIF 方向、ICC 色彩管理）。  
Beta 包不含 LibRaw，RAW（CR2/CR3/NEF 等）会明确拒绝并提示，不会假装成功；完整构建可通过「文件 → RAW 显影…」使用。

---

## 安装

### 方式一：安装已构建的 Beta 包（最终用户）

若你拿到的是 `LUMI RETOUCH_0.1.0_aarch64.dmg`（或同版本 `.app`）：

1. 打开 DMG，把 **LUMI RETOUCH.app** 拖到 **Applications**。
2. 首次启动：应用为 **ad-hoc 签名、未公证**，Gatekeeper 可能提示「无法验证开发者」。  
   在「系统设置 → 隐私与安全性」中点 **仍要打开**，或在 Finder 中右键应用 → **打开**。
3. 启动后应看到空状态「图库 00」「导入照片开始修图」。

命令行等价步骤：

```bash
hdiutil attach "LUMI RETOUCH_0.1.0_aarch64.dmg"
cp -R "/Volumes/LUMI RETOUCH/LUMI RETOUCH.app" /Applications/
open "/Applications/LUMI RETOUCH.app"
```

**卸载**：删除 `/Applications/LUMI RETOUCH.app` 即可（无后台服务、无数据库残留）。

### 方式二：从源码构建（开发者）

#### 环境要求

| 依赖 | 说明 |
| --- | --- |
| Node.js ≥ 22 + **pnpm** | 前端构建（Vite 8；仓库含 `pnpm-lock.yaml`） |
| Rust ≥ 1.87 + Cargo | 后端（`src-tauri`，`rust-version = "1.87"`） |
| macOS Xcode Command Line Tools | `xcode-select --install` |
| 平台 WebView | macOS 自带 WKWebView |

#### 步骤

```bash
# 1. 进入仓库
cd lumi人像   # 或你的本地目录名

# 2. 安装前端依赖
pnpm install

# 2.5 可选：下载人脸分区增强模型（提升唇/眉眼保护；研究用途许可，不入库、不入安装包）
#     代理示例：HTTPS_PROXY=http://127.0.0.1:7890 bash scripts/download_optional_models.sh
bash scripts/download_optional_models.sh

# 3. 开发模式（Vite 热更新 + Tauri 窗口）
pnpm app:dev

# 4. 生产构建（含默认 RAW feature 的完整包）
pnpm app:build

# 5. Beta 发行包（不含 LibRaw，与 1.0 Beta 一致）
#    同时用 tauri.beta.conf.json 覆盖 bundle：不含 LibRaw 资源、不打未验证的 Windows 安装包。
pnpm app:build:beta
```

构建产物位置：

| 产物 | 路径 |
| --- | --- |
| `.app` | `src-tauri/target/release/bundle/macos/LUMI RETOUCH.app` |
| `.dmg` | `src-tauri/target/release/bundle/dmg/LUMI RETOUCH_*.dmg` |

> **关于 RAW / LibRaw**  
> 默认构建（`pnpm app:build`）会链接 LibRaw，仅限**内部开发与自用**，对外分发前须完成 LGPL 合规审核。  
> 对外 Beta 一律使用 `pnpm app:build:beta`（`--no-default-features`），包内无 LibRaw 符号。

#### 常用开发命令

```bash
pnpm dev          # 仅前端 Vite
pnpm build        # tsc 类型检查 + vite build
pnpm typecheck    # 仅类型检查
pnpm test         # vitest 单测（前端）
pnpm test:watch   # 单测 watch
```

Rust 测试：

```bash
cd src-tauri
cargo test
```

---

## 使用教程

### 1. 导入照片

任选其一：

- 顶栏 **导入**，或菜单 **文件 → 导入照片…**（`⌘O`）
- 把照片拖进窗口
- 空状态点击「选择照片」

可多选；重复路径会自动去重。损坏文件、不支持扩展名、RAW 会弹出明确错误，图库不增加条目。

### 2. 一键精修（推荐首次使用）

1. 导入后切换到顶栏 **一键精修**。
2. 面板会自动做人脸检测与皮肤分析（首次略等进度）。
3. 选择档位：**自然 / 精致 / 高级**，拖动 **整体强度**。
4. 点击应用 → 参数一次性写入，可用 **对比** 左右检查。
5. 不满意：**撤销**（`⌘Z`）或 **重新精修**；已手动改过的项在重新精修时会尽量保留。

> 默认「自然」档最保守（保纹理优先），配方经过随包蒙版标定；想要更明显的变化选 **精致 / 高级**。检测不到人脸时面板会提示，修脸/修身前先换一张正脸完整的照片。

> 一键结果不是「黑盒锁死」：应用后仍可在 **手动调整** 里逐项改，再 `⌘Z` 回退。

### 3. 手动调整

切换到 **手动调整**，只保留核心开关，每个开关配一个 0–100 强度：

| 开关 | 作用 |
| --- | --- |
| 磨皮美肤 | 磨皮、纹理保护、细节恢复 |
| 祛痘祛斑 | 淡掉小痘印和小斑点，痣会保留 |
| 眼睛美化 | 淡黑眼圈与眼下细纹 |
| 肤色提亮 | 肤色均匀、提亮、去红、改善暗沉 |
| 光影调整 | 曝光、对比度、高光、阴影（基础曝光） |
| 照片色调 | 色温、色调、饱和度、自然饱和度（基础色彩） |
| 瘦脸 | 轻收脸型与下颌，五官保持不动 |
| 瘦身 | 收腰与身体轮廓；需先在「高级设置 → 人物选区」涂出人物 |

点开 **高级设置** 才能看到逐人脸开关、人物选区、修复画笔、旧调整清理与导出参数。

操作技巧：

- 每项拉回 **0** 即恢复该项原状。
- 按住 **`空格`** 可临时查看原图。
- **复制参数** `⌥⌘C` / **粘贴参数** `⌥⌘V` 可套用到另一张照片。
- **编辑 → 重置全部参数** 清空当前照片所有调整。

### 4. 入口速查

普通界面只有一条主链路：**导入 → 一键精修 / 手动调整 → 对比 → 导出**。

| 想做什么 | 去哪里 | 注意 |
| --- | --- | --- |
| 修人像皮肤 / 脸型 / 身材 | 左侧「一键精修」或「手动调整」 | 手动调整里逐项开关，强度拉到 0 即恢复该项 |
| 看修图前后差异 | 顶栏「对比」（`⌘\`）或按住空格 | 分屏 / 差异 / 按住原图三种方式 |
| 撤销 / 重做 | 顶栏箭头或 `⌘Z` / `⇧⌘Z` | 每一步参数写入都可回退 |
| 保存 / 打开项目 | 文件菜单或 `⌘S` / `⇧⌘O` | `.lumi` 单文件，无自动保存 |
| 批量修一组照片 | 文件 → 批量处理… | 参数应用、失败重试、逐张定位 |
| RAW 显影 | 文件 → RAW 显影… | Beta 包不含 LibRaw，会给出受控提示 |
| 查看本地模型状态 | 文件 → 模型状态… | 模型与推理都在本地 |

> AI 修复、换天空、局部调色、智能调色、滤镜预设、主体选区、历史面板已从普通界面隐藏；旧项目里保存的相关参数仍可正常打开与渲染。

### 5. 保存项目

- **文件 → 保存项目…**（`⌘S`）：首次选择路径，生成 `.lumi` 文件。
- 项目内含：照片引用、全部参数、人脸锚点、蒙版、导出设置等。
- **没有自动保存**。状态栏有「未保存」提示；关窗或 `⌘Q` 时若未保存会弹出确认（系统对话框按钮为英文 Yes/No）。
- **没有「另存为」**：`⌘S` 覆盖当前项目；需要副本请在 Finder 中复制 `.lumi` 再打开。

### 6. 打开项目

- **文件 → 打开项目…**（`⇧⌘O`，注意不是 `⌘O`）。
- 旧版本项目打开时若结构有差异，会走迁移并提示；参数应完整恢复。
- 源照片缺失时按「缺失源」流程提示，不会静默丢参数。

### 7. 导出

- **文件 → 导出当前照片…**（`⌘E`）。
- 格式：JPEG / PNG / WebP（可调质量）；PNG/TIFF 嵌 ICC 时为 16-bit，JPEG 为 8-bit。
- 单张按**原分辨率**导出，不缩放。
- 批量：**文件 → 批量处理…**，支持失败重试与覆盖确认。

### 8. 快捷键

| 快捷键 | 作用 |
| --- | --- |
| `⌘O` | 导入照片 |
| `⇧⌘O` | 打开项目 |
| `⌘S` | 保存项目 |
| `⌘E` | 导出当前照片 |
| `⌘Z` / `⇧⌘Z` | 撤销 / 重做 |
| `⌥⌘C` / `⌥⌘V` | 复制 / 粘贴参数 |
| `空格`（按住） | 临时看原图 |
| `F` | 适应窗口 |
| `1` | 实际像素（100%） |
| `2` | 放大到 200% |
| `⌘\` | 分屏对比 |

> 注意：`⌘O` 是**导入**，打开项目是 `⇧⌘O`。该键位已在发行说明中记录，与部分软件习惯不同。

### 9. 推荐工作流（一张样张）

```
导入照片
  → 一键精修（选档 + 强度）→ 对比检查
  → 手动微调磨皮 / 瘦脸 / 曝光
  → ⌘S 保存项目
  → ⌘E 导出
  → 需要下一组：继续导入或「批量处理」
```

---

## 已知限制（1.0 Beta）

1. **RAW 导入未开放**（LibRaw 许可审核中）；导入 RAW 会明确报错。
2. **未签名公证**：首次打开需右键「打开」或在系统设置中放行。
3. **Windows 未验证**，不随 Beta 发布。
4. **无自动保存**；崩溃前未 `⌘S` 的修改会丢失。
5. 皮肤蒙版是**二维语义蒙版**（MediaPipe 皮肤先验 + 几何/肤色补全，可选人脸分区细化），不宣称三维重建或语义抠图；人物/背景仍是手动蒙版。
6. **近景/裁切到局部脸的照片可能检测不到人脸**，此时磨皮、瘦脸、瘦身会整体跳过并在界面提示；大脸低置信误检同样按「无人脸」处理，不会围绕误检框修图。
7. **未下载可选人脸分区模型时**，唇部/眉眼保护退化为几何椭圆，磨皮可能轻微带到唇部；需要更干净的保护可按「能力边界」下载可选模型。
8. 稠密五官关键点（LEVEL 3）保持锁定，界面只提供 5 点几何锚点能力。
9. 无独立「新建项目」：导入照片即开始新项目。

---

## 项目结构（简图）

```
├── src/                 # React 前端（6 组入口、面板、状态、渲染钩子）
├── src-tauri/           # Rust 后端（解码、统一渲染管线、感知/磨皮/塑形、ONNX 推理、导出）
│   ├── src/ai_engine/   # 人脸与皮肤感知、蒙版细化、磨皮/塑形引擎
│   └── resources/models # 随包 YuNet + Selfie Multiclass 模型与许可（可选 BiSeNet 分区模型不入库）
├── docs/                # 阶段 0–6 验收、V2 引擎、V3 皮肤引擎、模型许可
├── scripts/             # 合规检查、可选模型下载、评测脚本
├── test-assets/         # 真实照片回归素材（本地，不入库）
└── dist/                # 前端构建产物（Vite）
```

## 文档索引

- **产品与阶段验收**：`docs/PRODUCT_SIMPLIFICATION_AUDIT.md`（阶段 0 精简）、`docs/AI_ENGINE_STAGE1_AUDIT.md` … `AI_ENGINE_STAGE6_REPORT.md`（阶段 1–6）
- **一键精修配方标定**：`docs/AI_ENGINE_ONE_CLICK_CALIBRATION.md`（三档配方、量测方法与改前/改后数据）
- **V2 引擎**（感知缓存、统一渲染管线、画质门槛）：`docs/AI_ENGINE_V2_ACCEPTANCE_REPORT.md`、`docs/AI_ENGINE_V2_AUDIT.md`、`docs/AI_ENGINE_V2_PHASE_*_REPORT.md`
- **Skin Engine V3**：`docs/SKIN_ENGINE_V3_AUDIT.md`、`docs/SKIN_ENGINE_V3_IMPLEMENTATION.md`、`docs/SKIN_ENGINE_V3_PERFORMANCE.md`、`docs/SKIN_ENGINE_V3_VISUAL_QA.md`、`docs/SKIN_ENGINE_V3_IMAGE_SOURCES.md`
- **模型与素材许可**：`docs/MODEL_LICENSE_REGISTER.md`、[THIRD_PARTY_LICENSES.md](./THIRD_PARTY_LICENSES.md)

---

## 第三方许可

依赖、模型权重与数据集登记见 [THIRD_PARTY_LICENSES.md](./THIRD_PARTY_LICENSES.md)。  
随包模型（YuNet / Selfie Multiclass）的 LICENSE 在 `src-tauri/resources/models/` 下；可选 BiSeNet 人脸分区模型不入库、不入安装包，其来源与研究用途限制见 THIRD_PARTY_LICENSES.md 与 `docs/AI_ENGINE_STAGE1_AUDIT.md` §6。

---

## 许可证

本仓库为私有项目（`package.json`：`private: true`）。对外分发前请确认：
1. LibRaw / LGPL 义务（若构建含 `raw` feature）；
2. 随包模型许可与署名；
3. 签名与公证策略。
---

## 验收与测试（如何复跑）

```bash
# 后端（在 src-tauri 目录）
cd src-tauri
cargo test --lib                        # 733 passed / 3 ignored
cargo test --test one_click_regression  # 一键精修回归
cargo test --test one_click_calibration # 一键三档配方标定（建议 --release 下量测）
cargo test --test stage5_oneclick       # 一键精修端到端（美肤 + 瘦脸 / 瘦身）
cargo test --test skin_mask_ab          # 磨皮蒙版 A/B（唇部 / 头发误处理率）
cargo test --test all_features_combined # 全功能叠加回归
cargo test --test model_license_guard   # 随包模型许可 / SHA256 / 打包清单守卫

# 前端（仓库根目录）
pnpm typecheck
pnpm test                               # vitest 231 passed / 1 skipped

# 打包（Apple Silicon）
npx tauri build --bundles dmg           # 完整包（含 RAW feature）
pnpm app:build:beta                     # 1.0 Beta 包（不含 LibRaw，约 22.4 MB）
```

> `model_license_guard` 只认「随包」权重：若已按上文下载可选人脸分区模型（`resources/models/face_parser/`），先把它移出目录再跑，否则会以「未登记」失败——该模型刻意不进入随包登记表。

- 阶段 0 产品精简审计：`docs/PRODUCT_SIMPLIFICATION_AUDIT.md`
- 阶段 2 蒙版复核（ROI 截断修复、人脸分区细化、误检闸门）：`docs/AI_ENGINE_STAGE2_REPORT.md` §9
- 阶段 5 一键整合（含自动瘦身画质校验）：`docs/AI_ENGINE_STAGE5_REPORT.md`
- 阶段 6 测试 / 性能 / 打包：`docs/AI_ENGINE_STAGE6_REPORT.md`
- 一键配方标定方法：`docs/AI_ENGINE_ONE_CLICK_CALIBRATION.md`
- 功能矩阵与逐项证据：`docs/AI_ENGINE_V2_ACCEPTANCE_REPORT.md`
- 真实素材来源与许可：`docs/SKIN_ENGINE_V3_IMAGE_SOURCES.md`、`test-assets/ai-suite/SOURCES.md`（素材不入库）
