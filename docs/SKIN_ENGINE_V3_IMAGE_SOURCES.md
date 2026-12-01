# Skin Engine V3.0 真实照片测试集来源与许可

> 素材位于 `test-assets/skin-v3/real/`（被 .gitignore 排除，不随仓库分发；
> 需要时按下方清单从 Wikimedia Commons 重新获取）。

## 来源与许可清单

# Skin Engine V3 真实人像素材 — 来源与许可清单

- **采集日期**：2026-12-01（本地时间 UTC+8）
- **素材目录**：`test-assets/skin-v3/real/`（`test-assets/` 已加入 `.gitignore`，大图与第三方素材不进入版本库）
- **采集方式**：直接调用 Wikimedia Commons API（`action=query&prop=imageinfo&iiprop=url|size|mime|extmetadata`），经本机代理 `http://127.0.0.1:7890` 访问。许可名称/许可 URL/作者/原始尺寸均取自 Commons 文件页 `extmetadata` 字段，并已逐张核对来源页；**未使用任何来源不明图片、未使用 AI/3D/合成图、未使用 FFHQ 等许可不清的数据集**。
- **本地处理**：Pillow 按 EXIF 方向纠正 → 转 RGB → 保存 JPEG（quality=95，4:4:4，不保留 EXIF）。7 张保留原始分辨率（短边均 ≥3000px，用于高分辨率测试）；其余统一缩至长边 3000px；ASC Leiden 素材由 TIFF 转 JPEG。未做任何磨皮/美颜/重绘/合成处理。
- **数量**：16 张，全部为真实拍摄照片，许可均为 CC0 / Public Domain / CC BY / CC BY-SA。
- **肖像权提示**：CC 许可仅解决著作权层面的使用许可，不当然豁免肖像权/人格权。本批素材按项目要求仅用于 LUMI Skin Engine V3 的内部视觉验收测试；如需对外发布或商用，须自行复核肖像使用场景。

## 逐张清单（16 张）

## 场景覆盖

# Skin Engine V3 真实人像素材 — 场景覆盖表

- 目录：`test-assets/skin-v3/real/`（16 张，全部真实拍摄照片，非 3D/AI/合成）
- 判定口径：「已覆盖」= 该图的主体内容可直接用于该场景的视觉验收；同一张图可覆盖多个场景。**未覆盖的场景不拿相近图冒充**。
- 交付分辨率：全部短边 ≥1600px；其中 9 张短边 ≥3000px（7 张为原分辨率不缩放：01/02/03/05/08/09/10；11/15 为 3000×3000）。
- 实测校验（2026-12-01，Pillow + shasum 复核）：16/16 短边 ≥1600px，9/16 短边 ≥3000px，合计 69.7 MB，全部 RGB JPEG，SHA256 与 `SOURCES.md` 记录一致。

