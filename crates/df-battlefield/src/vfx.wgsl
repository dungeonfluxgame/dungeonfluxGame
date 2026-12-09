// The battlefield's effects, missiles and figure sprites, drawn over the splats before the motion
// blur and the post pass, into the linear-light scene picture. Effects are premultiplied: their
// glow adds light, their smoke and shadow cover what is behind. Missiles and sprites write their
// own motion to the velocity picture (pixels moved since the last frame, x right and y down, then
// the distance from the eye's plane); effects leave it as it is. Numbers below are those of
// `vfx.rs` (`Shader::index`) and `vfx_shapes.rs` (`Mask`, `Expand`).

struct Family {
    // core colour, then the shader's number
    core: vec4f,
    // edge colour, then how much it darkens what is behind
    edge: vec4f,
};

struct Stage {
    view_projection: mat4x4<f32>,
    previous: mat4x4<f32>,
    // the eye, then the clock in seconds
    eye: vec4f,
    // the view's width and height in pixels
    size: vec4f,
    families: array<Family, 32>,
};

@group(0) @binding(0) var<uniform> stage: Stage;
@group(0) @binding(1) var sprite_art: texture_2d_array<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;

// How far toward the eye pieces are drawn, so the floor scan never hides them (metres).
const DECAL_TOWARD_EYE_M: f32 = 0.25;
const PIECE_TOWARD_EYE_M: f32 = 0.1;
const FIGURE_TOWARD_EYE_M: f32 = 0.08;
const PI: f32 = 3.14159265;
// A hot spark's colour (linear, over 1 so it glows under the tone map) and dry grit's.
const SPARK: vec3f = vec3f(3.4, 1.75, 0.6);
const DUST: vec3f = vec3f(0.42, 0.36, 0.29);

fn toward_eye(position: vec3f, metres: f32) -> vec3f {
    return position + normalize(stage.eye.xyz - position) * metres;
}

fn velocity(now: vec4f, before: vec4f) -> vec4f {
    let moved = (now.xy / now.w - before.xy / max(before.w, 1e-4)) * vec2f(0.5, -0.5)
        * stage.size.xy;
    return vec4f(moved, now.w, 0.0);
}

// ---- noise

fn squared(x: f32) -> f32 {
    return x * x;
}

fn hash2(p: vec2f) -> f32 {
    let q = fract(p * vec2f(123.34, 456.21));
    let r = q + dot(q, q + 45.32);
    return fract(r.x * r.y);
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2f(1.0, 0.0));
    let c = hash2(i + vec2f(0.0, 1.0));
    let d = hash2(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm(p: vec2f) -> f32 {
    var total = 0.0;
    var amplitude = 0.5;
    var at = p;
    for (var octave = 0; octave < 3; octave++) {
        total += noise(at) * amplitude;
        at = at * 2.03 + vec2f(17.0, 9.0);
        amplitude *= 0.5;
    }
    return total;
}

// ---- effect pieces

struct PieceIn {
    @location(0) position: vec3f,
    @location(1) corner: vec2f,
    @location(2) axis: vec4f,
    @location(3) uv: vec2f,
    @location(4) look: vec4f,
    @location(5) strength: f32,
};

struct PieceOut {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) look: vec4f,
    @location(2) strength: f32,
    @location(3) world: vec3f,
};

@vertex fn vs_piece(input: PieceIn) -> PieceOut {
    let to_eye = normalize(stage.eye.xyz - input.position);
    var level_right = vec3f(to_eye.z, 0.0, -to_eye.x);
    if (length(level_right) < 1e-4) {
        level_right = vec3f(1.0, 0.0, 0.0);
    }
    level_right = normalize(level_right);
    var world = input.position;
    var nudge = PIECE_TOWARD_EYE_M;
    let expand = u32(input.axis.w + 0.5);
    if (expand == 0u) {
        nudge = DECAL_TOWARD_EYE_M;
    } else if (expand == 1u) {
        let up = cross(to_eye, level_right);
        world += level_right * input.corner.x + up * input.corner.y;
    } else if (expand == 2u) {
        var side = cross(normalize(input.axis.xyz), to_eye);
        if (length(side) < 1e-4) {
            side = level_right;
        }
        world += normalize(side) * input.corner.x;
    } else {
        world += level_right * input.corner.x + vec3f(0.0, input.corner.y, 0.0);
    }
    var out: PieceOut;
    out.position = stage.view_projection * vec4f(toward_eye(world, nudge), 1.0);
    out.uv = input.uv;
    out.look = input.look;
    out.strength = input.strength;
    out.world = world;
    return out;
}

// ---- the crisp effect masks (40 and up): blows, strikes, chains, breath, smites and smoke.

// A tapering cut through the middle along `dir`, grown to `reach`.
fn cut_line(p: vec2f, dir: vec2f, reach: f32) -> f32 {
    let along = dot(p, dir);
    let off = abs(dot(p, vec2f(-dir.y, dir.x)));
    let taper = clamp(1.0 - abs(along) / max(reach, 1e-3), 0.0, 1.0);
    return smoothstep(0.075 * taper + 0.012, 0.0, off) * taper;
}

// A swing's smear: a crescent thin at its tail (u = 0) and full near its head (u = 1), the
// blade's edge a hot line through it over a faint streaked body, its head softly rounded. As
// `life` runs (its dissolve) grain eats it away from the tail.
fn swing_mask(uv: vec2f, life: f32, seed: f32) -> vec2f {
    let width = mix(0.1, 1.0, smoothstep(0.0, 0.8, uv.x));
    let side = abs(uv.y * 2.0 - 1.0) / width;
    let inside = clamp(1.0 - side, 0.0, 1.0);
    let edge = exp(-squared(side / 0.2));
    let body = pow(inside, 1.8) * (0.75 + 0.25 * sin(uv.y * 41.0 + seed * 13.0));
    let along = pow(max(uv.x, 0.0), 1.6) * smoothstep(1.0, 0.95, uv.x);
    let grain = noise(vec2f(uv.x * 16.0 + seed * 40.0, uv.y * 4.0));
    let keep = smoothstep(life * 1.15 - 0.1, life * 1.15 + 0.05, grain * 0.6 + uv.x * 0.4);
    let cover = (body * 0.4 + edge * 0.95) * along * keep;
    return vec2f(cover, edge * (0.35 + 0.65 * uv.x));
}

