# 阶段 1 · AI 人像感知引擎（审计 + 实现 + 真实照片验收）

> 对应任务书 m07797《核心引擎优先与产品精简重构》阶段 1：
> 「AI 人像感知引擎：准确识别人脸、五官、皮肤、头发、人体、背景」。
>
> 本阶段只做感知（区域/结构），不做磨皮/瘦脸/瘦身效果。所有数据可复跑，
> 未达到的能力一律标注「未接入」，不拿几何椭圆冒充语义分割。

## 1. 现有感知能力盘点（以代码与实测为准）

| 能力 | 实现 | 真实状态 | 证据 |
| --- | --- | --- | --- |
| 人脸检测 | YuNet 2023mar（`src-tauri/src/ai/face.rs`，MIT，228KB 随包） | ✅ 真实推理，多人可检 | 本轮 8 张真实素材共检出 21 张脸 |
| 五官位置 | YuNet 5 点：双眼、鼻尖、双嘴角（`FacePoint`） | ✅ 真实推理，**只有 5 点** | 几何合理性 21/21（见 §4） |
| 五官区域（几何） | `FaceGeometry` → 眼/眉/嘴/鼻保护椭圆（`src-tauri/src/ai_engine/skin_segmentation/mod.rs:351-388`） | ⚠️ 几何分区，不是逐像素语义 | 用于保护，不能声称五官已分割 |
| 皮肤/头发/衣服/背景（单脸） | MediaPipe Selfie Multiclass 256×256（Apache-2.0，16.4MB 随包，训练数据待核验） | ✅ 真实推理，`Perception::parse` + 缓存 | `ai_engine/perception/human_parsing.rs` |
| 皮肤/头发/衣服/背景（整图） | **本轮新增**：同一模型整图输入 | ✅ 真实推理（粗粒度） | 见 §3、§4 |
| 人体（人物）近似 | **本轮新增**：`FullParsing::person()` = 1 − p(background) | ⚠️ 近似，不是精确抠图 | 见 §4；非人物场景人体覆盖 = 0（正确） |
| 稠密关键点（478） | — | ❌ 未接入 | 需要 Face Landmarker/InsightFace 系权重（许可+网络待决） |
| 五官语义解析（眼睑/睫毛/唇纹） | — | ❌ 未接入 | 需要 BiSeNet/SCHP 类权重（许可+网络待决） |
| 人体姿态 | — | ❌ 未接入 | 需要 RTMPose 等权重 |
| 精确整图人物/前景分割 | — | ❌ 未接入 | 需要 BiRefNet 类权重；当前只有上面的粗粒度近似 |

## 2. 本轮实现的感知出口

### 2.1 整图六类解析（新增）

- `src-tauri/src/ai_engine/skin_segmentation/onnx.rs`
  - 抽出 `build_square_crop`（与单脸裁剪共用同一预处理口径）；
  - 新增 `pub fn infer_full(image: &Image16) -> AppResult<RawParsing>`：
    以图像中心、边长 = 长边的正方形裁剪 → 256×256 → 同一模型 → 六类概率。
- `src-tauri/src/ai_engine/perception/full_parsing.rs`（新增，已导出）
  - `pub const FULL_PARSE_MAX_EDGE: u32 = 1024`（先等比缩小再解析，控制内存）；
  - `pub struct FullParsing { width, height, face_skin, body_skin, hair, clothes, background, others, confidence }`；
  - `skin()`（face+body 求和）、`person()`（1−background）、`coverage_report()`、`resampled_to(width,height)`；
  - `pub fn parse_full_image(image: &Image16) -> AppResult<FullParsing>`。
- 出口注册：`src-tauri/src/ai_engine/perception/mod.rs`（`pub use full_parsing::{parse_full_image, FullParsing, FULL_PARSE_MAX_EDGE}`）。

### 2.2 单元测试（`cargo test --lib`）

`full_parsing.rs` 内 5 条：两类皮肤求和、人体=背景补集、覆盖率与蒙版一致、
重采样尺寸/值域/左右两半均值保持、空图像拒绝。

## 3. 集成验收（真实照片）

`src-tauri/tests/perception_full_parsing.rs`（3 条测试）：

1. `portrait_full_parsing_is_normalized_deterministic_and_separates_person_from_background`
   - 3 张真实照片：六类概率逐像素和 = 1（±0.02）、同图两次解析逐值一致、
     背景覆盖 ∈ (0.02, 0.999)、人体覆盖 > 0.02、脸框内皮肤概率 > 背景且 > 0.20；
   - 生成 4 联取证图（原图 | 人体 | 头发 | 皮肤）：`docs/assets/ai_engine/stage1/*.png`。
2. `small_image_is_parsed_at_native_resolution`：320×240 小图按原生分辨率解析，
   不强行放大；重采样到 800×600 后尺寸/值域正确。
