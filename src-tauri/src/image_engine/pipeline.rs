use std::time::Instant;

use crate::ai_engine::background::{apply_background, BackgroundReport};
use crate::ai_engine::body::{self, BodyReport, SubjectMasks};
use crate::ai_engine::face_frame::{FaceFrame, FaceGeometry};
use crate::ai_engine::repair::{apply_repair_layers, RepairLayerReport};
use crate::ai_engine::retouch::relight::{self, RelightReport, RelightSettings};
use crate::ai_engine::retouch::FaceRetouchReport;
use crate::ai_engine::segmentation;
use crate::ai_engine::skin_segmentation::{apply_ownership, build_skin_mask, SkinMask};
use crate::ai_engine::sky::{self as sky_stage, SkyReport};
use crate::error::AppResult;
use crate::face_reshape::{self, FaceReshapeReport};
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::operations::{detail, grade};
use crate::image_engine::params::{BeautyParams, EditParams, RelightModeKind};
use crate::image_engine::qc::QcReport;
use serde::Serialize;

pub type ProgressFn<'a> = &'a mut dyn FnMut(f32, &'static str);

/// 进度包装器：保证向 UI 汇报的进度**非递减**。
///
/// 管线各阶段的进度常量按执行顺序排列，但"跳过分支"、阶段内部多张人脸的
/// 循环、以及调用方（预览/导出）插入的进度点都可能让数值原地或小幅回退。
/// 阶段 E 统一在这里做单调化：任何小于上一次的值都被抬到上一次的值（阶段标签
/// 仍然更新，进度条只前进不倒退），NaN/越界值被夹回 `[0, 1]`。
struct MonotonicProgress<'a> {
    inner: &'a mut dyn FnMut(f32, &'static str),
    last: f32,
}

impl<'a> MonotonicProgress<'a> {
    fn new(inner: ProgressFn<'a>) -> Self {
        Self { inner, last: 0.0 }
    }

    fn report(&mut self, value: f32, stage: &'static str) {
        // 先防住 NaN/Infinity：`clamp` 对 NaN 会返回 NaN，不能依赖它兜底。
        let value = if value.is_finite() { value } else { self.last };
        let value = value.clamp(self.last, 1.0);
        self.last = value;
        (self.inner)(value, stage);
    }
}

/// 手动蒙版报告。`source` 固定为 `manual`，不含任何 AI 模型输出。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MaskReport {
    pub source: String,
    pub model_version: String,
    pub coverage: f32,
    pub edge_ratio: f32,
    pub strokes: usize,
    pub elapsed_ms: u128,
}

/// 管线副产物：塑形质量报告与用户可见警告。预览/导出都使用它，
/// 前端据此显示“已自动降强度”等提示，不再静默输出异常结果。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PipelineReport {
    pub reshape: Vec<FaceReshapeReport>,
    /// 每张脸的美肤执行明细（S1.2 诊断：参数是否生效、融合像素、皮肤变化）。
    #[serde(default)]
    pub faces: Vec<FaceRetouchReport>,
    /// 第五轮：每个身材对象的处理结果。
    pub body: Vec<BodyReport>,
    pub background: Option<BackgroundReport>,
    pub mask: Option<MaskReport>,
    pub warnings: Vec<String>,
    /// 阶段 2：AI 修复图层执行明细（去路人/祛纹身/去胡渣/消除穿帮）。
    #[serde(default)]
    pub repair: Vec<RepairLayerReport>,
    /// 阶段 3：补光执行明细（模式 / 强度 / 高光保护像素数）。
    #[serde(default)]
    pub relight: Option<RelightReport>,
    /// 阶段 5：AI 追色执行明细（未启用或参考图不可用时为 None）。
    #[serde(default)]
    pub color_match: Option<crate::ai_engine::color_match::ColorMatchReport>,
    /// 阶段 5：局部调色图层执行明细。
    #[serde(default)]
    pub local_adjust: Vec<crate::ai_engine::local_adjust::layers::LocalAdjustLayerReport>,
    /// 阶段 4：天空替换执行明细（真实执行方式 / 降级原因 / 警告）。
    #[serde(default)]
    pub sky: Option<SkyReport>,
    /// 阶段 E：统一质量报告（结构指标 + 视觉质量代理指标，口径见
    /// `image_engine::qc`）。美肤未执行时为 `None`，表示"未评估"而非"质量好"。
    #[serde(default)]
    pub qc: Option<QcReport>,
    /// 阶段 E：输入→输出的结构性伪影扫描（接缝/块状/过度抹平）。
    /// `basis = structuralOnly`，只做定量提示，不替代人工视觉验收。
    #[serde(default)]
    pub artifacts: Option<crate::image_engine::artifact::ArtifactReport>,
}