| # | 场景 | 状态 | 覆盖文件（可直接使用） | 说明 |
|---|---|---|---|---|
| 1 | 正常光 | 已覆盖 | `normal-frontal-01-rainer.jpg`、`skintone-african-13-williamstitt.jpg`、`skintone-southasian-14-escriba.jpg`、`normal-frontal-15-beer.jpg`、`glasses-elderly-16-rooster.jpg` | 均匀自然光 / 阴天散射光 / 室内柔光，肤色与纹理可辨 |
| 2 | 强光 / 硬光 | 已覆盖 | `hardlight-06-rice.jpg`（正午直射，眼部眯起、硬阴影）、`oily-wet-05-laos.jpg`（金色逆光、湿脸高光） | 2 张；06 为最典型硬光，面颊/额头阴影边界清晰 |
| 3 | 暗光 | 已覆盖 | `lowlight-profile-12-gnuckx.jpg`（low key，背景全黑） | 1 张主用；`rough-texture-09-cheroot.jpg` 为侧逆光偏暗场景，可作补充；面部局部高光、暗部细节可测 |
| 4 | 粗糙 / 高纹理皮肤 | 已覆盖 | `normal-frontal-01-rainer.jpg`、`hardlight-06-rice.jpg`、`occlusion-hand-08-canadamike.jpg`、`rough-texture-09-cheroot.jpg`、`skintone-southasian-14-escriba.jpg`、`glasses-elderly-16-rooster.jpg` | 老年皱纹/日晒纹理，09 为极近距离粗糙皮肤 |
| 5 | 正常毛孔皮肤 | 已覆盖 | `pores-closeup-10-tongue.jpg`（近距离可见毛孔）、`skintone-african-13-williamstitt.jpg`（近距正面）、`normal-frontal-15-beer.jpg` | 3 张；10/13 适合放大到 100% 看毛孔保真 |
| 6 | 明显痘印 / 瑕疵皮肤 | 已覆盖 | `acne-side-02-sedef94.jpg`、`acne-side-03-sedef94.jpg`（结节/囊肿型痤疮侧脸）、`acne-oily-04-rosu.jpg`（额头痤疮+油光） | 3 张；04 为面部局部特写（额头+闭眼），非全脸，但仍属同一皮肤病理场景 |
| 7 | 油性 / 反光皮肤 | 已覆盖 | `acne-oily-04-rosu.jpg`（油光额头）、`oily-wet-05-laos.jpg`（湿脸）、`oily-sweat-07-asc.jpg`（汗湿；依据文件名与画面整体湿亮感） | 3 张；07 距离稍远，反光细节相对弱，但可与 04/05 互补 |
| 8 | 干燥皮肤 | **未覆盖** | — | 原因见下节「未覆盖场景说明」 |
| 9 | 不同肤色（≥3 种） | 已覆盖（4 类） | 白/浅色：01、08、15、16；南亚/棕：11、14；东南亚/晒黑：05、06；深肤色：07、13；中等（侧光）：12 | 覆盖浅白、南亚、东南亚、非洲裔 4 类；15 为浅棕（东南亚） |
| 10 | 正面脸 | 已覆盖 | 主要：01、05、07、13、14、15、16；局部正面：04（额头+闭眼） | 7 张含完整/近正面人脸（01、05、07、13、14、15、16）；04 仅额头局部，不计入完整正面脸 |
| 11 | 侧脸 | 已覆盖 | `acne-side-02-sedef94.jpg`、`acne-side-03-sedef94.jpg`（近侧脸）、`lowlight-profile-12-gnuckx.jpg`（正侧脸）、`glasses-frontal-11-bangladesh.jpg`（约 3/4 侧，文件名中的 frontal 为原文件命名，实际非完全正面） | 4 张；2/3/12 适合侧脸磨皮边界测试 |
| 12 | 轻微遮挡（头发/手/眼镜） | 已覆盖 | 手/手指：`occlusion-hand-08-canadamike.jpg`（手指压脸）、`lowlight-profile-12-gnuckx.jpg`（手托下巴）、`skintone-african-13-williamstitt.jpg`（手托下巴）；头发：`acne-side-03-sedef94.jpg`（发丝贴脸）、`oily-wet-05-laos.jpg`（湿发贴脸） | 眼镜见 #13；手部遮挡 3 张，发丝遮挡 2 张 |
| 13 | 戴眼镜 | 已覆盖 | `glasses-frontal-11-bangladesh.jpg`、`glasses-elderly-16-rooster.jpg` | 2 张；11 为黑框眼镜反光边缘、16 为老花镜+老年皮肤 |
| 14 | 高分辨率人像（短边 ≥3000px） | 已覆盖 | 原尺寸保留 7 张：`normal-frontal-01-rainer.jpg`(4219×6329)、`acne-side-02-sedef94.jpg`(8160×6120)、`acne-side-03-sedef94.jpg`(4000×3000)、`oily-wet-05-laos.jpg`(4121×5837)、`occlusion-hand-08-canadamike.jpg`(3600×4500)、`rough-texture-09-cheroot.jpg`(5214×4000)、`pores-closeup-10-tongue.jpg`(6338×4851)；另 3000×3000 两张：11、15 | 满足「至少 4 张 ≥3000px 短边且保留原尺寸」（实际 7 张原尺寸保留） |

## 未覆盖场景说明

### 8. 干燥皮肤：未覆盖

经过以下合法来源检索后确认无法在不伪造/不冒充的前提下获得可用于面部验收的干燥皮肤真人照：
- Wikimedia Commons 的 `Ichthyosis` / `Xerosis` 类目与相关医学类目：全部为四肢、躯干或足部特写，无清晰面部；部分为医学绘图/教学照片，许可与场景均不合适。
- Commons 常规搜索（dry skin face / flaky skin / peeling skin face 等）返回的大多数是果皮、组织切片、动物或无关对象。
- Openverse（license=cc0,pdm,by,by-sa）搜索 dry/flaky skin face：结果含果皮、动物、绘图等无关内容，无可用的面部干燥皮肤真人照。
- SCIN / PAD-UFES-20 等皮肤数据集：许可为数据集自定义许可（非 CC），且多为病灶局部照；按任务约束不使用，以免「许可不清」问题。

因此本场景明确标为**未覆盖**，不用「有点干」或相近图冒充。建议后续用内部授权/自行拍摄的干燥皮肤人像补充。

## 其他说明

- 全部 16 张均通过 Wikimedia Commons API 的 `extmetadata` 核对许可字段，逐张记录来源页与许可 URL（见 `SOURCES.md`）。
- 交付图均为真实照片；未使用任何 3D 渲染、AI 生成、拼接合成或滤镜重绘。
- 大图不进入版本库：`test-assets/` 已加入仓库 `.gitignore`。
