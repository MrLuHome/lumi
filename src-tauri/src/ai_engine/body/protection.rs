//! 阶段 D：瘦身语义保护（衣服 / 背景 / 头发）。
//!
//! ## 背景
//!
//! 身体瘦身的位移场只认「人物 Alpha 轮廓」和「人脸框」：轮廓之外紧贴人物的
//! 2 个网格单元会被一起带着移动（见 `deformation::gate_by_alpha` 的注释）。
//! 没有语义时，衣服、背景、头发会和人体边缘一起被拉伸：
//!
//! - 衣服：衣摆、袖口、拉链、印花跟着轮廓一起弯；
//! - 背景：墙面、门窗、地砖直线在人物边缘附近被拉弯 / 出现鬼影；
//! - 头发：轮廓带内的发丝被拉扯。
//!
//! 阶段 A 已经交付 6 类人像语义分割（`perception::Parsing`）。本模块把
//! 「衣服 / 背景 / 头发 = 锁定」「身体皮肤 + 其他 = 可动」转成网格顶点级的
//! 允许位移权重，乘进位移场。
//!
//! ## 为什么必须是硬锁定
//!
//! 衣服纹理、背景直线对位移极其敏感，零点几个像素的位移就会让直线出现
//! 折点。因此这里不采用「权重 0.1」这种软衰减，而是：
//!
//! 1. 像素级锁定强度 `lock = max(衣服, 背景, 头发, 1 - (身体皮肤 + 其他))`；
//! 2. 对 `lock` 做可分离最大值滤波（半径 = `LOCK_REACH_CELLS` 个网格单元），
//!    把锁定区向外膨胀；
//! 3. 网格顶点只要落在膨胀后的锁定区里，位移直接清零。
//!
//! 双线性插值下一个像素受 4 个网格角点影响，角点到像素的最远距离是单元
//! 对角线（≈1.41 单元）；半径取 1.6 单元保证这 4 个角点全部被清零，
//! 于是**锁定像素的位移精确为 0**，而不是「接近 0」。
//!
//! 代价是保护边界外扩约 1.5 个网格单元（1600px 图上约 11px）：
//! 这段外扩区在网格空间做两次 [1,2,1]/4 平滑，作为人体可动区与锁定区之间
//! 的羽化过渡带，避免位移场出现硬跳变（硬跳变会带来折叠与锯齿）。
//!
//! ## 诚实边界
//!
//! - 语义来自 256×256 人像级分割，边界精度有限，必须按像素概率处理；
//! - 解析 ROI 只覆盖「人脸 1.5 倍框」（头到上胸），**ROI 之外没有任何语义**。
//!   因此本保护在 ROI 外退回旧行为（由人物 Alpha 门控），报告必须如实写明。
//! - 多人照片目前只按第一张可用人脸做一次解析（`body::apply_body` 的自动路径）。

use super::mesh::GridField;
use crate::ai_engine::perception::Parsing;

/// 类别概率高于该值的像素视为「锁定像素」（衣服 / 背景 / 头发）。
const LOCK_CONF: f32 = 0.5;
/// 顶点锁定窗口半径（网格单元数）。覆盖双线性插值的角点距离（≈1.41 单元）并留余量。
const LOCK_REACH_CELLS: f32 = 1.6;
/// 网格空间羽化次数。每次 [1,2,1]/4 平滑会把过渡带加宽约 1 个单元。
const FEATHER_PASSES: usize = 2;

/// 保护蒙版的覆盖率统计（全部相对解析 ROI 内的像素）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ProtectionStats {
    /// 衣服像素占比（衣服概率 > 0.5）。
    pub clothes_ratio: f32,
    /// 背景像素占比。
    pub background_ratio: f32,
    /// 头发像素占比。
    pub hair_ratio: f32,
    /// 可动区（身体皮肤 + 其他）占比。
    pub movable_ratio: f32,
    /// 解析 ROI 面积占整图面积的比例（说明保护的覆盖范围）。
    pub roi_coverage: f32,
}

