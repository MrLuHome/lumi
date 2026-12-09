//! Heal v4：瑕疵修复 + 纹理搬运 + 自测高频能量闭环。
//!
//! 背景（见 `docs/HEAL_V4_REPORT.md`）：旧实现把整张人脸 ROI 缩到 576 再放回，
//! 修补结果几乎被冲淡，红痘/白头基本还在。本模块改为：
//!
//! 1. 逐处瑕疵：在**原分辨率**取 576×576 窗口交给修补模型（只改瑕疵，不缩放整个 ROI）；
//! 2. 低频取修补结果，高频从附近**干净皮肤**搬运（v2 单块搬运 / v3 分块保能量搬运）；
//! 3. 闭环：逐处测量修复区高频能量与周围干净皮肤的比值，挑更接近 1.0 的候选，
//!    不足时补纹理增益（上限 1.8）。
//!
//! 硬约束：只写入瑕疵本体外扩 `sc(1)` 像素的范围（`touched`），其余像素逐位不变。
//!
//! 所有以像素计的半径/σ 都乘以 `k = max(1, ROI 长边 / 1600)`；`k = 1` 是实验验证过的尺度，
//! `k > 1`（预览大图/原图导出）只有单元测试覆盖，尚未做过真实人像视觉验收。
//!
//! 输入输出均为 HWC 交错 f32，范围 0..1。

use crate::error::AppResult;
use crate::image_engine::cancel::CancelToken;

/// 修补模型输入边长（`local_inpainting.onnx` 固定 576×576）。
pub const INPAINT_SIDE: usize = 576;
const BLOCK: usize = 20;
const N_CAND_V3: usize = 64;
const GAIN_MAX: f32 = 1.8;

/// 修补回调：入参 `(image 576*576*3 HWC 0..1, keep 576*576，1=保留 0=修复)`，
/// 返回 `576*576*3 HWC 0..1`。
pub type InpaintFn<'a> = dyn FnMut(&[f32], &[f32]) -> AppResult<Vec<f32>> + 'a;

#[derive(Debug, Clone, Default)]
pub struct HealStats {
    pub components: usize,
    pub skipped_protected: usize,
    pub touched_px: usize,
    pub picked_v2: usize,
    pub picked_v3: usize,
    pub mean_gain: f32,
}

pub struct HealOutput {
    /// 与输入同尺寸；仅 `touched` 为 true 的像素被改动。
    pub rgb: Vec<f32>,
    pub touched: Vec<bool>,
    pub stats: HealStats,
}

// ───────────────────────── 基础工具 ─────────────────────────

fn sc(v: f32, k: f32) -> usize {
    ((v * k).round() as usize).max(1)
}

fn lum3(p: &[f32]) -> f32 {
    0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]
}

fn kernel(sigma: f32) -> Vec<f32> {
    let r = ((3.0 * sigma).ceil() as isize).max(1);
    let mut k: Vec<f32> = (-r..=r)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let s: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= s);
    k
}

/// 可分离高斯模糊（边缘夹取），交错 `ch` 通道。
fn blur(src: &[f32], w: usize, h: usize, ch: usize, sigma: f32) -> Vec<f32> {
    let k = kernel(sigma.max(0.3));
    let r = (k.len() / 2) as isize;
    let mut tmp = vec![0.0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            for c in 0..ch {
                let mut a = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let xx = (x as isize + i as isize - r).clamp(0, w as isize - 1) as usize;
                    a += kv * src[(y * w + xx) * ch + c];
                }
                tmp[(y * w + x) * ch + c] = a;
            }
        }
    }
    let mut out = vec![0.0f32; src.len()];
    for y in 0..h {
        for x in 0..w {
            for c in 0..ch {
                let mut a = 0.0;
                for (i, kv) in k.iter().enumerate() {
                    let yy = (y as isize + i as isize - r).clamp(0, h as isize - 1) as usize;
                    a += kv * tmp[(yy * w + x) * ch + c];
                }
                out[(y * w + x) * ch + c] = a;
            }
        }
    }
    out
}

fn lum_plane(rgb: &[f32]) -> Vec<f32> {
    rgb.chunks_exact(3).map(lum3).collect()
}

