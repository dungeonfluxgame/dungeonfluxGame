// The grid lines (`overlay`, `grid_glow::grid_edges`): a hint of the board, not the board (the
// phones carry the exact grid; owner, 2026-12-08). At rest each intersection is a hairline gold
// cross, a surveyor's mark, the sides between them barely there; the light gathers round the
// acting figure and dissolves into the scan farther out; a move or area outlines its own squares
// for a moment. The full lines (dev toggle) draw every side whole and brighter. Each straight line
// is two quads: a ribbon lying on the floor and a low curtain standing on it. Each vertex carries
// its place on the line: across the ribbon (-1 to 1), up the curtain (metres), 1 on the curtain,
// then how far along the line (metres) and the line's length. The ripple, fade, focus and
// highlight come from `grid_glow`, so nothing is rebuilt per frame. Drawn additively.

struct Camera {
    view_projection: mat4x4<f32>,
    eye: vec4f,
    previous: mat4x4<f32>,
    size: vec4f,
};
// a: time (s), ripple progress, fade, ripple reach (m)
// b: ripple centre x, z, front width (m), ribbon half width (m)
// c: focus x, z, how much light gathers there (0 to 1), full lines (0 or 1)
// d: highlight centre x, z, radius (m), how lit (0 to 1)
struct Glow {
    a: vec4f,
    b: vec4f,
    c: vec4f,
    d: vec4f,
};
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<uniform> glow: Glow;

// The line is a hairline: a pixel wide, never wider than this, in metres.
const CORE_MAX_M: f32 = 0.015;
// Its faint soft edge's reach (m) and strength beside the line.
const SOFT_M: f32 = 0.02;
const SOFT_SHARE: f32 = 0.12;
// Each arm of an intersection's cross, in metres along its side.
const ARM_M: f32 = 0.22;
// The marks at rest: their opacity, the share of it the sides between them keep, and the
// curtain's height (m) and its share at its foot.
const MARK_ALPHA: f32 = 0.22;
const MARK_BETWEEN: f32 = 0.22;
const MARK_CURTAIN_M: f32 = 0.035;
const MARK_CURTAIN: f32 = 0.45;
// The full lines: every side whole and brighter, with a taller curtain.
const FULL_ALPHA: f32 = 0.5;
const FULL_CURTAIN_M: f32 = 0.09;
const FULL_CURTAIN: f32 = 1.0;
// Round the acting figure: full light within this (m), this much more at its feet, fading to this
// share by `FAR_M`.
const NEAR_M: f32 = 2.5;
const FAR_M: f32 = 10.0;
const NEAR_GAIN: f32 = 1.25;
const FAR_SHARE: f32 = 0.12;
// A highlighted square's light grows by this much at its height.
const HIGHLIGHT_GAIN: f32 = 2.2;
// The reveal ripple's flare, kept small.
const FLARE_GAIN: f32 = 0.4;
// A muted parchment gold, paler on the line itself, so the grade warms it with the scene.
const GOLD: vec3f = vec3f(0.92, 0.78, 0.52);
const PALE: vec3f = vec3f(1.0, 0.92, 0.76);
const HOT: vec3f = vec3f(1.0, 0.94, 0.84);

struct GridOut {
    @builtin(position) position: vec4f,
    @location(0) line: vec3f,
    @location(1) floor: vec2f,
    @location(2) along: vec2f,
};

@vertex fn vs_grid(
    @location(0) position: vec3f,
    @location(1) line: vec3f,
    @location(2) along: vec2f,
) -> GridOut {
    var out: GridOut;
    let nearer = position + normalize(camera.eye.xyz - position) * camera.eye.w;
    out.position = camera.view_projection * vec4f(nearer, 1.0);
    out.line = line;
    out.floor = position.xz;
    out.along = along;
    return out;
}

@fragment fn fs_grid(input: GridOut) -> @location(0) vec4f {
    // Derivatives first, in uniform control flow: a pixel's size across the line, in metres.
    let across_m = abs(input.line.x) * glow.b.w;
    let pixel_m = max(fwidth(across_m), 1e-5);
    let full = glow.c.w;
    let time = glow.a.x;
    let progress = glow.a.y;
    let distance_m = distance(input.floor, glow.b.xy);
    // The ripple: a line shows once the front has passed it, and flares a little as it does.
    let band = glow.b.z;
    let passed = progress * (glow.a.w + band) - distance_m;
    let shown = smoothstep(0.0, band, passed);
    let flare = FLARE_GAIN * exp(-pow((passed - band * 0.35) / (band * 0.3), 2.0))
        * smoothstep(0.0, 0.05, progress) * (1.0 - smoothstep(0.8, 1.0, progress));
    // The light round the acting figure, and the highlight's.
    let from_focus = distance(input.floor, glow.c.xy);
    let gathered = mix(NEAR_GAIN, FAR_SHARE, smoothstep(NEAR_M, FAR_M, from_focus));
    let reach = mix(1.0, gathered, glow.c.z);
    let inside = 1.0 - smoothstep(glow.d.z * 0.8, glow.d.z, distance(input.floor, glow.d.xy));
    let lit = glow.d.w * inside;
    // The cross arms at each end of the side, the side between them fading.
    let from_end = min(input.along.x, input.along.y - input.along.x);
    let arm = 1.0 - smoothstep(ARM_M * 0.45, ARM_M, from_end);
    let between = mix(MARK_BETWEEN, 1.0, max(full, lit));
    let presence = mix(between, 1.0, arm);
    // A hairline a pixel wide, thinner than a pixel where a pixel spans more than `CORE_MAX_M`.
    let coverage = min(pixel_m, CORE_MAX_M) / pixel_m;
    let core = max(0.0, 1.0 - across_m / pixel_m) * coverage;
    let soft = SOFT_SHARE * exp(-pow(across_m / max(SOFT_M, pixel_m * 2.0), 2.0));
    let edge = 1.0 - smoothstep(0.75, 1.0, abs(input.line.x));
    let rise_m = max(input.line.y, 0.0);
    let curtain_m = mix(MARK_CURTAIN_M, FULL_CURTAIN_M, full);
    let curtain_share = mix(MARK_CURTAIN, FULL_CURTAIN, full);
    let curtain_body = curtain_share * pow(max(1.0 - rise_m / curtain_m, 0.0), 2.2);
    let body = mix((core + soft) * edge, curtain_body, input.line.z);
    let drift = 0.5 + 0.5 * sin(input.floor.x * 0.45 + input.floor.y * 0.3 - time * 0.5);
    let level = mix(MARK_ALPHA, FULL_ALPHA, full) * reach * (1.0 + HIGHLIGHT_GAIN * lit);
    let glowing = body * presence * level * (0.9 + 0.1 * drift) + flare * body * presence;
    let alpha = clamp(glowing * shown * glow.a.z, 0.0, 1.0);
    let colour = mix(GOLD, PALE, mix(core, 1.0 - rise_m / curtain_m, input.line.z));
    let hot = mix(colour, HOT, clamp(flare + lit * 0.5, 0.0, 1.0) * 0.6);
    return vec4f(hot, alpha);
}