3. `stage1_perception_coverage_summary_on_real_photo_set`：8 张真实素材（人像特写 /
   生活场景 / 多人街景 / 无人杂物），汇总人脸数、5 点几何合理率、六类覆盖、
   脸框内皮肤/背景对比；结果写入
   `docs/assets/ai_engine/stage1/perception_summary.txt`。
   断言：解析成功 8/8、含人脸素材 ≥3、人脸总数 ≥5、关键点几何合理率 ≥90%、
   脸框内皮肤概率>背景的样本 ≥80%。

## 4. 实测数据（debug 构建，2026-12-02）

| 素材 | 解析尺寸 | 人脸 | 5点合理 | 皮肤 | 头发 | 衣服 | 背景 | 人体 | 脸框内皮肤/背景 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ai-suite/bearded_man_01 | 1024×683 | 1 | 1/1 | 0.193 | 0.080 | 0.083 | 0.585 | 0.415 | 0.583 / 0.016 |
| ai-suite/passerby_street_01 | 1024×683 | 15 | 15/15 | 0.014 | 0.039 | 0.313 | 0.561 | 0.439 | 0.207 / 0.019 |
| ai-suite/teeth_smile_01 | 703×1024 | 1 | 1/1 | 0.068 | 0.026 | 0.537 | 0.354 | 0.646 | 0.921 / 0.017 |
| ai-suite/clutter_object_01 | 1024×685 | 0 | — | 0.000 | 0.000 | 0.000 | 1.000 | 0.000 | — |
| skin-v3/normal-frontal-01 | 683×1024 | 1 | 1/1 | 0.354 | 0.078 | 0.246 | 0.314 | 0.686 | 0.933 / 0.017 |
| skin-v3/acne-side-02（2026-12-02 复核：该图人脸检测为毛发/耳区误检，见阶段 2 报告 §9） | 1024×768 | 1 | 1/1 | 0.634 | 0.082 | 0.151 | 0.114 | 0.886 | 0.815 / 0.017 |
| skin-v3/glasses-frontal-11 | 1024×1024 | 1 | 1/1 | 0.359 | 0.429 | 0.045 | 0.106 | 0.894 | 0.838 / 0.017 |
| skin-v3/lowlight-profile-12 | 680×1024 | 1 | 1/1 | 0.291 | 0.209 | 0.205 | 0.209 | 0.791 | 0.927 / 0.018 |

汇总：解析成功 **8/8**；含人脸素材 **7/8**；人脸 **21** 张、5 点几何合理 **21/21**；
脸框内皮肤 > 背景 **7/7**；每张整图解析耗时 **5.2–6.9 秒（debug）**。

## 5. 诚实边界（阶段 2–4 必须遵守）

1. **五官**：当前只有 5 点 + 几何椭圆，能定位眼/鼻/嘴的大致区域与保护带，
   **不能**区分眼睑、睫毛、唇纹、鼻翼；阶段 3 瘦脸只能依赖 5 点与几何带。
2. **整图人体**：`person()` 是自拍分割模型的非背景概率，多人/小人物/非人场景
   不可靠；`clutter_object_01` 上人体覆盖 0（正确地没有虚构人），
   但 `passerby_street_01` 的皮肤覆盖仅 0.014（远处人物太小，模型看不见）。
   阶段 4 瘦身只能把 `person()` 当**弱先验 + 用户可手绘修正**，不得声称自动抠图。
3. **性能**：debug 下整图解析 5–7s（六类蒙版逐像素标记 + 1024 长边缩小），
   目前**不在渲染管线里**；阶段 2/4 接入前必须做内容指纹缓存并在 release 下测时，
   不允许每帧重跑。
4. **未接入候选模型**：InsightFace（稠密关键点）、BiSeNet/SCHP（五官语义）、
   RTMPose（姿态）、BiRefNet（精确前景）都因**权重许可待核验 + 本机网络不可靠**
   （GitHub raw 时通时断、HF 长期超时）未引入。按任务书要求，需用户拍板
   许可证口径后，再按「下载→SHA256→随包/按需下载→许可登记」流程接入。

## 6. 阶段 1 验收结论

- 已交付：人脸检测、5 点五官位置（几何合理）、单脸六类解析（已有）、
  整图六类解析（新增）、人体/背景近似（新增）、可复跑的真实照片证据。
- 未交付（如实）：稠密关键点、五官逐像素语义、精确人体分割、姿态。
  这四项都依赖未获许可/未下载的第三方权重，不在「无新模型」约束内硬做。
- 阶段 2（磨皮）可基于：单脸 `Parsing` 皮肤/头发/衣服/背景通道 +
  `build_skin_mask` 的 ROI 蒙版 + `FullParsing` 的整图非皮肤保护做质量对照；
  阶段 4（瘦身）可基于 `FullParsing::person()` 弱先验 + 手绘修正。