/// 方形膨胀（半径 r，切比雪夫距离）。
fn dilate(mask: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    if r == 0 {
        return mask.to_vec();
    }
    let mut hor = vec![false; mask.len()];
    for y in 0..h {
        let mut pre = vec![0u32; w + 1];
        for x in 0..w {
            pre[x + 1] = pre[x] + mask[y * w + x] as u32;
        }
        for x in 0..w {
            let a = x.saturating_sub(r);
            let b = (x + r + 1).min(w);
            hor[y * w + x] = pre[b] - pre[a] > 0;
        }
    }
    let mut out = vec![false; mask.len()];
    for x in 0..w {
        let mut pre = vec![0u32; h + 1];
        for y in 0..h {
            pre[y + 1] = pre[y] + hor[y * w + x] as u32;
        }
        for y in 0..h {
            let a = y.saturating_sub(r);
            let b = (y + r + 1).min(h);
            out[y * w + x] = pre[b] - pre[a] > 0;
        }
    }
    out
}

struct Comp {
    pixels: Vec<u32>,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

/// 4 邻域连通域，面积在 `[min_area, max_area]` 内保留。
fn components(mask: &[bool], w: usize, h: usize, min_area: usize, max_area: usize) -> Vec<Comp> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || seen[start] {
            continue;
        }
        let mut c = Comp { pixels: Vec::new(), x0: usize::MAX, y0: usize::MAX, x1: 0, y1: 0 };
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            c.pixels.push(i as u32);
            c.x0 = c.x0.min(x);
            c.y0 = c.y0.min(y);
            c.x1 = c.x1.max(x);
            c.y1 = c.y1.max(y);
            let mut push = |nx: usize, ny: usize| {
                let j = ny * w + nx;
                if mask[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                push(x - 1, y);
            }
            if x + 1 < w {
                push(x + 1, y);
            }
            if y > 0 {
                push(x, y - 1);
            }
            if y + 1 < h {
                push(x, y + 1);
            }
        }
        if c.pixels.len() >= min_area && c.pixels.len() <= max_area {
            out.push(c);
        }
    }
    out
}

fn reflect101(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let n = n as isize;
    let mut i = i;
    loop {
        if i < 0 {
            i = -i;
        } else if i >= n {
            i = 2 * (n - 1) - i;
        } else {
            return i as usize;
        }
    }
}

/// 确定性伪随机（xorshift），保证同输入同输出。
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32) / ((1u64 << 24) as f32)
    }
    fn uniform(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

// ───────────────────────── 全局辅助量（只算一次） ─────────────────────────

struct Global<'a> {
    w: usize,
    h: usize,
    k: f32,
    im: &'a [f32],
    skin: &'a [f32],
    /// 原图高频：im - blur(im, 2k)（3 通道）。
    hf_src: Vec<f32>,
    /// blur(lum(im), 2k) / blur(lum(im), 3k)。
    ls2: Vec<f32>,
    ls3: Vec<f32>,
    /// 原图亮度带通：blur(lum, 0.8k) - blur(lum, 3k)。
    band0: Vec<f32>,
    clean06: Vec<bool>,
    /// clean05 的积分图 (w+1)*(h+1)。
    int05: Vec<u32>,
}

impl<'a> Global<'a> {
    fn new(im: &'a [f32], skin: &'a [f32], blemish: &[f32], w: usize, h: usize, k: f32) -> Self {
        let lum = lum_plane(im);
        let ls2 = blur(&lum, w, h, 1, 2.0 * k);
        let ls3 = blur(&lum, w, h, 1, 3.0 * k);
        let l08 = blur(&lum, w, h, 1, 0.8 * k);
        let band0: Vec<f32> = l08.iter().zip(&ls3).map(|(a, b)| a - b).collect();
        let b2 = blur(im, w, h, 3, 2.0 * k);
        let hf_src: Vec<f32> = im.iter().zip(&b2).map(|(a, b)| a - b).collect();
        let weak: Vec<bool> = blemish.iter().map(|&a| a > 0.2).collect();
        let bad3 = dilate(&weak, w, h, sc(3.0, k));
        let bad2 = dilate(&weak, w, h, sc(2.0, k));
        let clean06: Vec<bool> = (0..w * h).map(|i| skin[i] > 0.6 && !bad3[i]).collect();
        let clean05: Vec<bool> = (0..w * h).map(|i| skin[i] > 0.5 && !bad2[i]).collect();
        let mut int05 = vec![0u32; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0u32;
            for x in 0..w {
                row += clean05[y * w + x] as u32;
                int05[(y + 1) * (w + 1) + x + 1] = int05[y * (w + 1) + x + 1] + row;
            }
        }
        Self { w, h, k, im, skin, hf_src, ls2, ls3, band0, clean06, int05 }
    }