/// 一张图的身材保护权重。
///
/// 只在解析 ROI 内存数据（ROI 外没有任何语义数据，一律视为可动，
/// 由 `deformation::gate_by_alpha` 的轮廓门控负责）。
#[derive(Debug, Clone)]
pub struct BodyProtection {
    x0: i32,
    y0: i32,
    width: u32,
    height: u32,
    /// ROI 内每像素锁定强度：0 = 可动，1 = 必须完全保护。
    lock: Vec<f32>,
    /// ROI 内每像素软保护权重（= 1 - lock），仅用于可视化，不参与变形门控。
    weight: Vec<f32>,
    /// 锁定窗口的像素半径（由图像尺寸与网格单元推出）。
    reach: u32,
    /// 覆盖率统计。
    pub stats: ProtectionStats,
}

impl BodyProtection {
    /// 从阶段 A 的 6 类语义解析构造保护权重。
    pub fn from_parsing(parsing: &Parsing, image_width: u32, image_height: u32) -> Self {
        let width = parsing.width.max(1);
        let height = parsing.height.max(1);
        let count = width as usize * height as usize;
        let mut lock = vec![0.0f32; count];
        let mut weight = vec![1.0f32; count];
        let mut clothes_pixels = 0usize;
        let mut background_pixels = 0usize;
        let mut hair_pixels = 0usize;
        let mut movable_pixels = 0usize;

        for index in 0..count {
            let clothes = alpha_at(&parsing.clothes.alpha, index, count);
            let background = alpha_at(&parsing.background.alpha, index, count);
            let hair = alpha_at(&parsing.hair.alpha, index, count);
            let body = alpha_at(&parsing.body_skin.alpha, index, count);
            let others = alpha_at(&parsing.others.alpha, index, count);
            // 可动区 = 身体皮肤 + 其他（躯干与四肢）；脸部皮肤由 FaceGuard 负责，
            // 不属于这里的「可动区」，因此也被锁定。
            let movable = (body + others).clamp(0.0, 1.0);
            let value = clothes
                .max(background)
                .max(hair)
                .max(1.0 - movable)
                .clamp(0.0, 1.0);
            lock[index] = value;
            weight[index] = 1.0 - value;
            if clothes > LOCK_CONF {
                clothes_pixels += 1;
            }
            if background > LOCK_CONF {
                background_pixels += 1;
            }
            if hair > LOCK_CONF {
                hair_pixels += 1;
            }
            if movable > LOCK_CONF {
                movable_pixels += 1;
            }
        }

        // 与 `GridField::new` 使用同样的网格单元尺寸，保证膨胀半径与网格对齐。
        let short_edge = image_width.min(image_height).max(1) as f32;
        let cell = (short_edge / 160.0).clamp(6.0, 24.0);
        let reach = (cell * LOCK_REACH_CELLS).ceil().max(1.0) as u32;
        // 锁定区向外膨胀，把「像素级 0 位移」变成「顶点级 0 位移」。
        lock = dilate_max(&lock, width, height, reach);

        let total = count.max(1) as f32;
        let image_pixels = (image_width.max(1) as f64) * (image_height.max(1) as f64);
        let stats = ProtectionStats {
            clothes_ratio: clothes_pixels as f32 / total,
            background_ratio: background_pixels as f32 / total,
            hair_ratio: hair_pixels as f32 / total,
            movable_ratio: movable_pixels as f32 / total,
            roi_coverage: (count as f64 / image_pixels) as f32,
        };
        Self {
            x0: parsing.x0,
            y0: parsing.y0,
            width,
            height,
            lock,
            weight,
            reach,
            stats,
        }
    }

    /// 解析 ROI（全图坐标）。
    pub fn roi(&self) -> (i32, i32, u32, u32) {
        (self.x0, self.y0, self.width, self.height)
    }

    /// 锁定窗口的像素半径。
    pub fn reach(&self) -> u32 {
        self.reach
    }

    /// 全图坐标处的软保护权重（1 = 可动，0 = 完全保护）。ROI 外返回 1。
    ///
    /// 只用于可视化与统计；变形门控用的是硬锁定（见 [`Self::apply`]）。
    pub fn weight_at(&self, x: u32, y: u32) -> f32 {
        let local_x = x as i32 - self.x0;
        let local_y = y as i32 - self.y0;
        if local_x < 0
            || local_y < 0
            || local_x >= self.width as i32
            || local_y >= self.height as i32
        {
            return 1.0;
        }
        let index = local_y as usize * self.width as usize + local_x as usize;
        self.weight.get(index).copied().unwrap_or(1.0)
    }

