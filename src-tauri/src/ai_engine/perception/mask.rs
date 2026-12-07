//! 统一蒙版数据结构。
//!
//! 全仓所有区域（皮肤 / 头发 / 衣服 / 背景 / 五官保护 / 人物）统一用这一种类型，
//! 避免「每种蒙版一套坐标系、一套 alpha 语义」的历史问题。
//!
//! ## 坐标系规范（**必须遵守**）
//!
//! - 蒙版只保存**图像素坐标**下的一个矩形 ROI：`(x0, y0, width, height)`。
//! - `alpha[i]` 对应图像像素 `(x0 + i % width, y0 + i / width)`，取值 `0.0..=1.0`。
//! - `at(x, y)` 接收**全图**坐标，ROI 外返回 0。
//! - 任何 provider 输出都必须落到这套约定上；不允许出现「归一化坐标 alpha」。
//! - 分辨率：蒙版分辨率 = 生成它的那张图的像素分辨率。跨分辨率复用必须先显式重采样。

/// 0..1 的 alpha 蒙版，带像素 ROI。
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    pub x0: i32,
    pub y0: i32,
    pub width: u32,
    pub height: u32,
    /// 与 ROI 同尺寸的 alpha。
    pub alpha: Vec<f32>,
}

impl Mask {
    /// 全 0 蒙版。
    pub fn empty(x0: i32, y0: i32, width: u32, height: u32) -> Self {
        Self {
            x0,
            y0,
            width,
            height,
            alpha: vec![0.0; (width.max(1) as usize) * (height.max(1) as usize)],
        }
    }

    /// 全 1 蒙版。
    pub fn full(x0: i32, y0: i32, width: u32, height: u32) -> Self {
        Self {
            x0,
            y0,
            width,
            height,
            alpha: vec![1.0; (width.max(1) as usize) * (height.max(1) as usize)],
        }
    }