// A spark's streak along u: a hot head at u = 1 thinning to its tail.
fn spark_mask(uv: vec2f) -> vec2f {
    let side = abs(uv.y * 2.0 - 1.0) / mix(0.35, 1.0, uv.x);
    let line = exp(-squared(side * 2.0));
    let along = pow(max(uv.x, 0.0), 1.2) * smoothstep(1.0, 0.94, uv.x);
    return vec2f(line * along * 1.5, 0.8 + 0.5 * line * uv.x);
}

// A puff of grit thrown up where something struck (v up), swelling and settling as its life runs.
fn puff_mask(uv: vec2f, life: f32, seed: f32) -> vec2f {
    let swell = 0.45 + 0.55 * sqrt(life);
    let p = vec2f(uv.x * 2.0 - 1.0, uv.y * 2.0 - 0.7 - 0.25 * life) / swell;
    let billow = fbm(uv * 5.0 + vec2f(seed * 19.0, -life * 1.5)) - 0.5;
    let cover = smoothstep(1.0, 0.35, length(p) + billow * 0.6) * pow(1.0 - life, 1.4);
    return vec2f(cover * 0.8, 0.15 * cover);
}

// Two crossed cuts opening fast.
fn cut_mask(centred: vec2f, life: f32) -> vec2f {
    let reach = 0.95 * min(life * 5.0, 1.0);
    let first = cut_line(centred, vec2f(0.7071, 0.7071), reach);
    let second = cut_line(centred + vec2f(0.12, -0.05), vec2f(0.8, -0.6), reach * 0.8);
    let lines = max(first, second);
    let glow = 0.18 * squared(clamp(1.0 - length(centred), 0.0, 1.0));
    return vec2f(lines + glow, lines);
}

// A star of thin spikes round a hot point.
fn puncture_mask(centred: vec2f, seed: f32, life: f32) -> vec2f {
    let d = length(centred);
    let angle = atan2(centred.y, centred.x) + seed * 3.0;
    let spike = pow(abs(cos(angle * 4.0)), 36.0) + 0.6 * pow(abs(cos(angle * 4.0 + 0.39)), 60.0);
    let reach = 0.35 + 0.6 * min(life * 4.0, 1.0);
    let rays = spike * smoothstep(reach, 0.05, d);
    let point = smoothstep(0.2, 0.0, d);
    return vec2f(rays + point, point + rays * 0.5);
}

// A shock ring crumpling outward with cracks inside it.
fn shock_mask(centred: vec2f, life: f32) -> vec2f {
    let d = length(centred);
    let angle = atan2(centred.y, centred.x);
    let radius = 0.2 + 0.7 * life;
    let ring = exp(-squared((d - radius) / (0.05 + 0.1 * life))) * (1.0 - life * 0.6);
    let bend = noise(vec2f(d * 7.0, angle * 2.0)) * 1.4;
    let crack = step(0.94, abs(sin(angle * 5.0 + bend))) * step(d, radius) * smoothstep(0.05, 0.15, d);
    let core = smoothstep(0.3, 0.0, d) * (1.0 - life);
    return vec2f(ring + crack * 0.8 + core, ring + core);
}

// Two rows of fangs closing as `life` runs (y up).
fn jaws_mask(centred: vec2f, life: f32) -> vec2f {
    let x = centred.x;
    let y = -centred.y;
    let gap = 0.04 + 0.6 * (1.0 - life);
    let tooth = fract((x + 1.0) * 3.5) - 0.5;
    let fang = 0.3 * (1.0 - abs(tooth) * 2.0);
    let gum = gap + 0.28 * x * x;
    let upper = smoothstep(gum - fang - 0.02, gum - fang + 0.02, y) * step(y, gum);
    let lower = smoothstep(-gum + fang + 0.02, -gum + fang - 0.02, y) * step(-gum, y);
    let gums = exp(-squared((y - gum - 0.05) / 0.05)) + exp(-squared((y + gum + 0.05) / 0.05));
    let span = smoothstep(0.95, 0.7, abs(x));
    let fangs = (upper + lower) * span;
    return vec2f(fangs + gums * span * 0.6, fangs * 0.8);
}

// Jagged lightning along u, struck anew many times a second, with a branch (ends pinned).
fn chain_mask(uv: vec2f, seed: f32, time: f32) -> vec2f {
    let strike = floor(time * 14.0);
    let pinned = sin(PI * clamp(uv.x, 0.0, 1.0));
    let wobble = (fbm(vec2f(uv.x * 6.0 + seed * 20.0, strike * 1.7)) - 0.5) * pinned;
    let bolt = smoothstep(0.07, 0.0, abs(uv.y - 0.5 - wobble * 0.5));
    let fork = (fbm(vec2f(uv.x * 11.0 + 5.0, strike * 2.3 + seed)) - 0.5) * 1.2 * pinned;
    let branch = smoothstep(0.04, 0.0, abs(uv.y - 0.5 - fork * 0.5))
        * step(0.5, noise(vec2f(uv.x * 4.0, strike)));
    let glow = exp(-squared((uv.y - 0.5 - wobble * 0.5) / 0.2)) * 0.35;
    return vec2f(max(bolt, branch * 0.7) + glow, bolt + branch * 0.5);
}

// A breath billowing outward from its source (u out, v across), hottest at the mouth.
fn breath_mask(uv: vec2f, seed: f32, time: f32) -> vec2f {
    let q = vec2f(uv.x * 3.0 - time * 1.6, uv.y * 2.5) + vec2f(seed * 7.0, seed * 3.0);
    let billow = fbm(q) * 0.7 + fbm(q * 2.3 + vec2f(-time, 0.0)) * 0.4;
    let body = smoothstep(0.32, 0.72, billow);
    let sides = smoothstep(0.0, 0.25, uv.y) * smoothstep(1.0, 0.75, uv.y);
    let ends = smoothstep(0.0, 0.12, uv.x) * smoothstep(1.0, 0.8, uv.x);
    return vec2f(body * sides * ends, (1.0 - uv.x) * 0.8 + body * 0.3);
}