    fn clean05_frac(&self, y: usize, x: usize, bh: usize, bw: usize) -> f32 {
        let s = self.w + 1;
        let v = self.int05[(y + bh) * s + x + bw] + self.int05[y * s + x]
            - self.int05[y * s + x + bw]
            - self.int05[(y + bh) * s + x];
        v as f32 / (bh * bw) as f32
    }
}

// ───────────────────────── 单处瑕疵 ─────────────────────────

struct Window {
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
}

impl Window {
    fn idx(&self, gx: usize, gy: usize) -> usize {
        (gy - self.y0) * self.w + (gx - self.x0)
    }
}

fn rms_over(vals: &[f32], sel: impl Iterator<Item = usize>) -> Option<f32> {
    let (mut s, mut n) = (0.0f64, 0usize);
    for i in sel {
        s += (vals[i] as f64).powi(2);
        n += 1;
    }
    (n > 0).then(|| (s / n as f64).sqrt() as f32)
}

fn is_mole_or_specular(
    im: &[f32],
    _w: usize,
    comp: &Comp,
    ring: &[usize],
    to_g: impl Fn(usize) -> usize,
) -> bool {
    let (mut r_lum, mut r_rg) = (0.0f32, 0.0f32);
    for &li in ring {
        let gi = to_g(li);
        let p = &im[gi * 3..gi * 3 + 3];
        r_lum += lum3(p);
        r_rg += p[0] - p[1];
    }
    let rn = ring.len() as f32;
    r_lum /= rn;
    r_rg /= rn;

    let (mut c_lum, mut c_rg, mut c_min, mut c_max) = (0.0f32, 0.0f32, f32::MAX, f32::MIN);
    for &p_idx in &comp.pixels {
        let gi = p_idx as usize;
        let p = &im[gi * 3..gi * 3 + 3];
        let l = lum3(p);
        c_lum += l;
        c_rg += p[0] - p[1];
        c_min = c_min.min(l);
        c_max = c_max.max(l);
    }
    let cn = comp.pixels.len() as f32;
    c_lum /= cn;
    c_rg /= cn;

    let dl_mean = c_lum - r_lum;
    let dl_min = c_min - r_lum;
    let dl_max = c_max - r_lum;
    let d_rg = c_rg - r_rg;

    // 1) 黑/深棕痣：绝对亮度很低且明显暗于周围皮肤、不泛红（区别于暗斑与暗红痘印）
    let is_dark_mole = c_min < 0.25 && dl_min < -0.38 && dl_mean < -0.12 && d_rg < 0.025;
    // 2) 强高光/汗珠：明显亮于周围皮肤且不泛红
    let is_specular = dl_max > 0.16 && d_rg < 0.02;
    is_dark_mole || is_specular
}