    /// 全图坐标处的硬锁定判定：该像素是否必须保持 0 位移。
    pub fn locked_at(&self, x: u32, y: u32) -> bool {
        self.lock_near(x as f32, y as f32)
    }

    /// 把保护权重乘进位移场。调用方应保证此步在轮廓门控之后。
    ///
    /// 锁定顶点位移清零；锁定区外侧 `FEATHER_PASSES` 个网格单元内平滑过渡。
    pub fn apply(&self, field: &mut GridField) {
        if field.cols < 2 || field.rows < 2 {
            return;
        }
        let cols = field.cols;
        let rows = field.rows;
        let count = (cols * rows) as usize;
        let mut movable = vec![1.0f32; count];
        let mut locked = vec![false; count];
        let mut any_locked = false;
        for row in 0..rows {
            for col in 0..cols {
                let (x, y) = field.vertex(col, row);
                if self.lock_near(x, y) {
                    let index = (row * cols + col) as usize;
                    movable[index] = 0.0;
                    locked[index] = true;
                    any_locked = true;
                }
            }
        }
        if !any_locked {
            return;
        }

        // 网格空间羽化：均匀过渡带，避免锁定边界出现位移硬跳变。
        for _ in 0..FEATHER_PASSES {
            movable = blur_grid(&movable, cols, rows);
            for index in 0..count {
                if locked[index] {
                    movable[index] = 0.0;
                }
            }
        }

        for index in 0..field.dx.len().min(count) {
            field.dx[index] *= movable[index];
            field.dy[index] *= movable[index];
        }
    }

    /// 硬锁定采样：顶点落在膨胀后的锁定区里则返回 true。
    fn lock_near(&self, x: f32, y: f32) -> bool {
        let reach = self.reach as i32;
        let local_x = x.round() as i32 - self.x0;
        let local_y = y.round() as i32 - self.y0;
        // 距离 ROI 超过锁定半径时没有任何语义数据，不参与保护。
        if local_x < -reach
            || local_y < -reach
            || local_x >= self.width as i32 + reach
            || local_y >= self.height as i32 + reach
        {
            return false;
        }
        let sample_x = local_x.clamp(0, self.width as i32 - 1);
        let sample_y = local_y.clamp(0, self.height as i32 - 1);
        let index = sample_y as usize * self.width as usize + sample_x as usize;
        self.lock.get(index).copied().unwrap_or(0.0) >= LOCK_CONF
    }
}

#[inline]
fn alpha_at(values: &[f32], index: usize, count: usize) -> f32 {
    if values.len() == count {
        values[index]
    } else {
        values.get(index).copied().unwrap_or(0.0)
    }
}

/// 可分离最大值滤波（膨胀），半径单位：像素。
fn dilate_max(values: &[f32], width: u32, height: u32, radius: u32) -> Vec<f32> {
    let radius = radius as usize;
    if radius == 0 {
        return values.to_vec();
    }
    let w = width as usize;
    let h = height as usize;
    if values.len() != w * h {
        return values.to_vec();
    }
    let mut horizontal = vec![0.0f32; values.len()];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let start = x.saturating_sub(radius);
            let end = (x + radius + 1).min(w);
            let mut peak = 0.0f32;
            for xx in start..end {
                peak = peak.max(values[row + xx]);
            }
            horizontal[row + x] = peak;
        }
    }
    let mut output = vec![0.0f32; values.len()];
    for y in 0..h {
        let start = y.saturating_sub(radius);
        let end = (y + radius + 1).min(h);
        for x in 0..w {
            let mut peak = 0.0f32;
            for yy in start..end {
                peak = peak.max(horizontal[yy * w + x]);
            }
            output[y * w + x] = peak;
        }
    }
    output
}