/// 完整渲染管线：
/// 皮肤蒙版 → 瑕疵 → 自然磨皮 → 肤色 → 眼周 → 白平衡/光影/HSL/曲线/LUT
/// → 清晰度 → 锐化 → 颗粒 → 暗角。
///
/// 预览与导出共用本函数，唯一区别是输入缓冲区尺寸；人脸结果使用归一化坐标，
/// 因此任意分辨率下都是同一套算法路径。没有检测结果时不会做任何皮肤处理。
pub fn render(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
    cancel: &CancelToken,
) -> AppResult<Image16> {
    render_with_progress(image, params, faces, cancel, &mut |_, _| {})
}

pub fn render_with_progress(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
    cancel: &CancelToken,
    progress: ProgressFn<'_>,
) -> AppResult<Image16> {
    render_with_report(image, params, faces, cancel, progress).map(|(image, _)| image)
}

/// 与 `render_with_progress` 相同，但额外返回塑形质量报告。
pub fn render_with_report(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
    cancel: &CancelToken,
    progress: ProgressFn<'_>,
) -> AppResult<(Image16, PipelineReport)> {
    render_with_report_and_gpu(image, params, faces, None, cancel, progress)
}

/// 完整渲染管线（支持传入 `ComputeEngine` 启用 GPU Compute Shader 调色）。
pub fn render_with_report_and_gpu(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
    gpu: Option<&crate::gpu::ComputeEngine>,
    cancel: &CancelToken,
    progress: ProgressFn<'_>,
) -> AppResult<(Image16, PipelineReport)> {
    let params = params.clone().clamped();
    let mut progress = MonotonicProgress::new(progress);
    let mut report = PipelineReport::default();
    if params.is_neutral() {
        progress.report(1.0, "复用原图");
        return Ok((image.clone(), report));
    }
    cancel.check()?;

    let mut output = image.clone();
    // A4：记录经过塑形同步更新后的工作人脸坐标，供下游锐化与追色使用。
    let mut active_faces: Vec<FaceFrame> = faces.to_vec();

    // 阶段 2：AI 修复（去路人/祛纹身/去胡渣/消除穿帮）先于任何人物/背景处理，
    // 后续蒙版与美化都基于修复后的像素计算。
    if params.has_repair() {
        progress.report(0.01, "AI 修复");
        let started = Instant::now();
        report.repair = apply_repair_layers(&mut output, &params.repair_layers, cancel)?;
        let filled: u64 = report
            .repair
            .iter()
            .map(|entry| entry.filled_px as u64)
            .sum();
        for entry in &report.repair {
            if let Some(note) = &entry.note {
                report
                    .warnings
                    .push(format!("修复图层 {}：{}", entry.layer_id, note));
            }
            if let Some(degraded) = entry.degraded {
                report.warnings.push(format!(
                    "修复图层 {} 已降级（{}）",
                    entry.layer_id, degraded
                ));
            }
        }
        report.warnings.push(format!(
            "AI 修复：{} 个图层，填充 {} 像素，耗时 {}ms",
            report.repair.len(),
            filled,
            started.elapsed().as_millis()
        ));
        cancel.check()?;
    }

    // 第五轮：手动人物蒙版 → 身材 → 背景。全部都只改变人物蒙版内/外的对应区域，
    // 没有相关参数时不会走到这里，旧像素路径保持不变。
    let needs_subject_work =
        params.has_body() || params.has_background() || params.has_subject_mask();
    let mut subject_masks: Option<SubjectMasks> = None;
    if needs_subject_work {
        progress.report(0.02, "人物蒙版");
        let started = Instant::now();
        // 有手绘蒙版就用用户的；只做瘦身时尝试用整图人像解析自动生成，
        // 避免「必须手绘整个人」才能用瘦身。自动结果会如实写进 warnings。
        let global = if params.subject_mask.has_content() {
            segmentation::build_subject_mask(&output, &params.subject_mask)
        } else if params.has_body() && !faces.is_empty() {
            let auto = segmentation::build_auto_subject_mask(&output);
            if auto.alpha.iter().any(|value| *value > 0.5) {
                report.warnings.push(
                    "人物蒙版来自整图人像近似解析（自动，非手绘）；多人、小人物或复杂背景请改用手绘主体选区"
                        .into(),
                );
            }
            auto
        } else {
            segmentation::build_subject_mask(&output, &params.subject_mask)
        };
        let mut masks = SubjectMasks::new(output.width(), output.height());
        masks.global = global.alpha.clone();
        for entry in params.body.iter().filter(|entry| entry.enabled) {
            if !entry.has_own_mask() {
                continue;
            }
            let mask = segmentation::build_mask_from_strokes(
                &output,
                &entry.mask_strokes,
                &params.subject_mask,
            );
            masks.subjects.push((entry.subject_id.clone(), mask.alpha));
        }
        let combined = masks.combined();
        let covered = combined.iter().filter(|value| **value > 0.5).count();
        report.mask = Some(MaskReport {
            source: global.source.clone(),
            model_version: global.model_version.clone(),
            coverage: if combined.is_empty() {
                0.0
            } else {
                covered as f32 / combined.len() as f32
            },
            edge_ratio: global.edge_ratio(),
            strokes: params.subject_mask.strokes.len()
                + params
                    .body
                    .iter()
                    .map(|entry| entry.mask_strokes.len())
                    .sum::<usize>(),
            elapsed_ms: started.elapsed().as_millis(),
        });
        subject_masks = Some(masks);
        cancel.check()?;
    }

    if params.has_body() {
        let active: Vec<_> = params
            .body
            .iter()
            .filter(|entry| entry.enabled && entry.is_active())
            .cloned()
            .collect();
        let masks =
            subject_masks.get_or_insert_with(|| SubjectMasks::new(output.width(), output.height()));
        progress.report(0.08, "身材调整");
        let body_reports = body::apply_body(&mut output, masks, &active, &active_faces, cancel)?;
        for entry in &body_reports {
            for note in &entry.notes {
                report
                    .warnings
                    .push(format!("人物 {}：{}", entry.subject_id, note));
            }
            if entry.degraded {
                report.warnings.push(format!(
                    "人物 {} 的变形已自动降强度以保护图像",
                    entry.subject_id
                ));
            }
        }
        if body_reports.iter().all(|entry| entry.affected_pixels == 0) {
            report
                .warnings
                .push("未检测到可用的身材蒙版，身材调整未改变像素".into());
        }
        report.body = body_reports;
        cancel.check()?;
    }

    if params.has_background() {
        let combined = subject_masks
            .as_ref()
            .map(|masks| masks.combined())
            .unwrap_or_default();
        let has_subject = combined.iter().any(|value| *value > 0.5);
        if has_subject {
            progress.report(0.16, "背景处理");
            let background = apply_background(&mut output, &combined, &params.background, cancel)?;
            for note in &background.notes {
                report.warnings.push(note.clone());
            }
            report.background = Some(background);
        } else {
            progress.report(0.16, "背景处理已跳过");
            report
                .warnings
                .push("背景处理需要人物蒙版：请先用蒙版画笔标记人物，已跳过背景".into());
        }
        cancel.check()?;
    }

    let wants_beauty = params.skin_smooth > 0.0
        || params.neutral_gray > 0.0
        || params.teeth_whiten > 0.0
        || params
            .faces
            .iter()
            .any(|face| face.enabled && face.beauty.is_active());

    if wants_beauty {
        if active_faces.is_empty() {
            // 不静默退化成全图磨皮：明确提示需要先检测人脸。
            progress.report(0.24, "未检测到人脸，已跳过美肤");
            report.warnings.push("未检测到人脸，已跳过美肤".into());
        } else {
            progress.report(0.24, "皮肤分割");
            let beauty_reports =
                apply_beauty(&mut output, &params, &active_faces, cancel, &mut progress)?;
            if beauty_reports.is_empty() {
                report.warnings.push(
                    "美肤未执行：没有人脸携带生效参数（检查参数条目是否启用）或蒙版构建失败".into(),
                );
            } else {
                for (idx, face_report) in beauty_reports.iter().enumerate() {
                    if let Some(reason) = &face_report.teeth_skipped {
                        report
                            .warnings
                            .push(format!("人脸 #{}：牙齿美白已跳过（{reason}）", idx + 1));
                    }
                    if let Some(reason) = &face_report.blemish_skipped {
                        report
                            .warnings
                            .push(format!("人脸 #{}：去瑕已跳过（{reason}）", idx + 1));
                    }
                    if face_report.skin_engine_ran && face_report.fused_pixels == 0 {
                        report
                            .warnings
                            .push(format!("人脸 #{}：磨皮未写入有效皮肤像素", idx + 1));
                    }
                }
            }
            report.faces = beauty_reports;
        }
        // 阶段 E：把美肤阶段已算出的结构指标汇总成统一质量报告。
        // 没有有效人脸时也给出空摘要 + 已知局限，表示"未评估"，不伪造分数。
        report.qc = Some(QcReport::assemble(&report.faces));
    }

    // 阶段 3：四种补光（自然/戏剧/柔光/逆光）。高光与肤色保护在 relight 内部，
    // 逆光模式额外用第一张可用人脸的皮肤蒙版做主体/背景分离。
    if params.relight_amount > 0.0 {
        progress.report(0.51, "补光");
        let mode = match params.relight_mode {
            RelightModeKind::Natural => relight::RelightMode::Natural,
            RelightModeKind::Dramatic => relight::RelightMode::Dramatic,
            RelightModeKind::Soft => relight::RelightMode::Soft,
            RelightModeKind::Backlight => relight::RelightMode::Backlight,
        };
        // 四种模式都尽量提供皮肤蒙版：任务书要求补光保护肤色，
        // 没有蒙版时 `relight` 内部会退化为全图 ±0.14 限幅并如实写进 notes。
        // 蒙版构建走感知缓存：若美肤阶段已经算过同一张脸，这里命中的是缓存。
        let skin_mask = active_faces.iter().find_map(|face| {
            if !face.is_usable() {
                return None;
            }
            build_skin_mask(&output, face, &params.manual_mask).ok()
        });
        let settings = RelightSettings {
            mode,
            amount: params.relight_amount,
        };
        let relight_report = relight::relight(&mut output, settings, skin_mask.as_ref(), cancel)?;
        if relight_report.protected_highlights > 0 {
            report.warnings.push(format!(
                "补光：{} 个高光像素受保护未处理",
                relight_report.protected_highlights
            ));
        }
        for note in &relight_report.notes {
            report.warnings.push(note.clone());
        }
        report.relight = Some(relight_report);
        cancel.check()?;
    }

    // 阶段 4：天空替换。没有语义分割模型，当前为「颜色梯度辅助选区」的真实降级实现：
    // 报告里 mode/provider/warnings 会如实标注，绝不冒充 AI 分割结果。
    if params.sky.is_active() {
        progress.report(0.53, "天空替换");
        let custom = if params.sky.preset == crate::image_engine::params::SkyPresetKind::Custom {
            params
                .sky
                .custom_image
                .as_deref()
                .and_then(|path| sky_stage::load_custom_sky(path).ok())
        } else {
            None
        };
        let sky_report = sky_stage::apply_sky(&mut output, &params.sky, custom.as_deref(), cancel)?;
        for warning in &sky_report.warnings {
            report.warnings.push(warning.clone());
        }
        // 人像 + 天空是很常见的组合，但当前选区是颜色梯度启发式：
        // 浅色虚化背景、浅色墙面都可能被当成天空。只要换天空真的发生了、
        // 画面里又有人脸，就给用户一条可见提示（不阻止，但必须让他先确认选区）。
        if sky_report.applied {
            let face_count = active_faces.iter().filter(|face| face.is_usable()).count();
            if face_count > 0 {
                report.warnings.push(format!(
                    "检测到 {face_count} 张人脸：若背景原本不是天空（例如浅色墙面/虚化背景），替换可能不自然，请先点「查看选区」确认范围"
                ));
            }
        }
        report.sky = Some(sky_report);
        cancel.check()?;
    }

    if params.has_reshape() {
        if active_faces.is_empty() {
            progress.report(0.54, "未检测到人脸，已跳过塑形");
            report.warnings.push("面部塑形需要先检测人脸".into());
        } else {
            progress.report(0.54, "面部塑形");
            let reports = face_reshape::apply_face_reshape_aligned(
                &mut output,
                &mut active_faces,
                &params.reshape,
                cancel,
            )?;
            for entry in &reports {
                if entry.degraded {
                    report.warnings.push(format!(
                        "人脸 #{} 的塑形已自动降强度（{:.0}%），请检查参数",
                        entry.face_id,
                        entry.applied_scale * 100.0
                    ));
                }
                for note in &entry.notes {
                    if note.contains("置信度")
                        || note.contains("安全范围")
                        || note.contains("未改变")
                    {
                        report
                            .warnings
                            .push(format!("人脸 #{}：{}", entry.face_id, note));
                    }
                }
            }
            report.reshape = reports;
        }
    }

    progress.report(0.60, "调色");
    let plan = grade::GradePlan::build(&params)?;

    // A2：当开启了美肤平滑且随后开启清晰度/锐化时，基于当前（已对齐塑形后）人脸构建
    // 皮肤保护权重（已排除眼/眉/唇），防止把刚平滑掉的皮肤毛孔重新锐化放大。
    let skin_protect_for_detail = if wants_beauty
        && (params.clarity > 0.0 || params.sharpness > 0.0)
        && !active_faces.is_empty()
    {
        build_full_skin_protect(&output, &active_faces, &params.manual_mask)
    } else {
        None
    };

    let clarity_radius = if params.clarity > 0.0 {
        (output.width().min(output.height()) / 160).clamp(2, 18)
    } else {
        0
    };
    let clarity_amount = if params.clarity > 0.0 {
        params.clarity / 100.0 * 0.6
    } else {
        0.0
    };
    let sharpness_amount = if params.sharpness > 0.0 {
        params.sharpness / 100.0 * 1.5
    } else {
        0.0
    };
    let grain_strength = if params.grain > 0.0 {
        params.grain / 100.0
    } else {
        0.0
    };
    let vignette_strength = if params.vignette > 0.0 {
        params.vignette / 100.0
    } else {
        0.0
    };

    // LUMI 2.0：单次 GPU 串联调色 + 清晰度 + 锐化 + 颗粒 + 暗角（零中间 CPU 读回）
    let ran_chained_gpu = plan.try_apply_grade_and_detail_gpu(
        &mut output,
        gpu,
        clarity_radius,
        clarity_amount,
        sharpness_amount,
        grain_strength,
        vignette_strength,
        skin_protect_for_detail.as_deref(),
    );
    if !ran_chained_gpu {
        plan.apply_with_gpu(&mut output, gpu, cancel)?;

        if params.clarity > 0.0 {
            progress.report(0.68, "清晰度");
            output = detail::unsharp_mask_with_skin_protect(
                &output,
                clarity_radius,
                clarity_amount,
                skin_protect_for_detail.as_deref(),
            );
            cancel.check()?;
        }
        if params.sharpness > 0.0 {
            progress.report(0.76, "锐化");
            output = detail::unsharp_mask_with_skin_protect(
                &output,
                1,
                sharpness_amount,
                skin_protect_for_detail.as_deref(),
            );
            cancel.check()?;
        }
        if params.grain > 0.0 {
            progress.report(0.84, "颗粒");
            detail::add_grain(&mut output, grain_strength);
            cancel.check()?;
        }
        if params.vignette > 0.0 {
            progress.report(0.90, "暗角");
            detail::add_vignette(&mut output, vignette_strength);
        }
    } else {
        progress.report(0.90, "GPU 调色与细节");
        cancel.check()?;
    }

    if params.has_color_match() {
        progress.report(0.91, "AI 追色");
        if let Some(reference_path) = params.color_match.reference_path.clone() {
            match crate::ai_engine::color_match::load_reference(&reference_path) {
                Ok(reference) => {
                    let mut skin_for_match: Option<crate::ai_engine::mask::MaskBuffer> = None;
                    if params.color_match.protect_skin {
                        if let Some(face) = active_faces.iter().find(|face| face.is_usable()) {
                            match crate::ai_engine::skin_segmentation::build_skin_mask(
                                &output,
                                face,
                                &params.manual_mask,
                            ) {
                                Ok(mask) => {
                                    skin_for_match =
                                        Some(crate::ai_engine::mask::MaskBuffer::from(&mask));
                                }
                                Err(error) => report.warnings.push(format!(
                                    "AI 追色未能建立肤色保护蒙版：{error}；将只保护高光"
                                )),
                            }
                        }
                    }
                    let matched = crate::ai_engine::color_match::match_colors(
                        &mut output,
                        &reference,
                        &params.color_match,
                        skin_for_match.as_ref(),
                        cancel,
                    )?;
                    report.warnings.push(format!(
                        "AI 追色：{} 像素被调整（采样 {} 点，{:.0}ms）",
                        matched.applied_pixels, matched.sampled_pixels, matched.elapsed_ms
                    ));
                    report.color_match = Some(matched);
                    cancel.check()?;
                }
                Err(error) => report
                    .warnings
                    .push(format!("AI 追色参考图不可用：{error}")),
            }
        } else {
            report
                .warnings
                .push("AI 追色已启用但没有参考图，已跳过".into());
        }
    }

    if params.has_local_adjust() {
        progress.report(0.92, "局部调整");
        let layer_reports = crate::ai_engine::local_adjust::layers::apply_layers(
            &mut output,
            &params.local_adjust_layers,
            &params.subject_mask,
            cancel,
        )?;
        for layer in layer_reports.iter() {
            let label = match layer.kind {
                "brush" => "画笔",
                "linear" => "线性渐变",
                "radial" => "径向渐变",
                "subject" => "主体",
                "background" => "背景",
                _ => layer.kind,
            };
            if let Some(reason) = layer.skipped_reason {
                report
                    .warnings
                    .push(format!("局部调色（{}）：{}", label, reason));
            } else if layer.applied_pixels > 0 {
                report.warnings.push(format!(
                    "局部调色（{}）：{} 像素，平均变化 {:.4}",
                    label, layer.applied_pixels, layer.mean_abs_delta
                ));
            }
        }
        report.local_adjust = layer_reports;
        cancel.check()?;
    }

    // 阶段 E：结构性伪影扫描。对比「输入图 → 最终输出」，量化接缝/块状/过度抹平，
    // 超阈值时写入用户可见警告；只做结构代理，不替代人工视觉验收。
    progress.report(0.96, "伪影扫描");
    // 瘦脸/瘦身是几何形变，会把已有轮廓整体平移。用报告里的最大位移比换算出
    // 位移提示，交给伪影扫描排除「位移造成的假接缝」；非几何渲染位移为 0，
    // 检出强度与之前完全一致。
    let displacement_hint = displacement_hint_px(&report, image.width(), image.height());
    match crate::image_engine::artifact::scan_for_pipeline_with_displacement(
        image,
        &output,
        displacement_hint,
        cancel,
    ) {
        Ok(scan) => {
            for warning in &scan.warnings {
                report.warnings.push(warning.clone());
            }
            report.artifacts = Some(scan);
        }
        Err(error) => report.warnings.push(format!("伪影扫描未执行：{error}")),
    }

    progress.report(0.96, "编码");
    Ok((output, report))
}

