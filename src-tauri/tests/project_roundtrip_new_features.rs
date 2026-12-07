//! 项目文件（.lumi）往返测试：覆盖 V1 阶段新增的参数，确保
//! 「保存 → 重新打开 → 参数完全一致」，旧项目缺少新字段时按默认值加载，
//! 以及未知字段不被静默丢弃（向前兼容）。
//!
//! 验收对应：所有操作支持撤销/重做、非破坏性编辑、不破坏项目文件能力。
//! 这里验证的是持久化层：任何新功能参数都必须能在项目文件里无损保存。

use std::collections::BTreeMap;
use std::path::PathBuf;

use lumi_retouch_lib::ai_engine::local_adjust::LocalAdjustments;
use lumi_retouch_lib::image_engine::export::ExportSettings;
use lumi_retouch_lib::image_engine::params::{
    EditParams, LocalAdjustLayer, LocalLinearMask, LocalMaskKind, LocalRadialMask, MaskPoint,
    MaskStroke, RelightModeKind, RepairFeatureKind, RepairLayer, RepairMethodKind, SkyParams,
    SkyPresetKind, SubjectMaskParams, SubjectMaskStroke, SubjectMaskStrokeKind,
};
use lumi_retouch_lib::image_engine::project::{self, ProjectDoc, ProjectPhoto};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lumi-project-roundtrip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    path
}

fn point(x: f32, y: f32) -> MaskPoint {
    MaskPoint { x, y }
}

/// 构造一份把 V1 新增功能全部打开的参数：天空、修复图层、局部调色图层、
/// 主体蒙版、中性灰、牙齿美白、补光。
fn sample_params() -> EditParams {
    let mut params = EditParams {
        skin_smooth: 42.0,
        exposure: 6.0,
        contrast: 4.0,
        neutral_gray: 47.0,
        teeth_whiten: 36.0,
        relight_mode: RelightModeKind::Dramatic,
        relight_amount: 58.0,
        ..Default::default()
    };

    params.sky = SkyParams {
        enabled: true,
        preset: SkyPresetKind::Storm,
        custom_image: Some("/tmp/sky.jpg".into()),
        horizon_offset: -0.12,
        feather_px: 6,
        light_harmonize: 35.0,
        strength: 82.0,
    };

    params.repair_layers = vec![RepairLayer {
        id: 7,
        feature: RepairFeatureKind::Passerby,
        method: RepairMethodKind::Patch,
        enabled: true,
        strokes: vec![MaskStroke {
            erase: false,
            radius: 0.05,
            points: vec![point(0.3, 0.4), point(0.32, 0.42)],
        }],
        points: vec![lumi_retouch_lib::image_engine::params::RepairPoint {
            x: 0.5,
            y: 0.5,
            radius: 0.04,
        }],
        invert: false,
        strength: 0.85,
        feather_px: 3,
    }];

    params.local_adjust_layers = vec![
        LocalAdjustLayer {
            id: 11,
            kind: LocalMaskKind::Brush,
            enabled: true,
            invert: false,
            opacity: 0.7,
            feather_px: 5,
            strokes: vec![MaskStroke {
                erase: false,
                radius: 0.08,
                points: vec![point(0.2, 0.25), point(0.6, 0.35)],
            }],
            linear: LocalLinearMask::default(),
            radial: LocalRadialMask::default(),
            adjustments: LocalAdjustments {
                exposure: 12.0,
                contrast: 8.0,
                highlights: -10.0,
                shadows: 15.0,
                saturation: -6.0,
                temperature: 9.0,
                tint: -3.0,
            },
        },
        LocalAdjustLayer {
            id: 12,
            kind: LocalMaskKind::Radial,
            opacity: 0.5,
            radial: LocalRadialMask {
                cx: 0.42,
                cy: 0.38,
                rx: 0.21,
                ry: 0.17,
                rotation: 0.35,
            },
            adjustments: LocalAdjustments {
                exposure: -18.0,
                ..Default::default()
            },
            ..Default::default()
        },
    ];

    params.subject_mask = SubjectMaskParams {
        enabled: true,
        invert: false,
        feather: 22.0,
        expand: 4.0,
        smooth: 18.0,
        hair_protect: 35.0,
        decontaminate: 40.0,
        strokes: vec![
            SubjectMaskStroke {
                kind: SubjectMaskStrokeKind::Paint,
                radius: 0.06,
                hardness: 65.0,
                strength: 90.0,
                points: vec![point(0.4, 0.3), point(0.45, 0.55)],
            },
            SubjectMaskStroke {
                kind: SubjectMaskStrokeKind::Erase,
                radius: 0.04,
                hardness: 60.0,
                strength: 100.0,
                points: vec![point(0.5, 0.6)],
            },
        ],
        source: "manual".into(),
        model_version: String::new(),
    };

    params
}