/// 返回该瑕疵 mm 内每个像素的修复值 `(roi_index, rgb)`；`None` 表示放弃（保持原像素）。
#[allow(clippy::too_many_arguments)]
fn heal_one(
    g: &Global,
    comp: &Comp,
    inpaint: &mut InpaintFn,
    rng: &mut Rng,
    stats: &mut HealStats,
    gains: &mut Vec<f32>,
) -> AppResult<Option<Vec<(usize, [f32; 3])>>> {
    let (w, h, k) = (g.w, g.h, g.k);
    let margin = sc(14.0, k) + sc(6.0, k);
    let win = Window {
        x0: comp.x0.saturating_sub(margin),
        y0: comp.y0.saturating_sub(margin),
        w: (comp.x1 + margin + 1).min(w) - comp.x0.saturating_sub(margin),
        h: (comp.y1 + margin + 1).min(h) - comp.y0.saturating_sub(margin),
    };
    let (ww, wh) = (win.w, win.h);
    let n = ww * wh;

    // 窗口内的本体 / 外扩 mm
    let mut comp_l = vec![false; n];
    for &p in &comp.pixels {
        let (x, y) = (p as usize % w, p as usize / w);
        comp_l[win.idx(x, y)] = true;
    }
    let mm_l = dilate(&comp_l, ww, wh, sc(1.0, k));
    let inpaint_hole = dilate(&comp_l, ww, wh, sc(3.5, k));
    let mm_px: Vec<usize> = (0..n).filter(|&i| mm_l[i]).collect();
    let to_g = |li: usize| -> usize { (win.y0 + li / ww) * w + win.x0 + li % ww };

    // 周围干净皮肤环（用于黑痣/高光保护与 v4 纹理闭环）
    let ring_outer = dilate(&mm_l, ww, wh, sc(14.0, k));
    let ring_inner = dilate(&mm_l, ww, wh, sc(3.0, k));
    let ring: Vec<usize> = (0..n)
        .filter(|&i| ring_outer[i] && !ring_inner[i] && g.clean06[to_g(i)])
        .collect();

    if ring.len() >= 30 && is_mole_or_specular(g.im, w, comp, &ring, to_g) {
        stats.skipped_protected += 1;
        return Ok(None);
    }

    let mut im_l = vec![0.0f32; n * 3];
    for ly in 0..wh {
        for lx in 0..ww {
            let gi = (win.y0 + ly) * w + win.x0 + lx;
            im_l[(ly * ww + lx) * 3..(ly * ww + lx) * 3 + 3].copy_from_slice(&g.im[gi * 3..gi * 3 + 3]);
        }
    }

    // ── v1：原分辨率 576 窗口修补（以瑕疵质心为中心，反射填充）──
    let (mut cx, mut cy) = (0usize, 0usize);
    for &p in &comp.pixels {
        cx += p as usize % w;
        cy += p as usize / w;
    }
    cx /= comp.pixels.len();
    cy /= comp.pixels.len();
    let half = (INPAINT_SIDE / 2) as isize;
    let (ox, oy) = (cx as isize - half, cy as isize - half);
    let mut crop = vec![0.0f32; INPAINT_SIDE * INPAINT_SIDE * 3];
    let mut keep = vec![1.0f32; INPAINT_SIDE * INPAINT_SIDE];
    for yy in 0..INPAINT_SIDE {
        let sy = reflect101(oy + yy as isize, h);
        for xx in 0..INPAINT_SIDE {
            let sx = reflect101(ox + xx as isize, w);
            let o = (yy * INPAINT_SIDE + xx) * 3;
            crop[o..o + 3].copy_from_slice(&g.im[(sy * w + sx) * 3..(sy * w + sx) * 3 + 3]);
            let (gx, gy) = (ox + xx as isize, oy + yy as isize);
            if gx >= win.x0 as isize
                && gy >= win.y0 as isize
                && (gx as usize) < win.x0 + ww
                && (gy as usize) < win.y0 + wh
                && inpaint_hole[win.idx(gx as usize, gy as usize)]
            {
                keep[yy * INPAINT_SIDE + xx] = 0.0;
            }
        }
    }
    let ip = inpaint(&crop, &keep)?;
    let mm_f: Vec<f32> = mm_l.iter().map(|&b| b as u8 as f32).collect();
    let soft1: Vec<f32> = blur(&mm_f, ww, wh, 1, 1.2 * k)
        .iter()
        .map(|v| (v * 1.6).clamp(0.0, 1.0))
        .collect();
    let mut v1 = im_l.clone();
    for &li in &mm_px {
        let (gx, gy) = ((win.x0 + li % ww) as isize, (win.y0 + li / ww) as isize);
        let (xx, yy) = (gx - ox, gy - oy);
        if xx < 0 || yy < 0 || xx >= INPAINT_SIDE as isize || yy >= INPAINT_SIDE as isize {
            continue;
        }
        let gi = to_g(li);
        if g.skin[gi] <= 0.35 {
            continue;
        }
        let a = soft1[li];
        let o = (yy as usize * INPAINT_SIDE + xx as usize) * 3;
        for c in 0..3 {
            v1[li * 3 + c] = im_l[li * 3 + c] * (1.0 - a) + ip[o + c].clamp(0.0, 1.0) * a;
        }
    }

    let lum_v1 = lum_plane(&v1);
    let lf1_lum = blur(&lum_v1, ww, wh, 1, 2.0 * k);
    let lt = blur(&lum_v1, ww, wh, 1, 3.0 * k);
    let lf1 = blur(&v1, ww, wh, 3, 2.0 * k);
    let soft_mm: Vec<f32> = blur(&mm_f, ww, wh, 1, 1.0 * k);

    // ── v2：整块单偏移搬运 ──
    let cw = comp.x1 - comp.x0 + 1;
    let ch_ = comp.y1 - comp.y0 + 1;
    let ext = cw.max(ch_) as f32;
    let r = ext + 6.0 * k;
    let mut best2: Option<(f32, isize, isize)> = None;
    for dist in [1.6f32, 2.4, 3.4] {
        for a in 0..12 {
            let ang = a as f32 / 12.0 * std::f32::consts::TAU;
            let dx = (ang.cos() * dist * r).round() as isize;
            let dy = (ang.sin() * dist * r).round() as isize;
            let (mut ok, mut cost) = (true, 0.0f32);
            for &li in &mm_px {
                let (gx, gy) = ((win.x0 + li % ww) as isize + dx, (win.y0 + li / ww) as isize + dy);
                if gx < 0 || gy < 0 || gx as usize >= w || gy as usize >= h {
                    ok = false;
                    break;
                }
                let ti = gy as usize * w + gx as usize;
                if !g.clean06[ti] {
                    ok = false;
                    break;
                }
                cost += (lf1_lum[li] - g.ls2[ti]).abs();
            }
            if ok {
                cost /= mm_px.len() as f32;
                if best2.map_or(true, |b| cost < b.0) {
                    best2 = Some((cost, dy, dx));
                }
            }
        }
    }
    let mut v2 = v1.clone();
    if let Some((_, dy, dx)) = best2 {
        for &li in &mm_px {
            let (gx, gy) = ((win.x0 + li % ww) as isize + dx, (win.y0 + li / ww) as isize + dy);
            let ti = gy as usize * w + gx as usize;
            let s = soft_mm[li];
            for c in 0..3 {
                v2[li * 3 + c] = (v1[li * 3 + c] * (1.0 - s) + lf1[li * 3 + c] * s + g.hf_src[ti * 3 + c] * s)
                    .clamp(0.0, 1.0);
            }
        }
    }

    // ── v3：分块搬运（保能量混合）──
    let bsz = sc(BLOCK as f32, k);
    let step = (bsz / 2).max(1);
    let hann: Vec<f32> = (1..=bsz)
        .map(|i| (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (bsz + 1) as f32).cos()).sqrt())
        .collect();
    let mut acc = vec![0.0f32; n * 3];
    let mut wa = vec![0.0f32; n];
    let (by_lo, by_hi) = (
        comp.y0.saturating_sub(2),
        if h > bsz { (comp.y1 + 2).min(h - bsz) } else { 0 },
    );
    let (bx_lo, bx_hi) = (
        comp.x0.saturating_sub(2),
        if w > bsz { (comp.x1 + 2).min(w - bsz) } else { 0 },
    );
    let d_hi = (bsz as f32 * 6.0).max(1.2 * ext + 60.0 * k);
    let d_lo = bsz as f32 * 1.2;
    let mut by = by_lo;
    while by <= by_hi && h > bsz {
        let mut bx = bx_lo;
        while bx <= bx_hi && w > bsz {
            // 块与窗口求交：块必须落在窗口内
            if bx >= win.x0 && by >= win.y0 && bx + bsz <= win.x0 + ww && by + bsz <= win.y0 + wh {
                let mut cover = 0usize;
                for yy in 0..bsz {
                    for xx in 0..bsz {
                        cover += mm_l[win.idx(bx + xx, by + yy)] as usize;
                    }
                }
                if cover as f32 / (bsz * bsz) as f32 >= 0.15 {
                    let mut best: Option<(f32, usize, usize)> = None;
                    for _ in 0..N_CAND_V3 {
                        let d = rng.uniform(d_lo, d_hi);
                        let a = rng.uniform(0.0, std::f32::consts::TAU);
                        let sy = (by as f32 + d * a.sin()) as isize;
                        let sx = (bx as f32 + d * a.cos()) as isize;
                        if sy < 0 || sx < 0 || sy as usize + bsz > h || sx as usize + bsz > w {
                            continue;
                        }
                        let (sy, sx) = (sy as usize, sx as usize);
                        if g.clean05_frac(sy, sx, bsz, bsz) < 0.97 {
                            continue;
                        }
                        let mut c = 0.0f32;
                        for yy in 0..bsz {
                            for xx in 0..bsz {
                                c += (lt[win.idx(bx + xx, by + yy)] - g.ls3[(sy + yy) * w + sx + xx]).abs();
                            }
                        }
                        c /= (bsz * bsz) as f32;
                        if best.map_or(true, |b| c < b.0) {
                            best = Some((c, sy, sx));
                        }
                    }
                    if let Some((_, sy, sx)) = best {
                        for yy in 0..bsz {
                            for xx in 0..bsz {
                                let wgt = hann[yy] * hann[xx] + 1e-3;
                                let li = win.idx(bx + xx, by + yy);
                                let si = (sy + yy) * w + sx + xx;
                                for c in 0..3 {
                                    acc[li * 3 + c] += g.hf_src[si * 3 + c] * wgt;
                                }
                                wa[li] += wgt * wgt;
                            }
                        }
                    }
                }
            }
            bx += step;
        }
        by += step;
    }
    let mut v3 = v1.clone();
    for &li in &mm_px {
        if wa[li] <= 1e-3 {
            continue;
        }
        let s = soft_mm[li];
        let norm = wa[li].sqrt();
        for c in 0..3 {
            v3[li * 3 + c] =
                (v1[li * 3 + c] * (1.0 - s) + lf1[li * 3 + c] * s + acc[li * 3 + c] / norm * s).clamp(0.0, 1.0);
        }
    }

    // ── v4：闭环挑选 + 纹理增益 ──
    let pick = |v: &[f32]| -> Vec<f32> {
        let l = lum_plane(v);
        let a = blur(&l, ww, wh, 1, 0.8 * k);
        let b = blur(&l, ww, wh, 1, 3.0 * k);
        a.iter().zip(&b).map(|(x, y)| x - y).collect()
    };
    let result_of = |cand: &[f32], gain: f32| -> Vec<(usize, [f32; 3])> {
        let hf: Vec<f32> = if gain > 1.0 {
            let b = blur(cand, ww, wh, 3, 2.0 * k);
            cand.iter().zip(&b).map(|(a, b)| a - b).collect()
        } else {
            Vec::new()
        };
        mm_px
            .iter()
            .map(|&li| {
                let mut px = [0.0f32; 3];
                for c in 0..3 {
                    let base = cand[li * 3 + c];
                    px[c] = if gain > 1.0 { base + (gain - 1.0) * hf[li * 3 + c] } else { base }.clamp(0.0, 1.0);
                }
                (to_g(li), px)
            })
            .collect()
    };

    stats.components += 1;
    if ring.len() < 50 {
        stats.picked_v2 += 1;
        return Ok(Some(result_of(&v2, 1.0)));
    }
    let er = rms_over(&g.band0, ring.iter().map(|&i| to_g(i))).unwrap_or(0.0);
    let (b2, b3) = (pick(&v2), pick(&v3));
    let c2 = rms_over(&b2, mm_px.iter().copied()).unwrap_or(1e-6).max(1e-6);
    let c3 = rms_over(&b3, mm_px.iter().copied()).unwrap_or(1e-6).max(1e-6);
    let use3 = (c3 / er.max(1e-6)).ln().abs() < (c2 / er.max(1e-6)).ln().abs();
    let (cand, ec) = if use3 { (&v3, c3) } else { (&v2, c2) };
    if use3 {
        stats.picked_v3 += 1;
    } else {
        stats.picked_v2 += 1;
    }
    let gain = (er / ec).clamp(1.0, GAIN_MAX);
    gains.push(gain);
    Ok(Some(result_of(cand, gain)))
}