// A shaft of light striking down (v up): a hot core, rays falling along it, brightest as it
// strikes.
fn smite_mask(uv: vec2f, life: f32, seed: f32, time: f32) -> vec2f {
    let middle = clamp(1.0 - abs(uv.x * 2.0 - 1.0), 0.0, 1.0);
    let core = pow(middle, 8.0);
    let shaft = pow(middle, 2.5) * 0.6;
    let row = uv.y * 3.0 + time * 2.8 + seed;
    let falling = smoothstep(0.7, 1.0, fract(row))
        * step(0.45, hash2(vec2f(floor(uv.x * 9.0), floor(row)))) * pow(middle, 1.5);
    let strike = 1.0 - smoothstep(0.0, 0.35, life);
    let top = smoothstep(1.0, 0.55, uv.y);
    return vec2f((shaft + core + falling * 0.6) * (0.7 + 0.6 * strike) * top, core + strike * middle);
}

// Smoke billowing up and spreading as it rises (v up).
fn smoke_mask(uv: vec2f, seed: f32, time: f32) -> vec2f {
    let q = vec2f(uv.x * 2.5 + seed * 5.0, uv.y * 2.0 - time * 0.7);
    let n = fbm(q + vec2f(fbm(q * 1.7 + vec2f(time * 0.3, 0.0)), 0.0));
    let puffs = smoothstep(0.38, 0.75, n);
    let across = abs(uv.x * 2.0 - 1.0);
    let sides = 1.0 - smoothstep(0.35 + 0.5 * uv.y, 0.55 + 0.45 * uv.y, across);
    let height = smoothstep(0.0, 0.1, uv.y) * smoothstep(1.0, 0.55, uv.y);
    let cover = puffs * sides * height;
    return vec2f(cover, cover * (1.0 - uv.y) * 0.5);
}

// The shape a piece is cut to: x its cover (0 to 1), y its heat (how near its core).
fn mask(kind: u32, uv: vec2f, life: f32, time: f32, seed: f32) -> vec2f {
    let centred = uv * 2.0 - 1.0;
    let d = length(centred);
    let across = abs(uv.y * 2.0 - 1.0);
    switch kind {
        case 0u: { // disc
            let cover = pow(clamp(1.0 - d, 0.0, 1.0), 1.4);
            return vec2f(cover, 1.0 - d);
        }
        case 1u: { // ring
            let band = exp(-squared((d - 0.82) / 0.07));
            let inside = 0.25 * clamp(1.0 - d, 0.0, 1.0) * (1.0 - life);
            return vec2f(band + inside, band);
        }
        case 2u: { // beam
            let ends = smoothstep(0.0, 0.03, uv.x) * smoothstep(1.0, 0.97, uv.x);
            let cover = pow(clamp(1.0 - across, 0.0, 1.0), 1.6) * ends;
            return vec2f(cover, pow(max(1.0 - across, 0.0), 4.0));
        }
        case 3u: { // trail: tapering to a point at its tail, a hot line down its middle
            let side = across / mix(0.18, 1.0, uv.x);
            let body = squared(clamp(1.0 - side, 0.0, 1.0));
            let core = exp(-squared(side / 0.3));
            let along = pow(max(uv.x, 0.0), 1.3) * smoothstep(1.0, 0.96, uv.x);
            return vec2f((body * 0.7 + core * 0.5) * along, core * uv.x);
        }
        case 4u: { // fill
            let edge = max(abs(centred.x), abs(centred.y));
            return vec2f(0.35 + 0.65 * smoothstep(0.75, 1.0, edge), edge);
        }
        case 5u: { // fan
            let sides = smoothstep(0.0, 0.12, uv.y) * smoothstep(1.0, 0.88, uv.y);
            let cover = sides * smoothstep(1.0, 0.85, uv.x) * (0.5 + 0.5 * uv.x);
            return vec2f(cover, 1.0 - uv.x * 0.6);
        }
        case 6u: { // column
            let cover = pow(max(1.0 - uv.y, 0.0), 1.3) * 0.8;
            return vec2f(cover, 1.0 - uv.y);
        }
        case 7u: { // arc
            let cover = clamp(1.0 - across, 0.0, 1.0) * sin(PI * uv.x) * (1.0 - life * 0.5);
            return vec2f(cover, pow(max(1.0 - across, 0.0), 3.0));
        }
        case 8u: { // pillar
            let middle = clamp(1.0 - abs(uv.x * 2.0 - 1.0), 0.0, 1.0);
            let cover = pow(middle, 2.0) * (1.0 - uv.y * 0.7);
            return vec2f(cover, pow(middle, 6.0));
        }
        case 9u: { // mark
            let angle = atan2(centred.y, centred.x) + time * 1.5;
            let ring = exp(-squared((d - 0.65) / 0.09));
            let ticks = step(0.75, fract(angle / (2.0 * PI) * 6.0)) * smoothstep(1.0, 0.75, d)
                * step(0.45, d);
            return vec2f(max(ring, ticks), ring);
        }
        case 10u: { // motes
            let cell = vec2f(uv.x * 5.0, uv.y * 6.0 - time * 1.2);
            let jitter = vec2f(hash2(floor(cell)), hash2(floor(cell) + 7.0));
            let dot_at = length(fract(cell) - 0.25 - jitter * 0.5);
            let mote = smoothstep(0.18, 0.0, dot_at) * (1.0 - uv.y);
            let middle = clamp(1.0 - abs(uv.x * 2.0 - 1.0), 0.0, 1.0);
            return vec2f(mote + 0.15 * middle * (1.0 - uv.y), mote);
        }
        case 40u: { return swing_mask(uv, life, seed); }
        case 41u: { return cut_mask(centred, life); }
        case 42u: { return puncture_mask(centred, seed, life); }
        case 43u: { return shock_mask(centred, life); }
        case 45u: { return jaws_mask(centred, life); }
        case 46u: { return chain_mask(uv, seed, time); }
        case 47u: { return breath_mask(uv, seed, time); }
        case 48u: { return smite_mask(uv, life, seed, time); }
        case 49u: { return smoke_mask(uv, seed, time); }
        case 50u: { return spark_mask(uv); }
        case 51u: { return puff_mask(uv, life, seed); }
        default: { // wall
            let cover = (1.0 - uv.y * 0.8) * smoothstep(0.0, 0.05, uv.x)
                * smoothstep(1.0, 0.95, uv.x);
            return vec2f(cover, 1.0 - uv.y);
        }
    }
}