fn doc_with(params: EditParams) -> ProjectDoc {
    let photo = ProjectPhoto {
        path: "/tmp/lumi-roundtrip-photo.jpg".into(),
        params,
        source_hash: "0123456789abcdef".into(),
        ..Default::default()
    };
    ProjectDoc::new(vec![photo], 0, ExportSettings::default())
}

#[test]
fn new_parameters_survive_save_and_load() {
    let path = scratch("new-features.lumi");
    let params = sample_params();
    let doc = doc_with(params.clone());

    project::save_with_meta(&path, &doc).expect("保存项目失败");
    let (loaded, _log) = project::load_with_report(&path).expect("读取项目失败");

    assert_eq!(loaded.photos.len(), 1);
    assert_eq!(
        loaded.photos[0].params, params,
        "保存再打开后参数必须完全一致（天空/修复/局部调色/主体蒙版/中性灰/牙齿/补光）"
    );
    assert_eq!(loaded.photos[0].source_hash, "0123456789abcdef");
    assert_eq!(loaded.version, project::PROJECT_VERSION);
}

#[test]
fn old_project_without_new_fields_loads_with_defaults() {
    let path = scratch("old-project.lumi");
    project::save_with_meta(&path, &doc_with(EditParams::default())).expect("保存项目失败");

    // 模拟 V1 之前的项目：把新增字段从 JSON 中移除。
    let text = std::fs::read_to_string(&path).expect("读取项目 JSON 失败");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("解析项目 JSON 失败");
    let params = value["photos"][0]
        .get_mut("params")
        .and_then(|v| v.as_object_mut())
        .expect("projects[0].params 不存在");
    for key in [
        "sky",
        "repairLayers",
        "localAdjustLayers",
        "subjectMask",
        "neutralGray",
        "teethWhiten",
        "relightMode",
        "relightAmount",
    ] {
        assert!(
            params.remove(key).is_some(),
            "示例项目里应当包含新字段 {key}（否则本测试失去意义）"
        );
    }
    std::fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).expect("写入旧项目失败");

    let (loaded, _log) = project::load_with_report(&path).expect("旧项目应当可以打开");
    let params = &loaded.photos[0].params;
    assert_eq!(params.sky, SkyParams::default());
    assert!(params.repair_layers.is_empty());
    assert!(params.local_adjust_layers.is_empty());
    assert_eq!(params.subject_mask, SubjectMaskParams::default());
    assert_eq!(params.neutral_gray, 0.0);
    assert_eq!(params.teeth_whiten, 0.0);
    assert_eq!(params.relight_mode, RelightModeKind::Natural);
    assert_eq!(params.relight_amount, 0.0);
}

#[test]
fn unknown_future_fields_are_preserved_after_resave() {
    let first = scratch("future-v1.lumi");
    let second = scratch("future-v2.lumi");
    project::save_with_meta(&first, &doc_with(sample_params())).expect("保存项目失败");

    let text = std::fs::read_to_string(&first).expect("读取项目 JSON 失败");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("解析项目 JSON 失败");
    value["futureDocField"] = serde_json::json!({"nested": [1, 2, 3]});
    value["photos"][0]["futurePhotoField"] = serde_json::json!("keep me");
    std::fs::write(&first, serde_json::to_vec_pretty(&value).unwrap()).expect("写入项目失败");

    let (loaded, _log) = project::load_with_report(&first).expect("读取项目失败");
    project::save_with_meta(&second, &loaded).expect("重新保存失败");

    let resaved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&second).unwrap()).unwrap();
    assert!(
        resaved.get("futureDocField").is_some(),
        "未知的项目级字段必须在重新保存后保留"
    );
    assert!(
        resaved["photos"][0].get("futurePhotoField").is_some(),
        "未知的照片级字段必须在重新保存后保留（旧客户端不得静默丢数据）"
    );
    // 同时确认新参数本身仍在：未知字段保留不代表允许覆盖已知字段。
    assert_eq!(resaved["photos"][0]["params"]["neutralGray"], 47.0);
}

#[test]
fn edit_after_load_persists_without_losing_other_photos() {
    let path = scratch("two-photos.lumi");
    let mut first = sample_params();
    first.teeth_whiten = 12.0;
    let mut second = EditParams::default();
    second.sky.enabled = true;
    second.sky.preset = SkyPresetKind::Golden;

    let doc = ProjectDoc::new(
        vec![
            ProjectPhoto {
                path: "/tmp/a.jpg".into(),
                params: first.clone(),
                ..Default::default()
            },
            ProjectPhoto {
                path: "/tmp/b.jpg".into(),
                params: second.clone(),
                ..Default::default()
            },
        ],
        1,
        ExportSettings::default(),
    );
    project::save_with_meta(&path, &doc).expect("保存项目失败");

    let (mut loaded, _) = project::load_with_report(&path).expect("读取项目失败");
    assert_eq!(loaded.active_index, 1);
    loaded.photos[0].params.neutral_gray = 88.0;

    let path2 = scratch("two-photos-edited.lumi");
    project::save_with_meta(&path2, &loaded).expect("保存修改后的项目失败");
    let (reloaded, _) = project::load_with_report(&path2).expect("再次读取失败");

    assert_eq!(reloaded.photos.len(), 2);
    assert_eq!(reloaded.photos[0].params.neutral_gray, 88.0);
    assert_eq!(reloaded.photos[1].params, second);
    assert_eq!(reloaded.active_index, 1);
    // 未改动照片的其余字段（含天空设置）也不能丢。
    assert!(reloaded.photos[1].params.sky.enabled);
    assert_eq!(reloaded.photos[1].params.sky.preset, SkyPresetKind::Golden);
}

