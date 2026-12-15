// The post pass (post.rs): the tilt-shift blur, kept off the figures (focus.rs), and the colour
// grade composite with the patina (patina.rs).
struct Look {
    // centre, half height, feather, blur pixels
    tilt: vec4f,
    // angle, on, width, height
    tilt_more: vec4f,
    // blur direction, exposure scale, contrast
    direction: vec4f,
    // white balance gains (LMS), saturation
    balance: vec4f,
    // lift, vibrance
    lift: vec4f,
    // 1 / gamma, vignette
    gamma: vec4f,
    // gain, tonemap (0 none, 1 ACES, 2 filmic)
    gain: vec4f,
    // split-tone shadows, split balance
    shadows: vec4f,
    // split-tone highlights, raw (1: no grade, for the velocity view)
    highlights: vec4f,
    // figures kept sharp, their boxes' feather, cinema bloom strength, bloom threshold
    focus: vec4f,
    // the patina's dust, shafts, grain and falloff (0 when off)
    patina_amounts: vec4f,
    // the shafts' source (shares of the screen), their strength, a mote's pixels at 1080 lines
    patina_light: vec4f,
    // the falloff's edge tint, the pause's deeper falloff
    patina_edge: vec4f,
    // seconds, the motes' offset (screen heights), the grain's frame
    patina_time: vec4f,
    // creator film strength, High Fantasy switch, edge smoothing, reserved
    film: vec4f,
    // near, far, focus distance, circle of confusion at infinity in pixels
    lens: vec4f,
    // reciprocal floor depth at centre, horizontal and vertical gradients, front box is dice
    floor_view: vec4f,
    // each figure's box: left, top, right, bottom (shares of the screen)
    figures: array<vec4f, 16>,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var blurred: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
@group(0) @binding(3) var<uniform> look: Look;
@group(0) @binding(4) var bloom_tex: texture_2d<f32>;
@group(0) @binding(5) var world_depth: texture_depth_2d;

struct Out { @builtin(position) position: vec4f, @location(0) uv: vec2f };

@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Out;
    out.position = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn size() -> vec2f {
    return look.tilt_more.zw;
}

// 0 inside every figure's box, rising to 1 a box feather past it (`focus::clear_of_figures`).
fn clear_of_figures(uv: vec2f) -> f32 {
    let aspect = size().x / max(size().y, 1.0);
    var clear = 1.0;
    let count = min(u32(look.focus.x + 0.5), 16u);
    for (var index = 0u; index < count; index++) {
        let found = look.figures[index];
        let outside = max(max(found.xy - uv, uv - found.zw), vec2f(0.0)) * vec2f(aspect, 1.0);
        clear = min(clear, smoothstep(0.0, max(look.focus.y, 0.0001), length(outside)));
    }
    return clear;
}

// 0 inside the focus band, rising to 1 a feather past it.
fn band_amount(uv: vec2f) -> f32 {
    let aspect = size().x / max(size().y, 1.0);
    let offset = vec2f((uv.x - 0.5) * aspect, uv.y - look.tilt.x);
    let angle = look.tilt_more.x;
    let across = vec2f(-sin(angle), cos(angle));
    let distance = abs(dot(offset, across));
    return smoothstep(look.tilt.y, look.tilt.y + max(look.tilt.z, 0.0001), distance);
}

// Sparse splats only write depth in their opaque cores. Reconstruct the scanned floor
// in the gaps so a continuous surface doesn't sparkle between sharp and soft pixels.
fn inverse_depth(uv: vec2f) -> f32 {
    let pixel = clamp(vec2i(uv * size()), vec2i(0), vec2i(size()) - vec2i(1));
    let raw = textureLoad(world_depth, pixel, 0);
    if raw < 0.99998 {
        return mix(1.0 / look.lens.x, 1.0 / look.lens.y, raw);
    }
    let ray = vec3f(1.0, 2.0 * uv - vec2f(1.0));
    return max(0.0, dot(look.floor_view.xyz, ray));
}

// Keep the graphic tilt band off the cast. The optical lens uses actual
// depth, including bystanders and the space between arms and legs. The
// dice result alone stays legible regardless of the focus pull.
fn blur_radius(uv: vec2f, clear: f32) -> f32 {
    let tilt = look.tilt.w * 0.70 * band_amount(uv) * clear;
    let lens = look.lens;
    if lens.w <= 0.0 { return tilt; }
    var mask = 1.0;
    if look.floor_view.w > 0.5 && look.focus.x >= 1.0 {
        let dice = look.figures[0];
        let outside = max(max(dice.xy - uv, uv - dice.zw), vec2f(0.0));
        mask = smoothstep(0.0, 12.0, length(outside * size()));
    }
    let disparity = clamp(1.0 - lens.z * inverse_depth(uv), -1.25, 1.0);
    let coc = lens.w * abs(disparity);
    let limit = mix(5.5, 14.5, clear) * clamp(size().y / 720.0, 0.75, 1.5);
    // The lens supplies a diameter. A nine-tap Gaussian has sigma
    // close to half its radius, while a disc's sigma is diameter / 4.
    // Ease into defocus around the focal plane: keep near-field grass crisp
    // while opening background bokeh cleanly on f/1.8-2.0 telephoto shots.
    let radius = coc * mix(0.14, 0.92, smoothstep(-0.08, 0.36, disparity))
        * mix(0.60, 1.0, smoothstep(0.02, 0.22, abs(disparity)));
    return max(tilt, min(limit, radius) * mask);
}

@fragment fn fs_blur(input: Out) -> @location(0) vec4f {
    let radius_px = blur_radius(input.uv, clear_of_figures(input.uv));
    if radius_px <= 0.45 {
        return textureSampleLevel(source, smooth_sampler, input.uv, 0.0);
    }
    let step = look.direction.xy * (radius_px / 4.0) / size();
    var sum = vec4f(0.0);
    var total = 0.0;
    let focal = look.lens.z;
    var centre = 0.0;
    if look.lens.w > 0.0 { centre = inverse_depth(input.uv); }
    for (var tap = -4; tap <= 4; tap++) {
        let uv = input.uv + step * f32(tap);
        var weight = exp(-f32(tap * tap) / 8.0);
        if look.lens.w > 0.0 && tap != 0 {
            // Suppress foreground silhouette bleed onto an out-of-focus wall.
            let nearer = (inverse_depth(uv) - centre) * focal;
            weight *= 1.0 - 0.96 * smoothstep(0.035, 0.18, nearer);
        }
        sum += textureSampleLevel(source, smooth_sampler, uv, 0.0) * weight;
        total += weight;
    }
    return sum / total;
}

// --- 5-level Physical Jimenez HDR Cinema Bloom Pyramid (Karis-weighted) ---

fn bloom_sample(uv: vec2f) -> vec3f {
    return clamp(textureSampleLevel(source, smooth_sampler, uv, 0.0).rgb, vec3f(0.0), vec3f(4.0));
}

fn karis_weight(c: vec3f) -> f32 {
    return 1.0 / (1.0 + dot(c, vec3f(0.2126, 0.7152, 0.0722)));
}

fn soft_threshold(c: vec3f, threshold: f32) -> vec3f {
    let knee = 0.25;
    let br = max(c.r, max(c.g, c.b));
    let soft = clamp(br - (threshold - knee), 0.0, 2.0 * knee);
    let rq = (soft * soft) / max(4.0 * knee, 1e-4);
    let contrib = max(br - threshold, rq) / max(br, 1e-4);
    return c * contrib;
}

// First downsample (full -> 1/2): 13-tap Jimenez filter with Karis luminance weighting + soft
// bright-pass knee so single-pixel HDR glints and specular sparks bloom smoothly with zero fireflies.
@fragment fn fs_bloom_prefilter(input: Out) -> @location(0) vec4f {
    let t = vec2f(1.0) / max(vec2f(textureDimensions(source, 0)), vec2f(1.0));
    let uv = input.uv;
    let a = bloom_sample(uv + vec2f(-2.0, 2.0) * t);
    let b = bloom_sample(uv + vec2f( 0.0, 2.0) * t);
    let c = bloom_sample(uv + vec2f( 2.0, 2.0) * t);
    let d = bloom_sample(uv + vec2f(-2.0, 0.0) * t);
    let e = bloom_sample(uv);
    let f = bloom_sample(uv + vec2f( 2.0, 0.0) * t);
    let g = bloom_sample(uv + vec2f(-2.0,-2.0) * t);
    let h = bloom_sample(uv + vec2f( 0.0,-2.0) * t);
    let i = bloom_sample(uv + vec2f( 2.0,-2.0) * t);
    let j = bloom_sample(uv + vec2f(-1.0, 1.0) * t);
    let k = bloom_sample(uv + vec2f( 1.0, 1.0) * t);
    let l = bloom_sample(uv + vec2f(-1.0,-1.0) * t);
    let m = bloom_sample(uv + vec2f( 1.0,-1.0) * t);

    let g0 = (a + b + d + e) * 0.25;
    let g1 = (b + c + e + f) * 0.25;
    let g2 = (d + e + g + h) * 0.25;
    let g3 = (e + f + h + i) * 0.25;
    let g4 = (j + k + l + m) * 0.25;

    let w0 = karis_weight(g0) * 0.125;
    let w1 = karis_weight(g1) * 0.125;
    let w2 = karis_weight(g2) * 0.125;
    let w3 = karis_weight(g3) * 0.125;
    let w4 = karis_weight(g4) * 0.5;
    let avg = (g0 * w0 + g1 * w1 + g2 * w2 + g3 * w3 + g4 * w4) / max(w0 + w1 + w2 + w3 + w4, 1e-4);
    let thresh = max(look.focus.w, 0.1);
    return vec4f(soft_threshold(avg, thresh), 1.0);
}

// Progressive 13-tap Jimenez downsample across the 5-level HDR pyramid.
@fragment fn fs_bloom_down(input: Out) -> @location(0) vec4f {
    let t = vec2f(1.0) / max(vec2f(textureDimensions(source, 0)), vec2f(1.0));
    let uv = input.uv;
    let a = bloom_sample(uv + vec2f(-2.0, 2.0) * t);
    let b = bloom_sample(uv + vec2f( 0.0, 2.0) * t);
    let c = bloom_sample(uv + vec2f( 2.0, 2.0) * t);
    let d = bloom_sample(uv + vec2f(-2.0, 0.0) * t);
    let e = bloom_sample(uv);
    let f = bloom_sample(uv + vec2f( 2.0, 0.0) * t);
    let g = bloom_sample(uv + vec2f(-2.0,-2.0) * t);
    let h = bloom_sample(uv + vec2f( 0.0,-2.0) * t);
    let i = bloom_sample(uv + vec2f( 2.0,-2.0) * t);
    let j = bloom_sample(uv + vec2f(-1.0, 1.0) * t);
    let k = bloom_sample(uv + vec2f( 1.0, 1.0) * t);
    let l = bloom_sample(uv + vec2f(-1.0,-1.0) * t);
    let m = bloom_sample(uv + vec2f( 1.0,-1.0) * t);

    let out_col = e * 0.125
        + (a + c + g + i) * 0.03125
        + (b + d + f + h) * 0.0625
        + (j + k + l + m) * 0.125;
    return vec4f(out_col, 1.0);
}

// 9-tap tent upsample (drawn additively onto the next-finer mip level).
@fragment fn fs_bloom_up(input: Out) -> @location(0) vec4f {
    let t = vec2f(1.25) / max(vec2f(textureDimensions(source, 0)), vec2f(1.0));
    let uv = input.uv;
    let c = bloom_sample(uv) * 4.0
        + (bloom_sample(uv + vec2f(-t.x, 0.0)) + bloom_sample(uv + vec2f(t.x, 0.0))
         + bloom_sample(uv + vec2f(0.0, -t.y)) + bloom_sample(uv + vec2f(0.0, t.y))) * 2.0
        + bloom_sample(uv + vec2f(-t.x, -t.y)) + bloom_sample(uv + vec2f(t.x, -t.y))
        + bloom_sample(uv + vec2f(-t.x,  t.y)) + bloom_sample(uv + vec2f(t.x,  t.y));
    return vec4f(c * (1.0 / 16.0), 1.0);
}

// Linear sRGB to LMS cone space and back (CAT02-based, as Unity's post-processing).
const LINEAR_TO_LMS = mat3x3f(
    vec3f(3.90405e-1, 7.08416e-2, 2.31082e-2),
    vec3f(5.49941e-1, 9.63172e-1, 1.28021e-1),
    vec3f(8.92632e-3, 1.35775e-3, 9.36245e-1));
const LMS_TO_LINEAR = mat3x3f(
    vec3f(2.85847, -2.10182e-1, -4.18120e-2),
    vec3f(-1.62879, 1.15820, -1.18169e-1),
    vec3f(-2.48910e-2, 3.24281e-4, 1.06867));
// Stephen Hill's fit of the ACES reference and output transforms, for linear sRGB.
const ACES_IN = mat3x3f(
    vec3f(0.59719, 0.07600, 0.02840),
    vec3f(0.35458, 0.90834, 0.13383),
    vec3f(0.04823, 0.01566, 0.83777));
const ACES_OUT = mat3x3f(
    vec3f(1.60475, -0.10208, -0.00327),
    vec3f(-0.53108, 1.10813, -0.07276),
    vec3f(-0.07367, -0.00605, 1.07602));
const LUMA = vec3f(0.2126, 0.7152, 0.0722);
const GREY = 0.18;
// Each curve's input scale that keeps 18% grey near 18% grey, so a curve change keeps exposure.
const ACES_SCALE = 1.45;
const FILMIC_SCALE = 3.0;
const FILMIC_WHITE = 11.2;

fn aces(colour: vec3f) -> vec3f {
    let v = ACES_IN * (colour * ACES_SCALE);
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    return ACES_OUT * (a / b);
}

// John Hable's filmic curve (Uncharted 2).
fn hable(x: vec3f) -> vec3f {
    let a = 0.15; let b = 0.50; let c = 0.10; let d = 0.20; let e = 0.02; let f = 0.30;
    return (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f;
}

fn filmic(colour: vec3f) -> vec3f {
    return hable(colour * FILMIC_SCALE) / hable(vec3f(FILMIC_WHITE));
}

fn srgb_encode(c: vec3f) -> vec3f {
    return select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308));
}

