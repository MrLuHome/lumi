# LUMI RETOUCH — S1 正式接入 AI 感知层与本地推理运行时

> 基线分支：`main`
> 基线提交：`fb990d160334cd22e5a2d705ea32e74120d5268c`
> 执行分支：`s1-perception-runtime`
> 阶段目标：把经过 S0 真实验证的感知模型接入 LUMI 正式调用链；不做空壳、不伪造能力、不允许静默回退。
> 本任务书由 DeepSeek/Codex 执行。完成后必须提交代码、测试、真实照片产物和报告。

---

## 0. 本阶段边界

S1 只负责「AI 感知 + 本地推理基础设施」：

1. 统一 ONNX 模型推理运行时（ONNX Runtime；macOS CoreML EP 可选启用，CPU 为稳定基线）。
2. 正式接入 MediaPipe Face Landmarker：478 点、blendshapes、面部变换矩阵。
3. 正式接入 MediaPipe Pose Landmarker：33 点、world landmarks、可用的姿态置信度。
4. 复用现有已验证的 Selfie Multiclass ONNX 推理，不重复造模型；把 6 类概率图可靠映射到 LUMI 的语义蒙版体系。
5. 建立统一模型资源、版本、SHA-256、许可、运行时能力和诊断记录。
6. 用真实照片证明模型输出正确，并接入现有 Provider/感知数据结构。

**S1 不做：**磨皮算法重写、GPUPixel 正式渲染接入、瘦脸/瘦身变形算法重写、UI 大改、BiRefNet 直接打包上线。它们属于后续阶段，不能把未完成工作混进 S1。

## 1. 必须遵守的仓库基线与分支规则

- 只从本任务书指定的 `s1-perception-runtime` 分支推进；该分支从 `main@fb990d1` 创建。
- 不得把旧的 `ai-engine-rebuild` 分支或 Draft PR #1 合并进来。该分支与 main 已分叉，必须以本分支为干净起点。
- 开工先执行 `git status`、`git rev-parse HEAD`、`git log -5 --oneline`，确认工作区干净且祖先为指定基线。
- 不得直接向 main 提交；完成后提交 PR，等待验收。
- 本阶段不得删除仍在被调用的旧实现；但新 Provider 完成真实验证并接管正式入口后，必须在同一阶段移除被替代的旧 Provider/旧检测调用路径，不保留长期双引擎或静默 fallback。按 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md` 与 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md` 更新删除台账。

## 2. S0 已确认的技术事实（不得重新假设）

详见 `docs/UPSTREAM_PROJECT_AUDIT.md`、`docs/AI_ENGINE_V4_S0_BASELINE_AUDIT.md`。

### 2.1 MediaPipe

- Face Landmarker 官方模型已在 S0 实际运行：478 landmarks、52 blendshapes、4×4 facial transformation matrix。
- 真实照片检出率不是 100%。S0 24 张样本中 14 张检出；必须把「未检出」作为明确状态返回，禁止伪造关键点或沿用上次帧结果。
- Pose Landmarker full 已实际输出 33 landmarks、world landmarks 与 mask；头肩特写、背面、远景可能低置信度或超出适用范围。
- Selfie Multiclass 已有真实 6 类概率图推理：background、hair、body-skin、face-skin、clothes、others；每像素类别概率和约等于 1。复用现有模型和转换产物，先审查现有实现，不要重复下载或重复转换。
- 官方 `.task` 模型不是一个简单 ONNX 文件；S0 已验证强行转 ONNX 不可行。**Face/Pose 使用 MediaPipe 官方原生 Task Runtime，不得强行转 ONNX。**

### 2.2 ONNX Runtime

- Rust `ort 2.0.0-rc.15` 已在 S0 验证可编译、可推理。
- CoreML EP 确实可执行部分 ONNX 节点，但不保证 Neural Engine；CPU 是必须可用的确定性基线。
- ONNX Runtime 只服务 ONNX 模型（例如现有 Selfie Multiclass ONNX）；不要用它包装 MediaPipe Task Runtime。

### 2.3 人物分割模型边界