## 7. 复跑命令

```bash
cd src-tauri
cargo test --lib ai_engine::perception::full_parsing
cargo test --test perception_full_parsing -- --nocapture   # 约 3 分钟（debug）
```

产物（gitignore，不入库）：`docs/assets/ai_engine/stage1/`。

## 6. 可选增强模型（本地使用，不随版本库分发）

> 2026-12-02 产品决定：**模型许可不再作为「本地可用」的前置门槛**（用户明确：本地能用就行）。
> 引入的模型仍需在文档里如实记录来源与许可限制；随包内置的模型仍走 `model_license_guard` 校验，
> 可选模型不入版本库、缺失时引擎自动降级，不改变默认行为。

| 模型 | 文件 | 体积 | SHA256 | 契约（tract 实测） | 状态 |
| --- | --- | --- | --- | --- | --- |
| BiSeNet 人脸分区解析（CelebAMask-HQ 19 类） | `src-tauri/resources/models/face_parser/faceparser.onnx` | 53,201,152 B | `345f7ced4e64f7fe68a913ad717e23d971b37cb68b41f6b9a0b7124bac0740ee` | 单输入 `[1,3,512,512]` F32；3 个输出 `[1,19,512,512]`（out/out16/out32） | **已接入** `perception::face_parsing`（可选，缺失自动跳过）；真实照片验收 `tests/face_parsing_real.rs` |
| MODNet 抠图（Apache-2.0） | `onnx/model.onnx`（Xenova/modnet，25.9MB） | — | — | tract 类型推导失败（`Resize_228`），当前运行时无法加载 | 暂不采用 |

下载：`./scripts/download_optional_models.sh`（可通过 `HTTPS_PROXY` 走代理）。
来源：<https://huggingface.co/bluefoxcreation/Face_parsing_onnx>（BiSeNet face parsing 的 ONNX 导出）。
接入计划：`perception::face_parsing` 输出人脸内 skin / hair / lips / mouth / eyes / brows / neck / cloth 分区，
优先用于磨皮蒙版（替换当前「6 类整图 + 几何五官椭圆」的近似蒙版）、唇部排除与牙齿定位。
### 6.1 人脸分区解析已接入（模块级，尚未替换默认蒙版）

- 代码：`src-tauri/src/ai_engine/perception/face_parsing.rs`
  - `available()` 只做文件存在性判断（不加载）；`parse_face(image, face_frame)` 按人脸框 1.25× 正方形裁剪 → 512² → ImageNet 归一化 → tract 推理 → 取第 1 个输出 `[1,19,512,512]` argmax → 合并出 `skin / hair / lips / mouth_inner / eyes / brows / head` 七张掩膜（原图坐标，`Mask` 约定）。
  - 类别顺序按 CelebAMask-HQ 19 类（**曾按经验写成错误顺序，实测可视化后逐类核对修正**：0 背景、1 皮肤、2/3 左右眉、4/5 左右眼、6 眼镜、7/8/9 左右耳/耳环、10 鼻、11 嘴内、12/13 上下唇、14/15 颈、16 衣服、17 头发、18 帽子）。
  - 单测保证类号布局；模型缺失或推理失败返回 `Ok(None)`，调用方回退旧蒙版。
- 真实照片验收 `src-tauri/tests/face_parsing_real.rs`（`cargo test --test face_parsing_real`）：
  - `acne-side-02`：ROI 633×659，皮肤 61.3%、头发 25.9%、唇 0.6%、嘴内 0.5%（confidence 1.000，**debug 8.0s**）；
  - `teeth_smile_01`：ROI 526×526，皮肤 32.2%、头发 16.0%、眉毛 0.9%、眼睛 0.4%、唇 0.9%、嘴内 0.4%（debug 6.5s）。
  - 可视化：`docs/assets/ai_engine/stage1/faceparsing_*.png`（左原图 / 右分区色块），人眼核对：发际线、眉毛、眼睛、上下唇、嘴内、颈部均分区正确，明显细于现有 6 类整图解析。
- 缓存：`parse_face_cached(image, face)` 按「图像尺寸 + ROI 跨步采样 FNV 指纹 + 量化人脸几何」缓存到 96MB LRU（`cache_stats()/clear_cache()`），实测同图同脸第二次调用 **0ms**、两条目占 19.4MB（`tests/face_parsing_real.rs`）。缓存本身不解决首次推理的 6–8s（debug），release 实测后决定是否常驻。
- 尚未接入默认蒙版：接入需要重跑全部磨皮/牙齿真实照片基线。下一轮做接入与 A/B 对比（新区块蒙版 vs 旧 6 类+几何椭圆，看发际线/唇缘误差与伪影），再决定是否替换 `skin_segmentation::build_skin_mask` 的近似路径。
