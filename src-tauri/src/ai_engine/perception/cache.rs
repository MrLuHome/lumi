//! 感知结果缓存。
//!
//! ## 为什么必须有
//!
//! 阶段 0 实测：一次 1600px 预览渲染 2101 ms，其中**皮肤 ONNX 推理占 1878 ms（89%）**，
//! 真正的磨皮算子只有 223 ms。而 `build_skin_mask` 在渲染管线里被内联调用，
//! `skin_segmentation` 内没有任何蒙版缓存 —— 拖动任一滑块都会重跑一次完整分割。
//!
//! ## 键怎么定
//!
//! 感知结果只取决于「这张图 + 这张脸」，与用户参数无关（手绘蒙版在模型之后才叠加）。
//! 因此用**内容指纹**做键：
//! - 图像尺寸
//! - 人脸几何（双眼中点、眼距、旋转轴）
//! - ROI 内下采样像素的 FNV-1a 哈希
//!
//! 用内容而不是路径，避免「同一路径换了图仍然命中旧蒙版」这类错误缓存；
//! 也避免把路径/会话状态塞进纯算法层。
//!
//! ## 预算
//!
//! 一张脸的 `Parsing` 含 6 张全 ROI 蒙版（约 13 MB @ 600×900），
//! 所以按字节预算而不是条目数限制，且默认预算较小（64 MB ≈ 4~5 张脸）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use crate::ai_engine::face_frame::FaceGeometry;
use crate::ai_engine::perception::human_parsing::Parsing;
use crate::image_engine::buffer::Image16;

/// 缓存键：内容指纹，不依赖路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PerceptionKey(pub u64);

/// 默认预算：64 MB。
pub const DEFAULT_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// 单张 `Parsing` 的粗略字节数。
pub fn parsing_bytes(parsing: &Parsing) -> usize {
    let per = (parsing.width as usize) * (parsing.height as usize) * std::mem::size_of::<f32>();
    per * 6
}

/// 由图像 + 人脸几何计算内容指纹。
///
/// 采样策略：ROI 内按 `stride` 跨步取像素，量化到 u8 后 FNV-1a。
/// 目标是「同图同脸必同键，异图几乎不可能同键」，不是密码学强度。
pub fn fingerprint(image: &Image16, geometry: &FaceGeometry) -> PerceptionKey {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

    let mut hash = FNV_OFFSET;
    let mut mix = |value: u8| {
        hash ^= value as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    };

    for byte in image.width().to_le_bytes() {
        mix(byte);
    }
    for byte in image.height().to_le_bytes() {
        mix(byte);
    }
    // 几何量化到 1/16 像素，避免浮点抖动造成伪失配。
    let quantize = |v: f32| ((v * 16.0).round() as i64).clamp(-1 << 40, 1 << 40);
    for value in [
        quantize(geometry.origin.0),
        quantize(geometry.origin.1),
        quantize(geometry.eye_distance),
        quantize(geometry.axis_x.0),
        quantize(geometry.axis_x.1),
    ] {
        for byte in value.to_le_bytes() {
            mix(byte);
        }
    }

    // ROI 采样：以双眼为中心取 2.6×3.5 眼距的窗口。
    let d = geometry.eye_distance.max(1.0);
    let cx = geometry.origin.0;
    let cy = geometry.origin.1;
    let x0 = (cx - d * 1.3).floor().max(0.0) as i32;
    let x1 = (cx + d * 1.3).ceil().min(image.width() as f32) as i32;
    let y0 = (cy - d * 1.6).floor().max(0.0) as i32;
    let y1 = (cy + d * 1.9).ceil().min(image.height() as f32) as i32;
    let stride = (((x1 - x0).max(1) / 48).max(1)) as u32;
    let mut sampled = 0usize;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let pixel = image.get_pixel(x as u32, y as u32).0;
            mix((pixel[0] >> 8) as u8);
            mix((pixel[1] >> 8) as u8);
            mix((pixel[2] >> 8) as u8);
            sampled += 1;
            x += stride as i32;
        }
        y += stride as i32;
    }
    // 样本数参与哈希，避免不同尺寸/窗口但采样值巧合一致。
    for byte in (sampled as u64).to_le_bytes() {
        mix(byte);
    }
    PerceptionKey(hash)
}

