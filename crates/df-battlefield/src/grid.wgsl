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
    // ArrivalFrame from grid_glow/arrival.rs. Each entry contains
    // world centre xz, half the footprint in metres, age in seconds.
    counts: vec4f,
    arrivals: array<vec4f,8>,
    route: array<vec4f,64>,
};
@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<uniform> glow: Glow;

// The line is a hairline: a pixel wide, never wider than this, in metres.
const CORE_MAX_M: f32 = 0.015;
// Its faint soft edge's reach (m) and strength beside the line.
const SOFT_M: f32 = 0.02;
const SOFT_SHARE: f32 = 0.13;
// Each arm of an intersection's cross, in metres along its side.
const ARM_M: f32 = 0.22;
// The marks at rest: their opacity, the share of it the sides between them keep, and the
// curtain's height (m) and its share at its foot.
const MARK_ALPHA: f32 = 0.24;
const MARK_BETWEEN: f32 = 0.18;
const MARK_CURTAIN_M: f32 = 0.035;
const MARK_CURTAIN: f32 = 0.45;
// The full lines: every side whole and brighter, with a taller curtain.
const FULL_ALPHA: f32 = 0.5;
const FULL_CURTAIN_M: f32 = 0.048;
const FULL_CURTAIN: f32 = 0.46;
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
const GOLD: vec3f = vec3f(0.92, 0.48, 0.14);
const PALE: vec3f = vec3f(1.18, 0.86, 0.41);
const HOT: vec3f = vec3f(1.38, 1.13, 0.71);

struct GridOut {
    @builtin(position) position: vec4f,
    @location(0) line: vec3f,
    @location(1) floor: vec2f,
    @location(2) along: vec2f,
    @location(3) @interpolate(flat) trail: vec3f,
};

@vertex fn vs_grid(
    @location(0) position: vec3f,
    @location(1) line: vec3f,
    @location(2) along: vec4f,
    @location(3) join_offset: f32,
) -> GridOut {
    var out: GridOut;
    out.line = line;
    out.floor = position.xz;
    out.along = along.xy;
    if line.z > 1.5 {
        let delta = camera.eye.xyz - position;
        let near = position + delta * (camera.eye.w / max(length(delta), 1e-5));
        out.position = camera.view_projection * vec4f(near, 1.0);
        out.trail = vec3f(0.);
        return out;
    }
    // Classify the whole edge at its midpoint. The four sides of
    // the final square read together even across diagonal turns.
    var trail = vec3f(0.);
    for (var i=0u; i<u32(glow.counts.x); i++) {
        let cell = glow.route[i];
        let dif = abs(along.zw-cell.xy);
        if max(dif.x,dif.y) <= cell.z + 0.001 {
            let heat = smoothstep(0.,0.065,cell.w) * (1.-smoothstep(0.37,1.07,cell.w));
            let spark = heat * (1.-smoothstep(0.065,0.24,cell.w));
            trail.x = max(trail.x,heat);
            trail.y = max(trail.y,spark);
        }
    }
    for (var i=0u; i<u32(glow.counts.y); i++) {
        let p = glow.arrivals[i];
        let d = abs(along.zw-p.xy);
        let border = abs(max(d.x,d.y) - p.z);
        if border < 0.001 {
            let landed = smoothstep(-0.024,0.033,p.w) * (1.-smoothstep(0.16,1.19,p.w));
            trail.z = max(trail.z,landed);
        }
    }
    let active_edge = smoothstep(0.,0.2,max(trail.x,trail.z));
    let point = position + vec3f(0.,active_edge * join_offset,0.);
    let delta = camera.eye.xyz - point;
    let nearer = point + delta * (camera.eye.w / max(length(delta), 1e-5));
    out.position = camera.view_projection * vec4f(nearer, 1.0);
    out.trail = trail;
    return out;
}

// Signed distance in squares to a decelerating circular front. Lines and
// the narrow light crossing the floor use exactly the same clock and phase.
fn wave(p: vec4f, floor_xz: vec2f, square: f32) -> vec2f {
    let t = clamp(p.w/0.78,0.,1.);
    let radius = 0.38*p.z + 2.24*square*(1.-(1.-t)*(1.-t));
    let gain = smoothstep(0.,0.078,p.w)*(1.-smoothstep(0.17,0.70,p.w));
    return vec2f((radius-distance(floor_xz,p.xy))/square,gain);
}