- BiRefNet 通用权重约 928MB，S0 CPU 稳态中位耗时约 15.5–18.7 秒，峰值 RSS 约 7.2GB；当前不能作为默认生产模型直接打包。
- S1 不得把 BiRefNet 标成可用、不得默认下载/打包它，也不得用低分辨率 mask 直接驱动人体变形。
- S1 先把 Selfie Multiclass 6 类语义蒙版可靠接入；BiRefNet 轻量化、替代模型或降尺度+边缘细化方案放入后续独立选型，不阻塞本阶段 Face/Pose 正式接入。
- 任何模型必须核查代码许可证、权重许可证、训练数据许可和再分发条款。仅代码仓库有 MIT/Apache LICENSE 不代表模型和训练数据自动可商用。

## 3. 实施任务

### S1.1 统一 ONNX Runtime（仅 ONNX）

1. 新增明确的 Runtime abstraction，支持：
   - CPU provider（必选、稳定默认）。
   - macOS CoreML EP（可选，运行时探测；不支持时明确报告 CPU）。
   - 模型输入输出 tensor 的 shape/type 校验。
   - 模型加载失败、推理失败、超时、取消、内存异常的明确错误类型。
2. 使用锁定版本的 `ort` crate；动态库/静态库策略必须适合 Tauri 打包，禁止依赖用户机器上偶然安装的系统库。
3. CoreML EP 仅在 S0 已验证的格式和配置上启用；出现不兼容、分区异常或数值偏差时，返回可见诊断并由调度器选择 CPU provider。该 provider 选择是运行时能力选择，不得把旧算法当 fallback。
4. 将现有 Selfie Multiclass ONNX 推理迁移到统一 Runtime；同一模型只保留一个生产推理入口。
5. 补充 CPU/CoreML 输出一致性测试，采用容差比较，不要求跨 provider 逐位相同。
6. 记录 provider 实际执行证据（session provider 列表、节点分配/profile、耗时），不能仅凭配置声明“CoreML 已启用”。

### S1.2 MediaPipe 原生 Runtime Worker

1. 以官方 MediaPipe Tasks Runtime 运行 Face Landmarker 与 Pose Landmarker。
2. 先实现一个常驻本地 Worker（优先评估随应用打包的隔离 Python Runtime；若选其他语言/运行时，必须说明其打包、许可证、启动时延和维护成本）。
3. Worker 必须完全离线运行：模型随应用资源包提供或由用户明确下载到本地；推理期间不发起任何网络请求，不上传照片。
4. Rust 与 Worker 使用有版本号的 IPC 协议。要求：
   - request_id、协议版本、任务类型、图像宽高/像素格式、模型版本；
   - 明确的成功/失败状态、耗时、输出坐标系和置信度；
   - Worker 崩溃、超时、无响应时可重启；当前请求返回明确错误，不得静默伪造输出；
   - 不得把完整图像 Base64 塞入 JSON。优先采用受控临时文件/共享内存/二进制帧传输，并确保清理、权限和并发隔离；
   - 多张图片并发请求必须有 request_id 隔离，不能串帧；
   - 正确处理 EXIF 方向、RGB/RGBA 通道顺序、归一化、缩放和坐标逆变换。
5. Worker 启动后加载模型并执行 warm-up；将冷启动与稳态耗时分开记录。
6. 不允许依赖开发机全局 Python、用户手动 pip install 或网络下载才能运行正式应用。打包方案必须在干净 macOS 环境验证。

### S1.3 Face Landmarker 正式 Provider

1. 实现 MediaPipe Face Provider，并接入现有 `FaceProvider` / `FaceFrame` / `DenseFace` 数据结构。
2. 478 点索引必须使用 MediaPipe 官方拓扑语义；禁止把点序当作 dlib/YuNet 顺序。
3. 返回 52 blendshapes、4×4 facial transformation matrix（如当前数据结构支持），并明确坐标系、归一化方式和图像变换。
4. 对每张脸返回稳定 face_id、检测置信度、tracking/valid 状态。
5. 多人脸按配置返回，不能静默丢弃其余人脸。
6. 侧脸、遮挡、低光、无脸、多人脸、拼贴脸必须有测试；未检出必须显式返回 empty/no_face。
7. 478 点接入后，更新所有消费关键点的代码，禁止继续用 5 点索引解释 478 点。
8. 新 Provider 在真实照片验收通过后，替代生产链中的 YuNet 5 点检测入口；同批删除不再使用的 YuNet Provider、专属解码/适配代码和测试。不得保留双 Provider fallback。若有 YuNet 的非检测基础设施确实被其他模块使用，必须列出调用证据后保留。

