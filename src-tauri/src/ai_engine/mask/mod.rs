//! Mask Engine：通用蒙版生成、运算与质量检测。
//!
//! 这是阶段 1 基础设施的一部分：14 项能力里的「选区 / 蒙版 / 边缘融合 / 局部调整」
//! 全部复用本模块，避免每加一个功能就再写一套蒙版逻辑。
//!
//! ## 坐标系
//! - `MaskBuffer` 保存图像像素坐标下的矩形 ROI：`(x0, y0, width, height)`。
//! - `alpha[i]` 对应图像像素 `(x0 + i % width, y0 + i / width)`，0.0..=1.0。
//! - `at(x, y)` 接收**全图坐标**，ROI 外返回 0。
//! - 跨分辨率复用必须先显式 `resample_to`；本模块不猜测分辨率。
//!
//! ## 与旧结构的关系
//! 历史代码有 4 套蒙版容器（`perception::Mask`、`SkinMask`、`SubjectMask`、
//! 以及各处 `Vec<f32>`）。阶段 1 不删除它们，只提供适配器：新代码统一用
//! `MaskBuffer`，旧代码在边界处转换。

use crate::ai_engine::perception::Mask as PerceptionMask;
use crate::ai_engine::segmentation::SubjectMask;
use crate::ai_engine::skin_segmentation::SkinMask;

/// 通用 alpha 蒙版（ROI 矩形 + 0..1 浮点 alpha）。
#[derive(Debug, Clone, PartialEq)]
pub struct MaskBuffer {
    pub x0: i32,
    pub y0: i32,
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<f32>,
}

impl MaskBuffer {
    /// 全 0 蒙版。
    pub fn new(x0: i32, y0: i32, width: u32, height: u32) -> Self {
        let (w, h) = (width.max(1) as usize, height.max(1) as usize);
        Self {
            x0,
            y0,
            width: w as u32,
            height: h as u32,
            alpha: vec![0.0; w * h],
        }
    }

    /// 全 1 蒙版。
    pub fn filled(x0: i32, y0: i32, width: u32, height: u32, value: f32) -> Self {
        let mut mask = Self::new(x0, y0, width, height);
        mask.alpha.fill(value.clamp(0.0, 1.0));
        mask
    }