// ───────────────────────── 入口 ─────────────────────────

/// 对 ROI 执行瑕疵修复。
///
/// * `roi`：HWC f32 0..1；
/// * `skin`：皮肤 alpha（与 ROI 同尺寸）；
/// * `blemish`：检测出的瑕疵 alpha（与 ROI 同尺寸，已乘皮肤蒙版）；
/// * `strength`：0..1，对修复结果与原像素做线性混合。
pub fn heal_roi(
    roi: &[f32],
    w: usize,
    h: usize,
    skin: &[f32],
    blemish: &[f32],
    strength: f32,
    inpaint: &mut InpaintFn,
    cancel: &CancelToken,
) -> AppResult<HealOutput> {
    let mut out = HealOutput {
        rgb: roi.to_vec(),
        touched: vec![false; w * h],
        stats: HealStats::default(),
    };
    if w < 32 || h < 32 || strength <= 0.0 {
        return Ok(out);
    }
    let k = (w.max(h) as f32 / 1600.0).max(1.0);
    let seeds: Vec<bool> = blemish.iter().map(|&a| a > 0.25).collect();
    let grown = dilate(&seeds, w, h, sc(2.0, k));
    let min_area = (6.0 * k * k) as usize;
    let max_area = (2500.0 * k * k) as usize;
    let comps = components(&grown, w, h, min_area, max_area);
    if comps.is_empty() {
        return Ok(out);
    }
    let g = Global::new(roi, skin, blemish, w, h, k);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut gains = Vec::new();
    for comp in &comps {
        cancel.check()?;
        if let Some(px) = heal_one(&g, comp, inpaint, &mut rng, &mut out.stats, &mut gains)? {
            for (gi, v) in px {
                for c in 0..3 {
                    let o = roi[gi * 3 + c];
                    out.rgb[gi * 3 + c] = o + (v[c] - o) * strength;
                }
                if !out.touched[gi] {
                    out.touched[gi] = true;
                    out.stats.touched_px += 1;
                }
            }
        }
    }
    out.stats.mean_gain = if gains.is_empty() { 1.0 } else { gains.iter().sum::<f32>() / gains.len() as f32 };
    Ok(out)
}