### S1.4 Pose Landmarker 正式 Provider

1. 接入 MediaPipe Pose Landmarker Full（如性能无法达标，再单独提交 Lite 对照证据，不得未经测量直接换模型）。
2. 接入现有 Pose Provider 抽象，输出 33 点 image landmarks、world landmarks、visibility/presence 与 mask（若模型输出）。
3. 坐标、单位、左右侧、图像方向必须写入类型/文档，不允许用裸数组在业务层传递。
4. 对多人、全身、半身、头肩特写、背面、远景和遮挡场景建立置信度门控。
5. 低置信度时明确标记不可用于变形；不允许把不可靠点位交给瘦身算法。
6. 验证通过后，替换 `DisabledPoseProvider` 的生产入口；移除已被替代的禁用实现和死代码。不要在 S1 提前重写瘦身变形算法。

### S1.5 Selfie Multiclass 语义蒙版接入

1. 审计现有 `skin_segmentation` ONNX 路径和模型注册，复用 S0 已验证权重，不重复引入第二份模型。
2. 统一输出 6 类概率图及类别定义，验证每像素概率和、尺寸、插值、方向和置信度。
3. 将 hair、body-skin、face-skin、clothes、background、others 映射到现有 MaskBuffer/语义蒙版类型。
4. 必须保留概率，不要过早二值化；后续磨皮、塑形需要置信度和软边界。
5. 设计边界处理：发丝、耳朵、下颌、手臂、衣领和肤色相近背景。低置信度区域不能作为高权重保护/变形区域。
6. 对远景全身人物的失效案例返回低置信度/unsupported，而不是扩大 mask 猜测人物区域。

### S1.6 模型资产、许可与打包

1. 每个模型登记：来源 URL、上游仓库 commit、模型版本、SHA-256、文件大小、输入输出、用途、运行时、代码许可证、权重许可证、训练数据许可、再分发许可、是否可商用。
2. 模型资源必须纳入应用打包资源配置；在干净机器/无网络环境启动成功。
3. 模型损坏、SHA 不匹配、版本不兼容时阻止加载并给出可读错误。
4. 不得在启动或推理期间偷偷下载模型。
5. 禁止引入 GPUPixel 的 `mars-face-kit`、MNN 静态依赖或无许可证第三方资产。

## 4. 数据结构和错误语义

- 感知输出必须带：`request_id`、`model_id`、`model_version`、`runtime_provider`、`image_size`、`coordinate_space`、`elapsed_ms`、`confidence`。
- Face、Pose、Segmentation 的“未检测到”“低置信度”“模型不可用”“推理失败”必须是不同状态。
- 禁止用空数组掩盖模型失败；禁止复用上一张图的结果；禁止以 YuNet/旧算法输出冒充 MediaPipe。
- 不允许把检测结果静默缓存到另一张照片；缓存 key 至少包含 image content hash、模型版本、任务参数和方向信息。
- 所有输出必须能通过诊断命令或开发调试面板导出为 JSON/PNG 供人工检查。

## 5. 真实照片验收（必须提交产物）

使用仓库已有、许可清楚的 `test-assets` 测试集，至少覆盖：

- 16 张人像：正脸、侧脸、遮挡、眼镜、不同肤色、低光、多人/小脸、无脸。
- 6 张人体：全身、半身、头肩、背面、远景、多人。
- 6 张语义分割样本：发丝、皮肤、衣服、复杂背景、肤色相近背景、远景。

每个任务输出：
- 原图缩略图；
- Face 478 点可视化叠加图（含点编号抽查）；
- Pose 33 点骨架叠加图；
- Selfie Multiclass 六类彩色概率图/每类灰度图；
- 原始 JSON（含置信度、坐标、耗时、模型/provider 信息）；
- 汇总 CSV/Markdown 指标表。

