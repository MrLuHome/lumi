// 细节与氛围计算着色器：皮肤保护清晰度（Clarity）→ 皮肤保护锐化（Sharpness）→ 颗粒 → 暗角
// 与 Rust 端 `image_engine::operations::detail` 数学一致；`input[idx].a` 携带 `skin_protect` 权重。

struct Params {
    values: array<f32>,
};

@group(0) @binding(0) var<storage, read> input: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> output: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> params: Params;

fn smoothstep_scalar(edge0: f32, edge1: f32, value: f32) -> f32 {
    if (edge1 <= edge0) {
        return select(1.0, 0.0, value < edge0);
    }
    let t = clamp((value - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn hash_noise(x: u32, y: u32) -> f32 {
    var h = x * 374761393u + y * 668265263u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    let unit = f32((h ^ (h >> 16u)) & 0xFFFFu) / 65535.0;
    return unit * 2.0 - 1.0;
}

fn box_blur_sample(cx: i32, cy: i32, width: i32, height: i32, radius: i32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    var weight_sum = 0.0;
    let r = min(radius, 12);
    let step = max(1, radius / 6);
    for (var dy = -r; dy <= r; dy = dy + step) {
        let sy = clamp(cy + dy, 0, height - 1);
        for (var dx = -r; dx <= r; dx = dx + step) {
            let sx = clamp(cx + dx, 0, width - 1);
            let d2 = f32(dx * dx + dy * dy);
            let sigma2 = max(f32(r * r) * 0.45, 1.0);
            let w = exp(-d2 / sigma2);
            sum = sum + input[u32(sy * width + sx)].rgb * w;
            weight_sum = weight_sum + w;
        }
    }
    return sum / max(weight_sum, 1e-6);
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
    let protect = clamp(src.a, 0.0, 1.0);
    let gain = 1.0 - 0.85 * protect;

    let clarity_radius = i32(params.values[2]);
    let clarity_amount = params.values[3];
    let sharpness_amount = params.values[4];
    let grain_strength = params.values[5];
    let vignette_strength = params.values[6];

    let w_i = i32(width);
    let h_i = i32(height);
    let x_i = i32(id.x);
    let y_i = i32(id.y);

    if (clarity_amount > 0.0 && clarity_radius > 0) {
        let low = box_blur_sample(x_i, y_i, w_i, h_i, clarity_radius);
        let detail = rgb - low;
        rgb = clamp(rgb + detail * clarity_amount * gain, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if (sharpness_amount > 0.0) {
        let low1 = box_blur_sample(x_i, y_i, w_i, h_i, 1);
        let detail1 = rgb - low1;
        rgb = clamp(rgb + detail1 * sharpness_amount * gain, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if (grain_strength > 0.0) {
        let amp = clamp(grain_strength, 0.0, 1.0) * 0.055;
        let noise = hash_noise(id.x, id.y) * amp;
        rgb = clamp(rgb + vec3<f32>(noise), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if (vignette_strength > 0.0) {
        let cx = f32(width) * 0.5;
        let cy = f32(height) * 0.5;
        let max_d = max(sqrt(cx * cx + cy * cy), 1.0);
        let dx = f32(id.x) - cx;
        let dy = f32(id.y) - cy;
        let dist = sqrt(dx * dx + dy * dy) / max_d;
        let falloff = smoothstep_scalar(0.42, 1.0, dist);
        let factor = 1.0 - clamp(vignette_strength, 0.0, 1.0) * 0.62 * falloff;
        rgb = clamp(rgb * factor, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    output[index] = vec4<f32>(rgb, 1.0);
}