// ───────────────────────── 测试（不依赖模型） ─────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    /// 合成皮肤：平滑底色 + 确定性高频噪声（模拟毛孔）。
    fn synth(w: usize, h: usize) -> Vec<f32> {
        let mut rng = Rng(12345);
        let mut v = vec![0.0f32; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let n = (rng.next() - 0.5) * 0.06;
                let base = [0.78 + 0.03 * (x as f32 / w as f32), 0.58, 0.50];
                for c in 0..3 {
                    v[(y * w + x) * 3 + c] = (base[c] + n).clamp(0.0, 1.0);
                }
            }
        }
        v
    }

    /// 在 (cx,cy) 画一颗红痘（半径 5 的红色圆盘）。
    fn add_pimple(v: &mut [f32], w: usize, cx: usize, cy: usize) -> Vec<f32> {
        let h = v.len() / 3 / w;
        let mut a = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let d = (((x as f32 - cx as f32).powi(2) + (y as f32 - cy as f32).powi(2)) as f32).sqrt();
                if d <= 5.0 {
                    v[(y * w + x) * 3] = 0.85;
                    v[(y * w + x) * 3 + 1] = 0.30;
                    v[(y * w + x) * 3 + 2] = 0.30;
                    a[y * w + x] = 1.0;
                }
            }
        }
        a
    }

    /// 假修补模型：把被遮挡区域用整窗平均色填充（故意偏糊，验证纹理补偿）。
    fn fake_inpaint(img: &[f32], keep: &[f32]) -> AppResult<Vec<f32>> {
        let (mut s, mut n) = ([0.0f32; 3], 0.0f32);
        for i in 0..keep.len() {
            if keep[i] > 0.5 {
                for c in 0..3 {
                    s[c] += img[i * 3 + c];
                }
                n += 1.0;
            }
        }
        let mean = [s[0] / n, s[1] / n, s[2] / n];
        let mut out = img.to_vec();
        for i in 0..keep.len() {
            if keep[i] <= 0.5 {
                out[i * 3..i * 3 + 3].copy_from_slice(&mean);
            }
        }
        Ok(out)
    }

    fn band_rms(v: &[f32], w: usize, h: usize, idx: &[usize]) -> f32 {
        let l = lum_plane(v);
        let a = blur(&l, w, h, 1, 0.8);
        let b = blur(&l, w, h, 1, 3.0);
        let d: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x - y).collect();
        rms_over(&d, idx.iter().copied()).unwrap()
    }

    #[test]
    fn heals_pimple_and_keeps_outside_bit_exact() {
        let (w, h) = (200usize, 200usize);
        let mut img = synth(w, h);
        let blem = add_pimple(&mut img, w, 100, 100);
        let skin = vec![1.0f32; w * h];
        let mut f = |a: &[f32], k: &[f32]| fake_inpaint(a, k);
        let out = heal_roi(&img, w, h, &skin, &blem, 1.0, &mut f, &CancelToken::default()).unwrap();

        assert!(out.stats.touched_px > 20, "应改动瑕疵像素");
        // 红痘中心应被去红
        let ci = (100 * w + 100) * 3;
        assert!(out.rgb[ci + 1] > img[ci + 1] + 0.15, "绿通道应回升（红印被去掉）");
        // 触及范围之外逐位不变
        for i in 0..w * h {
            if !out.touched[i] {
                assert_eq!(out.rgb[i * 3..i * 3 + 3], img[i * 3..i * 3 + 3], "像素 {i} 不应被改动");
            }
        }
        // 触及范围必须限制在瑕疵本体附近（半径 5 + 约 3px）
        for i in 0..w * h {
            if out.touched[i] {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                assert!(((x - 100.0).powi(2) + (y - 100.0).powi(2)).sqrt() <= 12.0, "渗出过远");
            }
        }
    }

    #[test]
    fn healed_region_keeps_texture_energy() {
        let (w, h) = (200usize, 200usize);
        let mut img = synth(w, h);
        let blem = add_pimple(&mut img, w, 100, 100);
        let skin = vec![1.0f32; w * h];
        let mut f = |a: &[f32], k: &[f32]| fake_inpaint(a, k);
        let out = heal_roi(&img, w, h, &skin, &blem, 1.0, &mut f, &CancelToken::default()).unwrap();

        let region: Vec<usize> = (0..w * h).filter(|&i| out.touched[i]).collect();
        let ring: Vec<usize> = (0..w * h)
            .filter(|&i| {
                let d = (((i % w) as f32 - 100.0).powi(2) + ((i / w) as f32 - 100.0).powi(2)).sqrt();
                (25.0..45.0).contains(&d)
            })
            .collect();
        let ratio = band_rms(&out.rgb, w, h, &region) / band_rms(&out.rgb, w, h, &ring);
        // 假修补是纯平均色（高频为 0）；纹理搬运 + 增益后应回到接近周围皮肤
        assert!((0.6..1.6).contains(&ratio), "修复区高频能量比 {ratio:.2} 超出自然范围");
    }

    #[test]
    fn strength_zero_and_no_blemish_are_identity() {
        let (w, h) = (96usize, 96usize);
        let img = synth(w, h);
        let skin = vec![1.0f32; w * h];
        let none = vec![0.0f32; w * h];
        let mut f = |a: &[f32], k: &[f32]| fake_inpaint(a, k);
        let o = heal_roi(&img, w, h, &skin, &none, 1.0, &mut f, &CancelToken::default()).unwrap();
        assert_eq!(o.rgb, img);
        let mut img2 = synth(w, h);
        let blem = add_pimple(&mut img2, w, 48, 48);
        let o = heal_roi(&img2, w, h, &skin, &blem, 0.0, &mut f, &CancelToken::default()).unwrap();
        assert_eq!(o.rgb, img2);
    }

    #[test]
    fn deterministic() {
        let (w, h) = (160usize, 160usize);
        let mut img = synth(w, h);
        let blem = add_pimple(&mut img, w, 80, 80);
        let skin = vec![1.0f32; w * h];
        let mut f = |a: &[f32], k: &[f32]| fake_inpaint(a, k);
        let a = heal_roi(&img, w, h, &skin, &blem, 1.0, &mut f, &CancelToken::default()).unwrap();
        let b = heal_roi(&img, w, h, &skin, &blem, 1.0, &mut f, &CancelToken::default()).unwrap();
        assert_eq!(a.rgb, b.rgb);
    }

    #[test]
    fn preserves_dark_mole_and_specular_highlight() {
        let (w, h) = (180usize, 180usize);
        let mut img = synth(w, h);
        let mut blem = vec![0.0f32; w * h];
        // (60, 60) 放一颗深黑痣，(120, 120) 放一滴汗珠高光
        for y in 0..h {
            for x in 0..w {
                let d1 = (((x as f32 - 60.0).powi(2) + (y as f32 - 60.0).powi(2)) as f32).sqrt();
                if d1 <= 4.0 {
                    img[(y * w + x) * 3..=(y * w + x) * 3 + 2].copy_from_slice(&[0.12, 0.09, 0.08]);
                    blem[y * w + x] = 1.0;
                }
                let d2 = (((x as f32 - 120.0).powi(2) + (y as f32 - 120.0).powi(2)) as f32).sqrt();
                if d2 <= 4.0 {
                    img[(y * w + x) * 3..=(y * w + x) * 3 + 2].copy_from_slice(&[0.98, 0.97, 0.96]);
                    blem[y * w + x] = 1.0;
                }
            }
        }
        let skin = vec![1.0f32; w * h];
        let mut f = |a: &[f32], k: &[f32]| fake_inpaint(a, k);
        let out = heal_roi(&img, w, h, &skin, &blem, 1.0, &mut f, &CancelToken::default()).unwrap();
        assert_eq!(out.stats.skipped_protected, 2, "黑痣与高光应均被保护跳过");
        assert_eq!(out.stats.touched_px, 0);
        assert_eq!(out.rgb, img);
    }
}
