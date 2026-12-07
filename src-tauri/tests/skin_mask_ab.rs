//! 蒙版 A/B 量测：旧「整图 6 类 + 几何五官椭圆」蒙版 vs 新 BiSeNet 19 类人脸分区。
//! 只量测、不改默认行为：验证新分区能把头发/唇/眼睛从可磨皮区里排掉多少。
use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};
use lumi_retouch_lib::ai::face::FaceEngine;
use lumi_retouch_lib::ai_engine::face_frame::FaceFrame;
use lumi_retouch_lib::ai_engine::perception::face_parsing;
use lumi_retouch_lib::ai_engine::skin_segmentation::build_skin_mask;
use lumi_retouch_lib::image_engine::buffer::{fit_within, Image16};
use lumi_retouch_lib::image_engine::decoder;

fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../test-assets")
}

fn yunet() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources/models/yunet/face_detection_yunet_2023mar.onnx")
}

fn face0(image: &Image16) -> Option<FaceFrame> {
    let (w, h) = image.dimensions();
    let engine = FaceEngine::default();
    let detected = engine.detect(&yunet(), image, w, h, &mut |_, _| {}).ok()?;
    detected
        .faces
        .first()
        .map(|face| FaceFrame::from_detected(face, w, h))
}

fn summarize(name: &str, image: &Image16, frame: &FaceFrame) -> Option<()> {
    let current = build_skin_mask(image, frame, &Default::default()).ok()?;
    let parsed = face_parsing::parse_face_cached(image, frame)
        .ok()
        .flatten()?;
    let fine = &parsed.skin;
    let (w, h) = image.dimensions();
    let (x0, y0, x1, y1) = (
        fine.x0,
        fine.y0,
        fine.x0 + fine.width as i32,
        fine.y0 + fine.height as i32,
    );

    let mut hair_n = 0u64;
    let mut hair_in_current = 0u64;
    let mut hair_current_alpha = 0f64;
    let mut hair_fine_alpha = 0f64;
    let mut lips_n = 0u64;
    let mut lips_current_alpha = 0f64;
    let mut lips_fine_alpha = 0f64;
    let mut fine_active = 0u64;
    let mut current_active_in_fine = 0u64;

    for y in y0.max(0)..y1.min(h as i32) {
        for x in x0.max(0)..x1.min(w as i32) {
            let hair = parsed.hair.at(x as u32, y as u32);
            let lips = parsed
                .lips
                .at(x as u32, y as u32)
                .max(parsed.mouth_inner.at(x as u32, y as u32));
            let skin = fine.at(x as u32, y as u32);
            let current_alpha = if x >= current.x0
                && y >= current.y0
                && x < current.x0 + current.width as i32
                && y < current.y0 + current.height as i32
            {
                current.alpha[((y - current.y0) as usize) * current.width as usize
                    + (x - current.x0) as usize]
            } else {
                0.0
            };
            if hair > 0.5 {
                hair_n += 1;
                hair_current_alpha += current_alpha as f64;
                hair_fine_alpha += skin as f64;
                if current_alpha > 0.5 {
                    hair_in_current += 1;
                }
            }
            if lips > 0.5 {
                lips_n += 1;
                lips_current_alpha += current_alpha as f64;
                lips_fine_alpha += skin as f64;
            }
            if skin > 0.5 {
                fine_active += 1;
            }
            if current_alpha > 0.5 && skin > 0.5 {
                current_active_in_fine += 1;
            }
        }
    }
    let area = ((x1 - x0).max(1) * (y1 - y0).max(1)) as f64;
    eprintln!(
        "[mask-ab] {name}: roi={}x{} 新蒙版皮肤={:.1}% 旧蒙版命中新皮肤={:.1}% | 头发像素 {} 个：旧蒙版纳入 {:.1}%（其中 alpha>0.5 占 {:.1}%），新皮肤 alpha 均值 {:.2} | 唇/嘴内 {} 个：旧 alpha {:.2}，新皮肤 alpha {:.2}",
        fine.width,
        fine.height,
        fine_active as f64 / area * 100.0,
        current_active_in_fine as f64 / fine_active.max(1) as f64 * 100.0,
        hair_n,
        hair_in_current as f64 / hair_n.max(1) as f64 * 100.0,
        hair_current_alpha / hair_n.max(1) as f64,
        hair_fine_alpha / hair_n.max(1) as f64,
        lips_n,
        lips_current_alpha / lips_n.max(1) as f64,
        lips_fine_alpha / lips_n.max(1) as f64
    );

    // 可视化：红=新法判为头发/唇（应被排除），绿=新皮肤，蓝=旧蒙版 alpha。
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let pixel = image.get_pixel(x, y).0;
            let base = [
                (pixel[0] >> 8) as u8,
                (pixel[1] >> 8) as u8,
                (pixel[2] >> 8) as u8,
            ];
            let skin = fine.at(x, y);
            let hair = parsed.hair.at(x, y);
            let lips = parsed.lips.at(x, y).max(parsed.mouth_inner.at(x, y));
            let current_alpha = if x as i32 >= current.x0
                && y as i32 >= current.y0
                && (x as i32) < current.x0 + current.width as i32
                && (y as i32) < current.y0 + current.height as i32
            {
                current.alpha[((y as i32 - current.y0) as usize) * current.width as usize
                    + (x as i32 - current.x0) as usize]
            } else {
                0.0
            };
            let r =
                (base[0] as f32 * 0.65 + if hair > 0.5 || lips > 0.5 { 90.0 } else { 0.0 }) as u8;
            let g = (base[1] as f32 * 0.65 + skin * 90.0) as u8;
            let b = (base[2] as f32 * 0.55 + current_alpha * 110.0) as u8;
            out.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/assets/ai_engine/stage2/mask_ab");
    std::fs::create_dir_all(&dir).unwrap();
    out.save(dir.join(format!("{name}.png"))).unwrap();
    Some(())
}

#[test]
fn skin_mask_ab_real_photos() {
    for path in [
        assets().join("skin-v3/real/acne-side-02-sedef94.jpg"),
        assets().join("ai-suite/teeth_smile_01.jpg"),
        assets().join("skin-v3/real/normal-frontal-15-beer.jpg"),
    ] {
        if !path.is_file() {
            eprintln!("[mask-ab] missing {}", path.display());
            continue;
        }
        let image = fit_within(&decoder::decode(&path).unwrap().image, 1600);
        let Some(frame) = face0(&image) else {
            eprintln!("[mask-ab] {} 未检测到人脸，跳过", path.display());
            continue;
        };
        let Some(parsed) = face_parsing::parse_face_cached(&image, &frame)
            .ok()
            .flatten()
        else {
            eprintln!("[mask-ab] 人脸分区模型缺失，跳过");
            return;
        };
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        summarize(&name, &image, &frame).expect("量测");
        assert!(parsed.confidence > 0.2, "分区置信度应有效");
    }
}