    /// 从 alpha 构造；长度不符时按缺失补 0（不让坏数据 panic 掉渲染链）。
    pub fn from_alpha(x0: i32, y0: i32, width: u32, height: u32, mut alpha: Vec<f32>) -> Self {
        let expected = (width.max(1) as usize) * (height.max(1) as usize);
        if alpha.len() != expected {
            alpha.resize(expected, 0.0);
        }
        Self {
            x0,
            y0,
            width,
            height,
            alpha,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.alpha.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.alpha.is_empty() || self.alpha.iter().all(|value| *value <= 0.001)
    }

    /// 全图坐标取样；ROI 外返回 0。
    #[inline]
    pub fn at(&self, x: u32, y: u32) -> f32 {
        let local_x = x as i32 - self.x0;
        let local_y = y as i32 - self.y0;
        if local_x < 0
            || local_y < 0
            || local_x >= self.width as i32
            || local_y >= self.height as i32
        {
            return 0.0;
        }
        let index = (local_y as u32 * self.width + local_x as u32) as usize;
        self.alpha.get(index).copied().unwrap_or(0.0)
    }

    /// ROI 内局部坐标取样（不做 ROI 偏移，越界返回 0）。
    #[inline]
    pub fn at_local(&self, local_x: u32, local_y: u32) -> f32 {
        if local_x >= self.width || local_y >= self.height {
            return 0.0;
        }
        let index = (local_y * self.width + local_x) as usize;
        self.alpha.get(index).copied().unwrap_or(0.0)
    }

    /// 迭代 `(全图 x, 全图 y, alpha)`。
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32, f32)> + '_ {
        self.alpha.iter().enumerate().map(move |(index, value)| {
            let local_x = index as u32 % self.width.max(1);
            let local_y = index as u32 / self.width.max(1);
            (self.x0 as u32 + local_x, self.y0 as u32 + local_y, *value)
        })
    }

    /// alpha > 0.02 的像素数。
    pub fn active_pixels(&self) -> usize {
        self.alpha.iter().filter(|value| **value > 0.02).count()
    }

    pub fn mean_alpha(&self) -> f32 {
        if self.alpha.is_empty() {
            0.0
        } else {
            self.alpha.iter().sum::<f32>() / self.alpha.len() as f32
        }
    }

    /// ROI 内 alpha > 0.5 的比例（0..1）。用于判断「这块区域到底有没有东西」。
    pub fn coverage(&self) -> f32 {
        if self.alpha.is_empty() {
            return 0.0;
        }
        let hit = self.alpha.iter().filter(|value| **value > 0.5).count();
        hit as f32 / self.alpha.len() as f32
    }

    /// 逐元素缩放并 clamp 到 0..1。
    pub fn scaled(mut self, factor: f32) -> Self {
        if factor.is_finite() {
            for value in self.alpha.iter_mut() {
                *value = (*value * factor).clamp(0.0, 1.0);
            }
        }
        self
    }

    /// 逐元素 clamp 到 0..1（外部数据入口统一过这一道）。
    pub fn clamped(mut self) -> Self {
        for value in self.alpha.iter_mut() {
            if !value.is_finite() {
                *value = 0.0;
            } else {
                *value = value.clamp(0.0, 1.0);
            }
        }
        self
    }

    /// 径向羽化：把硬边界变成 `radius` 像素的过渡带。
    ///
    /// 用可分离的双向 box 平滑近似高斯，O(w·h)，不引入额外依赖。
    pub fn feathered(mut self, radius: u32) -> Self {
        if radius == 0 || self.alpha.is_empty() {
            return self;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return self;
        }
        let r = radius as usize;
        let mut temp = vec![0f32; self.alpha.len()];
        // 水平
        for y in 0..h {
            let row = y * w;
            let mut sum = 0f32;
            let mut count = 0usize;
            for x in 0..w.min(r + 1) {
                sum += self.alpha[row + x];
                count += 1;
            }
            for x in 0..w {
                if x + r + 1 < w {
                    sum += self.alpha[row + x + r + 1];
                    count += 1;
                }
                if x > r {
                    sum -= self.alpha[row + x - r - 1];
                    count -= 1;
                }
                temp[row + x] = sum / count.max(1) as f32;
            }
        }
        // 垂直
        for x in 0..w {
            let mut sum = 0f32;
            let mut count = 0usize;
            for y in 0..h.min(r + 1) {
                sum += temp[y * w + x];
                count += 1;
            }
            for y in 0..h {
                if y + r + 1 < h {
                    sum += temp[(y + r + 1) * w + x];
                    count += 1;
                }
                if y > r {
                    sum -= temp[(y - r - 1) * w + x];
                    count -= 1;
                }
                self.alpha[y * w + x] = (sum / count.max(1) as f32).clamp(0.0, 1.0);
            }
        }
        self
    }

    /// 与另一块蒙版逐像素取 max（要求几何一致；不一致时返回 self 并记录不匹配）。
    ///
    /// 跨 ROI 的合并请先 `pad_to` 到同一 ROI。
    pub fn union(&self, other: &Mask) -> Mask {
        if self.x0 != other.x0
            || self.y0 != other.y0
            || self.width != other.width
            || self.height != other.height
        {
            return self.clone();
        }
        let mut out = self.clone();
        for (index, value) in out.alpha.iter_mut().enumerate() {
            *value = (*value).max(other.alpha[index]).clamp(0.0, 1.0);
        }
        out
    }

    /// 与另一块蒙版逐像素取 min（用于「从 A 里扣掉 B」）。
    pub fn exclude(&self, other: &Mask) -> Mask {
        if self.x0 != other.x0
            || self.y0 != other.y0
            || self.width != other.width
            || self.height != other.height
        {
            return self.clone();
        }
        let mut out = self.clone();
        for (index, value) in out.alpha.iter_mut().enumerate() {
            *value = ((*value) * (1.0 - other.alpha[index])).clamp(0.0, 1.0);
        }
        out
    }

    /// 把蒙版 alpha 落到整图尺寸（ROI 外为 0），用于跨 provider 合并与最终消费。
    pub fn to_full(&self, image_width: u32, image_height: u32) -> Vec<f32> {
        let mut full = vec![0f32; (image_width.max(1) as usize) * (image_height.max(1) as usize)];
        for y in 0..self.height {
            let ty = self.y0 + y as i32;
            if ty < 0 || ty >= image_height as i32 {
                continue;
            }
            for x in 0..self.width {
                let tx = self.x0 + x as i32;
                if tx < 0 || tx >= image_width as i32 {
                    continue;
                }
                let src = (y * self.width + x) as usize;
                let dst = (ty as u32 * image_width + tx as u32) as usize;
                full[dst] = self.alpha[src].clamp(0.0, 1.0);
            }
        }
        full
    }

    /// 从整图 alpha 裁出一个 ROI 视图（不复制整图）。
    pub fn from_full(
        full: &[f32],
        image_width: u32,
        image_height: u32,
        x0: i32,
        y0: i32,
        width: u32,
        height: u32,
    ) -> Mask {
        let mut mask = Mask::empty(x0, y0, width, height);
        for y in 0..height {
            let sy = y0 + y as i32;
            if sy < 0 || sy >= image_height as i32 {
                continue;
            }
            for x in 0..width {
                let sx = x0 + x as i32;
                if sx < 0 || sx >= image_width as i32 {
                    continue;
                }
                let idx = (sy as u32 * image_width + sx as u32) as usize;
                let dst = (y * width + x) as usize;
                mask.alpha[dst] = full.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            }
        }
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_uses_global_coordinates_and_clamps_outside() {
        let mut mask = Mask::empty(100, 200, 4, 3);
        mask.alpha[0] = 1.0;
        assert_eq!(mask.at(100, 200), 1.0);
        assert_eq!(mask.at(99, 200), 0.0);
        assert_eq!(mask.at(104, 200), 0.0);
        assert_eq!(mask.at_local(0, 0), 1.0);
    }

    #[test]
    fn from_alpha_resizes_mismatched_input_instead_of_panicking() {
        let mask = Mask::from_alpha(0, 0, 4, 4, vec![1.0, 2.0]);
        assert_eq!(mask.alpha.len(), 16);
        assert_eq!(mask.alpha[0], 1.0);
        assert_eq!(mask.alpha[5], 0.0);
    }

    #[test]
    fn clamped_replaces_non_finite_with_zero() {
        let mask = Mask::from_alpha(0, 0, 2, 1, vec![f32::NAN, 3.0]).clamped();
        assert_eq!(mask.alpha[0], 0.0);
        assert_eq!(mask.alpha[1], 1.0);
    }

    #[test]
    fn feathered_spreads_hard_edge() {
        let mut mask = Mask::empty(0, 0, 9, 1);
        mask.alpha[4] = 1.0;
        let soft = mask.feathered(2);
        assert!(soft.alpha[4] < 1.0, "羽化后中心应下降");
        assert!(
            soft.alpha[3] > 0.0 && soft.alpha[5] > 0.0,
            "羽化应扩散到邻域"
        );
        assert_eq!(soft.alpha[0], 0.0);
    }

    #[test]
    fn exclude_removes_overlap() {
        let a = Mask::full(0, 0, 3, 1);
        let b = Mask::from_alpha(0, 0, 3, 1, vec![1.0, 0.0, 0.5]);
        let out = a.exclude(&b);
        assert_eq!(out.alpha[0], 0.0);
        assert_eq!(out.alpha[1], 1.0);
        assert!((out.alpha[2] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn to_full_and_back_roundtrip() {
        let mut mask = Mask::empty(2, 1, 3, 2);
        for (i, value) in mask.alpha.iter_mut().enumerate() {
            *value = (i as f32) / 6.0;
        }
        let full = mask.to_full(8, 8);
        let back = Mask::from_full(&full, 8, 8, 2, 1, 3, 2);
        for (a, b) in mask.alpha.iter().zip(back.alpha.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }
}