/// 将塑形报告里的最大位移比换算成像素位移提示（取脸宽参考边 `min(w,h)`）。
///
/// 只作为伪影扫描的「附近已有边缘」搜索半径，不参与任何像素计算；没有塑形时返回 0。
pub fn displacement_hint_px(report: &PipelineReport, width: u32, height: u32) -> u32 {
    let reference = width.min(height) as f32;
    let mut ratio = 0f32;
    for face in &report.reshape {
        ratio = ratio.max(face.max_displacement_ratio);
    }
    for body in &report.body {
        ratio = ratio.max(body.displacement_max_ratio);
    }
    (ratio * reference).round().clamp(0.0, 32.0) as u32
}

fn apply_beauty(
    output: &mut Image16,
    params: &EditParams,
    faces: &[FaceFrame],
    cancel: &CancelToken,
    progress: &mut MonotonicProgress<'_>,
) -> AppResult<Vec<FaceRetouchReport>> {
    struct Entry {
        mask: SkinMask,
        geometry: FaceGeometry,
        beauty: BeautyParams,
        dense_lip_excluded: bool,
    }

    let mut entries = Vec::new();
    for face in faces {
        if !face.is_usable() {
            continue;
        }
        let beauty = params
            .face_beauty_match(&face.uuid, face.id)
            .filter(|entry| entry.enabled)
            .map(|entry| entry.beauty.clone())
            .unwrap_or_default();
        if !beauty.is_active()
            && params.skin_smooth <= 0.0
            && params.neutral_gray <= 0.0
            && params.teeth_whiten <= 0.0
        {
            continue;
        }
        let mask = match build_skin_mask(output, face, &params.manual_mask) {
            Ok(mask) => mask,
            Err(_) => continue,
        };
        let geometry = match FaceGeometry::from_face(face, output.width(), output.height()) {
            Ok(geometry) => geometry,
            Err(_) => continue,
        };
        entries.push(Entry {
            mask,
            geometry,
            beauty,
            dense_lip_excluded: face
                .dense
                .as_ref()
                .is_some_and(crate::ai_engine::skin_segmentation::has_dense_lip_protection),
        });
    }

    if entries.is_empty() {
        progress.report(0.50, "无可用人脸");
        return Ok(Vec::new());
    }

    let centers: Vec<(f32, f32)> = entries
        .iter()
        .map(|entry| entry.geometry.center())
        .collect();
    let mut masks = Vec::with_capacity(entries.len());
    let mut usable = Vec::with_capacity(entries.len());
    for entry in entries {
        masks.push(entry.mask);
        usable.push((entry.geometry, entry.beauty, entry.dense_lip_excluded));
    }
    apply_ownership(&mut masks, &centers);

    let mut reports = Vec::new();
    for (index, mask) in masks.iter().enumerate() {
        cancel.check()?;
        // 美肤阶段内部进度窗口：0.26..0.50（多脸按已完成比例推进）。
        progress.report(
            0.26 + 0.24 * (index as f32 / masks.len().max(1) as f32),
            "自然磨皮",
        );
        let (geometry, beauty, dense_lip_excluded) = &usable[index];
        let report = crate::ai_engine::retouch::apply_face_retouch_with_options(
            output,
            mask,
            geometry,
            beauty,
            params.skin_smooth,
            &params.repair_points,
            params.neutral_gray,
            params.teeth_whiten,
            *dense_lip_excluded,
            cancel,
        )?;
        reports.push(report);
    }
    Ok(reports)
}

