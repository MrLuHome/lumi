# LUMI RETOUCH — 核心人像算法技术审计与替代方案研究

> 审计日期：2026-12-07
> 审计分支：`s1-perception-runtime`
> 审计范围：面部塑形、皮肤磨皮、祛痘祛斑、皮肤分割/人脸解析、统一处理管线及开源替代技术
> 原则：仅基于源码、实测数据与可核实的上游仓库/许可事实；不修改核心算法，不把理论可行写成已验证。

---

## 1. 当前算法真实实现情况

### 1.1 面部塑形（`src-tauri/src/face_reshape/`）

- **控制网格构建**（`face_mesh.rs:21-28, 196-323`）：
  - 以 `FACE_RINGS`（4 层同心椭圆环）+ `OUTER_RING`（固定外环）为基础骨架，叠加 `EYE_RINGS` / `NOSE_RINGS` / `MOUTH_RINGS` 局部环。
  - 若 `FaceFrame.dense` 存在，`push_dense_points`（`face_mesh.rs:164-195`）追加 MediaPipe 区域点，并用 `WELD_DISTANCE = 0.01`（眼距归一化单位）按保护优先级焊接邻近点。
  - 轮廓分析 `contour.rs:12` 仍标为 `CONTOUR_METHOD = "yunet5-bbox-contour"`，即五官/下颌线/颧骨锚点仍以 5 点 + 人脸框几何推导为主。
- **三角剖分与质量控制**（`triangulation.rs`、`quality.rs:22-39`）：
  - 使用 f64 Bowyer–Watson Delaunay 剖分生成三角网。
  - `quality::stabilize` 强制检查面积比 `MIN_AREA_RATIO = 0.52`、`MAX_AREA_RATIO = 1.80`、位移上限 `MAX_FACE_DISPLACEMENT_RATIO = 0.26` / `MAX_FEATURE_DISPLACEMENT_RATIO = 0.14` 及三角形翻转；超限时先对违规顶点做最多 10 轮 `0.75` 局部回退，仍不满足则对全局强度做 12 步二分搜索。
- **重采样与边界混合**（`warp.rs:1-30`、`boundary.rs:1-15`）：
  - 采用基于 Delaunay 三角形的**分片仿射反向映射**（目标三角形重心坐标光栅化 → 原图快照 `source` **双线性插值**采样）。
  - 通过 `AlphaRegion`（纯几何椭圆边界羽化）与原图混合写回，不依赖语义人脸分割。

### 1.2 皮肤磨皮（`src-tauri/src/ai_engine/retouch/`）

- **主编排**（`skin_engine.rs:57-220`）：
  1. `fusion::extract_roi` 将 `Image16`（`u16`）ROI 转为 `f32` `[0, 1]`。
  2. `texture_protect::build_texture_protection`（`texture_protect.rs:24-50`）基于 3×3 模糊亮度的局部梯度生成 `edge_keep` 权重，并与 `mask.alpha` 相乘得到 `process_w`。
  3. **第一重平滑 — 频率分离**（`skin_engine.rs:103-127`、`frequency.rs:20-70`）：对带 Halo 的 ROI 做 Guided Filter（`radius = (mw * 0.02).clamp(3, 96)`），可选在低频上做 `even_low` 盒式平滑，再按 `high_keep`（`0.10..0.95`）将高频回注到低频。
  4. **第二重平滑 — 多尺度双边网格**（`skin_engine.rs:129-141`、`bilateral_grid.rs:1-89`）：在频率分离重组后的 `rgb` 上，再执行 `levels = 1..3` 的空间×亮度分箱双边网格（Splat → 可分盒式模糊 → 归一化 → 三线性 Slice → 粗到细金字塔 Catmull-Rom 上采样融合 → 细节层 soft-threshold 回注）。
  5. **自适应衰减**（`skin_engine.rs:149-177`、`adaptive.rs`）：按局部粗糙度与区域（颈部/下颌线降权）将结果向原图 `orig_rgb` 线性回退。
  6. **过度平滑兜底恢复**（`skin_engine.rs:182-188`、`quality_gate.rs:1-50`）：比较 `orig_rgb` 与 `rgb` 的 3×3 高频能量比，对被过度抹平区域按 `24×24` 平滑后的 `recovery` 图还原最多 `50%` 差分。
  7. `fusion::fuse` 按 `process_w` 将 `f32` 写回 `Image16`（`u16`）。

### 1.3 祛痘祛斑（`src-tauri/src/ai_engine/retouch/blemish.rs`）

