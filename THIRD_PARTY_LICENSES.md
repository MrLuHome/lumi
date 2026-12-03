# 第三方资产授权清单

本项目使用的所有非自研资产（代码依赖、模型代码、模型权重、数据集与测试素材）的授权登记表，用于在开发与分发前快速核对法律风险。

- 登记日期：2026-12-03（对齐当前精简版：主界面只保留「一键精修 / 手动调整」与「文件」菜单基础能力）
- 机器可读的随包模型登记以 `src-tauri/src/ai_engine/model_registry/builtin.rs` 为准；四字段许可结论以 `docs/MODEL_LICENSE_REGISTER.md` 为准。本文件是清单与口径说明。

## 更新规则

以下任一情况发生时，必须在同一次提交中同步登记到对应表格：

- 新增、升级或移除代码依赖（含间接依赖中引入的强传染性许可）
- 引入模型代码（训练/推理/数据处理脚本、CUDA 算子、第三方仓库 vendored 代码）
- 下载或引用模型权重（含微调产物、量化版本、LoRA 等衍生权重）
- 使用数据集或测试素材（训练、微调、评测、演示）

每条记录需填写完整，不确定的字段写「待确认」并在备注中说明，不要留空或凭印象填写。许可证名称以实际 LICENSE 文件为准，不以 README 描述为准。

## 1. 代码依赖

### 1.1 随包运行时依赖（进入 `.app` / `.dmg`）

| 名称 | 版本或 commit | 来源链接 | 许可证 | 是否允许商用 | 分发/再分发方式 | 备注 |
| --- | --- | --- | --- | --- | --- | --- |
| Tauri | 2.x | https://github.com/tauri-apps/tauri | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | 保留版权与许可证声明 |
| @tauri-apps/api | 2.12.x | https://github.com/tauri-apps/tauri | MIT OR Apache-2.0 | 是 | 打包进前端资源 | 前端 IPC 调用层 |
| React / React DOM | 19.3.x | https://github.com/facebook/react | MIT | 是 | 打包进前端资源 | 保留版权声明 |
| zustand | 5.1.x | https://github.com/pmndrs/zustand | MIT | 是 | 打包进前端资源 | — |
| lucide-react | 1.76.x | https://github.com/lucide-icons/lucide | ISC | 是 | 打包进前端资源 | 保留 ISC 声明 |
| image | 0.25.x | https://github.com/image-rs/image | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | 解码/编码 JPG/PNG/WebP/TIFF；传递依赖保持同许可族 |
| tract-onnx | 0.23.x | https://github.com/sonos/tract | Apache-2.0 OR MIT | 是 | 随应用二进制分发 | 纯 Rust ONNX 推理；未使用 ONNX Runtime 二进制 |
| sha2 | 0.10.x | https://github.com/RustCrypto/hashes | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | 校验模型 SHA256 |
| serde / serde_json | 1.x | https://github.com/serde-rs/serde | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | — |
| thiserror | 2.x | https://github.com/dtolnay/thiserror | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | — |
| rfd | 0.15.x | https://github.com/PolyMeilex/rfd | MIT | 是 | 随应用二进制分发 | 系统原生文件对话框 |
| rayon | 1.10.x | https://github.com/rayon-rs/rayon | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | 多线程像素处理 |
| lcms2 | 6.3.0（static） | https://github.com/mm2/Little-CMS | MIT | 是 | 静态链接进应用二进制 | Little CMS；16-bit ICC 转换、显示 Profile |
| wgpu | 30.0.2 | https://github.com/gfx-rs/wgpu | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | Metal 后端；当前主力路径为 CPU，其他平台未实机验证 |
| pollster | 0.4 | https://github.com/zesterer/pollster | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | GPU 异步等待 |
| bytemuck | 1.x | https://github.com/Lokathor/bytemuck | Zlib OR MIT OR Apache-2.0 | 是 | 随应用二进制分发 | GPU buffer 字节转换 |
| flate2 | 1.x | https://github.com/rust-lang/flate2-rs | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | PNG iCCP 压缩 |
| tiff | 0.9.x | https://github.com/image-rs/image-tiff | MIT | 是 | 随应用二进制分发 | CMYK TIFF 读取；16-bit 导出为自实现编码器 |
| base64 | 0.22.x | https://github.com/marshallpierce/rust-base64 | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | RAW 内嵌预览与 PNG data URL |
| libc | 0.2.x | https://github.com/rust-lang/libc | MIT OR Apache-2.0 | 是 | 随应用二进制分发 | Unix 平台调用 |
| libraw_rs_vendor（`raw` feature，可选） | 1.0.0（内置 LibRaw 0.21.1） | https://github.com/mgolub2/libraw_rs_vendor、https://github.com/LibRaw/LibRaw | LGPL-2.1-only OR CDDL-1.0（本项目选择 LGPL-2.1） | 条件满足：LGPL 分发义务完成且法务审核通过 | 静态链接进应用二进制；完整包在 `resources/libraw/` 随包提供合规附件 | 仅使用识别/unpack/元数据/内嵌预览，不调用 `dcraw_process`。随包材料：`COPYRIGHT`、`LICENSE.LGPL-2.1`、`LICENSE.CDDL-1.0`、`SOURCE.md`、`RELINK.md`、`MODIFICATIONS.md`、`libraw-build.sh`、完整源码 tar.gz。**状态：LEGAL_REVIEW_PENDING**（材料齐备待法务审核，见 `scripts/check_release_compliance.sh`）。1.0 Beta 用 `--no-default-features` 构建，**不含** LibRaw |