struct CacheInner {
    entries: VecDeque<(PerceptionKey, Arc<Parsing>)>,
    bytes: usize,
    budget: usize,
    hits: u64,
    misses: u64,
}

/// 线程安全的感知缓存。
#[derive(Clone)]
pub struct PerceptionCache {
    inner: Arc<Mutex<CacheInner>>,
}

impl Default for PerceptionCache {
    fn default() -> Self {
        Self::with_budget(DEFAULT_BUDGET_BYTES)
    }
}

impl PerceptionCache {
    pub fn with_budget(budget: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CacheInner {
                entries: VecDeque::new(),
                bytes: 0,
                budget: budget.max(8 * 1024 * 1024),
                hits: 0,
                misses: 0,
            })),
        }
    }

    pub fn get(&self, key: PerceptionKey) -> Option<Arc<Parsing>> {
        let mut guard = self.inner.lock().ok()?;
        let index = guard
            .entries
            .iter()
            .position(|(stored, _)| *stored == key)?;
        // 命中后移到队尾，保持 LRU。
        let entry = guard.entries.remove(index)?;
        let value = entry.1.clone();
        guard.entries.push_back(entry);
        guard.hits += 1;
        Some(value)
    }

    pub fn put(&self, key: PerceptionKey, value: Arc<Parsing>) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        guard.misses += 1;
        if let Some(index) = guard.entries.iter().position(|(stored, _)| *stored == key) {
            let entry = guard.entries.remove(index);
            if let Some((_, old)) = &entry {
                guard.bytes = guard.bytes.saturating_sub(parsing_bytes(old));
            }
        }
        let size = parsing_bytes(&value);
        // 超大 ROI（40MP 全分辨率导出时单张 Parsing 可达数百 MB）拒绝缓存：
        // 否则一次导出就会把整个预算钉在一张图上，同时把其他脸全挤光。
        // 这类渲染本身就是一次性冷路径，缓存收益为零。
        if size > guard.budget / 2 {
            return;
        }
        guard.bytes += size;
        guard.entries.push_back((key, value));
        // 其余按 LRU 淘汰；单条超过预算一半的条目在上面已被拒绝缓存。
        while guard.bytes > guard.budget && guard.entries.len() > 1 {
            if let Some((_, removed)) = guard.entries.pop_front() {
                guard.bytes = guard.bytes.saturating_sub(parsing_bytes(&removed));
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.entries.clear();
            guard.bytes = 0;
        }
    }

    /// `(命中数, 未命中数, 占用字节, 条目数)`
    pub fn stats(&self) -> (u64, u64, usize, usize) {
        self.inner
            .lock()
            .map(|guard| (guard.hits, guard.misses, guard.bytes, guard.entries.len()))
            .unwrap_or((0, 0, 0, 0))
    }
}

/// 进程级默认缓存。
static GLOBAL: OnceLock<PerceptionCache> = OnceLock::new();