- **检测**：在皮肤 ROI 内计算 `r_large = (width * 0.075).clamp(10, 48)` 的盒均值作为大尺度亮度基底；用 `luma - box_mean(2)` 的 `MAD * 1.4826` 估计传感器噪声 `σ`；在皮肤置信图（`box_mean(alpha, 3)`）内筛选满足 `residual < -local_thresh` 且 `residual > local_dark_cut`（`dark_cut = -0.36` / 黑头 `-0.30`）的像素。
- **筛选**：8 邻域膨胀后 BFS 提取连通域，按 `min_area`（3 或 2）、`max_area`（皮肤 2% / 0.12%）、长宽比 `≤ 3.6`、填充率 `≥ 0.30`、包围盒跨度、平均残差过滤，并限制单 pass 修复面积 `≤ skin_pixels / 12`。
- **修复**：用皮肤置信度加权的大尺度 RGB 基底 `base_rgb[index]` 作为纯低频填充色（`strength = 0.80..0.95`），外围做 `2px` 距离场羽化。

### 1.4 皮肤分割与人脸解析（`skin_segmentation/`、`perception/face_parsing.rs`、`lip_exclusion.rs`）

- **基础分割**：MediaPipe Selfie Multiclass（`selfie_multiclass_256x256.onnx`，256×256 输入，6 类：`background / hair / body-skin / face-skin / clothes / others`），经 `ort`（CPU 默认 / CoreML 可选）推理，取 `body-skin + face-skin` 与几何五官保护相乘，再与 `geometry_alpha` 融合。
- **可选人脸分区细化**：若本地存在 `faceparser.onnx`（BiSeNet CelebAMask-HQ 19 类，512×512 输入，走 `tract-onnx` CPU），在 `refine_mask_with_face_parsing` 中生成二值 `0/1` 的 `skin` 与 `head` 掩膜进行乘法裁切（保留率 `< 35%` 时回退）。
- **唇部排除**：`lip_exclusion.rs` 用 5 点中的两嘴角构造几何旋转唇带 `LipBand`，在 `apply_face_retouch` 入口从 `SkinMask` 剔除。
- **已接入但尚未用于皮肤分割/塑形主逻辑的资产**：S1.3 已在主链路接入 MediaPipe Face Landmarker（478 点 + 52 blendshapes + 4×4 矩阵，`mediapipe-face`），但 `skin_segmentation` 和 `lip_exclusion` 仍主要依赖 `FaceGeometry`（5 点锚点）。

### 1.5 统一处理管线（`src-tauri/src/image_engine/pipeline.rs`）

- 统一 `Image16`（16-bit RGBA `Vec<u16>`）主链，执行顺序：
  `Repair (0.01)` → `SubjectMask (0.02)` → `Body (0.08)` → `Background (0.16)` → `Beauty [Blemish → LipExclusion → SkinEngine → Tone → Eyes → NeutralGray → Teeth] (0.24..0.50)` → `Relight (0.51)` → `Sky (0.53)` → `FaceReshape (0.52)` → `Grade (0.60)` → `Clarity (0.68)` → `Sharpness (0.76)` → `Grain (0.84)` → `Vignette (0.90)` → `ColorMatch (0.91)` → `LocalAdjust (0.92)` → `ArtifactScan (0.96)`。

---

## 2. 当前算法存在的问题（源码与测试证据）

### 2.1 面部塑形
1. **网格骨架仍受制于旧 5 点几何，稠密点与椭圆环叠加易引发局部网格挤压**：
   - `face_mesh.rs:204-287` 无条件先生成 `FACE_RINGS` / `EYE_RINGS` / `NOSE_RINGS` / `MOUTH_RINGS`，再叠加 `push_dense_points`，即使有 `WELD_DISTANCE = 0.01` 焊接，不同层环与稠密点交错仍会产生大量 `2px` 级狭长三角形（`v2_phase_c_reshape_tiers.rs:705` 注释与断言已证实 `damped_points > 0` 常态触发）。
2. **分片仿射 + 双线性采样导致局部画质软化**：
   - 仿射变换在三角形边界仅 $C^0$ 连续（导数不连续），且 `warp.rs` 使用双线性插值（低通效应明显），在大眼/瘦脸拉伸区会降低发丝与睫毛锐度。
3. **几何椭圆混合边界不感知真实发际线与耳部**：
   - `boundary.rs` 使用基于 `FaceGeometry` 的固定椭圆遮罩，侧脸或遮挡时可能把耳廓、前景发丝或颈部边缘带入形变。

### 2.2 皮肤磨皮
1. **存在明确的「双引擎重复平滑 + 先抹后还」冗余链路**：
   - `skin_engine.rs:107-140` 先跑完一遍 `FrequencySplit`（Guided Filter 模糊低频 + `high_keep` 重组），紧接着在同一份 `rgb` 上再跑一遍多尺度 `bilateral_grid_smooth`（且内部 `bilateral_grid.rs:61` 还有 `invert_strength_for_two_passes`），然后再用 `adaptive` 回混原图，再用 `quality_gate` 把被抹平的高频还原回原图。
   - **后果**：算力开销翻倍、调参耦合极深（`high_keep`、`detail_threshold`、`detail_keep_floor`、`adaptive`、`quality_gate` 五处共同决定最终强度），出现「某处改动需多处补偿斜率」的问题（`bilateral_grid.rs:36-40`、`skin_engine.rs:117-120` 注释均印证了这一点）。