// The family's pattern over a piece: x how much of its cover shows, y its heat, z how much smoke
// or shadow it adds.
fn pattern(shader: u32, uv: vec2f, world: vec3f, heat: f32, seed: f32, time: f32) -> vec3f {
    let p = uv * 4.0 + vec2f(seed * 31.0, seed * 17.0);
    let centred = uv * 2.0 - 1.0;
    let d = length(centred);
    switch shader {
        case 0u: { // fire: flame licking upward over smoke
            let n = fbm(p + vec2f(0.0, -time * 2.6));
            let flame = smoothstep(0.25, 0.85, n * 0.9 + heat * 0.55);
            return vec3f(flame, flame * flame + heat * 0.2, (1.0 - flame) * 0.6);
        }
        case 1u: { // frost: crystal facets with glints
            let cell = floor(uv * 9.0 + seed * 5.0);
            let facet = 0.55 + 0.45 * hash2(cell);
            let glint = step(0.975, hash2(floor(uv * 28.0) + floor(time * 7.0)));
            return vec3f(facet + glint, heat * facet + glint, 0.1);
        }
        case 2u: { // lightning: forked arcs
            let wobble = (fbm(vec2f(uv.x * 7.0 + seed * 13.0, time * 9.0)) - 0.5) * 0.7;
            let arc = smoothstep(0.08, 0.0, abs(uv.y - 0.5 - wobble));
            let fork = smoothstep(0.05, 0.0, abs(uv.y - 0.5 + wobble * 1.3)) * 0.6;
            let flicker = 0.6 + 0.4 * step(0.3, hash2(vec2f(floor(time * 18.0), seed)));
            let spoke = atan2(centred.y, centred.x) * 1.3 + fbm(vec2f(d * 6.0, time * 8.0));
            let radial = smoothstep(0.06, 0.0, abs(fract(spoke) - 0.5) - 0.42);
            let lines = max(max(arc, fork), radial * step(0.2, heat));
            return vec3f((lines + heat * 0.35) * flicker, lines * flicker, 0.0);
        }
        case 3u: { // thunder: pressure rings running out
            let rings = 0.5 + 0.5 * sin((d - time * 2.5) * 22.0);
            return vec3f(0.35 + 0.65 * rings, rings * heat, 0.15);
        }
        case 4u: { // acid: bubbling drips
            let cell = fract(p * 1.5 + vec2f(0.0, -time * 0.4)) - 0.5;
            let pop = 0.5 + 0.5 * sin(time * 5.0 + hash2(floor(p * 1.5)) * 6.28);
            let bubble = smoothstep(0.35, 0.25, length(cell)) * pop;
            let drip = smoothstep(0.5, 1.0, fbm(vec2f(uv.x * 9.0, uv.y * 2.0 - time * 1.5)));
            return vec3f(0.45 + bubble + drip * 0.5, bubble * 0.8 + heat * 0.3, 0.25);
        }
        case 5u: { // poison: a drifting cloud
            let n = fbm(p * 0.8 + vec2f(time * 0.35, time * 0.2));
            let cloud = smoothstep(0.25, 0.75, n);
            return vec3f(cloud, cloud * 0.4, cloud * 0.55);
        }
        case 6u: { // necrotic: dark tendrils
            let n = 1.0 - abs(fbm(p * 1.4 + vec2f(time * 0.5, -time * 0.8)) * 2.0 - 1.0);
            let tendril = pow(n, 3.0);
            return vec3f(tendril, tendril * heat * 0.6, 0.65 * smoothstep(0.2, 0.7, n));
        }
        case 7u: { // radiant: turning rays and a hot core
            let angle = atan2(centred.y, centred.x);
            let rays = pow(0.5 + 0.5 * sin(angle * 9.0 + time * 1.8 + seed * 6.0), 6.0);
            return vec3f(0.55 + rays * 0.6 + heat * 0.4, heat + rays * 0.4, 0.0);
        }
        case 8u: { // force: a shimmering lattice with a passing sheen
            let q = p * 2.0;
            let hex = abs(fract(q + vec2f(q.y * 0.5, 0.0)) - 0.5);
            let lattice = smoothstep(0.42, 0.5, max(hex.x, hex.y));
            let sheen = smoothstep(0.85, 1.0, sin((uv.x + uv.y) * 6.0 - time * 4.0));
            return vec3f(0.45 + lattice * 0.6 + sheen * 0.5, heat * 0.7 + sheen, 0.05);
        }
        case 9u: { // psychic: ripples
            let ripples = 0.5 + 0.5 * sin(d * 28.0 - time * 7.0 + fbm(p) * 3.0);
            return vec3f(0.35 + ripples * 0.65, ripples * heat, 0.1);
        }
        case 10u: { // healing: soft and warm
            let glow = 0.7 + 0.3 * sin(time * 3.0 + seed * 9.0);
            return vec3f(glow, heat * glow, 0.0);
        }
        case 11u: { // arcane: sparkles in a soft glow
            let sparkle = step(0.96, hash2(floor(uv * 22.0) + floor(time * 9.0)));
            return vec3f(0.6 + sparkle, heat * 0.7 + sparkle, 0.0);
        }
        default: { // physical: dust and grit
            let dust = smoothstep(0.3, 0.8, fbm(p * 1.3 + vec2f(time * 0.6, 0.0)));
            return vec3f(dust, dust * 0.3, dust * 0.5);
        }
    }
}

// ---- status looks and figure dressing (masks 12 and up): each draws its own shape and motion,
// its family only colours it. x its cover, y its heat, z how much it darkens what is behind.

const TAU: f32 = 6.2831853;

fn ring_at(d: f32, radius: f32, width: f32) -> f32 {
    return exp(-squared((d - radius) / width));
}