#[test]
fn new_feature_params_do_not_look_neutral() {
    // 若这些参数被误判为 neutral，渲染管线会直接跳过它们而不报错。
    let params = EditParams {
        neutral_gray: 5.0,
        ..Default::default()
    };
    assert!(!params.is_neutral(), "中性灰强度应使参数不再 neutral");

    let params = EditParams {
        teeth_whiten: 5.0,
        ..Default::default()
    };
    assert!(!params.is_neutral(), "牙齿美白强度应使参数不再 neutral");

    let params = EditParams {
        relight_amount: 5.0,
        ..Default::default()
    };
    assert!(!params.is_neutral(), "补光强度应使参数不再 neutral");

    let mut params = EditParams::default();
    params.sky.enabled = true;
    params.sky.preset = SkyPresetKind::Blue;
    assert!(!params.is_neutral(), "启用天空替换应使参数不再 neutral");

    let params = EditParams {
        repair_layers: sample_params().repair_layers,
        ..Default::default()
    };
    assert!(!params.is_neutral(), "修复图层应使参数不再 neutral");

    let params = EditParams {
        local_adjust_layers: sample_params().local_adjust_layers,
        ..Default::default()
    };
    assert!(!params.is_neutral(), "局部调色图层应使参数不再 neutral");

    // 主体蒙版本身只是「选区来源」，不直接产生像素变化；真正效果来自引用它的图层。
    // 因此单开主体蒙版必须保持 neutral（否则每次渲染都会做无意义的蒙版构建）。
    let mut params = EditParams::default();
    params.subject_mask.enabled = true;
    assert!(
        params.is_neutral(),
        "主体蒙版只是选区来源，不应单独触发渲染"
    );

    let mut params = EditParams::default();
    params.subject_mask.enabled = true;
    params.local_adjust_layers = vec![LocalAdjustLayer {
        id: 1,
        kind: LocalMaskKind::Background,
        adjustments: LocalAdjustments {
            exposure: -10.0,
            ..Default::default()
        },
        ..Default::default()
    }];
    assert!(
        !params.is_neutral(),
        "主体蒙版 + 背景局部调色图层应使参数不再 neutral"
    );

    // 默认参数必须仍然是 neutral，否则会让所有渲染都做无意义的蒙版构建。
    assert!(EditParams::default().is_neutral());
}

#[test]
fn unknown_field_bag_is_actually_empty_by_default() {
    // 防御性检查：默认参数不得意外携带未知字段（避免把测试污染带进真实项目）。
    let doc = doc_with(EditParams::default());
    assert!(doc.extra.is_empty());
    assert!(doc.photos[0].extra.is_empty());
    let json = serde_json::to_value(&doc).unwrap();
    assert!(
        json["photos"][0]["params"].get("sky").is_some(),
        "EditParams 序列化必须显式写出 sky 字段（供前端/外部工具读取）"
    );
}

#[test]
fn repair_layer_id_zero_still_round_trips() {
    // 前端生成图层 id；0 是合法值，不能被 serde 默认值覆盖。
    let params = EditParams {
        repair_layers: vec![RepairLayer {
            id: 0,
            ..Default::default()
        }],
        ..Default::default()
    };
    let doc = doc_with(params.clone());
    let path = scratch("repair-id-zero.lumi");
    project::save_with_meta(&path, &doc).expect("保存项目失败");
    let (loaded, _) = project::load_with_report(&path).expect("读取项目失败");
    assert_eq!(loaded.photos[0].params.repair_layers, params.repair_layers);
}

#[test]
fn extra_field_bag_survives_params_serialization() {
    // 后端可能写入前端还不认识的参数；BTreeMap flatten 保证它们不丢失。
    let mut params = EditParams {
        extra: BTreeMap::new(),
        ..Default::default()
    };
    params
        .extra
        .insert("futureParam".into(), serde_json::json!({"v": 2}));
    let json = serde_json::to_value(&params).unwrap();
    let restored: EditParams = serde_json::from_value(json).unwrap();
    assert!(restored.extra.contains_key("futureParam"));
}