2. **`frequency.rs` 与 `skin_engine.rs` 存在 Padding 上限失配隐患**：
   - `skin_engine.rs:103` 允许 `radius` 随分辨率放大到 `96`（`clamp(3, 96)`），而 `frequency.rs:27` `split` 的 `pad = (radius * 2 + 4).min(40)` 上限锁定为 `40`（注：主链 `split_planes` 需核对各自 pad，但独立调用 `frequency::split` 在大半径下已存在边界截断风险）。
3. **色彩空间与纹理保护分离**：
   - 双边网格与频率分离均在非线性 sRGB（0..1）RGB 三通道独立执行，未在 YCbCr/Lab 下将亮度平滑与色度平滑解耦，容易在强平滑时造成局部色度漂移或高反差斑驳。

### 2.3 祛痘祛斑
1. **无纹理合成能力，填充后易留平块痕迹**：
   - `blemish.rs:596-603` 直接用低频 `base_rgb[index]` 替换瑕疵像素，完全丢弃高频皮肤毛孔纹理；在大痘印或高纹理皮肤上会产生光滑「补丁感」。
2. **真实照片合成验收当前未达标**：
   - 在当前基线运行 `cargo test --test v2_phase_b_blemish_synthetic`，实测 3 张真实人像注入合成痘印后的平均改善率仅 **28.2%**（`good` 样本仅 **17.3%**），未达到该测试 `> 35%` 的验收阈值（主要受宽脸框参数变化与可选 `faceparser.onnx` 协同影响）。
3. **单维度亮度残差阈值难以稳定区分「深色痘印」与「雀斑/小痣」**：
   - 仅依赖 `luma - base_large` 与固定 `dark_cut` 截断，强光/暗光或深肤色下敏感度漂移；高密度雀斑图靠 `repair_budget = skin_pixels / 12` 硬截断，可能导致半脸雀斑被修、半脸保留的不一致现象。

### 2.4 皮肤分割与人脸解析
1. **`Selfie Multiclass` 分辨率过低且无五官细节类别**：
   - `256×256` 输入在整脸/半身图上边缘粗糙，且没有眉毛/眼睛/嘴唇/牙齿类别；单独使用必须依赖几何 `LipBand` 兜底，而 `lip_exclusion.rs:26-30` 明确承认侧脸/抬头/低头时几何唇带会偏移误伤。
2. **可选 `BiSeNet`（`faceparser.onnx`）存在法律与工程双重阻塞**：
   - 权重基于 **CelebAMask-HQ**（仅限非商业研究/教育），**不可商用**、不可随包分发；且当前仍走 `tract-onnx` CPU，输出为 `0/1` 硬二值掩膜而非软概率。
3. **已有的 MediaPipe 478 点稠密五官多边形尚未接入 `SkinMask`**：
   - S1.3 已将 478 点（含精确 `OuterLips`、`InnerLips`、`LeftEye`、`RightEye`、`LeftEyebrow`、`RightEyebrow`、`FaceOval`）接入 `FaceFrame.dense`，但 `lip_exclusion.rs` 与 `skin_segmentation` 仍在使用 5 点几何椭圆。

### 2.5 统一处理管线
1. **重复进出 `Image16 (u16)` 与多套局部色彩转换**：
   - `apply_face_retouch` 内部：`blemish` 读/写 `Image16` → `skin_engine` 转 `f32` 再写回 `Image16` → `tone` 逐像素 `u16 → f32 → CIELAB → f32 → u16` → `eyes` 再次 `u16 → CIELAB → u16` → `neutral_gray` 再次读写 `Image16`。虽未降到 8-bit，但存在多次 `u16` 舍入与重复内存拷贝/颜色空间往返。
2. **`Clarity` 与 `Sharpness` 未避让已磨皮皮肤**：
   - `pipeline.rs:441-451` 在磨皮和塑形之后对全图做 `unsharp_mask`，会直接把 `skin_engine` 刚平滑掉的毛孔噪点与双边网格残留边缘重新锐化放大，形成「磨皮与锐化互相抵消」。
3. **塑形后坐标与蒙版缓存错位**：
   - `FaceReshape` 在 `0.52` 变形了人脸像素，但 `0.91` 的 `ColorMatch`（`pipeline.rs:470`）若命中缓存或基于变形前 `faces` 构建 `build_skin_mask`，则保护蒙版与变形后的脸部轮廓存在空间错位。
4. **进度值单调性隐患**：
   - `pipeline.rs:377` 天空替换上报 `0.53`，紧接着 `pipeline.rs:411` 面部塑形上报 `0.52`（依赖 `MonotonicProgress` 内部钳制，语义顺序本身不协调）。

---

## 3. 开源替代技术清单与深度调研

> 以下项目均核实了源码结构、License、模型/依赖及本地可行性（部分已在本机 `upstream/` 编译实测）。