    /// 从 alpha 构造；长度不符时补 0 / 截断（与历史结构保持一致的容错语义）。
    pub fn from_alpha(x0: i32, y0: i32, width: u32, height: u32, mut alpha: Vec<f32>) -> Self {
        let expected = (width.max(1) as usize) * (height.max(1) as usize);
        if alpha.len() != expected {
            alpha.resize(expected, 0.0);
        }
        for value in &mut alpha {
            *value = value.clamp(0.0, 1.0);
        }
        Self {
            x0,
            y0,
            width: width.max(1),
            height: height.max(1),
            alpha,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn is_empty(&self) -> bool {
        self.alpha.is_empty()
    }

    fn index(&self, local_x: i32, local_y: i32) -> Option<usize> {
        if local_x < 0
            || local_y < 0
            || local_x >= self.width as i32
            || local_y >= self.height as i32
        {
            return None;
        }
        Some(local_y as usize * self.width as usize + local_x as usize)
    }

    /// 全图坐标读取；ROI 外为 0。
    pub fn at(&self, x: i32, y: i32) -> f32 {
        let local_x = x - self.x0;
        let local_y = y - self.y0;
        self.index(local_x, local_y)
            .map(|i| self.alpha[i])
            .unwrap_or(0.0)
    }

    /// 局部坐标读取（ROI 内）。
    pub fn at_local(&self, local_x: u32, local_y: u32) -> f32 {
        self.index(local_x as i32, local_y as i32)
            .map(|i| self.alpha[i])
            .unwrap_or(0.0)
    }

    /// 局部坐标写入（ROI 外忽略）。
    pub fn set_local(&mut self, local_x: u32, local_y: u32, value: f32) {
        if let Some(i) = self.index(local_x as i32, local_y as i32) {
            self.alpha[i] = value.clamp(0.0, 1.0);
        }
    }

    /// 平均 alpha（0..1），空蒙版为 0。
    pub fn coverage(&self) -> f32 {
        if self.alpha.is_empty() {
            return 0.0;
        }
        self.alpha.iter().sum::<f32>() / self.alpha.len() as f32
    }

    /// alpha >= threshold 的像素数。
    pub fn active_pixels(&self, threshold: f32) -> usize {
        self.alpha.iter().filter(|a| **a >= threshold).count()
    }

    /// alpha >= threshold 的像素包围盒（图像坐标）：`(x0, y0, x1, y1)`，x1/y1 为开区间。
    pub fn bounds(&self, threshold: f32) -> Option<(i32, i32, i32, i32)> {
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for (i, a) in self.alpha.iter().enumerate() {
            let active = if threshold <= 0.0 {
                *a > 0.0
            } else {
                *a >= threshold
            };
            if !active {
                continue;
            }
            let x = (i % self.width as usize) as i32;
            let y = (i / self.width as usize) as i32;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        if min_x == i32::MAX {
            None
        } else {
            Some((
                self.x0 + min_x,
                self.y0 + min_y,
                self.x0 + max_x + 1,
                self.y0 + max_y + 1,
            ))
        }
    }

    /// 以非零区域裁切成紧致 ROI（全零返回 1×1 的空蒙版，保持坐标合法）。
    pub fn cropped(&self) -> MaskBuffer {
        match self.bounds(0.0) {
            Some((x0, y0, x1, y1)) => {
                let w = (x1 - x0).max(1) as u32;
                let h = (y1 - y0).max(1) as u32;
                let mut out = MaskBuffer::new(x0, y0, w, h);
                for y in 0..h {
                    for x in 0..w {
                        out.set_local(x, y, self.at(x0 + x as i32, y0 + y as i32));
                    }
                }
                out
            }
            None => MaskBuffer::new(self.x0, self.y0, 1, 1),
        }
    }

    /// 平铺到全图（ROI 外补 0）。`image_width/image_height` 必须是底图像素尺寸。
    pub fn to_full(&self, image_width: u32, image_height: u32) -> MaskBuffer {
        let w = image_width.max(1);
        let h = image_height.max(1);
        let mut out = MaskBuffer::new(0, 0, w, h);
        for y in 0..self.height {
            for x in 0..self.width {
                let gx = self.x0 + x as i32;
                let gy = self.y0 + y as i32;
                if gx < 0 || gy < 0 || gx >= w as i32 || gy >= h as i32 {
                    continue;
                }
                out.set_local(gx as u32, gy as u32, self.at_local(x, y));
            }
        }
        out
    }

    /// 从全图 alpha 裁出非零 ROI。
    pub fn from_full(alpha: &[f32], width: u32, height: u32) -> MaskBuffer {
        MaskBuffer::from_alpha(0, 0, width, height, alpha.to_vec()).cropped()
    }

    /// 边界复制（clamp-to-edge）的可分离盒式模糊，用于羽化。
    fn box_blur(&self, radius: u32) -> MaskBuffer {
        let r = radius as i32;
        if r <= 0 {
            return self.clone();
        }
        let (w, h) = (self.width as i32, self.height as i32);
        let mut tmp = self.clone();
        // 水平方向：滑动窗口 + clamp 边界。
        let mut row = vec![0.0f32; w as usize];
        for y in 0..h {
            let base = (y as usize) * w as usize;
            for x in 0..w {
                let mut sum = 0.0;
                let mut count = 0.0;
                for dx in -r..=r {
                    let sx = x + dx;
                    // ROI 之外视为未选中（alpha = 0），保证蒙版边缘被自然羽化。
                    if sx < 0 || sx >= w {
                        count += 1.0;
                        continue;
                    }
                    sum += self.alpha[base + sx as usize];
                    count += 1.0;
                }
                row[x as usize] = sum / count;
            }
            tmp.alpha[base..base + w as usize].copy_from_slice(&row);
        }
        // 垂直方向。
        let mut out = tmp.clone();
        for x in 0..w {
            for y in 0..h {
                let mut sum = 0.0;
                let mut count = 0.0;
                for dy in -r..=r {
                    let sy = y + dy;
                    if sy < 0 || sy >= h {
                        count += 1.0;
                        continue;
                    }
                    sum += tmp.alpha[sy as usize * w as usize + x as usize];
                    count += 1.0;
                }
                out.alpha[y as usize * w as usize + x as usize] = sum / count;
            }
        }
        out
    }

    /// 羽化（两遍盒式模糊近似高斯）。`radius_px` 为 0 时原样返回。
    pub fn feather(&self, radius_px: u32) -> MaskBuffer {
        if radius_px == 0 {
            return self.clone();
        }
        self.box_blur(radius_px).box_blur(radius_px)
    }

    /// 腐蚀（可分离最小值滤波，方形结构元）。半径 0 返回自身。
    pub fn erode(&self, radius_px: u32) -> MaskBuffer {
        self.morphology(radius_px, true)
    }

    /// 膨胀（可分离最大值滤波，方形结构元）。
    pub fn dilate(&self, radius_px: u32) -> MaskBuffer {
        self.morphology(radius_px, false)
    }

    fn morphology(&self, radius_px: u32, erode: bool) -> MaskBuffer {
        let r = radius_px as i32;
        if r <= 0 {
            return self.clone();
        }
        let (w, h) = (self.width as i32, self.height as i32);
        let pick = |a: f32, b: f32| if erode { a.min(b) } else { a.max(b) };
        let mut tmp = self.clone();
        for y in 0..h {
            let base = y as usize * w as usize;
            for x in 0..w {
                let mut acc = if erode { 1.0f32 } else { 0.0f32 };
                for dx in -r..=r {
                    let sx = x + dx;
                    // ROI 之外视为未选中：腐蚀可从 ROI 边缘内收，膨胀不会越过 ROI。
                    let value = if sx < 0 || sx >= w {
                        0.0
                    } else {
                        self.alpha[base + sx as usize]
                    };
                    acc = pick(acc, value);
                }
                tmp.alpha[base + x as usize] = acc;
            }
        }
        let mut out = tmp.clone();
        for x in 0..w {
            for y in 0..h {
                let mut acc = if erode { 1.0f32 } else { 0.0f32 };
                for dy in -r..=r {
                    let sy = y + dy;
                    let value = if sy < 0 || sy >= h {
                        0.0
                    } else {
                        tmp.alpha[sy as usize * w as usize + x as usize]
                    };
                    acc = pick(acc, value);
                }
                out.alpha[y as usize * w as usize + x as usize] = acc;
            }
        }
        out
    }

    /// 阈值化为二值蒙版（>= threshold 置 1，其余 0）。
    pub fn threshold(&self, threshold: f32) -> MaskBuffer {
        let t = threshold.clamp(0.0, 1.0);
        let mut out = self.clone();
        for value in &mut out.alpha {
            *value = if *value >= t { 1.0 } else { 0.0 };
        }
        out
    }

    /// 双线性重采样到新的 ROI 尺寸（x0/y0 不变，尺寸按比例映射）。
    pub fn resample_to(&self, width: u32, height: u32) -> MaskBuffer {
        let w = width.max(1);
        let h = height.max(1);
        if w == self.width && h == self.height {
            return self.clone();
        }
        let sx = self.width.max(1) as f32 / w as f32;
        let sy = self.height.max(1) as f32 / h as f32;
        let mut out = MaskBuffer::new(self.x0, self.y0, w, h);
        for y in 0..h {
            let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, self.height.saturating_sub(1) as f32);
            let y0 = fy.floor() as u32;
            let y1 = (y0 + 1).min(self.height.saturating_sub(1));
            let ty = fy - y0 as f32;
            for x in 0..w {
                let fx =
                    ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, self.width.saturating_sub(1) as f32);
                let x0 = fx.floor() as u32;
                let x1 = (x0 + 1).min(self.width.saturating_sub(1));
                let tx = fx - x0 as f32;
                let p00 = self.at_local(x0, y0);
                let p10 = self.at_local(x1, y0);
                let p01 = self.at_local(x0, y1);
                let p11 = self.at_local(x1, y1);
                let top = p00 * (1.0 - tx) + p10 * tx;
                let bottom = p01 * (1.0 - tx) + p11 * tx;
                out.set_local(x, y, top * (1.0 - ty) + bottom * ty);
            }
        }
        out
    }

    /// 与另一张蒙版求并集（两 ROI 可能不同：统一到并集包围盒再逐像素取 max）。
    pub fn union(&self, other: &MaskBuffer) -> MaskBuffer {
        self.combine(other, |a, b| a.max(b))
    }

    /// 求交集（取 min）。
    pub fn intersect(&self, other: &MaskBuffer) -> MaskBuffer {
        self.combine(other, |a, b| a.min(b))
    }

    /// 从自身减去另一张蒙版（`self * (1 - other)`）。
    pub fn subtract(&self, other: &MaskBuffer) -> MaskBuffer {
        self.combine(other, |a, b| (a * (1.0 - b)).clamp(0.0, 1.0))
    }

    /// 反相：1 - alpha。
    pub fn invert(&self) -> MaskBuffer {
        let mut out = self.clone();
        for value in &mut out.alpha {
            *value = 1.0 - *value;
        }
        out
    }

    fn combine(&self, other: &MaskBuffer, f: impl Fn(f32, f32) -> f32) -> MaskBuffer {
        let (mut min_x, mut min_y) = (self.x0, self.y0);
        let (mut max_x, mut max_y) = (self.x0 + self.width as i32, self.y0 + self.height as i32);
        min_x = min_x.min(other.x0);
        min_y = min_y.min(other.y0);
        max_x = max_x.max(other.x0 + other.width as i32);
        max_y = max_y.max(other.y0 + other.height as i32);
        let w = (max_x - min_x).max(1) as u32;
        let h = (max_y - min_y).max(1) as u32;
        let mut out = MaskBuffer::new(min_x, min_y, w, h);
        for y in 0..h {
            for x in 0..w {
                let gx = min_x + x as i32;
                let gy = min_y + y as i32;
                let value = f(self.at(gx, gy), other.at(gx, gy));
                out.set_local(x, y, value);
            }
        }
        out
    }

    /// 到最近非蒙版像素的近似欧氏距离（chamfer 3-4，像素单位）。
    /// 蒙版内（alpha >= 0.5）返回正距离，蒙版外为负值。
    pub fn distance_transform(&self) -> Vec<f32> {
        let (w, h) = (self.width as usize, self.height as usize);
        const BIG: f32 = 1.0e6;
        let mut dist = vec![0.0f32; w * h];
        let mut inside = vec![0.0f32; w * h];
        // 0 = 边界外沿候选，快速填充内部距离。
        for (i, a) in self.alpha.iter().enumerate() {
            inside[i] = if *a >= 0.5 { BIG } else { 0.0 };
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if inside[i] == 0.0 {
                    continue;
                }
                // ROI 边界外视为未选中，边界像素到选区外的距离为 1。
                if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    inside[i] = 1.0;
                }
            }
        }
        let mut d = inside.clone();
        // 正向扫描。
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if inside[i] == 0.0 {
                    d[i] = 0.0;
                    continue;
                }
                if d[i] == 0.0 {
                    d[i] = BIG;
                }
                let mut best = d[i];
                if x > 0 {
                    best = best.min(d[i - 1] + 1.0);
                }
                if y > 0 {
                    best = best.min(d[i - w] + 1.0);
                    if x > 0 {
                        best = best.min(d[i - w - 1] + 1.414);
                    }
                    if x + 1 < w {
                        best = best.min(d[i - w + 1] + 1.414);
                    }
                }
                d[i] = best;
            }
        }
        // 反向扫描。
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let i = y * w + x;
                if inside[i] == 0.0 {
                    continue;
                }
                let mut best = d[i];
                if x + 1 < w {
                    best = best.min(d[i + 1] + 1.0);
                }
                if y + 1 < h {
                    best = best.min(d[i + w] + 1.0);
                    if x + 1 < w {
                        best = best.min(d[i + w + 1] + 1.414);
                    }
                    if x > 0 {
                        best = best.min(d[i + w - 1] + 1.414);
                    }
                }
                d[i] = best;
            }
        }
        // 外部也用同样的两遍扫描得到到内部的距离，取负号。
        let mut e = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                // 弃权像素作为种子（距离 0），选区外像素从 0 开始累加。
                e[i] = if self.alpha[i] >= 0.5 { 0.0 } else { BIG };
            }
        }
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if self.alpha[i] >= 0.5 {
                    continue;
                }
                let mut best = e[i];
                if x > 0 {
                    best = best.min(e[i - 1] + 1.0);
                }
                if y > 0 {
                    best = best.min(e[i - w] + 1.0);
                    if x > 0 {
                        best = best.min(e[i - w - 1] + 1.414);
                    }
                    if x + 1 < w {
                        best = best.min(e[i - w + 1] + 1.414);
                    }
                }
                e[i] = best;
            }
        }
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let i = y * w + x;
                if self.alpha[i] >= 0.5 {
                    continue;
                }
                let mut best = e[i];
                if x + 1 < w {
                    best = best.min(e[i + 1] + 1.0);
                }
                if y + 1 < h {
                    best = best.min(e[i + w] + 1.0);
                    if x + 1 < w {
                        best = best.min(e[i + w + 1] + 1.414);
                    }
                    if x > 0 {
                        best = best.min(e[i + w - 1] + 1.414);
                    }
                }
                e[i] = best;
            }
        }
        for i in 0..w * h {
            dist[i] = if self.alpha[i] >= 0.5 { d[i] } else { -e[i] };
        }
        dist
    }

    /// 连通域（4 连通，alpha >= threshold 视为前景）。
    pub fn connected_components(&self, threshold: f32) -> MaskComponents {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut labels = vec![0u32; w * h];
        let mut components: Vec<MaskComponent> = Vec::new();
        let mut next = 1u32;
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if self.alpha[i] < threshold || labels[i] != 0 {
                    continue;
                }
                let label = next;
                next += 1;
                stack.push((x, y));
                labels[i] = label;
                let mut area = 0usize;
                let (mut min_x, mut min_y) = (x, y);
                let (mut max_x, mut max_y) = (x, y);
                let mut alpha_sum = 0.0f32;
                while let Some((cx, cy)) = stack.pop() {
                    let ci = cy * w + cx;
                    area += 1;
                    alpha_sum += self.alpha[ci];
                    min_x = min_x.min(cx);
                    min_y = min_y.min(cy);
                    max_x = max_x.max(cx);
                    max_y = max_y.max(cy);
                    let neighbors = [
                        (cx.wrapping_sub(1), cy),
                        (cx + 1, cy),
                        (cx, cy.wrapping_sub(1)),
                        (cx, cy + 1),
                    ];
                    for (nx, ny) in neighbors {
                        if nx >= w || ny >= h {
                            continue;
                        }
                        let ni = ny * w + nx;
                        if labels[ni] != 0 || self.alpha[ni] < threshold {
                            continue;
                        }
                        labels[ni] = label;
                        stack.push((nx, ny));
                    }
                }
                components.push(MaskComponent {
                    label,
                    area,
                    x0: self.x0 + min_x as i32,
                    y0: self.y0 + min_y as i32,
                    x1: self.x0 + max_x as i32 + 1,
                    y1: self.y0 + max_y as i32 + 1,
                    mean_alpha: alpha_sum / area as f32,
                });
            }
        }
        MaskComponents {
            width: self.width,
            height: self.height,
            labels,
            components,
        }
    }

    /// 质量检测：覆盖率、边界宽度、连通域、空洞、是否贴 ROI 边缘。
    pub fn quality(&self) -> MaskQuality {
        let components = self.connected_components(0.5);
        let largest = components
            .components
            .iter()
            .map(|c| c.area)
            .max()
            .unwrap_or(0);
        let total: usize = components.components.iter().map(|c| c.area).sum();
        let holes = self.holes();
        // 软边宽度：alpha 在 (0.15, 0.85) 的像素 ÷ 边界像素数 × 2。
        let soft = self
            .alpha
            .iter()
            .filter(|a| **a > 0.15 && **a < 0.85)
            .count();
        let boundary = self
            .alpha
            .iter()
            .enumerate()
            .filter(|(_, a)| **a >= 0.5)
            .filter(|(i, _)| self.is_boundary(*i))
            .count();
        let edge_width_px = if boundary == 0 {
            0.0
        } else {
            soft as f32 / boundary as f32 * 2.0
        };
        let touches_border = (0..self.width as usize).any(|x| self.alpha[x] >= 0.5)
            || (0..self.width as usize)
                .any(|x| self.alpha[(self.height as usize - 1) * self.width as usize + x] >= 0.5)
            || (0..self.height as usize).any(|y| self.alpha[y * self.width as usize] >= 0.5)
            || (0..self.height as usize)
                .any(|y| self.alpha[y * self.width as usize + self.width as usize - 1] >= 0.5);
        MaskQuality {
            coverage: self.coverage(),
            active_pixels: self.active_pixels(0.5),
            mean_alpha: self.coverage(),
            bounds: self.bounds(0.5),
            edge_width_px,
            components: components.components.len(),
            holes,
            largest_component_ratio: if total == 0 {
                0.0
            } else {
                largest as f32 / total as f32
            },
            touches_border,
        }
    }

    fn is_boundary(&self, index: usize) -> bool {
        let w = self.width as usize;
        let x = index % w;
        let y = index / w;
        (x > 0 && self.alpha[index - 1] < 0.5)
            || (x + 1 < w && self.alpha[index + 1] < 0.5)
            || (y > 0 && self.alpha[index - w] < 0.5)
            || (y + 1 < self.height as usize && self.alpha[index + w] < 0.5)
    }

    /// 背景连通域数（4 连通、不连 ROI 边的空腔）。
    pub fn holes(&self) -> usize {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut visited = vec![false; w * h];
        let mut holes = 0;
        let mut stack: Vec<(usize, usize)> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if self.alpha[i] >= 0.5 || visited[i] {
                    continue;
                }
                visited[i] = true;
                stack.push((x, y));
                let mut touches_border = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
                while let Some((cx, cy)) = stack.pop() {
                    let ci = cy * w + cx;
                    let _ = ci;
                    let neighbors = [
                        (cx.wrapping_sub(1), cy),
                        (cx + 1, cy),
                        (cx, cy.wrapping_sub(1)),
                        (cx, cy + 1),
                    ];
                    for (nx, ny) in neighbors {
                        if nx >= w || ny >= h {
                            continue;
                        }
                        let ni = ny * w + nx;
                        if visited[ni] || self.alpha[ni] >= 0.5 {
                            continue;
                        }
                        visited[ni] = true;
                        if nx == 0 || ny == 0 || nx + 1 == w || ny + 1 == h {
                            touches_border = true;
                        }
                        stack.push((nx, ny));
                    }
                }
                if !touches_border {
                    holes += 1;
                }
            }
        }
        holes
    }

    /// 在蒙版上画一个圆形笔触（alpha 与已有值取 max）。坐标全图。
    pub fn paint_circle(&mut self, cx: i32, cy: i32, radius: f32, hardness: f32, opacity: f32) {
        let r = radius.max(0.5);
        let hard = hardness.clamp(0.0, 1.0);
        let alpha = opacity.clamp(0.0, 1.0);
        let x0 = (cx as f32 - r).floor() as i32;
        let x1 = (cx as f32 + r).ceil() as i32;
        let y0 = (cy as f32 - r).floor() as i32;
        let y1 = (cy as f32 + r).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let local_x = x - self.x0;
                let local_y = y - self.y0;
                if local_x < 0
                    || local_y < 0
                    || local_x >= self.width as i32
                    || local_y >= self.height as i32
                {
                    continue;
                }
                let dx = x as f32 - cx as f32;
                let dy = y as f32 - cy as f32;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > r {
                    continue;
                }
                // hardness 内为实心，外侧平滑过渡到 0。
                let t = if dist <= r * hard {
                    1.0
                } else {
                    let span = (r - r * hard).max(1e-3);
                    1.0 - ((dist - r * hard) / span).clamp(0.0, 1.0)
                };
                let value = alpha * t;
                let i = local_y as usize * self.width as usize + local_x as usize;
                self.alpha[i] = self.alpha[i].max(value);
            }
        }
    }

    /// 沿线段画笔触（胶囊形，两端圆头）。坐标全图。
    pub fn paint_stroke(
        &mut self,
        from: (f32, f32),
        to: (f32, f32),
        radius: f32,
        hardness: f32,
        opacity: f32,
    ) {
        let dx = to.0 - from.0;
        let dy = to.1 - from.1;
        let length = (dx * dx + dy * dy).sqrt();
        let steps = (length / (radius.max(0.5) * 0.5)).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let cx = from.0 + dx * t;
            let cy = from.1 + dy * t;
            self.paint_circle(
                cx.round() as i32,
                cy.round() as i32,
                radius,
                hardness,
                opacity,
            );
        }
    }

    /// 平移 ROI（不改变内容）。
    pub fn translated(&self, dx: i32, dy: i32) -> MaskBuffer {
        let mut out = self.clone();
        out.x0 += dx;
        out.y0 += dy;
        out
    }

    /// 生长（膨胀后再羽化边沿，用于「修复区外扩保护带」）。
    pub fn grow(&self, radius_px: u32) -> MaskBuffer {
        self.dilate(radius_px)
    }

    /// 收缩（腐蚀，用于「去掉贴边噪点」）。
    pub fn shrink(&self, radius_px: u32) -> MaskBuffer {
        self.erode(radius_px)
    }

    pub fn to_perception_mask(&self) -> PerceptionMask {
        PerceptionMask::from_alpha(
            self.x0,
            self.y0,
            self.width,
            self.height,
            self.alpha.clone(),
        )
    }

    pub fn to_skin_mask(&self) -> SkinMask {
        SkinMask {
            x0: self.x0,
            y0: self.y0,
            width: self.width,
            height: self.height,
            alpha: self.alpha.clone(),
        }
    }
}