### 1.2 仅构建 / 测试期依赖（不进入发行产物）

| 名称 | 版本 | 来源链接 | 许可证 | 备注 |
| --- | --- | --- | --- | --- |
| vite | 8.x | https://github.com/vitejs/vite | MIT | 前端构建 |
| vitest | 5.x | https://github.com/vitest-dev/vitest | MIT | 前端单测 |
| TypeScript | 5.9.x | https://github.com/microsoft/TypeScript | Apache-2.0 | 类型检查 |
| @vitejs/plugin-react | 6.3.x | https://github.com/vitejs/vite-plugin-react | MIT | Vite React 插件 |
| @tauri-apps/cli | 2.12.x | https://github.com/tauri-apps/tauri | MIT OR Apache-2.0 | 打包与开发 CLI |
| @types/node、@types/react、@types/react-dom | 26.x / 19.x | https://github.com/DefinitelyTyped/DefinitelyTyped | MIT | 类型声明 |

> 全量依赖清单以 `pnpm-lock.yaml` 与 `src-tauri/Cargo.lock` 为准；构建期 Rust crates（`tauri-build`、proc-macro 系等）不进入发行产物，发布前建议用 `cargo license` 与前端许可证扫描工具做一次全量核对（尚未自动化）。

## 2. 模型代码

本项目**不随包分发任何模型训练/推理代码**，也不 vendored 第三方 CUDA 算子或推理框架二进制：

- ONNX 权重直接由纯 Rust 的 `tract-onnx` 执行（见 1.1 表）。
- 人脸/皮肤预处理、后处理均为自研代码，位于 `src-tauri/src/ai_engine/`。
- 模型文件仅以权重 + LICENSE 形式随包，见第 3 节。

## 3. 随包模型权重（进入安装包）

机器可读登记（名称、路径、体积、SHA256、许可证据）在 `src-tauri/src/ai_engine/model_registry/builtin.rs`；`cargo test --test model_license_guard` 会校验登记与实际文件、LICENSE、`tauri.conf.json` 打包清单的一致性。