### 3.1 面部塑形替代方案

| 方案/项目 | 仓库 / 来源 | License | 最近维护与状态 | 算法原理与实际 I/O | 移植性 / 本地部署 |
|---|---|---|---|---|---|
| **GPUPixel `FaceReshapeFilter`** | `pixpark/gpupixel` (`src/filter/face_reshape_filter.cc`) | **Apache-2.0**（主体）；注：`mars-face-kit` 无许可，**必须剥离** | 活跃（v1.3.0）；已在本机 M4 编译并跑通离屏 FBO | GPU GLSL 局部曲线/径向挤压与拉伸（`curveWarp` 反向采样），输入 9 组关键点 + 大眼 2 组 | **可直接移植滤镜与 GLSL**（已在本机实测 1080p **3.85ms**、4K **10.57ms**），需用 MediaPipe 478 点替换 `mars-face-kit` |
| **Moving Least Squares (MLS)** | `mpizenberg/rust_mls` (`crates.io: moving-least-squares-image`)；`cuixing158/Moving-Least-Squares-Image-Deformation` | **MPL-2.0**（`rust_mls`）；**MIT**（MATLAB→C 方案） | `rust_mls` 纯 Rust 实现，支持 `rayon` 并行 | Schaefer 2006 刚性/相似/仿射移动最小二乘，输入控制点对 $(p_i, q_i)$，输出全局 $C^\infty$ 光滑反向位移场（可先在粗网格上求 MLS 再插值） | **极易移植**：无外部模型依赖，纯 CPU/GPU 可跑；彻底消除 Delaunay 三角翻转与狭长三角回退问题 |
| **ARAP Deformation** | `libigl/libigl` (`igl::arap`)；Rust `baby_shark` | **MPL-2.0**（`libigl` 核心）；MIT（`baby_shark`） | `libigl` 长期活跃维护 | Sorkine & Alexa 2007 局部刚性保持迭代求解（稀疏线性系统 $L p' = b$） | **需二次开发**：对几十个控制点的 2D 人脸局部变形属于大材小用，稀疏矩阵求解引入不必要复杂度与依赖（Eigen） |

### 3.2 皮肤磨皮替代方案

| 方案/项目 | 仓库 / 来源 | License | 最近维护与状态 | 算法原理与实际 I/O | 移植性 / 本地部署 |
|---|---|---|---|---|---|
| **GPUPixel 美颜磨皮链** | `pixpark/gpupixel` (`beauty_face_filter.cc` / `bilateral_filter.cc`) | **Apache-2.0**（衍生自 GPUImage） | 活跃；本机 M4 实测跑通 | GPU 双边滤波 + 高反差保留肤质融合 + 4 张 LUT 美白/红润，输入 RGBA 纹理 + 强度标量 | **可直接移植**：需与 LUMI 的 16-bit/ICC 色彩链及皮肤蒙版结合（在 `wgpu`/GL 离屏执行） |
| **OpenCV `photo` 保边滤波** | `opencv/opencv` (`edgePreservingFilter` / `detailEnhance`) | **Apache-2.0**（4.5.0+） | 工业级持续维护 | Domain Transform 递归滤波（$O(N)$ 复杂度，与滤波半径无关），输入/输出 8-bit/float 图像 | **参考算法即可**：Domain Transform 公式简洁，用纯 Rust 实现几十行即可，无需引入庞大 OpenCV C++ 依赖 |
| **Bilateral Skin Smoothing** | `drliuhuan/bilateral-skin-smoothing` | **Apache-2.0**（需注意版权占位符与商业算法逆向复原背景） | v0.1.0 Alpha；本机实测 27/27 上游测试通过 | 16-bit packed YCC + 12-bit 定点多尺度双边网格 | **仅参考公开数学结构**（Paris & Durand 2009），LUMI 已有 `bilateral_grid.rs`，不必重造，应简化移除重复的频率分离层 |
| **ABPN 学习型磨皮** | `aoguai/skin-retouching-onnxruntime`（封装阿里 ModelScope `cv_unet_skin_retouching_torch`） | 代码 MIT；**上游权重受 ModelScope/研究条款限制** | 社区 ONNX 封装 | 金字塔网络直接预测残差图（`retouch_generator.onnx` + `local_detection/inpainting.onnx`） | **不建议直接商用**：上游权重商用授权不清，且网络偏重，4K 需切块且易丢失原始肤色一致性 |
| **RapidRetouch** | 开源修图参考 | **AGPL-3.0** | — | — | ❌ **法律红线：AGPL-3.0 传染性极强，禁止移植或参考其具体代码进入闭源/商业桌面端** |

### 3.3 祛痘祛斑替代方案

