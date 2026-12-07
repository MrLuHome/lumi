//! 大图导出内存预估（**诚实提示，不强制阻拦**）。
//!
//! 16-bit RGBA 管线在导出时会同时持有：缓存源图 clone、渲染输出、若干中间缓冲
//! （频率平面、蒙版、伪影扫描副本）以及解码/编码峰值。release 实测见
//! `docs/SKIN_ENGINE_V3_PERFORMANCE.md`：38.9MP 场景整进程峰值 RSS ≈ 3.24GB。
//!
//! 这里用 64 B/像素做保守估算，并在预计峰值超过 2 GiB 时给用户一条可读提示。
//! 估算值只用于「提醒」，不参与任何渲染决策，也不会改变输出。

/// 经验估算：每像素 64 B（含源图、输出、中间缓冲与编解码峰值）。
pub const ESTIMATED_BYTES_PER_PIXEL: u64 = 64;

/// 预计峰值超过该值（2 GiB）时提示用户。
pub const MEMORY_WARN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// 估算单张图的导出峰值内存（字节）。未知尺寸（0）返回 0。
pub fn estimate_peak_bytes(width: u32, height: u32) -> u64 {
    (width as u64)
        .saturating_mul(height as u64)
        .saturating_mul(ESTIMATED_BYTES_PER_PIXEL)
}

/// 百万像素数（展示用）。
pub fn megapixels(width: u32, height: u32) -> f64 {
    (width as f64 * height as f64) / 1_000_000.0
}

/// 需要在导出结果里提示用户的内存提醒；低于阈值返回 `None`。
pub fn memory_warning(width: u32, height: u32) -> Option<String> {
    let bytes = estimate_peak_bytes(width, height);
    if bytes < MEMORY_WARN_BYTES {
        return None;
    }
    Some(format!(
        "当前图片约 {:.1}MP，预计导出峰值内存约 {:.1}GB（按 64B/像素估算）。\
         内存紧张时请关闭其他应用或先缩小尺寸；此提示不会阻止导出。",
        megapixels(width, height),
        bytes as f64 / (1024.0 * 1024.0 * 1024.0)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_scales_with_pixels() {
        assert_eq!(estimate_peak_bytes(0, 0), 0);
        assert_eq!(estimate_peak_bytes(1000, 1000), 64_000_000);
        assert!(estimate_peak_bytes(2000, 2000) > estimate_peak_bytes(1000, 1000));
        // 40MP：约 2.38 GiB
        let bytes_40mp = estimate_peak_bytes(7300, 5480);
        assert!(bytes_40mp > MEMORY_WARN_BYTES);
    }

    #[test]
    fn normal_sizes_do_not_warn() {
        assert!(memory_warning(1920, 1080).is_none());
        assert!(memory_warning(3000, 2000).is_none());
        // 24MP ≈ 1.43 GiB，低于阈值
        assert!(memory_warning(6000, 4000).is_none());
    }

    #[test]
    fn large_images_warn_with_actionable_text() {
        let warning = memory_warning(7300, 5480).expect("40MP 应提示");
        assert!(
            warning.contains("40.0MP") || warning.contains("40.0"),
            "{warning}"
        );
        assert!(warning.contains("峰值内存"), "{warning}");
        assert!(warning.contains("不会阻止导出"), "{warning}");
    }

    #[test]
    fn megapixels_rounds_to_expected_value() {
        assert!((megapixels(4000, 3000) - 12.0).abs() < 1e-9);
        assert!((megapixels(7300, 5480) - 40.004).abs() < 0.01);
    }
}