| 名称 | 版本 | 来源 | 许可证 | 商用 | 分发方式 | 备注 |
| --- | --- | --- | --- | --- | --- | --- |
| YuNet 人脸检测 ONNX | 2023mar | https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet（镜像 https://huggingface.co/opencv/face_detection_yunet） | MIT | 是 | `bundle.resources` → `resources/models/yunet/` | 文件 `face_detection_yunet_2023mar.onnx`（232,589 B，SHA256 `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`）；输入 `[1,3,640,640]` F32 BGR Raw255（u16÷257）；输出 12 个张量 `cls_8/16/32`、`obj_8/16/32`、`bbox_8/16/32`、`kps_8/16/32`；CPU 推理；随包 `LICENSE`（MIT 全文）。训练数据许可未单独披露，按 `Unverified` 如实登记 |
| Selfie Multiclass 256×256 皮肤解析 ONNX | 256x256 | 官方 TFLite：https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_multiclass_256x256/float32/1/selfie_multiclass_256x256.tflite；模型卡：https://storage.googleapis.com/mediapipe-assets/Model%20Card%20Multiclass%20Segmentation.pdf；理想 ONNX 转换：https://github.com/16sakuraa/PortraitColorLab（`web/models/selfie_multiclass_256x256.onnx`） | Apache-2.0 | 是（需保留版权/许可/NOTICE） | `bundle.resources` → `resources/models/skin/`（onnx + `LICENSE` Apache-2.0 全文 + `CONVERSION.md`） | 文件 `selfie_multiclass_256x256.onnx`（16,453,400 B，SHA256 `485774fe148451ca3f6c53626654b9a5ea34d291fa07ddac53725aa35ec07587`）；官方 TFLite 16,371,837 B，SHA256 `c6748b1253a99067ef71f7e26ca71096cd449baefa8f101900ea23016507e0e0`；转换：tf2onnx 1.16.1 / opset 13，3 个 Resize 坐标模式改为 `asymmetric`（误差 ≤0.0001 为第三方声明，本轮未独立复现）；输入 `[1,3,256,256]` RGB `[-1,1]`，输出 `[1,6,256,256]` **logits**（类别 0 背景 / 1 头发 / 2 身体皮肤 / 3 面部皮肤 / 4 衣服 / 5 其他），后处理需沿类别维自行 softmax；**训练数据许可 Unverified**：模型卡仅写 `trained on thousands of samples with diverse identities`，未命名数据集、未声明许可 |

> 口径：皮肤权重虽然是 Apache-2.0，但**训练数据**许可未披露，界面与文档都按 `Unverified` 披露，不得说成「整条数据链路已清」。

## 4. 可选 / 非随包模型

| 名称 | 版本 / 文件 | 来源 | 许可结论 | 分发方式 | 备注 |
| --- | --- | --- | --- | --- | --- |
| BiSeNet 人脸分区解析（CelebAMask-HQ 19 类）ONNX | `faceparser.onnx`（53,201,152 B，SHA256 `345f7ced4e64f7fe68a913ad717e23d971b37cb68b41f6b9a0b7124bac0740ee`） | https://huggingface.co/bluefoxcreation/Face_parsing_onnx；训练数据集 CelebAMask-HQ | **不可随包商用**：未核实到明确可商用的权重许可，且训练数据 CelebAMask-HQ 原许可限研究用途 | **不随版本库、不随安装包分发**。由用户运行 `scripts/download_optional_models.sh` 自行下载到 `src-tauri/resources/models/face_parser/`（`.gitignore` 忽略）；缺失时引擎自动降级，行为不变 | 用途：磨皮蒙版的人脸分区细化（唇/眉眼/嘴内/头发保护）；产品决定与许可口径见 `docs/AI_ENGINE_STAGE1_AUDIT.md` §6。商用发布前需替换为可商用权重，或保持「用户自备、默认不启用」 |
| 用户自备 ONNX（模型管理导入） | 用户本地文件 | 用户自行提供 | 用户声明（LUMI 固定标记 `UserUnverified`） | 不随包分发，不进入 `bundle.resources`；导入后复制到 `<app_data>/face-models/<id>/`，SHA256 写入 manifest | 不把「用户声明可商用」当作事实，也不包装为官方商业能力 |
| 评估后未采用 | — | — | — | 不下载、不打包、无正式入口 | BiRefNet（权重与训练数据条款未核清）、SAM 2（依赖与桌面分发成本）、MediaPipe Pose `.task`（与 tract 不兼容）、RVM（GPL-3.0）、MODNet（tract 加载 `Resize_228` 失败）、InsightFace 系解析（条款未核清）。详见 `docs/AI_ENGINE_STAGE1_AUDIT.md` §6 |

## 5. 数据集与测试素材

本项目**不训练模型**，无训练数据集。测试素材均不进入发行产物：