| 方案/项目 | 仓库 / 来源 | License | 最近维护与状态 | 算法原理与实际 I/O | 移植性 / 本地部署 |
|---|---|---|---|---|---|
| **OpenCV `INPAINT_TELEA`** | `opencv/opencv` (`modules/photo/src/inpaint.cpp`) | **Apache-2.0** | 长期稳定 | Telea 2004 Fast Marching Method（按梯度方向加权从边界向内传播） | **纯数学易用 Rust 实现**；速度极快（毫秒级），但同样**不重建毛孔纹理**，仅适合 `≤ 4px` 微小斑点 |
| **频率分离 + Patch 纹理保留修复（工程标准方案）** | 经典图像处理（Criminisi/PatchMatch 思想 + 高低频分离） | 自研无许可风险 | — | 低频用皮肤基底/Telea 填平色斑，**高频从邻近健康皮肤 Patch 采样（或衰减保留）并做泊松/羽化融合** | **最适合 LUMI 现有 16-bit CPU 架构**：毫秒级、保留真实毛孔、无模型体积与许可风险 |
| **LaMa (`saic-mdal/lama`)** | `saic-mdal/lama` / `Carve/LaMa-ONNX` | **Apache-2.0** | 成熟稳定 | Fast Fourier Convolutions（FFC）大感受野修补，ONNX 约 **200–350MB** FP32，固定输入（如 `512×512`） | **不适合自动祛痘**：CPU 推理约 **2–25 秒/图**，过重；但非常适合作为「手动去路人/大面积修复图层（`repair_layers`）」的可选 AI 增强后端 |

### 3.4 皮肤分割与人脸解析替代方案

| 模型 / 项目 | 仓库 / 来源 | 代码许可 | 权重 / 训练数据许可 | 模型大小与速度（本地） | 商业可用性结论 |
|---|---|---|---|---|---|
| **MediaPipe Face Landmarker（已随包）** | `google-ai-edge/mediapipe` | **Apache-2.0** | **Apache-2.0**（`face_landmarker.task`） | **3.76 MB**；本机 CPU **6.15–6.24 ms** | ✅ **可商用**；478 点可直接构造精确的眼/眉/唇/脸缘多边形掩膜，零额外体积 |
| **MediaPipe Selfie Multiclass（已随包）** | `google-ai-edge/mediapipe` | **Apache-2.0** | Apache-2.0（训练数据未披露，`Unverified`） | **~16 MB**（ONNX）；ORT CPU **23.2 ms** | ⚠️ **已随包并如实披露**；适合大类（头发/皮肤/衣服/背景）粗先验 |
| **MODNet** | `ZHKKKe/MODNet` | **Apache-2.0** | **Apache-2.0** | ONNX **~25 MB**；CPU `512×512` 约 **150–300 ms** | ✅ **可商用**；适合轻量级人像前景抠图/主体蒙版，**不提供五官/皮肤分类** |
| **BiRefNet (`portrait` 变体)** | `ZhengPeng7/BiRefNet` | **MIT** | MIT（`portrait` 用 P3M-10k MIT + TR-humans Apache-2.0；`general` 用 DIS5K **非商用**） | `general` ONNX **928 MB**（15.5–18.7s CPU，RSS 7.2GB）；`lite` 约 177 MB | ⚠️ **仅限可选下载的「人物精细抠图」**（且应选 `portrait`/`lite` 避开 DIS5K），不适合实时人像磨皮 |
| **BiSeNet (`face-parsing.PyTorch`)** | `zllrunning/face-parsing.PyTorch` | **MIT** | **CelebAMask-HQ（明确非商用）** | ~50 MB | ❌ **不可商用 / 不可随包**，仅可作用户自备本地可选增强 |
| **SegFormer Face Parsing** | `nvidia/segformer` / HF 社区权重 | NVIDIA Source Code License | **非商用研究/评估限制** + CelebAMask-HQ | ~15–100 MB | ❌ **不可商用** |

---

## 4. 各技术优劣对比（9 维度评估）