// Drops running down from the chest and falling to the floor (v up).
fn drips(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let columns = 6.0;
    let cell = floor(uv.x * columns);
    let h = hash2(vec2f(cell, seed * 13.0 + 1.0));
    let x = (cell + 0.3 + 0.4 * hash2(vec2f(cell, 7.0 + seed))) / columns;
    let phase = fract(time * (0.3 + 0.25 * h) + h * 5.0);
    let top = 0.72 - 0.22 * hash2(vec2f(cell, 3.0 + seed));
    let y = top * (1.0 - phase * phase);
    let offset = vec2f((uv.x - x) * columns * 2.4, (uv.y - y) * 10.0);
    let pointed = select(1.0, 0.55, offset.y > 0.0);
    let drop = smoothstep(1.0, 0.35, length(offset * vec2f(1.0, pointed)));
    let trail = smoothstep(0.14, 0.0, abs(uv.x - x) * columns) * step(y, uv.y) * step(uv.y, top)
        * 0.35 * (1.0 - phase);
    let body = smoothstep(0.12, 0.32, uv.x) * smoothstep(0.88, 0.68, uv.x);
    let cover = (drop + trail) * body * step(0.3, h);
    return vec3f(cover, 0.35 + 0.65 * drop, 0.3 * cover);
}

// A few slow dark drops running down from the chest, each with a thin wet trail behind it and a
// small sheen on its shoulder (v up). Dark: the family's edge colour, a little of its core in the
// sheen only, and the figure behind darkened under each drop.
fn blood(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let columns = 8.0;
    let cell = floor(uv.x * columns);
    let h = hash2(vec2f(cell, seed * 13.0 + 2.0));
    let x = (cell + 0.3 + 0.4 * hash2(vec2f(cell, 11.0 + seed))) / columns;
    let phase = fract(time * (0.07 + 0.05 * h) + h * 7.0);
    let top = 0.7 - 0.12 * hash2(vec2f(cell, 5.0 + seed));
    let low = 0.06;
    let y = mix(top, low, phase);
    let offset = vec2f((uv.x - x) * columns * 3.0, (uv.y - y) * 8.0);
    let pointed = select(1.0, 0.5, offset.y > 0.0);
    let drop = smoothstep(1.0, 0.45, length(offset * vec2f(1.0, pointed)));
    let thread = smoothstep(0.16, 0.0, abs(uv.x - x) * columns) * step(y, uv.y) * step(uv.y, top)
        * 0.3;
    let sheen = smoothstep(0.4, 0.0, length(offset - vec2f(-0.3, -0.25))) * drop;
    let fade = smoothstep(0.0, 0.1, phase) * smoothstep(1.0, 0.82, phase);
    let body = smoothstep(0.25, 0.4, uv.x) * smoothstep(0.75, 0.6, uv.x);
    let cover = (drop + thread) * body * fade * step(0.1, h);
    return vec3f(cover * 0.8, 0.02 + 0.08 * drop + 0.3 * sheen, 0.85 * cover);
}

// A ring on the floor beating outward once a second, over a steady faint ring.
fn pulse_ring(d: f32, seed: f32, time: f32) -> vec3f {
    let phase = fract(time * 0.9 + seed);
    let wave = ring_at(d, 0.55 + phase * 0.38, 0.06) * (1.0 - phase);
    let steady = ring_at(d, 0.6, 0.05) * (0.3 + 0.12 * sin(time * 5.6));
    return vec3f(wave + steady, wave, 0.0);
}

// Curling wisps rising round the figure (v up).
fn wisps(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let sway = vec2f(sin(uv.y * 4.0 + time * 1.1 + seed * 6.0) * 0.25, 0.0);
    let n = fbm(vec2f(uv.x * 3.0 + seed * 5.0, uv.y * 2.2 - time * 0.55) + sway);
    let m = fbm(vec2f(uv.x * 5.0 - time * 0.2, uv.y * 3.0 - time * 0.9) + vec2f(3.7, seed));
    let curl = smoothstep(0.48, 0.82, n * 0.7 + m * 0.5);
    let height = smoothstep(0.0, 0.18, uv.y) * smoothstep(1.0, 0.45, uv.y);
    let sides = smoothstep(0.0, 0.3, uv.x) * smoothstep(1.0, 0.7, uv.x);
    let cover = curl * height * sides;
    return vec3f(cover * 0.85, cover * 0.45, cover * 0.55);
}

// Flames licking up from the feet with embers rising (v up).
fn flames(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let width = 1.0 - abs(uv.x * 2.0 - 1.0);
    let n = fbm(vec2f(uv.x * 4.0 + seed * 3.0, uv.y * 3.0 - time * 2.4));
    let flame = smoothstep(0.0, 0.55, width * 1.15 - uv.y * 1.05 + (n - 0.5) * 0.9)
        * smoothstep(0.0, 0.06, uv.y);
    let cell = vec2f(uv.x * 7.0, uv.y * 5.0 - time * 1.1);
    let j = hash2(floor(cell) + vec2f(seed * 9.0, 0.0));
    let spot = fract(cell) - 0.5 - (vec2f(j, fract(j * 7.31)) - 0.5) * 0.6;
    let ember = smoothstep(0.12, 0.0, length(spot)) * step(0.72, j) * (1.0 - uv.y)
        * smoothstep(0.0, 0.25, width);
    let heat = clamp(flame * 1.3 - uv.y * 0.45, 0.0, 1.25);
    return vec3f(flame * 0.9 + ember, heat + ember, flame * 0.12 * uv.y);
}

// Ice shards crusting the feet and flakes drifting down (v up).
fn frost_crust(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let shards = 11.0;
    let at = uv.x * shards + seed * 3.0;
    let tall = 0.12 + 0.2 * hash2(vec2f(floor(at), seed));
    let spike = tall * (1.0 - abs(fract(at) - 0.5) * 2.0);
    let sides = smoothstep(0.02, 0.2, uv.x) * smoothstep(0.98, 0.8, uv.x);
    let crust = smoothstep(0.015, 0.0, uv.y - spike) * sides;
    let facet = 0.55 + 0.45 * hash2(floor(uv * vec2f(22.0, 30.0)));
    let cell = vec2f(uv.x * 6.0, uv.y * 7.0 + time * 0.35);
    let j = hash2(floor(cell) + vec2f(seed * 5.0, 2.0));
    let flake = smoothstep(0.1, 0.0, length(fract(cell) - 0.5 - (vec2f(j, fract(j * 3.7)) - 0.5) * 0.5))
        * step(0.6, j) * sides;
    let glint = step(0.985, hash2(floor(uv * 34.0) + floor(time * 5.0))) * crust;
    let haze = 0.1 * sides * (1.0 - uv.y);
    return vec3f(crust * facet + flake * 0.8 + glint + haze, crust * 0.45 + flake + glint, 0.0);
}