| 名称 | 范围 | 来源 / 许可 | 分发方式 | 备注 |
| --- | --- | --- | --- | --- |
| Skin V3 真实人像集（16 张） | `test-assets/skin-v3/real/` | Wikimedia Commons，混合 CC0 / Public Domain / CC BY / CC BY-SA；逐张来源、作者与许可见 `docs/SKIN_ENGINE_V3_IMAGE_SOURCES.md` 与本地 `test-assets/skin-v3/SOURCES.md` | 仅本地测试，`.gitignore` 忽略，不打包 | 覆盖暗光/侧脸/眼镜/多人/肤色差异等；含近景裁切样张（用于验证检测边界） |
| AI Suite 真实照片（7 张） | `test-assets/ai-suite/` | Wikimedia Commons，CC0 / CC BY / CC BY-SA；逐张见本地 `test-assets/ai-suite/SOURCES.md` | 仅本地测试，`.gitignore` 忽略，不打包 | 含路人/街景/身体姿态等回归素材 |
| 自动化测试合成图 | 代码内生成（`src-tauri/tests/`） | 自研，无第三方权利 | 测试运行时生成，不落盘为资产 | 纯色肤色 + 确定性纹理/瑕疵覆盖 |
| 旧测试样张（fixtures） | `src-tauri/tests/fixtures/images/` | **来源待确认**（历史样张派生：暗光/高光/EXIF/16-bit 等变体） | 仅源码测试目录，不打包 | 发布前必须替换为自有或已授权素材；不得把样张用于宣传/演示 |

## 6. 合规流程与工具

1. **随包模型闸门**：`src-tauri/src/ai_engine/model_registry/` 统一登记（名称、路径、体积、SHA256、许可四字段）；`builtin.rs` 是唯一真相，`ai/model.rs` 常量从登记表派生。
2. **守卫测试**：`cargo test --test model_license_guard` 校验「登记 ↔ 实际文件 ↔ 体积/SHA256 ↔ 随包 LICENSE ↔ `tauri.conf.json` resources」。**注意**：可选 faceparser 模型是刻意不登记的本地增强；若已下载到 `resources/models/face_parser/`，需先移出再跑该测试，否则会以「未登记」失败。
3. **LibRaw / LGPL**：完整包随 `resources/libraw/` 提供对应源码、构建脚本、许可全文与重链接说明；`scripts/check_release_compliance.sh` 检查产物是否包含全部合规附件，并始终输出 `LEGAL_REVIEW_PENDING`（自动检查不能替代法务审核）。1.0 Beta 用 `pnpm app:build:beta`（`--no-default-features`）不含 LibRaw。
4. **新增/升级资产核对清单**：
   - [ ] 权重是否标注「仅限研究 / 非商业」或训练数据仅限学术使用
   - [ ] 许可证是否独立于仓库代码许可（模型卡自定义协议、镜像站声明不等于官方授权）
   - [ ] 是否触发 GPL / AGPL / SSPL 等传染性许可
   - [ ] 是否要求署名、引用论文、保留 NOTICE / 「Powered by」
   - [ ] 是否需签署 CLA 或额外使用协议
   - [ ] 训练数据是否存在版权或肖像权争议（人像项目尤其注意）
   - [ ] 官方下载地址是否可用于复现（优先官方发布页，不用第三方镜像替代来源）
5. **发布前全量扫描建议**：`cargo license` + 前端依赖许可证扫描；本条尚未自动化。

## 7. 已知缺口与发布前待办

1. **LibRaw（LGPL-2.1）**：豁免材料已随包，但法务审核未完成（`LEGAL_REVIEW_PENDING`）。对外分发完整包前须完成审核；否则只发布不含 LibRaw 的 Beta 包。
2. **BiSeNet 人脸分区模型**：研究用途许可，保持「用户自行下载、不进安装包」；若未来要随包/商用，需替换为可商用权重并完成四字段登记。
3. **测试素材肖像权**：真实照片集仅本地使用且来源已逐张记录；旧 fixtures 样张来源待确认，发布前替换。
4. **依赖许可全量核对**：`cargo license` / 前端扫描尚未自动化，发布前补跑。
5. **平台范围**：当前仅 macOS Apple Silicon 完成实机验收；Windows/Linux 未验证、不发布。
6. **签名与公证**：当前为 ad-hoc 签名、未公证，首次启动需用户手动放行。

## 8. 更新记录

- **2026-12-03**：按当前精简版与随包清单重写。新增 Selfie Multiclass 随包权重（Apache-2.0、训练数据 `Unverified`）与可选 BiSeNet 人脸分区模型的「不入包、用户自备」口径；补充用户自备 ONNX、测试素材来源、模型许可闸门与守卫测试说明；修正 LibRaw 合规材料（源码/许可/重链接说明已随包，状态 `LEGAL_REVIEW_PENDING`）；移除已不存在的 `tauri-plugin-opener` 与 Apple Vision Provider 行；删除对已清理历史文档的引用，改为现行 `docs/MODEL_LICENSE_REGISTER.md`、`docs/AI_ENGINE_STAGE1_AUDIT.md` 等。