| 维度 | 现行 Delaunay + 双线性 | **MLS + Bicubic/Lanczos（推荐 CPU/GPU）** | GPUPixel 滤镜链（GPU） | 现行双引擎磨皮（Freq+Grid） | **单核 YCbCr 频率分离/双边网格** | 现行纯色填充祛痘 | **低频修复+邻域高频纹理移植** |
|---|---|---|---|---|---|---|---|
| **1. 实际修图效果** | 易因三角回退产生档位压制 | 形变自然顺滑、无三角折痕 | 实时流畅，风格偏商业美颜 | 易反复抵消，强档偏平 | 层次清晰、肤色与细节分离 | 易留光滑色块平斑 | 色斑消除且毛孔连续 |
| **2. 纹理保留能力** | 双线性采样轻微糊化边缘 | Bicubic/Lanczos 锐度保持极佳 | 双边滤波器固定半径易糊细纹 | 依赖后置 `quality_gate` 挽救 | 原生保纹理，无需后置补救 | 填充区高频归零 | 从健康邻域移植真实毛孔 |
| **3. 自然程度** | 几何椭圆边界易露馅 | $C^\infty$ 光滑场 + 478 点语义边界 | 偏强美颜风格，需重调参数 | 局部有平块/过渡不均风险 | 专业商业修图质感 | 中小痘可接受，大痘假面 | 接近手工中性灰+修补质感 |
| **4. 伪影控制** | 狭长三角易翻转，靠质量门强拦 | 无三角翻转、无网格折痕 | FBO 边界需处理 | 曾反复出现接缝/块状问题 | 单 pass 稳定，无叠加伪影 | 无硬边但有平滑补丁感 | 泊松/羽化 + 纹理匹配无接缝 |
| **5. 处理速度** | 较快（几十 ms） | 粗网格 MLS + 重采样（几十 ms） | **极快（3.8–10.6 ms）** | 偏慢（两套重滤波全跑） | **提速 ~2×**（砍掉重复滤波） | 极快（< 10 ms） | 快（10–30 ms） |
| **6. 内存占用** | 低 | 低（仅需低分位移场） | 需显存 + 纹理回传 | 偏高（多份 ROI 浮点拷贝） | 显著降低（单份 `f32` ROI） | 低 | 低 |
| **7. 本地部署能力** | 纯 Rust CPU，零依赖 | 纯 Rust CPU / `wgpu` 均可 | 需维护 C++ GL/Metal 桥接 | 纯 Rust CPU | 纯 Rust CPU / `wgpu` | 纯 Rust CPU | 纯 Rust CPU |
| **8. 商业许可证** | 自研无风险 | **MIT / Apache-2.0 / 自研极简** | **Apache-2.0**（剥离 mars 后） | 自研无风险 | 自研无风险 | 自研无风险 | 自研无风险 |
| **9. 工程维护成本** | 高（三角质量门+焊接补丁多） | **低**（公式简洁、无网格拓扑） | 中高（跨 C++/GL/Metal FFI） | **极高**（5 个耦合模块互相拉扯） | **低**（单一职责清晰） | 中（阈值调参脆弱） | 中（清晰可测） |

---

## 5. License 审查结论

| 类别 | 组件 / 项目 | 许可结论 | 商业使用与分发规则 |
|---|---|---|---|
| **完全商业友好** | MediaPipe Face/Pose Landmarker、GPUPixel 主体（剥离 mars/MNN 后）、OpenCV Telea/DomainTransform 算法思想、ONNX Runtime / `ort`、LaMa、MODNet | **Apache-2.0 / MIT** | 可闭源商用与随包分发；须在 `THIRD_PARTY_LICENSES.md` 保留版权声明、LICENSE 文本及修改说明 |
| **弱传染/可控** | `rust_mls` / `libigl` 核心 | **MPL-2.0** | 可用于闭源商用应用；若修改 MPL-2.0 源码文件，须公开这些被修改文件本身的源码（若完全用 Rust 独立实现 Schaefer MLS 论文公式则无 MPL 义务） |
| **有训练数据前提** | MediaPipe Selfie Multiclass（`Unverified`）、BiRefNet-general（DIS5K 非商用）、BiRefNet-portrait（P3M-10k MIT + TR-humans Apache-2.0） | 代码 MIT/Apache-2.0，数据链各异 | Selfie Multiclass 已随包且在清单如实标注；若后续引入 BiRefNet，**应优先使用 `portrait` 或 `lite` 并避免默认随包 `general`** |
| **禁止随包/商用** | BiSeNet `faceparser.onnx`（CelebAMask-HQ）、SegFormer 权重、GPUPixel `mars-face-kit`、ABPN/ModelScope 权重 | **非商用 / 无许可** | 严禁随安装包分发或作为默认商业能力；`faceparser.onnx` 仅保持用户自备可选状态 |
| **绝对禁止** | **RapidRetouch** | **AGPL-3.0** | 强传染性协议，严禁移植或参考代码进入商业桌面端 |

---

## 6. 推荐技术架构（适合 LUMI 本地 16-bit 桌面端）

围绕 LUMI **16-bit RGBA 统一渲染管线**、**Apple Silicon / 跨平台桌面本地运行**与**商业合规**原则，推荐如下目标架构：

1. **统一感知层（Perception Layer — 已在 S1 打通主体）**：
   - **人脸几何**：全面使用 **MediaPipe Face Landmarker（478 点 + 52 blendshapes + 变换矩阵）**。
   - **语义皮肤与五官保护**：用 **478 点官方拓扑多边形**（`OuterLips / InnerLips / LeftEye / RightEye / LeftEyebrow / RightEyebrow / FaceOval`）生成精确到像素的连续软羽化五官排除掩膜，**直接取代几何椭圆与 `LipBand`**；与 **Selfie Multiclass** 6 类概率图融合形成高质量 `SkinMask`。
   - **人体/前景（按需）**：姿态用 **MediaPipe Pose Landmarker（33 点 + 门控）**；轻量前景分割可评估 **MODNet（Apache-2.0，25MB）**，高精度精细抠图作为用户按需下载的 **BiRefNet-portrait + Guided Filter 边缘细化**。