// Three stars orbiting over the head; the nearer ones brighter.
fn orbit_stars(centred: vec2f, seed: f32, time: f32) -> vec3f {
    var cover = 0.0;
    for (var star = 0; star < 3; star++) {
        let angle = time * 2.4 + seed * 6.0 + f32(star) * 2.0944;
        let near = 0.5 + 0.5 * sin(angle);
        let at = vec2f(cos(angle) * 0.62, sin(angle) * 0.22);
        let q = (centred - at) / (0.2 + 0.08 * near);
        let spin = atan2(q.y, q.x) + time * 3.0;
        let points = 0.42 * (0.55 + 0.45 * cos(5.0 * spin));
        let shape = smoothstep(0.08, 0.0, length(q) - points);
        cover = max(cover, shape * (0.45 + 0.55 * near));
    }
    return vec3f(cover, cover, 0.0);
}

// Hearts rising over the head, each fading in and out.
fn hearts(centred: vec2f, seed: f32, time: f32) -> vec3f {
    var cover = 0.0;
    for (var heart = 0; heart < 3; heart++) {
        let phase = fract(time * 0.45 + f32(heart) / 3.0 + seed);
        let at = vec2f(sin(phase * 6.0 + f32(heart) * 2.0) * 0.32, 0.55 - phase * 1.2);
        let q = (centred - at) / 0.3;
        let x = q.x * 1.15;
        let y = -q.y * 1.15 + 0.3;
        let field = pow(x * x + y * y - 1.0, 3.0) - x * x * y * y * y;
        let shape = smoothstep(0.03, -0.06, field);
        cover = max(cover, shape * sin(phase * PI));
    }
    return vec3f(cover, cover * 0.7, 0.0);
}

// A dizzy spiral over the head.
fn swirl(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let d = length(centred * vec2f(1.0, 1.8));
    let angle = atan2(centred.y * 1.8, centred.x);
    let arms = pow(0.5 + 0.5 * sin(angle * 2.0 - d * 13.0 + time * 4.5 + seed * 6.0), 5.0);
    let cover = arms * smoothstep(1.0, 0.7, d) * smoothstep(0.08, 0.25, d);
    return vec3f(cover, cover * 0.6, 0.0);
}

// A ring of chain links on the floor, turning slowly.
fn chains(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let d = length(centred);
    let links = 16.0;
    let around = (atan2(centred.y, centred.x) + time * 0.18 + seed) / TAU * links;
    let link = floor(around);
    let along = fract(around) - 0.5;
    let across = (d - 0.8) / (TAU * 0.8 / links);
    var shape = 0.0;
    if (fract(link * 0.5) < 0.25) {
        let e = length(vec2f(along / 0.5, across / 0.3));
        shape = smoothstep(0.22, 0.06, abs(e - 0.72));
    } else {
        shape = smoothstep(0.09, 0.03, abs(across)) * smoothstep(0.55, 0.38, abs(along));
    }
    let glint = pow(0.5 + 0.5 * sin(around * 0.7 - time * 2.0), 12.0);
    return vec3f(shape * (0.75 + glint), shape * (0.3 + glint), shape * 0.45);
}

// A ring of runes spinning.
fn runes(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let d = length(centred);
    let rims = ring_at(d, 0.95, 0.02) + ring_at(d, 0.66, 0.02) * 0.7;
    let around = (atan2(centred.y, centred.x) + time * 0.6) / TAU * 12.0;
    let cell = floor(around);
    let local = vec2f(fract(around), (d - 0.69) / 0.24);
    let g = hash2(vec2f(cell, seed * 7.0 + 3.0));
    let inside = step(0.18, local.x) * step(local.x, 0.82) * step(0.15, local.y) * step(local.y, 0.85);
    let upright_stroke = smoothstep(0.09, 0.0, abs(local.x - 0.5)) * step(0.25, g);
    let level_stroke = smoothstep(0.09, 0.0, abs(local.y - 0.25 - 0.5 * fract(g * 7.0)))
        * step(0.4, fract(g * 3.0));
    let slant = smoothstep(0.09, 0.0, abs(local.x - local.y)) * step(0.5, fract(g * 13.0));
    let glyph = max(max(upright_stroke, level_stroke), slant) * inside;
    let cover = rims * 0.6 + glyph;
    return vec3f(cover, glyph * 0.8 + rims * 0.3, 0.0);
}

// A dark band over the eyes.
fn veil(centred: vec2f) -> vec3f {
    let band = smoothstep(0.32, 0.18, abs(centred.y)) * smoothstep(1.0, 0.7, abs(centred.x));
    let edge = band * smoothstep(0.1, 0.3, abs(centred.y));
    return vec3f(edge * 0.4, 0.1, band * 0.85);
}

// Sound rings at the ears, struck through.
fn hush(centred: vec2f, time: f32) -> vec3f {
    let d = length(centred);
    let ears = smoothstep(0.2, 0.6, abs(centred.x) - abs(centred.y) * 0.6);
    let phase = fract(time * 0.7);
    let arcs = (ring_at(d, 0.55, 0.05) + ring_at(d, 0.8, 0.05) * (1.0 - phase)) * ears * 0.7;
    let slash = smoothstep(0.08, 0.02, abs(centred.y + centred.x * 0.7)) * smoothstep(0.95, 0.8, d);
    return vec3f(arcs + slash, slash * 0.6, 0.0);
}

// A weak heartbeat: two quick pulses, then rest.
fn heartbeat(centred: vec2f, time: f32) -> vec3f {
    let phase = fract(time / 1.15);
    let beat = exp(-squared((phase - 0.06) / 0.04)) + 0.7 * exp(-squared((phase - 0.24) / 0.05));
    let disc = squared(clamp(1.0 - length(centred), 0.0, 1.0));
    let cover = disc * (0.12 + beat * 0.9);
    return vec3f(cover, beat * disc, 0.0);
}