fn build_full_skin_protect(
    image: &Image16,
    faces: &[FaceFrame],
    manual: &crate::image_engine::params::ManualMask,
) -> Option<Vec<f32>> {
    let w = image.width() as usize;
    let h = image.height() as usize;
    let mut full = vec![0.0f32; w * h];
    let mut any = false;
    for face in faces {
        if !face.is_usable() {
            continue;
        }
        let Ok(mask) = build_skin_mask(image, face, manual) else {
            continue;
        };
        any = true;
        for ly in 0..mask.height {
            let gy = mask.y0 + ly as i32;
            if gy < 0 || gy as usize >= h {
                continue;
            }
            for lx in 0..mask.width {
                let gx = mask.x0 + lx as i32;
                if gx < 0 || gx as usize >= w {
                    continue;
                }
                let idx = gy as usize * w + gx as usize;
                let a = mask.alpha[(ly * mask.width + lx) as usize];
                if a > full[idx] {
                    full[idx] = a;
                }
            }
        }
    }
    if any {
        Some(full)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn neutral_render_is_identity() {
        let image: Image16 = Image16::from_pixel(8, 8, Rgba([1000, 20000, 60000, 65535]));
        let rendered =
            render(&image, &EditParams::default(), &[], &CancelToken::default()).unwrap();
        assert_eq!(rendered.into_raw(), image.into_raw());
    }

    #[test]
    fn pipeline_applies_multiple_stages_in_order() {
        let image: Image16 = Image16::from_pixel(16, 16, Rgba([30_000, 30_000, 30_000, 65535]));
        let params = EditParams {
            exposure: 25.0,
            saturation: 30.0,
            vignette: 20.0,
            ..Default::default()
        };
        let mut stages = Vec::new();
        let rendered = render_with_progress(
            &image,
            &params,
            &[],
            &CancelToken::default(),
            &mut |value, label| {
                stages.push((value, label));
            },
        )
        .unwrap();
        assert!(rendered.get_pixel(8, 8).0[0] > 30_000);
        assert!(stages.len() >= 3);
    }

    #[test]
    fn missing_lut_returns_clear_error() {
        use crate::image_engine::params::LutSettings;
        let image: Image16 = Image16::from_pixel(4, 4, Rgba([1, 2, 3, 65535]));
        let params = EditParams {
            lut: Some(LutSettings {
                path: "/nonexistent/lumi.cube".into(),
                name: "missing".into(),
                strength: 100.0,
            }),
            ..Default::default()
        };
        let error = render(&image, &params, &[], &CancelToken::default()).unwrap_err();
        assert!(error.to_string().contains("lumi.cube") || error.to_string().contains("No such"));
    }

    #[test]
    fn background_replaces_only_outside_manual_mask() {
        use crate::image_engine::params::{
            BackgroundMode, BackgroundParams, MaskPoint, SubjectMaskParams, SubjectMaskStroke,
            SubjectMaskStrokeKind,
        };
        let image: Image16 = Image16::from_pixel(64, 64, Rgba([30_000, 30_000, 30_000, 65535]));
        let params = EditParams {
            subject_mask: SubjectMaskParams {
                enabled: true,
                feather: 0.0,
                smooth: 0.0,
                hair_protect: 0.0,
                strokes: vec![SubjectMaskStroke {
                    kind: SubjectMaskStrokeKind::Paint,
                    radius: 0.25,
                    hardness: 100.0,
                    strength: 100.0,
                    points: vec![MaskPoint { x: 0.5, y: 0.5 }],
                }],
                ..Default::default()
            },
            background: BackgroundParams {
                enabled: true,
                mode: BackgroundMode::SolidColor,
                color: "#FF0000".into(),
                decontaminate: 0.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let (rendered, report) = render_with_report(
            &image,
            &params,
            &[],
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert!(report.background.is_some());
        assert_eq!(rendered.get_pixel(0, 0).0[0], 0xFFFF);
        assert_eq!(rendered.get_pixel(0, 0).0[1], 0);
        assert_eq!(
            rendered.get_pixel(32, 32).0,
            [30_000, 30_000, 30_000, 65535]
        );
    }

    #[test]
    fn body_edit_changes_subject_not_corner() {
        use crate::image_engine::params::{
            BodyAdjust, BodyShape, MaskPoint, SubjectMaskParams, SubjectMaskStroke,
            SubjectMaskStrokeKind,
        };
        let image: Image16 = Image16::from_fn(64, 64, |x, y| {
            Rgba([
                (x as u16 * 800).min(60000),
                (y as u16 * 800).min(60000),
                20000,
                65535,
            ])
        });
        let corner_before = image.get_pixel(0, 0).0;
        let params = EditParams {
            subject_mask: SubjectMaskParams {
                enabled: true,
                feather: 0.0,
                smooth: 0.0,
                hair_protect: 0.0,
                strokes: vec![SubjectMaskStroke {
                    kind: SubjectMaskStrokeKind::Paint,
                    radius: 0.3,
                    hardness: 100.0,
                    strength: 100.0,
                    points: vec![MaskPoint { x: 0.5, y: 0.5 }],
                }],
                ..Default::default()
            },
            body: vec![BodyAdjust {
                subject_id: "subject-1".into(),
                enabled: true,
                shape: BodyShape {
                    waist: -90.0,
                    ..Default::default()
                },
                anchors: Vec::new(),
                strokes: Vec::new(),
                mask_strokes: Vec::new(),
            }],
            ..Default::default()
        };
        let (rendered, report) = render_with_report(
            &image,
            &params,
            &[],
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(rendered.get_pixel(0, 0).0, corner_before);
        assert_eq!(report.body.len(), 1);
        assert!(report.body[0].affected_pixels > 0);
        assert_ne!(rendered.into_raw(), image.into_raw());
    }

    #[test]
    fn background_without_mask_warns_and_keeps_pixels() {
        use crate::image_engine::params::{BackgroundMode, BackgroundParams};
        let image: Image16 = Image16::from_pixel(16, 16, Rgba([1000, 2000, 3000, 65535]));
        let params = EditParams {
            background: BackgroundParams {
                enabled: true,
                mode: BackgroundMode::SolidColor,
                color: "#00FF00".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let (rendered, report) = render_with_report(
            &image,
            &params,
            &[],
            &CancelToken::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(rendered.into_raw(), image.into_raw());
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("人物蒙版")));
    }

    #[test]
    fn progress_wrapper_clamps_regressions_and_bad_values() {
        let mut values: Vec<f32> = Vec::new();
        {
            let mut raw = |value: f32, _stage: &'static str| values.push(value);
            let mut progress = MonotonicProgress::new(&mut raw);
            progress.report(0.5, "第一步");
            progress.report(0.2, "回退");
            progress.report(f32::NAN, "NaN");
            progress.report(2.0, "越界");
        }
        assert_eq!(values, vec![0.5, 0.5, 0.5, 1.0]);
    }

    /// 阶段 E 回归：一次性跑遍"身材/背景/美肤（跳过）/塑形（跳过）/调色/锐化"
    /// 等分支，断言回调进度非递减。用 64×64 合成图，不依赖真实照片与模型。
    #[test]
    fn progress_is_monotonic_across_skipped_and_active_stages() {
        use crate::image_engine::params::{
            BackgroundMode, BackgroundParams, BodyAdjust, BodyShape, MaskPoint, SubjectMaskParams,
            SubjectMaskStroke, SubjectMaskStrokeKind,
        };
        let image: Image16 = Image16::from_fn(64, 64, |x, y| {
            Rgba([
                (x as u16 * 800).min(60000),
                (y as u16 * 800).min(60000),
                20_000,
                65535,
            ])
        });
        let params = EditParams {
            exposure: 10.0,
            contrast: 10.0,
            clarity: 30.0,
            sharpness: 30.0,
            grain: 10.0,
            vignette: 20.0,
            skin_smooth: 50.0,
            faces: vec![],
            subject_mask: SubjectMaskParams {
                enabled: true,
                feather: 0.0,
                smooth: 0.0,
                hair_protect: 0.0,
                strokes: vec![SubjectMaskStroke {
                    kind: SubjectMaskStrokeKind::Paint,
                    radius: 0.3,
                    hardness: 100.0,
                    strength: 100.0,
                    points: vec![MaskPoint { x: 0.5, y: 0.5 }],
                }],
                ..Default::default()
            },
            body: vec![BodyAdjust {
                subject_id: "subject-1".into(),
                enabled: true,
                shape: BodyShape {
                    waist: -90.0,
                    ..Default::default()
                },
                anchors: Vec::new(),
                strokes: Vec::new(),
                mask_strokes: Vec::new(),
            }],
            background: BackgroundParams {
                enabled: true,
                mode: BackgroundMode::SolidColor,
                color: "#FF0000".into(),
                decontaminate: 0.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut values: Vec<f32> = Vec::new();
        let mut stages: Vec<&'static str> = Vec::new();
        let (_, report) = render_with_report(
            &image,
            &params,
            &[],
            &CancelToken::default(),
            &mut |value, stage| {
                values.push(value);
                stages.push(stage);
            },
        )
        .unwrap();
        for pair in values.windows(2) {
            assert!(
                pair[1] >= pair[0],
                "进度回退：{} -> {}\n完整序列 {:?}\n阶段 {:?}",
                pair[0],
                pair[1],
                values,
                stages
            );
        }
        assert!(values.iter().all(|value| (0.0..=1.0).contains(value)));
        for want in [
            "人物蒙版",
            "身材调整",
            "背景处理",
            "未检测到人脸，已跳过美肤",
            // 本用例没有请求塑形（FaceReshape 无 Default，构造成本高），
            // 因此塑形阶段整段跳过、不产生进度回调，这是预期行为。
            "调色",
            "清晰度",
            "锐化",
            "颗粒",
            "暗角",
            "编码",
        ] {
            assert!(stages.contains(&want), "缺少阶段 {want}: {stages:?}");
        }
        // 美肤被跳过时仍应产出"未评估"的统一 QC 报告，而不是 None/假分数。
        let qc = report.qc.expect("美肤阶段应产出 QC 报告");
        assert_eq!(qc.summary.faces, 0);
        assert!(!qc.visual_quality_available);
    }

    #[test]
    fn beauty_without_faces_does_not_touch_pixels() {
        use crate::image_engine::params::{BeautyParams, FaceBeauty};
        let image: Image16 = Image16::from_pixel(48, 48, Rgba([30_000, 24_000, 20_000, 65535]));
        let params = EditParams {
            faces: vec![FaceBeauty {
                face_id: 0,
                face_uuid: String::new(),
                enabled: true,
                beauty: BeautyParams {
                    skin_smooth: 100.0,
                    ..Default::default()
                },
            }],
            ..Default::default()
        };
        let mut stages = Vec::new();
        let rendered = render_with_progress(
            &image,
            &params,
            &[],
            &CancelToken::default(),
            &mut |_, label| stages.push(label),
        )
        .unwrap();
        assert_eq!(rendered.into_raw(), image.into_raw());
        assert!(stages.iter().any(|label| label.contains("未检测到人脸")));
    }
}