2. **面部塑形（Face Reshape — MLS 刚性/相似变形 + 高阶重采样）**：
   - 用 **Schaefer Moving Least Squares（MLS，Similarity/Rigid 模式）** 替代 `FACE_RINGS + Bowyer–Watson Delaunay`：
     - 基于 MediaPipe **478 点**（`FACE_OVAL`、眼眶、鼻翼、唇廓）与外围固定边界点构造控制点对 $(p_i, q_i)$。
     - 在低分辨率位移网格（如人脸 ROI 的 $1/4$ 分辨率或 $64\times 64$ 网格）上计算光滑 MLS 位移场，再插值到全分辨率执行 **Catmull-Rom / Bicubic** 反向重采样。
     - 蒙版边界结合 `FaceOval` + `Selfie` 头发/背景概率，彻底消除三角翻转与背景拉扯。

3. **皮肤磨皮（Skin Retouch — 统一 `f32` ROI + 单核 YCbCr 频率分离/双边滤波）**：
   - 合并冗余的「频率分离 + 双边网格 + 自适应衰减 + 纹理恢复」四重叠加，收敛为**单 pass 色彩与高频解耦管线**：
     - 在皮肤 ROI 内一次性转入 **`f32` YCbCr（或 Lab）**；
     - **低频层**：对 Y（亮度）做单尺度/双尺度保边平滑（Domain Transform 或优化后的双边网格）消除粗糙块斑与光影不均；对 Cb/Cr 做更大半径平滑消除泛红/暗沉/肤色不均（`tone_even` 顺带统一在此层完成！）；
     - **高频层**：提取局部高频细节，结合**局部粗糙度自适应阈值**（大振幅瑕疵衰减，微振幅毛孔纹理高比例保留），直接写回并按统一 `SkinMask` 融合，**最后在全局锐化阶段（`Clarity`/`Sharpness`）乘以 `1 - skin_protect` 避免把平滑区重新锐化**。

4. **祛痘祛斑（Blemish Removal — 高低频分离 + 邻域健康皮肤纹理移植）**：
   - **检测**：保留大尺度基底残差 + 连通域筛选（增加局部色度/边缘陡峭度特征以更好区分黑痣与红肿痘印）。
   - **修复**：低频用皮肤基底/Telea FMM 平滑填充，**高频从最近邻健康皮肤块采集并移植毛孔纹理**，消除「光滑补丁感」。
   - （可选进阶）大面积手动 `repair_layers` 可选引入 **LaMa ONNX（Apache-2.0）**。

5. **统一管线执行顺序优化**：
   - `Repair` → `SubjectMask & Body` → `Background` → `Beauty（单次 f32 ROI 内完成：祛痘 → 磨皮/匀肤色 → 眼周/牙齿）` → `FaceReshape（MLS）` → **重新对齐/更新人脸坐标后**再执行 `Relight / ColorMatch` → `Grade` → `Clarity / Sharpness（带皮肤保护衰减）` → `Grain / Vignette`。

---

## 7. 保留模块清单

| 模块路径 | 保留原因 |
|---|---|
| `src-tauri/src/image_engine/buffer.rs` (`Image16`) & `color_management/` | 16-bit RGBA 与 ICC 色彩管理基石，已通过全套恒等与一致性测试 |
| `src-tauri/src/ai_engine/perception_worker/` & `face_intelligence/providers/mediapipe*.rs` | S1 已验证的 MediaPipe 478 点 + 33 点 Pose 隔离运行时（Apache-2.0，6–7ms 级别） |
| `src-tauri/src/ai_engine/inference/ort_backend.rs` | 统一 ONNX Runtime（CPU + 可选 CoreML EP），已替换旧 `tract` Selfie 路径 |
| `src-tauri/src/ai_engine/skin_segmentation/onnx.rs` | Selfie Multiclass 6 类推理入口，可作为皮肤与头发/衣物粗先验继续复用 |
| `src-tauri/src/ai_engine/retouch/lab.rs`, `eyes.rs`, `teeth.rs`, `quality.rs` | 色彩空间工具、独立眼周/牙齿逻辑及结构质量指标评估可继续复用 |
| `src-tauri/src/ai_engine/body/pose.rs` (`MediaPipePoseProvider`) | S1.4 刚建立的强类型 33 点 Pose 与置信度门控 |

---

## 8. 替换模块清单