/// 连通域结果。
#[derive(Debug, Clone)]
pub struct MaskComponents {
    pub width: u32,
    pub height: u32,
    /// 与 ROI 同尺寸的标签（0 = 背景）。
    pub labels: Vec<u32>,
    pub components: Vec<MaskComponent>,
}

/// 单个连通域。
#[derive(Debug, Clone, PartialEq)]
pub struct MaskComponent {
    pub label: u32,
    pub area: usize,
    /// 图像坐标，x1/y1 为开区间。
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    pub mean_alpha: f32,
}

/// 蒙版质量报告。
#[derive(Debug, Clone, PartialEq)]
pub struct MaskQuality {
    pub coverage: f32,
    pub active_pixels: usize,
    pub mean_alpha: f32,
    pub bounds: Option<(i32, i32, i32, i32)>,
    /// 平均软边宽度（像素）。
    pub edge_width_px: f32,
    pub components: usize,
    pub holes: usize,
    pub largest_component_ratio: f32,
    pub touches_border: bool,
}

impl MaskQuality {
    /// 粗糙度启发：覆盖率太低、空洞多或碎成很多块时给 UI 提示。
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.active_pixels == 0 {
            out.push("选区为空");
        }
        if self.coverage > 0.0 && self.largest_component_ratio < 0.5 && self.components > 1 {
            out.push("选区较碎，建议合并或重新绘制");
        }
        if self.holes > 0 {
            out.push("选区存在空洞，可能造成光斑");
        }
        if self.touches_border {
            out.push("选区接触图像边缘，修复后可能出现接缝");
        }
        if self.edge_width_px > 60.0 {
            out.push("选区边缘过软，可能扩散到保护区域");
        }
        out
    }
}