// A ring of light over the head with sparkles running round it.
fn halo(centred: vec2f, time: f32) -> vec3f {
    let e = length(vec2f(centred.x, centred.y * 3.2));
    let band = ring_at(e, 0.72, 0.08);
    let angle = atan2(centred.y * 3.2, centred.x);
    let spark = pow(0.5 + 0.5 * sin(angle * 6.0 + time * 2.5), 10.0) * band;
    return vec3f(band * 0.8 + spark, band * 0.5 + spark, 0.0);
}

// Speed lines sweeping past (v up).
fn streaks(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let rows = 12.0;
    let row = floor(uv.y * rows);
    let h = hash2(vec2f(row, seed * 11.0));
    let head = fract(time * (1.2 + h) + h * 4.0) * 1.6 - 0.3;
    let behind = head - uv.x;
    let line = smoothstep(0.3, 0.0, behind) * step(0.0, behind)
        * smoothstep(0.5, 0.15, abs(fract(uv.y * rows) - 0.5) * 2.0) * step(0.45, h);
    let height = smoothstep(0.05, 0.2, uv.y) * smoothstep(1.0, 0.8, uv.y);
    let cover = line * height;
    return vec3f(cover, cover * 0.8, 0.0);
}

// A crosshair turning slowly over the head, breathing.
fn sigil(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let breath = 1.0 + 0.08 * sin(time * 3.0 + seed * 6.0);
    let p = centred * breath;
    let d = length(p);
    let angle = atan2(p.y, p.x) + time * 0.8;
    let rim = ring_at(d, 0.62, 0.06);
    let ticks = step(0.86, fract(angle / TAU * 4.0 + 0.07)) * smoothstep(0.95, 0.8, d) * step(0.35, d);
    let middle = smoothstep(0.14, 0.06, d);
    let cover = max(max(rim, ticks), middle);
    return vec3f(cover, cover * 0.7, cover * 0.2);
}

// A shimmering shell with a sheen passing over it.
fn ward(centred: vec2f, time: f32) -> vec3f {
    let d = length(centred);
    let shell = smoothstep(0.7, 0.98, d) * smoothstep(1.0, 0.97, d);
    let q = centred * 5.0;
    let cells = abs(fract(q + vec2f(q.y * 0.5, 0.0)) - 0.5);
    let lattice = smoothstep(0.4, 0.5, max(cells.x, cells.y)) * step(d, 0.98) * 0.25;
    let sheen = smoothstep(0.85, 1.0, sin((centred.x + centred.y) * 3.0 - time * 2.0)) * step(d, 0.98);
    let cover = shell * 0.8 + lattice * (0.6 + 0.4 * sin(time * 2.0)) + sheen * 0.3;
    return vec3f(cover, shell * 0.5 + sheen * 0.3, 0.0);
}

fn status_mask(kind: u32, uv: vec2f, seed: f32, time: f32) -> vec3f {
    let centred = uv * 2.0 - 1.0;
    let d = length(centred);
    switch kind {
        case 12u: { return drips(uv, seed, time); }
        case 13u: { return pulse_ring(d, seed, time); }
        case 14u: { return wisps(uv, seed, time); }
        case 15u: { return flames(uv, seed, time); }
        case 16u: { return frost_crust(uv, seed, time); }
        case 17u: { return orbit_stars(centred, seed, time); }
        case 18u: { return hearts(centred, seed, time); }
        case 19u: { return swirl(centred, seed, time); }
        case 20u: { return chains(centred, seed, time); }
        case 21u: { return runes(centred, seed, time); }
        case 22u: { return veil(centred); }
        case 23u: { return hush(centred, time); }
        case 24u: { return heartbeat(centred, time); }
        case 25u: { return halo(centred, time); }
        case 26u: { return streaks(uv, seed, time); }
        case 27u: { return sigil(centred, seed, time); }
        case 28u: { // contact shadow: darkens only
            return vec3f(0.0, 0.0, pow(clamp(1.0 - d, 0.0, 1.0), 1.4) * 0.6);
        }
        case 31u: { return ward(centred, time); }
        case 33u: { return blood(uv, seed, time); }
        default: { // a dust mote, twinkling slowly
            let twinkle = 0.6 + 0.4 * sin(time * 1.3 + seed * 40.0);
            let cover = squared(clamp(1.0 - d, 0.0, 1.0)) * twinkle;
            return vec3f(cover, cover * 0.5, 0.0);
        }
    }
}

@fragment fn fs_piece(input: PieceOut) -> @location(0) vec4f {
    let family = stage.families[u32(input.look.x + 0.5)];
    let kind = u32(input.look.y + 0.5);
    if (kind >= 12u && kind < 40u) {
        let shape = status_mask(kind, input.uv, input.look.w, stage.eye.w);
        let cover = clamp(shape.x, 0.0, 2.0) * input.strength;
        let heat = clamp(shape.y, 0.0, 1.5);
        let colour = mix(family.edge.rgb, family.core.rgb, clamp(heat, 0.0, 1.0))
            * (1.0 + max(heat - 1.0, 0.0));
        return vec4f(colour * cover, clamp(shape.z * input.strength, 0.0, 0.9));
    }
    let shape = mask(kind, input.uv, input.look.z, stage.eye.w, input.look.w);
    let shader = u32(family.core.w + 0.5);
    let look = pattern(shader, input.uv, input.world, shape.y, input.look.w, stage.eye.w);
    // The crisp masks (and a trail) keep their lines: the family's pattern shades them without
    // cutting them. A smear, sparks and grit keep their own look: the pattern only grains them.
    let crisp = kind >= 40u || kind == 3u;
    let clean = kind == 40u || kind >= 50u;
    let grain = select(0.55 + 0.45 * clamp(look.x, 0.0, 1.0), 0.8 + 0.2 * clamp(look.x, 0.0, 1.0), clean);
    let texture = select(look.x, grain, crisp);
    let cover = clamp(shape.x * texture, 0.0, 2.0) * input.strength;
    let heat = clamp(select(look.y, max(look.y, shape.y), crisp), 0.0, 1.5);
    var colour = mix(family.edge.rgb, family.core.rgb, clamp(heat, 0.0, 1.0))
        * (1.0 + max(heat - 1.0, 0.0));
    // A neutral family's (steel's) sparks burn warm and its grit is earthen; a coloured family's
    // keep its own colour (a flame blade's sparks are fire).
    if (kind >= 50u) {
        let hottest = max(family.core.r, max(family.core.g, family.core.b));
        let coolest = min(family.core.r, min(family.core.g, family.core.b));
        let neutral = 1.0 - smoothstep(0.08, 0.3, (hottest - coolest) / max(hottest, 1e-3));
        let own = select(DUST * (0.6 + heat), SPARK * (0.5 + 0.5 * heat), kind == 50u);
        colour = mix(colour, own, neutral);
    }
    // Smoke and shadow cover what is behind; the glow adds to it. Smoke (49) and grit (51)
    // always darken.
    let smoke = kind == 49u || kind == 51u;
    let darkening = select(look.z * family.edge.w, max(look.z, 0.6) * max(family.edge.w, 0.55), smoke);
    let shadow = clamp(shape.x * darkening, 0.0, 0.9) * input.strength;
    return vec4f(colour * cover * select(1.0, 0.45, smoke), shadow);
}