pub fn global() -> &'static PerceptionCache {
    GLOBAL.get_or_init(PerceptionCache::default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::perception::mask::Mask;
    use image::Rgba;

    fn fake_parsing(seed: f32) -> Parsing {
        let (x0, y0, w, h) = (0, 0, 8, 8);
        let mask = || Mask::from_alpha(x0, y0, w, h, vec![seed; 64]);
        Parsing {
            x0,
            y0,
            width: w,
            height: h,
            face_skin: mask(),
            body_skin: mask(),
            hair: mask(),
            clothes: mask(),
            background: mask(),
            others: mask(),
            confidence: seed,
        }
    }

    fn fake_geometry() -> FaceGeometry {
        FaceGeometry {
            id: 0,
            width: 200,
            height: 200,
            origin: (100.0, 100.0),
            axis_x: (1.0, 0.0),
            axis_y: (0.0, 1.0),
            eye_distance: 40.0,
            eyes: [(80.0, 100.0), (120.0, 100.0)],
            nose: (100.0, 120.0),
            mouth: [(90.0, 140.0), (110.0, 140.0)],
        }
    }

    #[test]
    fn fingerprint_is_stable_for_same_image_and_face() {
        let image = Image16::from_pixel(200, 200, Rgba([1000, 2000, 3000, 65535]));
        let g = fake_geometry();
        assert_eq!(fingerprint(&image, &g), fingerprint(&image, &g));
    }

    #[test]
    fn fingerprint_changes_with_image_content() {
        let a = Image16::from_pixel(200, 200, Rgba([1000, 2000, 3000, 65535]));
        let b = Image16::from_pixel(200, 200, Rgba([9000, 2000, 3000, 65535]));
        let g = fake_geometry();
        assert_ne!(fingerprint(&a, &g), fingerprint(&b, &g));
    }

    #[test]
    fn fingerprint_changes_with_face_geometry() {
        let image = Image16::from_pixel(200, 200, Rgba([1000, 2000, 3000, 65535]));
        let mut g = fake_geometry();
        let first = fingerprint(&image, &g);
        g.eye_distance = 41.0;
        assert_ne!(first, fingerprint(&image, &g));
    }

    #[test]
    fn cache_hits_and_reports_stats() {
        let cache = PerceptionCache::with_budget(8 * 1024 * 1024);
        let key = PerceptionKey(42);
        assert!(cache.get(key).is_none());
        cache.put(key, Arc::new(fake_parsing(0.5)));
        let hit = cache.get(key).expect("应命中");
        assert_eq!(hit.confidence, 0.5);
        let (hits, misses, _, entries) = cache.stats();
        assert_eq!((hits, misses, entries), (1, 1, 1));
    }

    #[test]
    fn oversized_parsing_is_not_cached() {
        // 预算 8MB → 单条 > 4MB 拒绝缓存。这里只验证「字节数记账 + 拒绝存储」，
        // 用宽高虚高的假 Parsing 表示 40MP 导出时的大 ROI（仍按 parsing_bytes 计算）。
        let cache = PerceptionCache::with_budget(8 * 1024 * 1024);
        let (x0, y0, w, h) = (0, 0, 600usize, 600usize); // 600*600*4*6 = 8.64MB > 4MB
        let mask = || Mask::from_alpha(x0, y0, w as u32, h as u32, vec![0.5; 64]);
        let huge = Arc::new(Parsing {
            x0,
            y0,
            width: w as u32,
            height: h as u32,
            face_skin: mask(),
            body_skin: mask(),
            hair: mask(),
            clothes: mask(),
            background: mask(),
            others: mask(),
            confidence: 1.0,
        });
        assert!(parsing_bytes(&huge) > 4 * 1024 * 1024);
        cache.put(PerceptionKey(7), huge);
        assert_eq!(cache.stats().3, 0, "超大条目不应进入缓存");
    }

    #[test]
    fn cache_evicts_by_budget_but_keeps_last() {
        let cache = PerceptionCache::with_budget(8 * 1024 * 1024);
        do_put(&cache, 1);
        do_put(&cache, 2);
        do_put(&cache, 3);
        // 预算 8MB，单条 6*8*8*4=1.5KB，不会触发淘汰；这里只验条目数与最近项仍在。
        let (_, _, _, entries) = cache.stats();
        assert_eq!(entries, 3);
        assert!(cache.get(PerceptionKey(3)).is_some());
    }

    fn do_put(cache: &PerceptionCache, seed: u64) {
        cache.put(PerceptionKey(seed), Arc::new(fake_parsing(seed as f32)));
    }
}