验收指标：
- 不能要求 100% 检出，但每个失败必须正确标记，不能伪造。
- 所有成功检测输出坐标必须落在正确图像坐标系；允许模型明确标记超出画面的点，但不得把归一化坐标误当像素坐标。
- 多图并发测试无串帧、无结果错配。
- 相同图片重复推理结果在合理容差内稳定。
- Face 稳态中位耗时目标 ≤ 30ms（S0 CPU 约 6.24ms，超过目标必须解释）；Pose Full 稳态中位目标 ≤ 100ms（S0 约 72.5ms）；Selfie 稳态目标 ≤ 250ms（S0 约 157ms）。报告冷启动、稳态、P95、内存峰值。
- 在 16GB Apple Silicon 环境不发生 OOM；记录 Worker 与主进程合计 RSS。

## 6. 回归红线

不得破坏：
- Image16 16-bit RGBA 主图像链；
- ICC 色彩管理、EXIF、原子导出；
- 预览/导出共用 render pipeline 与一致性测试；
- 项目保存/恢复、undo/redo、EditParams 兼容；
- 取消、进度、任务调度、内存护栏；
- 现有手动蒙版编辑能力。

必须执行并报告：
- `cargo fmt --check`
- `cargo clippy --all-targets --all-features -- -D warnings`（若项目现有基线有已记录例外，逐项说明）
- `cargo test --lib`
- 前端 typecheck/test（按仓库脚本）
- Tauri macOS release build
- 无网络启动和模型推理测试
- 项目保存/重开/撤销/导出回归
- preview/export consistency 回归

不得只报告“编译通过”。报告必须附命令、退出码、测试数量和日志路径。

## 7. 同批删除规则

新 Provider 只有在真实照片验收和回归通过后才能接管生产入口。接管的同一提交/同一 PR 内：

- 删除不再调用的 YuNet 生产 Provider 与专属适配代码；
- 删除被 MediaPipe Pose 替代的 DisabledPoseProvider 及死代码；
- 清理旧的重复 Selfie ONNX 推理入口（只保留统一 ORT 入口）；
- 删除对应失效测试，新增新 Provider 测试；不能通过删测试让测试变绿；
- 更新 `docs/LEGACY_ENGINE_REMOVAL_REPORT.md`，逐项写明路径、删除行数、原调用者、新调用者、验证证据。
- 不得保留 fallback、shadow pipeline 或第二套长期维护实现。

若某模块无法删除，必须给出实际调用点和必要性；仅以“以后可能用到”“兼容旧版本”为理由不接受。

## 8. 交付物

1. 可编译、可运行的正式实现与全部测试。
2. `docs/S1_IMPLEMENTATION_REPORT.md`：架构、IPC、模型、运行时、性能、失败语义、限制。
3. `docs/S1_REAL_PHOTO_VALIDATION.md`：数据集、逐项结果、指标、失败样本说明。
4. `docs/S1_LICENSE_AND_MODEL_MANIFEST.md`：来源、SHA、代码/权重/数据许可和分发结论。
5. `docs/LEGACY_ENGINE_REMOVAL_REPORT.md` 更新。
6. 可视化产物目录（不要提交用户隐私照片；只提交许可允许的公开测试图及输出）。
7. PR 描述必须列出真实运行证据、未完成项和明确限制。

## 9. 验收结论规则

- 所有必选项完成且所有回归通过：S1 PASS。
- Face/Pose 只有空接口、mock、静态 JSON 或单元测试：S1 FAIL。
- 只接入 Worker 但没有打包应用运行：S1 FAIL。
- 只有编译通过、没有真实照片输出：S1 FAIL。
- 依赖开发机全局 Python/联网下载才能工作：S1 FAIL。
- 模型许可证或权重来源不清楚：对应模型不得进入正式包，S1 不得宣称该能力已完成。
- 出现静默 fallback、结果串图、旧新双引擎长期共存：S1 FAIL。

**本阶段完成后停止，不得自动开始 S2。先提交 PR 和完整证据，等待人工验收。**
