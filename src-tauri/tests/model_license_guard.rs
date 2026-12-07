//! 随包模型的许可与打包守卫（任务书 §五：模型必须登记名称/许可/SHA256/体积/许可文件）。
//!
//! 这些断言针对的是「已经随包的东西」，成本一次 `metadata` + 一次 SHA256（16MB 级，可接受）：
//! 1. `builtin::ALL` 里每条登记记录必须对应 `resources/` 下真实文件，体积与 SHA256 一致；
//! 2. `resources/models/` 下每个权重文件都必须在登记表里（防止悄悄塞模型绕开许可闸门）；
//! 3. 许可字段与证据、随包 LICENSE 文件、官方发布页 URL 必须齐备；
//! 4. `tauri.conf.json` 的 `bundle.resources` 必须包含这些文件（否则开发机能跑、打包后定位不到）。
//!
//! 不覆盖「权重是否可商用/训练数据是否可商用」——那两个是 `license.rs` 的 Verdict3 字段，
//! 属于需要人工拍板的口径，测试只保证它们被如实登记、不被悄悄抹成空。

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use lumi_retouch_lib::ai_engine::model_registry::builtin;
use sha2::{Digest, Sha256};

fn manifest_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn resources_root() -> PathBuf {
    manifest_root().join("resources")
}

fn sha256_of(path: &Path) -> String {
    let mut file = fs::File::open(path).expect("打开权重文件");
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).expect("读取权重文件");
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    format!("{:x}", hasher.finalize())
}

/// `tauri.conf.json` 的 `bundle.resources` 实际声明的文件（绝对路径）。
///
/// 只检查**真正随包**的权重：`resources/models/` 下可能存在本地可选增强模型
/// （如 `face_parser/faceparser.onnx`，已被 `.gitignore` 且不在打包清单），
/// 它们不属于随包资产，不能套用「随包必须登记许可」的规则。
fn declared_bundle_files() -> BTreeSet<PathBuf> {
    let conf =
        fs::read_to_string(manifest_root().join("tauri.conf.json")).expect("读取 tauri.conf.json");
    let manifest: serde_json::Value = serde_json::from_str(&conf).expect("解析 tauri.conf.json");
    manifest["bundle"]["resources"]
        .as_array()
        .expect("bundle.resources 必须是数组")
        .iter()
        .filter_map(|entry| entry.as_str())
        // 通配项（如 `resources/libraw/*`）不参与权重登记校验。
        .filter(|entry| !entry.contains('*'))
        .map(|entry| manifest_root().join(entry))
        .collect()
}

/// 收集**打包装载**的权重文件（排除 LICENSE / *.md 说明文件与本地可选模型）。
fn bundled_weight_files() -> Vec<PathBuf> {
    let declared = declared_bundle_files();
    fn walk(dir: &Path, declared: &BTreeSet<PathBuf>, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, declared, out);
                continue;
            }
            let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
            let lower = name.to_ascii_lowercase();
            let is_doc =
                lower == "license" || lower.starts_with("license.") || lower.ends_with(".md");
            if !is_doc && declared.contains(&path) {
                out.push(path.clone());
            }
        }
    }
    let mut out = Vec::new();
    walk(&resources_root().join("models"), &declared, &mut out);
    out.sort();
    out
}

#[test]
fn every_registered_model_has_actual_file_with_matching_size_and_hash() {
    assert!(!builtin::ALL.is_empty(), "登记表为空时本测试无意义");
    for spec in builtin::ALL {
        let path = resources_root().join(spec.dir).join(spec.file_name);
        assert!(
            path.is_file(),
            "登记记录 `{}` 指向的文件不存在：{}",
            spec.id,
            path.display()
        );
        let size = fs::metadata(&path).expect("metadata").len();
        assert_eq!(
            size, spec.size_bytes,
            "`{}` 体积不符：登记 {} B，实际 {} B",
            spec.id, spec.size_bytes, size
        );
        let hash = sha256_of(&path);
        assert_eq!(hash, spec.sha256, "`{}` SHA256 不符", spec.id);
    }
}

#[test]
fn every_bundled_model_file_is_registered() {
    let registered: BTreeSet<&str> = builtin::ALL.iter().map(|spec| spec.file_name).collect();
    let files = bundled_weight_files();
    assert!(!files.is_empty(), "没有找到任何随包权重文件");
    for path in &files {
        let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
        assert!(
            registered.contains(name),
            "随包文件 `{}` 未在 model_registry::builtin 登记（新增模型必须登记许可与 SHA256）",
            path.display()
        );
    }
}

#[test]
fn license_evidence_and_bundled_license_are_recorded() {
    for spec in builtin::ALL {
        let license = &spec.license;
        assert!(
            license.spdx.map(str::is_empty) == Some(false),
            "`{}` 缺少 SPDX 许可标识",
            spec.id
        );
        assert!(
            !license.evidence.is_empty(),
            "`{}` 没有登记任何许可证据（URL + 原文摘句 + 访问日期）",
            spec.id
        );
        assert!(
            !license.weights.is_not_allowed(),
            "`{}` 的权重许可被判为不允许，却仍在随包登记表里",
            spec.id
        );
        assert!(
            spec.provenance.weights_url.starts_with("https://"),
            "`{}` 缺少官方发布页 URL",
            spec.id
        );
        assert!(
            spec.provenance.license_url.starts_with("https://"),
            "`{}` 缺少许可原文 URL",
            spec.id
        );
        let bundled = spec
            .provenance
            .bundled_license_file
            .unwrap_or_else(|| panic!("`{}` 未登记随包 LICENSE 文件路径", spec.id));
        // 登记的是「相对仓库根」的路径（src-tauri/resources/...），转到 crate 根校验。
        let rel = bundled.strip_prefix("src-tauri/").unwrap_or(bundled);
        let path = manifest_root().join(rel);
        assert!(
            path.is_file(),
            "`{}` 登记的随包 LICENSE 不存在：{}",
            spec.id,
            path.display()
        );
        assert!(
            !spec.provenance.verified_at.is_empty() && !spec.provenance.verified_by.is_empty(),
            "`{}` 缺少核验时间或核验人",
            spec.id
        );
    }
}

#[test]
fn tauri_bundle_resources_include_every_bundled_model() {
    let conf =
        fs::read_to_string(manifest_root().join("tauri.conf.json")).expect("读取 tauri.conf.json");
    let mut missing = Vec::new();
    for spec in builtin::ALL {
        let resource = format!("{}/{}", spec.dir, spec.file_name);
        if !conf.contains(&resource) {
            missing.push(resource);
        }
    }
    assert!(
        missing.is_empty(),
        "tauri.conf.json 的 bundle.resources 缺少随包模型（打包后会定位不到）：{missing:?}"
    );
    // LICENSE 文件也必须在打包清单里，方便分发时满足署名/许可要求。
    for spec in builtin::ALL {
        let license = manifest_root()
            .join("resources")
            .join(spec.dir)
            .join("LICENSE");
        if license.is_file() {
            assert!(
                conf.contains("LICENSE"),
                "tauri.conf.json 的 bundle.resources 缺少 LICENSE 文件"
            );
        }
    }
}