impl From<&PerceptionMask> for MaskBuffer {
    fn from(mask: &PerceptionMask) -> Self {
        MaskBuffer::from_alpha(
            mask.x0,
            mask.y0,
            mask.width,
            mask.height,
            mask.alpha.clone(),
        )
    }
}

impl From<&SkinMask> for MaskBuffer {
    fn from(mask: &SkinMask) -> Self {
        MaskBuffer::from_alpha(
            mask.x0,
            mask.y0,
            mask.width,
            mask.height,
            mask.alpha.clone(),
        )
    }
}

impl From<&SubjectMask> for MaskBuffer {
    fn from(mask: &SubjectMask) -> Self {
        MaskBuffer::from_full(&mask.alpha, mask.width, mask.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: u32, h: u32) -> MaskBuffer {
        MaskBuffer::new(0, 0, w, h)
    }

    fn fill_rect(mask: &mut MaskBuffer, x0: u32, y0: u32, w: u32, h: u32) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                mask.set_local(x, y, 1.0);
            }
        }
    }

    #[test]
    fn tests_are_discovered() {
        let mut mask = canvas(20, 20);
        fill_rect(&mut mask, 5, 5, 10, 10);
        assert!((mask.coverage() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn erode_and_dilate_change_coverage_monotonically() {
        let mut mask = canvas(60, 60);
        fill_rect(&mut mask, 20, 20, 20, 20);
        let eroded = mask.erode(3);
        let dilated = mask.dilate(3);
        assert!(eroded.coverage() > 0.0);
        assert!(eroded.coverage() < mask.coverage());
        assert!(dilated.coverage() > mask.coverage());
        // 方形结构元：腐蚀后边缘 3px 内为 0，内部保留。
        assert_eq!(eroded.at(20, 30), 0.0);
        assert_eq!(eroded.at(30, 30), 1.0);
        // 膨胀向外扩 3px，第 4px 处为 0。
        assert_eq!(dilated.at(17, 30), 1.0);
        assert_eq!(dilated.at(16, 30), 0.0);
    }

    #[test]
    fn feather_softens_edge_and_preserves_coverage() {
        let mut mask = canvas(80, 80);
        fill_rect(&mut mask, 20, 20, 20, 20);
        let feathered = mask.feather(4);
        let edge = feathered.at(20, 30);
        assert!(edge > 0.05 && edge < 0.95, "edge={edge}");
        // 零填充卷积保持总质量，覆盖率几乎不变。
        assert!((feathered.coverage() - mask.coverage()).abs() < 1e-4);
        // 内部保持为 1。
        assert!(feathered.at(30, 30) > 0.99);
    }

    #[test]
    fn boolean_ops_are_correct() {
        let mut a = canvas(60, 60);
        fill_rect(&mut a, 10, 10, 20, 20);
        let mut b = canvas(60, 60);
        fill_rect(&mut b, 20, 20, 20, 20);
        let union = a.union(&b);
        assert_eq!(union.active_pixels(0.5), 700);
        let inter = a.intersect(&b);
        assert_eq!(inter.active_pixels(0.5), 100);
        let diff = a.subtract(&b);
        assert_eq!(diff.active_pixels(0.5), 300);
        assert_eq!(diff.at(12, 12), 1.0);
        assert_eq!(diff.at(30, 30), 0.0);
        // ROI 不同也能正确合并。
        let c = MaskBuffer::filled(40, 40, 10, 10, 1.0);
        let union2 = a.union(&c);
        assert_eq!(union2.at(45, 45), 1.0);
        assert_eq!(union2.at(12, 12), 1.0);
    }

    #[test]
    fn resample_identity_and_scale() {
        let mut mask = canvas(20, 20);
        fill_rect(&mut mask, 5, 5, 10, 10);
        assert_eq!(mask.resample_to(20, 20), mask);
        let up = mask.resample_to(40, 40);
        assert!((up.coverage() - mask.coverage()).abs() < 0.02);
        assert_eq!(up.at(20, 20), 1.0);
    }

    #[test]
    fn connected_components_split_blobs() {
        let mut mask = canvas(60, 30);
        fill_rect(&mut mask, 5, 5, 10, 10);
        fill_rect(&mut mask, 30, 5, 10, 10);
        let comps = mask.connected_components(0.5);
        assert_eq!(comps.components.len(), 2);
        assert_eq!(comps.components[0].area, 100);
        assert_eq!(comps.components[1].x0, 30);
        assert_eq!(comps.labels[5 * 60 + 5], comps.components[0].label);
    }

    #[test]
    fn holes_are_detected() {
        let mut ring = canvas(40, 40);
        fill_rect(&mut ring, 10, 10, 20, 20);
        for y in 14..26 {
            for x in 14..26 {
                ring.set_local(x, y, 0.0);
            }
        }
        assert_eq!(ring.holes(), 1);
        let mut solid = canvas(40, 40);
        fill_rect(&mut solid, 10, 10, 20, 20);
        assert_eq!(solid.holes(), 0);
    }

    #[test]
    fn distance_transform_measures_depth() {
        let mut mask = canvas(41, 41);
        fill_rect(&mut mask, 10, 10, 21, 21);
        let dist = mask.distance_transform();
        // 语义是「到最近非选区像素的距离」：rect 为 x=10..30，中心 x=20 到 x=9 的距离为 11。
        let center = dist[20 * 41 + 20];
        assert!((center - 11.0).abs() < 1.0, "center={center}");
        // 选区边界像素到选区外距离为 1。
        let border = dist[20 * 41 + 10];
        assert!((border - 1.0).abs() < 1.0, "border={border}");
        // 选区外为负值。
        assert!(dist[5 * 41 + 5] < 0.0);
    }

    #[test]
    fn paint_stroke_marks_capsule() {
        let mut mask = canvas(50, 50);
        mask.paint_stroke((10.0, 10.0), (40.0, 10.0), 3.0, 0.8, 1.0);
        assert_eq!(mask.at(25, 10), 1.0);
        assert_eq!(mask.at(10, 10), 1.0);
        assert_eq!(mask.at(40, 10), 1.0);
        assert_eq!(mask.at(25, 20), 0.0);
    }

    #[test]
    fn crop_and_full_roundtrip() {
        let mut mask = canvas(60, 60);
        fill_rect(&mut mask, 10, 10, 5, 5);
        let full = mask.to_full(60, 60);
        assert_eq!(full.at(12, 12), 1.0);
        assert_eq!(full.at(0, 0), 0.0);
        let back = MaskBuffer::from_full(&full.alpha, 60, 60);
        assert_eq!(back.x0, 10);
        assert_eq!(back.y0, 10);
        assert_eq!(back.width, 5);
        assert_eq!(back.at(12, 12), 1.0);
    }

    #[test]
    fn quality_reports_warnings() {
        let empty = canvas(10, 10);
        let q = empty.quality();
        assert_eq!(q.active_pixels, 0);
        assert!(q.warnings().contains(&"选区为空"));
        let mut solid = canvas(60, 60);
        fill_rect(&mut solid, 10, 10, 20, 20);
        let q = solid.quality();
        assert_eq!(q.components, 1);
        assert_eq!(q.holes, 0);
        assert!(!q.touches_border);
        assert!(q.largest_component_ratio > 0.99);
        assert_eq!(q.bounds, Some((10, 10, 30, 30)));
    }

    #[test]
    fn adapters_roundtrip() {
        let skin = SkinMask {
            x0: 5,
            y0: 7,
            width: 4,
            height: 3,
            alpha: vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 0.0, 0.25],
        };
        let buffer = MaskBuffer::from(&skin);
        assert_eq!(buffer.at(5, 7), 0.1);
        assert_eq!(buffer.at_local(2, 0), 0.3);
        let back = buffer.to_skin_mask();
        assert_eq!(back.x0, skin.x0);
        assert_eq!(back.alpha, skin.alpha);
    }
}