/// 网格空间 [1,2,1]/4 可分离平滑（边界复制）。
fn blur_grid(values: &[f32], cols: u32, rows: u32) -> Vec<f32> {
    let c = cols as usize;
    let r = rows as usize;
    if values.len() != c * r || c < 2 || r < 2 {
        return values.to_vec();
    }
    let mut horizontal = vec![0.0f32; values.len()];
    for row in 0..r {
        for col in 0..c {
            let left = values[row * c + col.saturating_sub(1)];
            let center = values[row * c + col];
            let right = values[row * c + (col + 1).min(c - 1)];
            horizontal[row * c + col] = (left + 2.0 * center + right) * 0.25;
        }
    }
    let mut output = vec![0.0f32; values.len()];
    for row in 0..r {
        for col in 0..c {
            let up = horizontal[row.saturating_sub(1) * c + col];
            let center = horizontal[row * c + col];
            let down = horizontal[(row + 1).min(r - 1) * c + col];
            output[row * c + col] = (up + 2.0 * center + down) * 0.25;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_engine::perception::{Mask, Parsing};

    fn blank_mask(x0: i32, y0: i32, width: u32, height: u32) -> Mask {
        Mask::empty(x0, y0, width, height)
    }

    /// 构造一张 40×40 的解析结果：衣服占中央 12×12，其余是身体皮肤。
    fn synthetic_parsing() -> Parsing {
        let width = 40u32;
        let height = 40u32;
        let x0 = 10i32;
        let y0 = 10i32;
        let count = (width * height) as usize;
        let mut clothes = vec![0.0f32; count];
        let mut body = vec![0.0f32; count];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let inside = (14..26).contains(&x) && (14..26).contains(&y);
                if inside {
                    clothes[y * width as usize + x] = 0.9;
                } else {
                    body[y * width as usize + x] = 0.9;
                }
            }
        }
        Parsing {
            x0,
            y0,
            width,
            height,
            face_skin: blank_mask(x0, y0, width, height),
            body_skin: Mask::from_alpha(x0, y0, width, height, body),
            hair: blank_mask(x0, y0, width, height),
            clothes: Mask::from_alpha(x0, y0, width, height, clothes),
            background: blank_mask(x0, y0, width, height),
            others: blank_mask(x0, y0, width, height),
            confidence: 0.5,
        }
    }

    #[test]
    fn clothes_pixels_get_zero_displacement() {
        let parsing = synthetic_parsing();
        let protection = BodyProtection::from_parsing(&parsing, 200, 200);
        let mut field = GridField::new(200, 200);
        // 全场统一 30px 位移，用来检验保护是否精确清零。
        field.dx = vec![30.0; field.dx.len()];
        protection.apply(&mut field);
        // 衣服像素在全图坐标 (30, 30)（ROI 局部 (20,20)，位于衣服中心）。
        let (dx, dy) = field.displacement_at(30.5, 30.5);
        assert!(
            dx.abs() < 1e-3 && dy.abs() < 1e-3,
            "衣服位移应清零：dx={dx}"
        );
        // 远处身体皮肤仍有位移（保护只作用于锁定区及其羽化带）。
        let (far_dx, _) = field.displacement_at(15.5, 15.5);
        assert!(far_dx > 10.0, "可动区不应被清零：dx={far_dx}");
    }

    #[test]
    fn roi_outside_is_left_untouched() {
        let parsing = synthetic_parsing();
        let protection = BodyProtection::from_parsing(&parsing, 200, 200);
        let mut field = GridField::new(200, 200);
        field.dx = vec![5.0; field.dx.len()];
        protection.apply(&mut field);
        // 200px 图上网格单元 6px、锁定半径约 10px；远离 ROI 的 (150,150) 必须原样保留。
        let (dx, _) = field.displacement_at(150.5, 150.5);
        assert!((dx - 5.0).abs() < 1e-3, "ROI 外不应被保护影响：dx={dx}");
    }

    #[test]
    fn coverage_stats_are_meaningful() {
        let parsing = synthetic_parsing();
        let protection = BodyProtection::from_parsing(&parsing, 200, 200);
        let stats = protection.stats;
        assert!(
            stats.clothes_ratio > 0.08,
            "clothes={}",
            stats.clothes_ratio
        );
        assert!(stats.movable_ratio > 0.5, "movable={}", stats.movable_ratio);
        assert!(stats.background_ratio < 0.01);
        assert!(stats.roi_coverage > 0.02 && stats.roi_coverage < 0.3);
    }
}