| 原模块 | 替换方案 | 预期收益 |
|---|---|---|
| `face_reshape/face_mesh.rs`, `triangulation.rs`, `quality.rs`, `warp.rs` | **478 点驱动的 Schaefer MLS 变形 + Bicubic/Catmull-Rom 重采样** | 彻底消除三角翻转与局部降权倒挂，形变 $C^\infty$ 光滑且画质更锐利 |
| `face_reshape/contour.rs` (`yunet5-bbox-contour`) | **MediaPipe 478 点语义拓扑轮廓**（`FACE_OVAL`、眼/鼻/唇真实边界） | 侧脸/仰俯角轮廓精度本质提升，告别 5 点框级猜测 |
| `ai_engine/retouch/lip_exclusion.rs`（5 点 `LipBand`） | **478 点 `OuterLips` / `InnerLips` 语义多边形软掩膜** | 零额外模型即可实现像素级精准护唇 |
| `ai_engine/retouch/skin_engine.rs` + `frequency.rs` + `bilateral_grid.rs` 双重滤波架构 | **单 pass `f32` YCbCr 保边滤波 + 统一高低频纹理保留**（合并 `tone_even`） | 消除重复平滑与 5 层耦合调参，速度翻倍且避免反复 `Image16` 转换 |
| `ai_engine/retouch/blemish.rs` 纯低频 `base_rgb` 填充 | **低频 Telea/基底填充 + 邻域健康皮肤高频纹理移植** | 解决高纹理皮肤修完后留下的光滑补丁感，并修复 `v2_phase_b` 改善率不足 |
| `image_engine/pipeline.rs`（`Clarity`/`Sharpness` 全图锐化、`ColorMatch` 用旧人脸框） | **锐化加皮肤保护衰减 + 塑形后更新人脸/蒙版几何** | 防止磨皮成果被锐化抵消，消除塑形与追色蒙版错位 |

---

## 9. 删除模块清单（待新方案验收后同批清理）

| 待删除模块 | 删除条件与理由 |
|---|---|
| `src-tauri/src/ai/face.rs`, `model.rs`, `postprocess.rs` 及 `resources/models/yunet/` | 全量集成测试迁至 MediaPipe 478 点后，彻底移除遗留 YuNet 与 `tract-onnx` 依赖 |
| `src-tauri/src/ai_engine/inference/cpu_tract.rs` | 当不再加载 YuNet 及 `tract` 跑可选 `faceparser` 时，可完全下线 `tract-onnx` 减少编译体积 |
| `src-tauri/src/ai_engine/retouch/quality_gate.rs`（兜底纹理恢复） | 改为单核原生保纹理频分方案后，「先抹平再恢复 50%」的补丁逻辑不再需要 |
| `src-tauri/src/face_reshape/triangulation.rs`, `face_reshape/contour.rs` | 被 MLS 变形与 478 点语义轮廓直接替代后同批删除 |
| `src-tauri/src/ai_engine/retouch/lip_exclusion.rs` | 被 478 点精确唇部多边形掩膜替代后删除 |

---

## 10. 分阶段迁移方案

### Phase A：感知与蒙版基座统一（低风险、立竿见影）
1. 在 `skin_segmentation` 中接入 `FaceFrame.dense`（MediaPipe 478 点）的眼/眉/唇/脸缘多边形掩膜，替代几何 `LipBand` 与粗椭圆五官保护。
2. 修复 `pipeline.rs` 中 `Clarity`/`Sharpness` 对已磨皮皮肤的反向锐化（注入皮肤保护衰减），并修正 `FaceReshape` 后人脸几何对齐。
3. **验收**：现有全部单测、预览/导出一致性测试通过，唇部与眼周高频零泄漏。

### Phase B：祛痘算法升级（独立模块替换）
1. 在 `blemish.rs` 保留现有大尺度检测与连通域管线，将 `base_rgb` 纯色填充升级为「低频基底/Telea + 邻域健康皮肤高频纹理移植」。
2. 优化痣/雀斑保护特征（引入色度与边缘梯度特征）。
3. **验收**：`tests/beauty.rs`、`tests/slim_items.rs` 及 `tests/v2_phase_b_blemish_synthetic.rs` 全部通过（合成痘印改善率显著高于 35%，且毛孔纹理连续）。

### Phase C：磨皮内核收敛（单 pass YCbCr 保边频率分离）
1. 将 `skin_engine.rs` 从「Guided Filter 频率分离 + 双边网格 + 自适应 + 纹理恢复」收敛为单 pass `f32` YCbCr 高低频解耦引擎，统一处理磨皮与匀肤色（`tone_even`）。
2. 验证 1600px 预览与 40MP 导出的一致性及耗时（预期耗时减半）。
3. **验收**：`skin_v3_*`、纹理保留率、跨分辨率一致性及 16-bit 精度测试全绿。

### Phase D：面部塑形替换为 MLS + 高阶重采样
1. 基于 MediaPipe 478 点实现 Schaefer MLS（Similarity/Rigid）低分辨率位移场求解 + Bicubic/Catmull-Rom 反向重采样。
2. 替换 `face_reshape` 中的 `FACE_RINGS` 与 Bowyer–Watson Delaunay 网格管线；并同步清理 `YunNet`、`tract-onnx` 遗留测试与模型文件。
3. **验收**：`v2_phase_c_reshape_tiers.rs`、`g16_real_slim_acceptance.rs` 全绿，侧脸/大眼/瘦脸无三角折痕与背景弯曲，完成真人视觉盲评。
