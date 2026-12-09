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
    // figures kept sharp, their boxes' feather
    focus: vec4f,
    // the patina's dust, shafts, grain and falloff (0 when off)
    patina_amounts: vec4f,
    // the shafts' source (shares of the screen), their strength, a mote's pixels at 1080 lines
    patina_light: vec4f,
    // the falloff's edge tint, the pause's deeper falloff
    patina_edge: vec4f,
    // seconds, the motes' offset (screen heights), the grain's frame
    patina_time: vec4f,
    // each figure's box: left, top, right, bottom (shares of the screen)
    figures: array<vec4f, 16>,
};
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var blurred: texture_2d<f32>;
@group(0) @binding(2) var smooth_sampler: sampler;
@group(0) @binding(3) var<uniform> look: Look;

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

// The band's blur kept clear of the figures (`focus::blur_weight`).
fn blur_amount(uv: vec2f) -> f32 {
    return min(band_amount(uv), clear_of_figures(uv));
}

@fragment fn fs_blur(input: Out) -> @location(0) vec4f {
    let radius_px = look.tilt.w * blur_amount(input.uv);
    let step = look.direction.xy * (radius_px / 4.0) / size();
    var sum = vec4f(0.0);
    var total = 0.0;
    for (var tap = -4; tap <= 4; tap++) {
        let weight = exp(-f32(tap * tap) / 8.0);
        sum += textureSampleLevel(source, smooth_sampler, input.uv + step * f32(tap), 0.0) * weight;
        total += weight;
    }
    return sum / total;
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
    let depth = clamp(look.patina_amounts.w + look.patina_edge.w, 0.0, 1.0);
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

@fragment fn fs_composite(input: Out) -> @location(0) vec4f {
    var colour = textureSampleLevel(source, smooth_sampler, input.uv, 0.0).rgb;
    let clear = clear_of_figures(input.uv);
    if look.tilt_more.y > 0.5 {
        let soft = textureSampleLevel(blurred, smooth_sampler, input.uv, 0.0).rgb;
        let amount = min(band_amount(input.uv), clear);
        colour = mix(colour, soft, clamp(amount * 3.0, 0.0, 1.0));
    }
    if look.highlights.w > 0.5 {
        return vec4f(colour, 1.0);
    }
    colour = grade(colour, input.uv);
    colour = patina(colour, input.uv, clear);
    let encoded = srgb_encode(colour);
    // Half an 8-bit sRGB step of noise, so the screen's encoding does not band, and the grain.
    let dither = (noise(input.position.xy) - 0.5) / 255.0;
    let grained = dither + grain(input.position.xy, encoded, clear);
    colour = srgb_decode(clamp(encoded + grained, vec3f(0.0), vec3f(1.0)));
    return vec4f(colour, 1.0);
}
