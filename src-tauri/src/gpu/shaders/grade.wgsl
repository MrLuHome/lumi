// 完整调色计算着色器：白平衡 → 曝光 → 明暗色阶 → HSL → 饱和度/自然饱和度 → 曲线 → 3D LUT
// 与 Rust 端 `image_engine::operations::grade::GradePlan::apply` 保持一致的数学定义。

struct Params {
    values: array<f32>,
};

@group(0) @binding(0) var<storage, read> input: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> params: Params;

fn luma(c: vec3<f32>) -> f32 {
    return 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
}

fn smoothstep_scalar(edge0: f32, edge1: f32, value: f32) -> f32 {
    if (edge1 <= edge0) {
        return select(1.0, 0.0, value < edge0);
    }
    let t = clamp((value - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn rgb_to_hsl(c: vec3<f32>) -> vec3<f32> {
    let max_c = max(c.r, max(c.g, c.b));
    let min_c = min(c.r, min(c.g, c.b));
    let lightness = (max_c + min_c) * 0.5;
    let delta = max_c - min_c;
    if (delta <= 1e-6) {
        return vec3<f32>(0.0, 0.0, lightness);
    }
    var saturation = 0.0;
    if (lightness > 0.5) {
        let denom = 2.0 - max_c - min_c;
        if (abs(denom) > 1e-6) {
            saturation = delta / denom;
        }
    } else {
        let denom = max_c + min_c;
        if (abs(denom) > 1e-6) {
            saturation = delta / denom;
        }
    }
    var hue = 0.0;
    if (max_c == c.r) {
        hue = 60.0 * (((c.g - c.b) / delta) % 6.0);
    } else if (max_c == c.g) {
        hue = 60.0 * ((c.b - c.r) / delta + 2.0);
    } else {
        hue = 60.0 * ((c.r - c.g) / delta + 4.0);
    }
    hue = ((hue % 360.0) + 360.0) % 360.0;
    return vec3<f32>(hue, saturation, lightness);
}

fn hsl_to_rgb(hue_in: f32, saturation: f32, lightness: f32) -> vec3<f32> {
    if (saturation <= 1e-6) {
        return vec3<f32>(lightness, lightness, lightness);
    }
    let c = (1.0 - abs(2.0 * lightness - 1.0)) * saturation;
    let hue = ((hue_in % 360.0) + 360.0) % 360.0;
    let h = hue / 60.0;
    let x = c * (1.0 - abs((h % 2.0) - 1.0));
    let sector = u32(h);
    var rgb1 = vec3<f32>(c, 0.0, x);
    if (sector == 0u) {
        rgb1 = vec3<f32>(c, x, 0.0);
    } else if (sector == 1u) {
        rgb1 = vec3<f32>(x, c, 0.0);
    } else if (sector == 2u) {
        rgb1 = vec3<f32>(0.0, c, x);
    } else if (sector == 3u) {
        rgb1 = vec3<f32>(0.0, x, c);
    } else if (sector == 4u) {
        rgb1 = vec3<f32>(x, 0.0, c);
    }
    let m = lightness - c * 0.5;
    return rgb1 + vec3<f32>(m, m, m);
}

fn apply_hsl(rgb: vec3<f32>, hsl_count: u32) -> vec3<f32> {
    let hsl = rgb_to_hsl(rgb);
    let hue = hsl.x;
    let saturation = hsl.y;
    let lightness = hsl.z;
    if (saturation < 0.005) {
        return rgb;
    }

    var total_weight = 0.0;
    var hue_shift = 0.0;
    var sat_shift = 0.0;
    var lum_shift = 0.0;

    for (var i = 0u; i < hsl_count; i = i + 1u) {
        let base_idx = 16u + i * 4u;
        let base_hue = params.values[base_idx];
        let ch_hue = params.values[base_idx + 1u];
        let ch_sat = params.values[base_idx + 2u];
        let ch_lum = params.values[base_idx + 3u];

        var dist = abs(hue - base_hue);
        dist = min(dist, 360.0 - dist);
        let weight = clamp(1.0 - dist / 60.0, 0.0, 1.0);
        if (weight <= 0.0) {
            continue;
        }
        total_weight = total_weight + weight;
        hue_shift = hue_shift + weight * ch_hue / 100.0 * 30.0;
        sat_shift = sat_shift + weight * ch_sat / 100.0;
        lum_shift = lum_shift + weight * ch_lum / 100.0;
    }

    if (total_weight <= 0.0) {
        return rgb;
    }
    let norm = max(total_weight, 1.0);
    let new_hue = (((hue + hue_shift / norm) % 360.0) + 360.0) % 360.0;
    let new_sat = clamp(saturation * (1.0 + sat_shift / norm), 0.0, 1.0);
    let new_lum = clamp(lightness + lum_shift / norm * 0.22 * (1.0 - abs(lightness - 0.5)), 0.0, 1.0);
    return hsl_to_rgb(new_hue, new_sat, new_lum);
}

fn sample_curve(offset: u32, value: f32) -> f32 {
    let pos = clamp(value, 0.0, 1.0) * 255.0;
    let lo = u32(floor(pos));
    let hi = min(lo + 1u, 255u);
    let frac = pos - f32(lo);
    return params.values[offset + lo] * (1.0 - frac) + params.values[offset + hi] * frac;
}

fn lut_at(r: u32, g: u32, b: u32, n: u32) -> vec3<f32> {
    let idx = 1072u + (r + g * n + b * n * n) * 3u;
    return vec3<f32>(params.values[idx], params.values[idx + 1u], params.values[idx + 2u]);
}

fn sample_lut3d(c: vec3<f32>, n: u32) -> vec3<f32> {
    let scale = f32(n - 1u);
    let rf = clamp(c.r, 0.0, 1.0) * scale;
    let gf = clamp(c.g, 0.0, 1.0) * scale;
    let bf = clamp(c.b, 0.0, 1.0) * scale;
    let r0 = u32(floor(rf));
    let g0 = u32(floor(gf));
    let b0 = u32(floor(bf));
    let r1 = min(r0 + 1u, n - 1u);
    let g1 = min(g0 + 1u, n - 1u);
    let b1 = min(b0 + 1u, n - 1u);
    let fr = rf - f32(r0);
    let fg = gf - f32(g0);
    let fb = bf - f32(b0);

    let c00 = mix(lut_at(r0, g0, b0, n), lut_at(r1, g0, b0, n), fr);
    let c01 = mix(lut_at(r0, g0, b1, n), lut_at(r1, g0, b1, n), fr);
    let c10 = mix(lut_at(r0, g1, b0, n), lut_at(r1, g1, b0, n), fr);
    let c11 = mix(lut_at(r0, g1, b1, n), lut_at(r1, g1, b1, n), fr);
    let c0 = mix(c00, c01, fb);
    let c1 = mix(c10, c11, fb);
    return mix(c0, c1, fg);
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = u32(params.values[0]);
    let height = u32(params.values[1]);
    if (id.x >= width || id.y >= height) {
        return;
    }
    let index = id.y * width + id.x;
    let src = input[index];
    var rgb = src.rgb;

    let warm = params.values[2];
    let tint = params.values[3];
    let exposure_gain = params.values[4];
    let contrast_slope = params.values[5];
    let shadow_shift = params.values[6];
    let highlight_shift = params.values[7];
    let white_shift = params.values[8];
    let black_shift = params.values[9];
    let saturation = params.values[10];
    let vibrance = params.values[11];
    let curves_neutral = params.values[12] > 0.5;
    let lut_size = u32(params.values[13]);
    let lut_strength = params.values[14];
    let hsl_count = u32(params.values[15]);

    if (warm != 0.0 || tint != 0.0) {
        rgb.r = rgb.r * (1.0 + warm + tint * 0.35);
        rgb.g = rgb.g * (1.0 - tint);
        rgb.b = rgb.b * (1.0 - warm + tint * 0.35);
    }

    if (exposure_gain != 1.0) {
        rgb = rgb * exposure_gain;
    }

    let light = clamp(luma(rgb), 0.0, 1.0);
    if (shadow_shift != 0.0) {
        let mask = (1.0 - light) * (1.0 - light);
        rgb = rgb + vec3<f32>(shadow_shift * mask);
    }
    if (highlight_shift != 0.0) {
        let mask = light * light;
        rgb = rgb + vec3<f32>(highlight_shift * mask);
    }
    if (white_shift != 0.0) {
        let mask = smoothstep_scalar(0.55, 1.0, light);
        rgb = rgb + vec3<f32>(white_shift * mask);
    }
    if (black_shift != 0.0) {
        let mask = 1.0 - smoothstep_scalar(0.0, 0.45, light);
        rgb = rgb + vec3<f32>(black_shift * mask);
    }
    if (contrast_slope != 1.0) {
        rgb = (rgb - vec3<f32>(0.5)) * contrast_slope + vec3<f32>(0.5);
    }

    if (hsl_count > 0u) {
        rgb = apply_hsl(rgb, hsl_count);
    }

    if (saturation != 0.0 || vibrance != 0.0) {
        let current_light = luma(rgb);
        let max_c = max(rgb.r, max(rgb.g, rgb.b));
        let min_c = min(rgb.r, min(rgb.g, rgb.b));
        let chroma = clamp(max_c - min_c, 0.0, 1.0);
        let factor = max(1.0 + saturation + vibrance * (1.0 - chroma), 0.0);
        rgb = vec3<f32>(current_light) + (rgb - vec3<f32>(current_light)) * factor;
    }

    if (!curves_neutral) {
        rgb.r = sample_curve(304u, rgb.r);
        rgb.g = sample_curve(560u, rgb.g);
        rgb.b = sample_curve(816u, rgb.b);
        rgb.r = sample_curve(48u, rgb.r);
        rgb.g = sample_curve(48u, rgb.g);
        rgb.b = sample_curve(48u, rgb.b);
    }

    if (lut_size > 1u && lut_strength > 0.0) {
        let graded = sample_lut3d(rgb, lut_size);
        rgb = mix(rgb, graded, lut_strength);
    }

    output[index] = vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), src.a);
}