// ---- missiles

struct SolidOut {
    @builtin(position) position: vec4f,
    @location(0) colour: vec4f,
    @location(1) now: vec4f,
    @location(2) before: vec4f,
};

struct Drawn {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};

@vertex fn vs_solid(
    @location(0) position: vec3f,
    @location(1) colour: vec4f,
    @location(2) previous: vec3f,
) -> SolidOut {
    var out: SolidOut;
    out.position = stage.view_projection * vec4f(toward_eye(position, PIECE_TOWARD_EYE_M), 1.0);
    out.now = out.position;
    out.before = stage.previous * vec4f(toward_eye(previous, PIECE_TOWARD_EYE_M), 1.0);
    out.colour = colour;
    return out;
}

@fragment fn fs_solid(input: SolidOut) -> Drawn {
    var out: Drawn;
    out.colour = input.colour;
    out.velocity = velocity(input.now, input.before);
    return out;
}

// ---- figure sprites

struct SpriteOut {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) layer: u32,
    @location(2) tint: vec4f,
    @location(3) now: vec4f,
    @location(4) before: vec4f,
    // the flash's family, then the looks' fade, shimmer and grey (`status::PictureLook`)
    @location(5) @interpolate(flat) looks: vec4f,
    // 1 for a stand-in silhouette (drawn dark with a rim light), else 0
    @location(6) @interpolate(flat) stand_in: f32,
};

// A stand-in's layer is its picture's layer plus this (`sprites::STAND_IN_LAYER_FLAG`).
const STAND_IN_LAYER_FLAG: u32 = 1024u;
// How far, in picture widths, the rim light looks for the silhouette's edge.
const RIM_REACH: f32 = 0.007;

@vertex fn vs_sprite(
    @location(0) position: vec3f,
    @location(1) uv: vec2f,
    @location(2) layer: f32,
    @location(3) tint: vec4f,
    @location(4) previous: vec3f,
    @location(5) looks: vec4f,
) -> SpriteOut {
    var out: SpriteOut;
    out.position = stage.view_projection * vec4f(toward_eye(position, FIGURE_TOWARD_EYE_M), 1.0);
    out.now = out.position;
    out.before = stage.previous * vec4f(toward_eye(previous, FIGURE_TOWARD_EYE_M), 1.0);
    out.uv = uv;
    let raw_layer = u32(layer + 0.5);
    out.layer = raw_layer % STAND_IN_LAYER_FLAG;
    out.stand_in = select(0.0, 1.0, raw_layer >= STAND_IN_LAYER_FLAG);
    out.tint = tint;
    out.looks = looks;
    return out;
}

@fragment fn fs_sprite(input: SpriteOut) -> Drawn {
    let time = stage.eye.w;
    let shimmer = input.looks.z;
    // A shimmering figure wavers like heat haze.
    let waver = vec2f(
        sin(input.uv.y * 38.0 + time * 6.0) * 0.007,
        sin(input.uv.x * 31.0 + time * 4.3) * 0.004,
    ) * shimmer;
    let texel = textureSample(sprite_art, sprite_sampler, input.uv + waver, input.layer);
    if (texel.a < 0.45) {
        discard;
    }
    // A faded figure is dithered away, a fixed pattern on the screen, so it stays solid in depth.
    let fade = input.looks.y;
    if (fade < 0.999 && hash2(floor(input.position.xy * 0.5)) > fade) {
        discard;
    }
    var out: Drawn;
    var base = texel.rgb * input.tint.rgb;
    if (input.stand_in > 0.5) {
        // A stand-in is a near-black fill with a hint of its side's colour, edged by a bright rim
        // light found where the picture's alpha drops away within a short reach.
        let uv = input.uv + waver;
        let reach = vec2f(RIM_REACH, RIM_REACH * 0.75);
        var open = 1.0;
        for (var tap = 0u; tap < 8u; tap = tap + 1u) {
            let angle = f32(tap) * 0.785398;
            let around = textureSampleLevel(
                sprite_art, sprite_sampler, uv + vec2f(cos(angle), sin(angle)) * reach, input.layer, 0.0,
            ).a;
            open = min(open, around);
        }
        let edge = 1.0 - smoothstep(0.2, 0.9, open);
        let glint = 0.88 + 0.12 * sin(input.uv.y * 20.0 - time * 3.0);
        base = input.tint.rgb * (0.03 + 0.05 * texel.rgb) + input.tint.rgb * 1.5 * edge * glint;
    }
    let grey = dot(base, vec3f(0.2126, 0.7152, 0.0722));
    base = mix(base, vec3f(grey), clamp(input.looks.w, 0.0, 1.0));
    if (input.stand_in < 0.5) {
        base += vec3f(0.25, 0.3, 0.45) * shimmer * (0.5 + 0.5 * sin(input.uv.y * 20.0 - time * 3.0)) * 0.3;
    }
    // A hit flashes the figure in its blow's colour, toward white at its height, brighter than the
    // scene so the tone map keeps it.
    let family = stage.families[u32(input.looks.x + 0.5)];
    let hottest = max(max(family.core.r, family.core.g), max(family.core.b, 1e-3));
    let flash = mix(family.core.rgb / hottest * 2.4, vec3f(2.4, 2.3, 2.2), input.tint.a * 0.5);
    let lit = mix(base, flash, input.tint.a);
    out.colour = vec4f(lit, 1.0);
    out.velocity = velocity(input.now, input.before);
    return out;
}