// The floor scan loses fine detail at boot height. Sample the same
// draped geometry as the arrival wave, before any actor or HUD draws.
// All features are anchored in metres, independent of turn and camera.
fn earth_hash(p: vec2f) -> vec3f {
    var q = fract(p.xyx * vec3f(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yxz + 33.33);
    return fract((q.xxy + q.yzz) * q.zyx);
}

fn grains(p: vec2f, footprint: f32) -> f32 {
    let seed = earth_hash(floor(p));
    let local = fract(p) - 0.5 - (seed.xy - 0.5) * 0.35;
    let radius = 0.08 + seed.z * 0.215;
    let q = vec2f(local.x + 0.24 * local.y, local.y * (1.02 + seed.x * 0.68));
    let distance = length(q);
    let aa = clamp(footprint * 0.54, 0.022, 0.22);
    let stone = 1.0 - smoothstep(radius - aa, radius + aa, distance);
    let ground = 1.0 - smoothstep(radius - aa, radius + aa, length(q - vec2f(0.048, -0.065)));
    let facing = clamp(dot(q, vec2f(-0.63, 0.77)) / radius, -1., 1.);
    return (stone * (0.26 + 0.39 * facing + 0.22 * (seed.x - 0.5)) - ground * 0.29)
        * (1.0 - smoothstep(0.095, 0.35, footprint));
}

@fragment fn fs_earth(input: GridOut) -> @location(0) vec4f {
    let p = input.floor;
    let dx = dpdx(p);
    let dy = dpdy(p);
    let footprint = max(length(dx), length(dy));
    if footprint >= 0.04 { return vec4f(1.); }
    let turn = mat2x2f(0.8, 0.6, -0.6, 0.8);
    let gravel = grains(turn * p * 8.5, footprint * 8.5);
    let grit = grains(p * 21.4, footprint * 21.4);
    let sand = grains(turn * p * 46.2, footprint * 46.2);
    let amount = 0.59 * gravel + 0.78 * grit + 0.56 * sand;
    return vec4f(vec3f(1.) + vec3f(1.03, 1., 0.90) * amount, 1.);
}

@fragment fn fs_grid(input: GridOut) -> @location(0) vec4f {
    // Derivatives first, in uniform control flow: a pixel's size across the line, in metres.
    let across_m = abs(input.line.x) * glow.b.w;
    // Differentiate the signed offset. Taking abs first used to erase the
    // width when a distant core straddled a pair of neighbouring pixels.
    let pixel_m = max(fwidth(input.line.x) * glow.b.w, 1e-5);
    let along_m = max(fwidth(input.along.x), 1e-5);
    let pixel_floor = length(fwidth(input.floor))/max(input.along.y,0.001);
    if input.line.z > 1.5 {
        let width = sqrt(0.00013+0.16*pixel_floor*pixel_floor);
        var light = 0.;
        for (var i=0u; i<u32(glow.counts.y); i++) {
            let front = wave(glow.arrivals[i],input.floor,input.along.y);
            if front.x < -0.19 || front.x > 0.33 { continue; }
            let core = exp(-pow(abs(front.x)/width,2.))*0.011/width;
            let wake = exp(-pow(abs(front.x-0.028)/0.083,2.));
            light = max(light,front.y*(0.70*core+0.17*wake));
        }
        return vec4f(vec3f(1.92,0.94,0.092)*light,1.);
    }
    let full = glow.c.w;
    let time = glow.a.x;
    let progress = glow.a.y;
    let distance_m = distance(input.floor, glow.b.xy);
    // The ripple: a line shows once the front has passed it, and flares a little as it does.
    let band = max(glow.b.z, 0.0001);
    let passed = progress * (glow.a.w + band) - distance_m;
    let shown = smoothstep(0.0, band, passed);
    let phase = (passed - band * 0.35) / (band * 0.3);
    let flare = FLARE_GAIN * exp(-phase * phase)
        * smoothstep(0.0, 0.05, progress) * (1.0 - smoothstep(0.8, 1.0, progress));
    // The light round the acting figure, and the highlight's.
    let from_focus = distance(input.floor, glow.c.xy);
    let gathered = mix(NEAR_GAIN, FAR_SHARE, smoothstep(NEAR_M, FAR_M, from_focus));
    let reach = mix(1.0, gathered, glow.c.z);
    let radius = max(glow.d.z, 0.0001);
    let inside = 1.0 - smoothstep(radius * 0.8, radius, distance(input.floor, glow.d.xy));
    let lit = glow.d.w * inside;
    // The cross arms at each end of the side, the side between them fading.
    let from_end = min(input.along.x, input.along.y - input.along.x);
    let arm = 1.0 - smoothstep(ARM_M * 0.45, ARM_M, from_end);
    let between = mix(mix(MARK_BETWEEN, 0.65, full), 1.0, lit);
    let presence = mix(between, 1.0, arm);
    // A lozenge at the joint with short inlaid end stops on the four arms.
    let joint = from_end + across_m;
    let gem = 1.0 - smoothstep(0.015, 0.033 + 0.24 * along_m, joint);
    let notch = abs(from_end - 0.166);
    let stop_width = max(0.012, 0.66 * along_m);
    let stop = (1.0 - smoothstep(0.0, stop_width, notch)) * (0.012 / stop_width);
    let width = min(CORE_MAX_M, 0.006 + 0.004 * arm + pixel_m * 0.47);
    let spread = sqrt(width * width + 0.29 * pixel_m * pixel_m);
    let core = exp(-(across_m * across_m) / (spread * spread)) * width / spread;
    let halo = across_m / max(SOFT_M, pixel_m * 1.6);
    let soft = SOFT_SHARE * exp(-halo * halo);
    let detail = 0.55 * gem + 0.62 * stop;
    let edge = 1.0 - smoothstep(0.75, 1.0, abs(input.line.x));
    let rise_m = max(input.line.y, 0.0);
    let curtain_m = mix(MARK_CURTAIN_M, FULL_CURTAIN_M, full);
    let curtain_share = mix(MARK_CURTAIN, FULL_CURTAIN, full);
    let curtain_body = curtain_share * pow(max(1.0 - rise_m / curtain_m, 0.0), 2.2);
    let body = mix((core + soft + detail) * edge, curtain_body, input.line.z);
    let drift = 0.5 + 0.5 * sin(input.floor.x * 0.45 + input.floor.y * 0.3 - time * 0.5);
    let level = mix(MARK_ALPHA, FULL_ALPHA, full) * reach * (1.0 + HIGHLIGHT_GAIN * lit);
    let glowing = body * presence * level * (0.9 + 0.1 * drift) + flare * body * presence;
    let alpha = clamp(glowing * shown * glow.a.z, 0.0, 1.0);
    let polish = clamp(0.73 * core + detail, 0.0, 1.0);
    let colour = mix(GOLD, PALE, mix(polish, 0.31, input.line.z));
    let hot = mix(colour, HOT, clamp(flare + lit * 0.5, 0.0, 1.0) * 0.6);
    if glow.counts.y < 0.5 { return vec4f(hot, alpha); }

    // A thin travelling crest catches the neighbouring grid joints,
    // followed by a softer afterglow. Only actual terrain edges emit.
    var crest = 0.;
    var sweep = 0.;
    for (var i=0u; i<u32(glow.counts.y); i++) {
        let p = glow.arrivals[i];
        let front = wave(p,input.floor,input.along.y);
        let lag = front.x;
        let weight = front.y;
        let band_m = select(0.10,0.43,lag>0.);
        crest = max(crest,weight*exp(-pow(abs(lag)/band_m,2.)));
        sweep = max(sweep,weight*exp(-lag*lag*77.));
    }
    let route = input.trail.x;
    let land = input.trail.z;
    let lead = input.trail.y;
    let beam = max(0.77*route+0.57*lead,1.29*land);
    let glint = 1.-smoothstep(0.0,0.24,from_end);
    let filament = exp(-pow(across_m/max(0.017,0.72*pixel_m),2.));
    let bloom = exp(-pow(across_m/0.034,2.));
    let base = (0.78*filament+0.29*bloom+0.36*stop)*edge;
    let veil = 0.47*pow(max(0.,1.-rise_m/0.087),2.);
    let profile = mix(base,veil,input.line.z);
    let power = profile*(beam+0.33*crest+0.42*sweep)
        *(1.+glint*(0.34+0.75*land)+0.48*gem);
    let metal = mix(vec3f(1.78,0.59,0.017),vec3f(2.74,1.56,0.29),
        clamp(0.49*lead+0.32*land*land+glint*0.33+sweep*0.46,0.,1.));
    // The inlaid stops on each corner flash in pairs as the
    // destination locks, keeping its outline distinct from the wave.
    let inlay = 1.-smoothstep(0.003,0.018+along_m*0.31,abs(from_end-0.105)+0.32*across_m);
    let sparks = land*(stop+inlay)*edge*(1.-input.line.z);
    return vec4f(hot*alpha + metal*power + vec3f(2.1,1.67,0.75)*sparks, 1.);

}
