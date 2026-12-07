use image::{Rgba, RgbaImage};
use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::perception::face_parsing;
use lumi_retouch_lib::image_engine::buffer::fit_within;
use lumi_retouch_lib::image_engine::decoder;
use std::path::Path;

fn palette() -> [[u8; 3]; 19] {
    [
        [0, 0, 0],
        [235, 206, 178],
        [255, 200, 0],
        [255, 160, 0],
        [60, 200, 60],
        [40, 160, 40],
        [80, 80, 240],
        [210, 170, 140],
        [170, 130, 105],
        [250, 180, 120],
        [215, 175, 150],
        [40, 40, 40],
        [220, 60, 90],
        [170, 30, 70],
        [225, 190, 160],
        [205, 165, 135],
        [120, 120, 220],
        [120, 40, 20],
        [240, 200, 40],
    ]
}

#[test]
fn real_face_parsing_separates_hair_brows_lips_and_eyes() {
    for name in [
        "skin-v3/real/acne-side-02-sedef94.jpg",
        "ai-suite/teeth_smile_01.jpg",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../test-assets")
            .join(name);
        if !path.is_file() {
            eprintln!("[faceparse] missing {name}");
            continue;
        }
        let image = fit_within(&decoder::decode(&path).unwrap().image, 1600);
        let (w, h) = image.dimensions();
        let model = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/models/yunet/face_detection_yunet_2023mar.onnx");
        let faces = FaceEngine::default()
            .detect(&model, &image, w, h, &mut |_, _| {})
            .unwrap();
        let frame = FaceFrame::from_detected(&faces.faces[0], w, h);
        let Some(parsed) = face_parsing::parse_face(&image, &frame).expect("解析") else {
            eprintln!("[faceparse] 可选模型缺失，跳过（scripts/download_optional_models.sh 获取）");
            return;
        };
        // 类直方图统计
        let roi = &parsed.head;
        let mut counts = [0u32; 19];
        // 从各 mask 累加（无法还原 argmax 全类，改按已知类别累计覆盖）
        counts[1] = parsed.skin.alpha.iter().filter(|a| **a > 0.5).count() as u32;
        counts[17] = parsed.hair.alpha.iter().filter(|a| **a > 0.5).count() as u32;
        counts[12] = parsed.lips.alpha.iter().filter(|a| **a > 0.5).count() as u32;
        counts[11] = parsed
            .mouth_inner
            .alpha
            .iter()
            .filter(|a| **a > 0.5)
            .count() as u32;
        counts[4] = parsed.eyes.alpha.iter().filter(|a| **a > 0.5).count() as u32;
        counts[2] = parsed.brows.alpha.iter().filter(|a| **a > 0.5).count() as u32;
        let total = (roi.width * roi.height) as f32;
        eprintln!("[faceparse] {name}: roi {}x{} conf={:.3} elapsed={}ms skin={:.1}% hair={:.1}% lips={:.1}% mouth={:.1}% eyes={:.1}% brows={:.1}%",
            roi.width, roi.height, parsed.confidence, parsed.elapsed_ms,
            counts[1] as f32 / total * 100.0, counts[17] as f32 / total * 100.0,
            counts[12] as f32 / total * 100.0, counts[11] as f32 / total * 100.0,
            counts[4] as f32 / total * 100.0, counts[2] as f32 / total * 100.0);
        // 合成可视化：左=原图 ROI，右=类色块（黑=背景/未知，肤色=skin，深色=hair，红=lips，灰=mouth）
        let pal = palette();
        let mut out = RgbaImage::new(roi.width * 2, roi.height);
        for y in 0..roi.height {
            for x in 0..roi.width {
                let i = (y * roi.width + x) as usize;
                let px = image.get_pixel(roi.x0 as u32 + x, roi.y0 as u32 + y).0;
                out.put_pixel(
                    x,
                    y,
                    Rgba([
                        (px[0] >> 8) as u8,
                        (px[1] >> 8) as u8,
                        (px[2] >> 8) as u8,
                        255,
                    ]),
                );
                let class = if parsed.mouth_inner.alpha[i] > 0.5 {
                    10
                } else if parsed.lips.alpha[i] > 0.5 {
                    12
                } else if parsed.eyes.alpha[i] > 0.5 {
                    4
                } else if parsed.brows.alpha[i] > 0.5 {
                    2
                } else if parsed.hair.alpha[i] > 0.5 {
                    17
                } else if parsed.skin.alpha[i] > 0.5 {
                    1
                } else {
                    0
                };
                let c = pal[class];
                out.put_pixel(roi.width + x, y, Rgba([c[0], c[1], c[2], 255]));
            }
        }
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/ai_engine/stage1");
        std::fs::create_dir_all(&dir).unwrap();
        // 缓存：第一次（可能推理）后，同图同脸再取应命中且结果一致。
        let first = face_parsing::parse_face_cached(&image, &frame).expect("缓存解析");
        let started = std::time::Instant::now();
        let second = face_parsing::parse_face_cached(&image, &frame).expect("缓存解析");
        let cached_ms = started.elapsed().as_millis();
        let (hits, misses, bytes, entries) = face_parsing::cache_stats();
        eprintln!("[faceparse] cache hit={int} misses={misses} bytes={bytes} entries={entries} second_call={cached_ms}ms", int = hits);
        assert!(
            first.is_some() && second.is_some(),
            "缓存后仍应返回解析结果"
        );
        assert_eq!(
            first.as_ref().unwrap().skin.alpha,
            second.as_ref().unwrap().skin.alpha,
            "缓存命中结果应与首次一致"
        );
        assert!(cached_ms < 800, "缓存命中应远快于推理，实际 {cached_ms}ms");
        assert!(hits >= 1, "至少命中一次");

        let out_path = dir.join(format!(
            "faceparsing_{}.png",
            name.replace('/', "_").replace(".jpg", "")
        ));
        out.save(&out_path).unwrap();
        eprintln!("[faceparse] saved {}", out_path.display());

        // 结构断言：分区必须真实存在且比例合理（避免「全判成皮肤」也算通过的假验证）。
        if name.contains("teeth_smile") {
            assert!(counts[1] as f32 / total > 0.15, "皮肤区应有合理占比");
            assert!(counts[17] as f32 / total > 0.05, "头发区应被识别（>5%）");
            assert!(counts[2] as f32 / total > 0.001, "眉毛应被识别");
            assert!(counts[12] as f32 / total > 0.001, "嘴唇应被识别");
            assert!(counts[4] as f32 / total > 0.001, "眼睛应被识别");
        } else {
            assert!(counts[1] as f32 / total > 0.25, "近景脸部皮肤占比应高");
            assert!(counts[17] as f32 / total > 0.05, "长发应被识别为头发");
        }
    }
}