fn srgb_decode(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

// Jorge Jimenez's interleaved gradient noise, 0 to 1.
fn noise(pixel: vec2f) -> f32 {
    return fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
}

// Compress toward the luminance axis only near a display gamut boundary.
// A shared scale for all channels keeps the hue of costumes and hot glints.
fn print_gamut(y: f32, chroma: vec3f) -> vec3f {
    let peak = max(chroma.r, max(chroma.g, chroma.b));
    let trough = min(chroma.r, min(chroma.g, chroma.b));
    let demand = max(peak / max(1.0 - y, 1e-5), -trough / max(y, 1e-5));
    let excess = max(demand - 0.78, 0.0);
    let scale = (0.78 + 0.22 * excess / (0.22 + excess)) / max(demand, 0.78);
    return vec3f(y) + chroma * scale;
}

// Preserve texture through a steeper middle by rolling the bright end
// toward silver. Keep warmth local to bronze, skin and golden light.
fn high_fantasy(x: f32, rgb: vec3f, chroma: vec3f, pigment: f32) -> vec3f {
    let black = 0.0004;
    let t = x * (0.54 + 0.30 * smoothstep(0.06, 0.50, x) + 0.72 * smoothstep(0.42, 1.15, x));
    let response = t * (0.13 + 6.45 * t) / (1.0 + 0.95 * t + 6.25 * t * t);
    let rg = rgb.r - rgb.g;
    let gb = rgb.g - rgb.b;
    let leaf = smoothstep(0.04, 0.30, gb) * (1.0 - smoothstep(0.35, 0.68, rg));
    let warm_leaf = leaf * smoothstep(-0.30, 0.12, rg);
    let forest = leaf * smoothstep(0.08, 0.50, -rg);
    let y = black + response * (1.0 - 0.098 * forest - 0.16 * leaf
                                - 0.06 * warm_leaf * smoothstep(0.35, 0.70, response));
    // Rotate yellow-green/olive grass into deep cinema emerald with zero blue lift in shade.
    let chroma_rot = chroma + warm_leaf * vec3f(-0.28, 0.045, 0.0)
                   + leaf * vec3f(-0.12, 0.02, 0.0);
    let foliage = mix(vec3f(-0.14, 0.035, 0.0), vec3f(-0.17, 0.045, 0.012),
                      smoothstep(0.28, 0.72, y));
    let gold = smoothstep(0.03, 0.32, rg) * smoothstep(-0.04, 0.17, gb)
             * (1.0 - smoothstep(0.45, 0.90, rg - 0.55 * gb))
             * smoothstep(0.28, 0.60, pigment) * (1.0 - leaf);
    let shadow = 1.0 - smoothstep(0.012, 0.14, y);
    let silver = smoothstep(0.43, 0.81, y);
    let sun = smoothstep(0.065, 0.37, y) * (1.0 - silver) * (1.0 - leaf);
    let light = shadow * vec3f(-0.015,0.0,0.025) + silver * vec3f(-0.022,0.0,0.047)
              + sun * vec3f(0.093,0.012,-0.14);
    let stain = light * (1.0 - 0.76 * pigment) * (1.0 - 0.75 * gold)
              + leaf * foliage
              + gold * (1.0 - silver) * smoothstep(0.035, 0.22, y) * vec3f(0.08,0.018,-0.10);
    let scene_peak = x * max(rgb.r, max(rgb.g, rgb.b));
    let hot = max(smoothstep(0.76, 0.98, y), 0.75 * smoothstep(1.10, 3.00, scene_peak));
    let saturation = mix(1.0, 1.18, pigment) * (1.0 - 0.17 * gold)
                   * (1.0 - 0.14 * warm_leaf)
                   * (1.0 - 0.14 * silver - 0.05 * shadow)
                   * (1.0 - 0.52 * hot);
    let dye = chroma_rot * saturation * (y - black) + (stain - dot(stain, LUMA)) * y;
    // Roll top peaks smoothly toward 0.985 so saturated spells never clip a flat 255 plateau.
    let result = print_gamut(y, dye);
    let peak = max(result.r, max(result.g, result.b));
    if peak > 0.92 {
        let excess = peak - 0.92;
        let rolled = 0.92 + 0.065 * excess / (0.065 + excess);
        return result * (rolled / peak);
    }
    return result;
}

// Battle and creator prints. Work directly from scene-linear HDR so the stage
// tone map never clips the texture inside bright stone and speculars.
fn film_response(input: vec3f, uv: vec2f) -> vec3f {
    let scene = max(input, vec3f(0.0)) * look.direction.z;
    let exposure = dot(scene, LUMA);
    let x = min(exposure, 128.0);
    let rgb = scene / max(exposure, 0.0001);
    let chroma = rgb - dot(rgb, LUMA);
    let range = max(rgb.r, max(rgb.g, rgb.b)) - min(rgb.r, min(rgb.g, rgb.b));
    let pigment = smoothstep(0.12, 0.80, range);
    let aspect = size().x / max(size().y, 1.0);
    let corner = length((uv - vec2f(0.5)) * vec2f(aspect, 1.0));
    let vignette = 1.0 - 0.10 * smoothstep(0.42, 1.05, corner);
    if look.film.y > 0.5 {
        return high_fantasy(x, rgb, chroma, pigment) * vignette;
    }
    // Desert 65 mm. A gentle toe, a steeper middle and a long white shoulder.
    let black = 0.0020;
    let y = black + x * (0.25 + 4.50 * x) / (1.0 + 1.20 * x + 4.65 * x * x);
    // Yellow-green foliage towards dry ochre. Ease off through orange skin
    // and deep emerald fabrics, which retain their original hue.
    let green = rgb.g - rgb.b;
    let yellow = (rgb.r - rgb.b) / max(green, 0.001);
    let grass = smoothstep(0.10, 0.35, green) * smoothstep(-0.1, 0.58, yellow)
              * (1.0 - smoothstep(1.04, 1.42, yellow));
    let shadow = 1.0 - smoothstep(0.018, 0.16, y);
    let sun = smoothstep(0.065, 0.43, y);
    let shoulder = smoothstep(0.50, 0.82, y);
    // Petrol in the shade, amber in diffuse sunlight. Let the hottest
    // highlights taper to ivory. Keep strong dyes away from the split tone.
    let amber = mix(vec3f(0.245,-0.035,-0.36), vec3f(0.035,0.0,-0.09), shoulder);
    let light = shadow * vec3f(-0.28,0.035,0.18) + sun * amber;
    let stain = light * (1.0 - 0.69 * pigment) + grass * vec3f(0.10,0.0,-0.095);
    // Ease off the highlight and shadow desaturation for rich cloth dyes.
    let fade = 0.35 * shoulder * (1.0 - 0.65 * pigment)
             + 0.16 * shadow * (1.0 - 0.45 * pigment);
    let saturation = mix(0.77,0.91,pigment) * (1.0 - 0.52 * grass) * (1.0 - fade);
    let dye = chroma * saturation * (y - black) + (stain - dot(stain, LUMA)) * y;
    return print_gamut(y, dye) * vignette;
}

fn grade(input: vec3f, uv: vec2f) -> vec3f {
    var colour = max(input, vec3f(0.0)) * look.direction.z;
    colour = LMS_TO_LINEAR * ((LINEAR_TO_LMS * colour) * look.balance.xyz);
    colour = GREY * pow(max(colour, vec3f(0.0)) / GREY + 1e-6, vec3f(look.direction.w));
    let curve = u32(look.gain.w + 0.5);
    if curve == 1u {
        colour = aces(colour);
    } else if curve == 2u {
        colour = filmic(colour);
    }
    colour = clamp(colour, vec3f(0.0), vec3f(1.0));
    colour = look.gain.xyz * colour + look.lift.xyz * (1.0 - colour);
    colour = pow(max(colour, vec3f(0.0)), look.gamma.xyz);
    var luma = dot(colour, LUMA);
    colour = mix(vec3f(luma), colour, look.balance.w);
    let spread = max(colour.r, max(colour.g, colour.b)) - min(colour.r, min(colour.g, colour.b));
    colour = mix(vec3f(luma), colour, 1.0 + look.lift.w * (1.0 - clamp(spread, 0.0, 1.0)));
    luma = dot(max(colour, vec3f(0.0)), LUMA);
    let toward_highlights = smoothstep(0.0, 1.0, clamp(sqrt(luma) + look.shadows.w, 0.0, 1.0));
    colour *= mix(look.shadows.xyz, look.highlights.xyz, toward_highlights);
    let aspect = size().x / max(size().y, 1.0);
    let corner = length((uv - vec2f(0.5)) * vec2f(aspect, 1.0));
    colour *= 1.0 - look.gamma.w * smoothstep(0.35, 1.0, corner);
    return clamp(colour, vec3f(0.0), vec3f(1.0));
}

// The patina (`patina.rs`, `wire::PatinaSettings`): dust motes in the air, soft shafts from the
// sun's side, film grain and a warm falloff at the edges, over the graded picture. The motes,
// the shafts and the grain keep off the figures (`clear_of_figures`); the page's words are above
// the canvas and the dice tray is drawn after this pass, so neither takes any.

// Dave Hoskins' hashes (MIT), 0 to 1.
fn hash12(p: vec2f) -> f32 {
    var q = fract(vec3f(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn hash22(p: vec2f) -> vec2f {
    var q = fract(vec3f(p.xyx) * vec3f(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + 33.33);
    return fract((q.xx + q.yz) * q.zy);
}

// Soft shafts fanning down from the sun's side (`patina_light.xy`, above the top), slowly
// breathing, let through where the picture toward the sun is bright, fading with their length.
fn shafts(uv: vec2f) -> f32 {
    let aspect = size().x / max(size().y, 1.0);
    let anchor = look.patina_light.xy;
    let offset = (uv - anchor) * vec2f(aspect, 1.0);
    let angle = atan2(offset.y, offset.x);
    let t = look.patina_time.x;
    // Two sets of bands drifting slowly across each other (the fan never wraps round, so the
    // angle has no seam on the screen).
    let first = 0.5 + 0.5 * sin(angle * 23.0 + t * 0.11);
    let second = 0.5 + 0.5 * sin(angle * 37.0 - t * 0.07 + 1.3);
    let soft = smoothstep(0.08, 0.6, first * second);
    let breathe = 0.8 + 0.2 * sin(t * 0.4);
    let fade = exp(-max(length(offset) - 0.3, 0.0) * 1.2);
    var lit = 0.0;
    for (var tap = 1; tap <= 6; tap++) {
        let at = clamp(mix(uv, anchor, f32(tap) * 0.05), vec2f(0.0), vec2f(1.0));
        lit += dot(textureSampleLevel(source, smooth_sampler, at, 0.0).rgb, LUMA);
    }
    return soft * breathe * fade * smoothstep(0.05, 0.6, lit / 6.0);
}

// Motes in three layers, the near ones larger, softer and sliding more as the camera moves
// (`patina_time.yz`); each drifts and glints slowly in a cell of its own.
fn motes(uv: vec2f) -> f32 {
    let scale = size().y / 1080.0;
    let px = uv * size();
    let t = look.patina_time.x;
    let density = clamp(look.patina_amounts.x, 0.0, 1.0) * 0.3;
    var sum = 0.0;
    for (var layer = 0; layer < 3; layer++) {
        let far = f32(layer) * 0.5;
        let cell_px = mix(180.0, 90.0, far) * scale;
        let drift = vec2f(sin(t * 0.05 + far * 3.0) * 30.0 + t * 4.0, t * mix(5.0, 2.0, far));
        let parallax = look.patina_time.yz * 1080.0 * mix(1.0, 0.3, far);
        let p = (px + (drift + parallax) * scale) / cell_px + f32(layer) * 17.31;
        let seed = hash22(floor(p));
        let wander = vec2f(0.5) + 0.28 * vec2f(
            sin(t * 0.21 + seed.x * 6.28),
            cos(t * 0.17 + seed.y * 6.28));
        let gap = length((fract(p) - wander) * cell_px);
        let radius = max(look.patina_light.w * scale * mix(1.0, 0.45, far), 0.75);
        let disc = 1.0 - smoothstep(radius * mix(0.15, 0.45, far), radius, gap);
        let glint = 0.55 + 0.45 * sin(t * (0.6 + seed.y * 0.5) + seed.x * 40.0);
        let present = step(seed.x, density * mix(1.0, 0.5, far));
        sum += present * disc * glint * mix(1.0, 0.5, far);
    }
    return sum;
}

// The patina over the graded `colour_in` at `uv` (linear light, 0 to 1), `clear` of the figures.
fn patina(colour_in: vec3f, uv: vec2f, clear: f32) -> vec3f {
    var colour = colour_in;
    let sunlight = vec3f(1.0, 0.9, 0.72);
    var shaft = 0.0;
    if look.patina_amounts.y > 0.0 {
        shaft = shafts(uv) * look.patina_amounts.y * look.patina_light.z;
        colour += (1.0 - colour) * sunlight * (shaft * 0.2 * clear);
    }
    if look.patina_amounts.x > 0.0 {
        let catches = 0.25 + 0.75 * smoothstep(0.03, 0.45, dot(colour, LUMA)) + shaft * 2.0;
        let dust = motes(uv) * catches * min(look.patina_amounts.x, 1.5) * 0.3 * clear;
        colour += (1.0 - colour) * sunlight * clamp(dust, 0.0, 1.0);
    }
    let aspect = size().x / max(size().y, 1.0);
    let reach = length(vec2f(aspect, 1.0) * 0.5);
    let corner = length((uv - vec2f(0.5)) * vec2f(aspect, 1.0)) / reach;
    let depth = clamp(look.patina_edge.w, 0.0, 1.0);
    let edge = smoothstep(0.35, 1.0, corner) * depth;
    return colour * mix(vec3f(1.0), look.patina_edge.xyz, edge) * (1.0 - 0.6 * edge);
}

// Fine grain, new 24 times a second, strongest in the mid-tones, in sRGB (`encoded`).
fn grain(position: vec2f, encoded: vec3f, clear: f32) -> f32 {
    let frame = look.patina_time.w;
    let at = floor(position) + vec2f(frame * 37.0, frame * 91.0);
    let noise = hash12(at) + hash12(at + vec2f(17.3, 5.1)) - 1.0;
    let level = clamp(dot(encoded, LUMA), 0.0, 1.0);
    return noise * look.patina_amounts.z * 4.0 * level * (1.0 - level) * clear;
}

// Work in display-like luminance for the contrast test, keeping the actual
// samples in linear HDR. An isolated hot pixel must not wash out its neighbours.
fn edge_light(rgb: vec3f) -> f32 {
    let y = max(0.0, dot(rgb, LUMA) * look.direction.z);
    return sqrt(y / (1.0 + y));
}

fn edge_sample(uv: vec2f) -> vec3f {
    return textureSampleLevel(source, smooth_sampler, uv, 0.0).rgb;
}

// Follow a diagonal silhouette along its tangent. A flat area, a straight
// aligned edge or an isolated thin detail gets the original sample.
fn smooth_scene_edge(uv: vec2f, centre: vec3f) -> vec3f {
    let pixel = 1.0 / size();
    let dx = vec2f(pixel.x, 0.0);
    let dy = vec2f(0.0, pixel.y);
    let n = edge_light(edge_sample(uv - dy));
    let s = edge_light(edge_sample(uv + dy));
    let w = edge_light(edge_sample(uv - dx));
    let e = edge_light(edge_sample(uv + dx));
    let m = edge_light(centre);
    let low = min(m, min(min(n,s), min(w,e)));
    let high = max(m, max(max(n,s), max(w,e)));
    let contrast = high - low;
    let threshold = max(0.036, 0.22 * high);
    // Contrast-adaptive micro-detail sharpening using the four cardinal neighbours.
    // Restores crisp texture on armor, faces, blades and terrain without haloing silhouettes.
    if contrast <= threshold {
        let detail = m - (n + s + w + e) * 0.25;
        let window = smoothstep(0.005, 0.020, contrast)
                   * (1.0 - smoothstep(threshold * 0.85, threshold, contrast));
        let gain = clamp(1.85 * detail / max(0.08, m), -0.26, 0.26);
        return centre * (1.0 + look.film.z * gain * window);
    }

    let normal = vec2f(e - w, s - n);
    let major = max(abs(normal.x), abs(normal.y));
    let minor = min(abs(normal.x), abs(normal.y));
    if major < 1e-4 { return centre; }
    let along = vec2f(-normal.y, normal.x) / major * pixel;
    let pair = (edge_sample(uv - along * 0.55) + edge_sample(uv + along * 0.55)) * 0.5;
    let far_pair = (edge_sample(uv - along * 1.35) + edge_sample(uv + along * 1.35)) * 0.5;
    let wide = mix(pair, far_pair, 0.36);
    let value = edge_light(wide);
    let filtered = select(pair, wide, value >= low && value <= high);
    let bend = smoothstep(0.01, 0.35, minor / contrast);
    let confidence = smoothstep(threshold, 2.0 * threshold, contrast);
    let limit = min(1.0, 0.22 * contrast / max(0.001, abs(edge_light(filtered) - m)));
    return mix(centre, filtered, look.film.z * confidence * bend * limit);
}

@fragment fn fs_composite(input: Out) -> @location(0) vec4f {
    var colour = edge_sample(input.uv);
    if look.film.z > 0.0 && look.highlights.w < 0.5 {
        colour = smooth_scene_edge(input.uv, colour);
    }
    let clear = clear_of_figures(input.uv);
    if look.tilt_more.y > 0.5 {
        let soft = textureSampleLevel(blurred, smooth_sampler, input.uv, 0.0).rgb;
        let amount = smoothstep(0.45, 2.4, blur_radius(input.uv, clear));
        colour = mix(colour, soft, amount);
    }
    if look.highlights.w > 0.5 {
        return vec4f(colour, 1.0);
    }
    // Physical linear-HDR cinema bloom composited BEFORE ACES Filmic tonemapping for velvety
    // highlight halation around bright specular reflections, glints, and spell effects.
    if look.focus.z > 1e-4 {
        let glow = textureSampleLevel(bloom_tex, smooth_sampler, input.uv, 0.0).rgb;
        // An achromatic diffusion lobe with a small warm halation
        // component restricted to bright, near-neutral peaks. Saturated
        // spell hues pass through without an orange veil.
        let neutral = max(min(glow.r, min(glow.g,glow.b)),0.0);
        let halation = neutral * smoothstep(0.16,1.35,neutral);
        colour += (glow + vec3f(0.105,0.021,0.0)*halation) * look.focus.z;
    }
    // Both responses start from the same exposure and share bloom and grain.
    if look.film.x > 0.0 {
        let print_colour = film_response(colour, input.uv);
        if look.film.x < 1.0 {
            colour = mix(grade(colour, input.uv), print_colour, look.film.x);
        } else {
            colour = print_colour;
        }
    } else {
        colour = grade(colour, input.uv);
    }
    colour = patina(colour, input.uv, clear);
    let encoded = srgb_encode(colour);
    // Half an 8-bit sRGB step of noise, so the screen's encoding does not band, and the grain.
    let dither = (noise(input.position.xy) - 0.5) / 255.0;
    let grained = dither + grain(input.position.xy, encoded, clear);
    colour = srgb_decode(clamp(encoded + grained, vec3f(0.0), vec3f(1.0)));
    return vec4f(colour, 1.0);
}
