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
    // view size in pixels, near and far clip distances in metres
    size: vec4f,
    families: array<Family, 32>,
};

@group(0) @binding(0) var<uniform> stage: Stage;
@group(0) @binding(1) var sprite_art: texture_2d_array<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;
@group(1) @binding(0) var scene_depth: texture_depth_2d;

// How far toward the eye pieces are drawn, so the floor scan never hides them (metres).
const DECAL_TOWARD_EYE_M: f32 = 0.25;
const PIECE_TOWARD_EYE_M: f32 = 0.1;
const FIGURE_TOWARD_EYE_M: f32 = 0.08;
const PI: f32 = 3.14159265;
// A hot spark's colour (linear, over 1 so it glows under the tone map) and dry grit's.
const SPARK: vec3f = vec3f(3.4, 1.75, 0.6);
const DUST: vec3f = vec3f(0.42, 0.36, 0.29);

fn direction(delta: vec3f) -> vec3f {
    return delta / max(length(delta), 1e-6);
}

fn toward_eye(position: vec3f, metres: f32) -> vec3f {
    return position + direction(stage.eye.xyz - position) * metres;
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

// Keep neighbouring cells bit-identical. A fractional floating-point hash
// may be reassociated differently at the top and bottom of the same seam.
fn hash_cell(cell: vec2i) -> f32 {
    let bits = bitcast<vec2u>(cell);
    var h = (bits.x * 1597334677u) ^ (bits.y * 3812015801u) ^ 0x9e3779b9u;
    h = (h ^ (h >> 16u)) * 2246822519u;
    h = (h ^ (h >> 13u)) * 3266489917u;
    return f32(h ^ (h >> 16u)) / 4294967296.0;
}

fn hash2(p: vec2f) -> f32 {
    return hash_cell(vec2i(round(p * 1024.0)));
}

fn noise(p: vec2f) -> f32 {
    let i = vec2i(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash_cell(i);
    let b = hash_cell(i + vec2i(1, 0));
    let c = hash_cell(i + vec2i(0, 1));
    let d = hash_cell(i + vec2i(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Screen-filtered stroke. Broaden subpixel lines but conserve their energy.
fn stroke(delta: f32, width: f32, pixel: f32) -> f32 {
    let spread = sqrt(width * width + 0.24 * pixel * pixel);
    return exp(-squared(delta / spread)) * (width / spread);
}

fn falloff(low: f32, high: f32, value: f32) -> f32 {
    return 1.0 - smoothstep(low, high, value);
}

fn polar_angle(y: f32, x: f32) -> f32 {
    return atan2(y, select(x, 1e-7, abs(x) + abs(y) < 1e-7));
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
    @location(3) @interpolate(flat) shutter: vec2f,
    @location(4) world: vec3f,
    @location(5) origin: vec3f,
    // radius, height, expansion mode, displacement along the eye ray
    @location(6) @interpolate(flat) extent: vec4f,
};

@vertex fn vs_piece(input: PieceIn) -> PieceOut {
    let to_eye = direction(stage.eye.xyz - input.position);
    var level_right = vec3f(to_eye.z, 0.0, -to_eye.x);
    if (length(level_right) < 1e-4) {
        level_right = vec3f(1.0, 0.0, 0.0);
    }
    level_right = normalize(level_right);
    var world = input.position;
    var uv = input.uv;
    var shutter = vec2f(0.0);
    let radius = abs(input.corner.x);
    var height = 0.0;
    let expand = u32(input.axis.w + 0.5);
    if (expand == 1u) {
        let up = cross(to_eye, level_right);
        world += level_right * input.corner.x + up * input.corner.y;
    } else if (expand == 4u) {
        // Expand to the union of the head at shutter open and close.
        // The displacement only includes motion of the spell through the
        // world. Camera motion is integrated once by the scene blur.
        let up = cross(to_eye, level_right);
        let diameter = max(abs(input.corner.x) * 2.0, 1e-5);
        shutter = vec2f(dot(input.axis.xyz, level_right), -dot(input.axis.xyz, up)) / diameter;
        let low = min(shutter, vec2f(0.0));
        uv = low + input.uv * (1.0 + abs(shutter));
        let offset = (uv - 0.5) * diameter;
        world += level_right * offset.x - up * offset.y;
    } else if (expand == 2u) {
        var side = cross(direction(input.axis.xyz), to_eye);
        if (length(side) < 1e-4) {
            side = level_right;
        }
        world += normalize(side) * input.corner.x;
    } else if (expand == 3u) {
        // Bound rising gas in a plane normal to the eye ray. Include the
        // projected radius of both caps, even for a straight-down shot.
        height = input.axis.y;
        let half_h = height * 0.5;
        let center = world + vec3f(0.0, half_h, 0.0);
        let view = direction(stage.eye.xyz - center);
        let up = cross(view, level_right);
        let depth = length(view.xz) * radius + abs(view.y) * half_h;
        let scale = min(4.0, 1.0 / max(0.25, 1.0 - depth / max(length(stage.eye.xyz - center), 1e-4)));
        let h = half_h * length(view.xz) + radius * abs(view.y);
        world = center + scale * (level_right * input.corner.x + up * h * (2.0 * uv.y - 1.0));
    }
    var out: PieceOut;
    out.world = world;
    out.origin = input.position;
    out.extent = vec4f(radius, height, input.axis.w, -dot(input.axis.xyz, to_eye));
    out.position = stage.view_projection * vec4f(world, 1.0);
    out.uv = uv;
    out.look = input.look;
    out.strength = input.strength;
    out.shutter = shutter;
    return out;
}

// ---- the crisp effect masks (40 and up): blows, strikes, chains, breath, smites and smoke.

// A tapering cut through the middle along `dir`, grown to `reach`.
fn cut_line(p: vec2f, dir: vec2f, reach: f32) -> f32 {
    let along = dot(p, dir);
    let off = abs(dot(p, vec2f(-dir.y, dir.x)));
    let taper = clamp(1.0 - abs(along) / max(reach, 1e-3), 0.0, 1.0);
    return falloff(0.0, 0.075 * taper + 0.012, off) * taper;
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
    let along = pow(max(uv.x, 0.0), 1.6) * falloff(0.95, 1.0, uv.x);
    let grain = noise(vec2f(uv.x * 16.0 + seed * 40.0, uv.y * 4.0));
    let keep = smoothstep(life * 1.15 - 0.1, life * 1.15 + 0.05, grain * 0.6 + uv.x * 0.4);
    let cover = (body * 0.4 + edge * 0.95) * along * keep;
    return vec2f(cover, edge * (0.35 + 0.65 * uv.x));
}

// A spark's streak along u: a hot head at u = 1 thinning to its tail.
fn spark_mask(uv: vec2f, px: vec2f) -> vec2f {
    let width = 0.5 * mix(0.35, 1.0, uv.x);
    let filtered = sqrt(width * width + 0.64 * px.y * px.y);
    let line = exp(-squared((uv.y * 2.0 - 1.0) / filtered)) * width / filtered;
    let along = pow(max(uv.x, 0.0), 1.2) * falloff(0.94, 1.0, uv.x);
    return vec2f(line * along * 1.5, 0.8 + 0.5 * line * uv.x);
}

// Two crossed cuts opening fast.
fn cut_mask(centred: vec2f, life: f32) -> vec2f {
    let reach = 0.95 * (0.46 + 0.54 * min(life * 6.5, 1.0));
    let first = cut_line(centred, vec2f(0.7071, 0.7071), reach);
    let second = cut_line(centred + vec2f(0.12, -0.05), vec2f(0.8, -0.6), reach * 0.8);
    let lines = max(first, second);
    let glow = 0.18 * squared(clamp(1.0 - length(centred), 0.0, 1.0));
    return vec2f(lines + glow, lines);
}

// A star of thin spikes round a hot point.
fn puncture_mask(centred: vec2f, seed: f32, life: f32) -> vec2f {
    let d = length(centred);
    let angle = polar_angle(centred.y, centred.x) + seed * 3.0;
    let spike = pow(abs(cos(angle * 4.0)), 36.0) + 0.6 * pow(abs(cos(angle * 4.0 + 0.39)), 60.0);
    let reach = 0.35 + 0.6 * min(life * 4.0, 1.0);
    let rays = spike * falloff(0.05, reach, d);
    let point = falloff(0.0, 0.2, d);
    return vec2f(rays + point, point + rays * 0.5);
}

// A shock ring crumpling outward with cracks inside it.
fn shock_mask(centred: vec2f, life: f32, px: vec2f) -> vec2f {
    let d = length(centred);
    let angle = polar_angle(centred.y, centred.x);
    let radius = 0.2 + 0.7 * life;
    let ring = exp(-squared((d - radius) / (0.05 + 0.1 * life))) * (1.0 - life * 0.6);
    // Sample the fracture in Cartesian space to avoid a seam at ±pi.
    let bend = noise(centred * 6.5) * 1.4;
    let foot = max(px.x,px.y);
    let aa = clamp(4.0 * foot / max(d,0.18),0.012,0.23);
    let crack = smoothstep(0.94 - aa,0.94 + aa, abs(sin(angle * 5.0 + bend)))
        * falloff(radius - foot,radius + max(foot,0.001),d)
        * smoothstep(0.05, 0.15, d) * falloff(0.02,0.09,foot);
    let core = falloff(0.0, 0.3, d) * (1.0 - life);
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
    let lower = falloff(-gum + fang - 0.02, -gum + fang + 0.02, y) * step(-gum, y);
    let gums = exp(-squared((y - gum - 0.05) / 0.05)) + exp(-squared((y + gum + 0.05) / 0.05));
    let span = falloff(0.7, 0.95, abs(x));
    let fangs = (upper + lower) * span;
    return vec2f(fangs + gums * span * 0.6, fangs * 0.8);
}

// A continuous discharge, pinned at both ends. Forks grow from the
// main channel instead of redrawing a new independent bolt every frame.
fn chain_mask(uv: vec2f, seed: f32, time: f32, px: vec2f) -> vec2f {
    let u = uv.x;
    let phase = seed * 29.0 + time * 4.7;
    let pinned = 4.0 * u * (1.0 - u);
    let jag = fbm(vec2f(8.0 * u + seed * 12.0, phase));
    let spine = 0.5 + (jag - 0.44) * 0.72 * pinned;
    let width = px.y + 0.95 * px.x;
    let bolt = stroke(uv.y - spine, 0.029, width);
    let glow = stroke(uv.y - spine, 0.115, width);
    let side = select(-1.0, 1.0, fract(seed * 5.1) > 0.5);
    let gap = side * smoothstep(0.22, 0.68, u) * (0.10 + 0.19 * noise(vec2f(u * 16.0, phase)));
    let fork = stroke(uv.y - spine - gap, 0.018, width)
        * smoothstep(0.22, 0.34, u) * falloff(0.48, 0.83, u);
    let fade = falloff(0.39, 0.50, abs(uv.y - 0.5));
    let pulse = 0.92 + 0.08 * sin(u * 11.0 - time * 18.0 + seed);
    return vec2f((bolt + 0.59 * fork + 0.31 * glow) * fade * pulse, bolt + 0.72 * fork);
}

// A breath billowing outward from its source (u out, v across), hottest at the mouth.
fn breath_mask(uv: vec2f, seed: f32, time: f32) -> vec2f {
    let q = vec2f(uv.x * 3.0 - time * 1.6, uv.y * 2.5) + vec2f(seed * 7.0, seed * 3.0);
    let billow = fbm(q) * 0.7 + fbm(q * 2.3 + vec2f(-time, 0.0)) * 0.4;
    let body = smoothstep(0.32, 0.72, billow);
    let sides = smoothstep(0.0, 0.25, uv.y) * falloff(0.75, 1.0, uv.y);
    let ends = smoothstep(0.0, 0.12, uv.x) * falloff(0.8, 1.0, uv.x);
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
    let top = falloff(0.55, 1.0, uv.y);
    return vec2f((shaft + core + falling * 0.6) * (0.7 + 0.6 * strike) * top, core + strike * middle);
}

// A pair of fine concentric inscriptions and six slowly turning lozenges.
// World-space quads can be almost edge-on, so filter all the way to the horizon.
fn seal(p: vec2f, d: f32, seed: f32, time: f32, px: f32) -> vec2f {
    let angle = polar_angle(p.y, p.x) + seed * 1.7;
    let gate = angle + time * 0.19;
    let rays = abs(sin(3.0 * gate));
    let node = rays * 0.26 + abs(d - 0.80) * 0.82;
    let gem = stroke(node - 0.075, 0.012, px) + 0.75 * stroke(node, 0.027, px);
    let rim = stroke(d - 0.915, 0.012, px) * (0.49 + 0.49 * smoothstep(0.17, 0.28, rays));
    let inner = stroke(d - 0.69, 0.011, px) * smoothstep(0.19, 0.35, rays);
    let segment = smoothstep(0.08, 0.31, sin(6.0 * angle - time * 0.61));
    let inlay = stroke(d - 0.795, 0.009, px) * segment * smoothstep(0.37, 0.58, rays);
    let glow = 0.105 * stroke(d - 0.80, 0.131, px);
    let lines = rim + 0.72 * inner + gem + 0.7 * inlay;
    return vec2f((lines + glow) * falloff(0.94, 1.0, d), 0.21 + 0.47 * lines + 0.29 * gem);
}

// The shape a piece is cut to: x its cover (0 to 1), y its heat (how near its core).
fn mask(kind: u32, uv: vec2f, life: f32, time: f32, seed: f32, px: vec2f) -> vec2f {
    let centred = uv * 2.0 - 1.0;
    let d = length(centred);
    let across = abs(uv.y * 2.0 - 1.0);
    switch kind {
        case 0u: { // projectile, flare and impact
            let point = stroke(d, 0.16, px.y);
            let glow = 0.54 * exp(-squared(d / 0.46));
            let wave = stroke(d - 0.18 - 0.72 * life, 0.033, length(px))
                * life * (1.0 - life);
            return vec2f((point + glow + wave) * falloff(0.80, 1.0, d), point + glow + wave);
        }
        case 1u: { // shock front with a thin trailing rim and a decaying wake
            let pixel = length(px);
            let front = stroke(d - 0.84, 0.025, pixel);
            let wake = stroke(d - 0.77, 0.105, pixel);
            let echo = stroke(d - 0.70 + 0.11 * life, 0.013, pixel);
            let pressure = (1.0 - life) * 0.21 * exp(-squared(d / 0.62));
            return vec2f((front + wake * 0.28 + 0.48 * echo + pressure) * falloff(0.94, 1.0, d), front + 0.36 * echo);
        }
        case 2u: { // beam
            let ends = smoothstep(0.0, 0.03, uv.x) * falloff(0.97, 1.0, uv.x);
            let line = stroke(across, 0.132, 2.0 * px.y);
            let wake = exp(-squared(across / 0.47));
            let flow = 0.86 + 0.14 * sin(uv.x * 16.0 - time * 12.0);
            return vec2f((0.9 * line + 0.43 * wake) * flow * ends, line);
        }
        case 3u: { // trail: tapering to a point at its tail, a hot line down its middle
            let side = across / mix(0.18, 1.0, uv.x);
            let body = squared(clamp(1.0 - side, 0.0, 1.0));
            let core = exp(-squared(side / 0.3));
            let along = pow(max(uv.x, 0.0), 1.3) * falloff(0.96, 1.0, uv.x);
            return vec2f((body * 0.7 + core * 0.5) * along, core * uv.x);
        }
        case 4u: { // fill
            let edge = max(abs(centred.x), abs(centred.y));
            return vec2f(0.35 + 0.65 * smoothstep(0.75, 1.0, edge), edge);
        }
        case 5u: { // fan
            let sides = smoothstep(0.0, 0.12, uv.y) * falloff(0.88, 1.0, uv.y);
            let cover = sides * falloff(0.85, 1.0, uv.x) * (0.5 + 0.5 * uv.x);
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
        case 9u: { return seal(centred, d, seed, time, length(px) * 1.4); }
        case 40u: { return swing_mask(uv, life, seed); }
        case 41u: { return cut_mask(centred, life); }
        case 42u: { return puncture_mask(centred, seed, life); }
        case 43u: { return shock_mask(centred, life, px); }
        case 45u: { return jaws_mask(centred, life); }
        case 46u: { return chain_mask(uv, seed, time, px); }
        case 47u: { return breath_mask(uv, seed, time); }
        case 48u: { return smite_mask(uv, life, seed, time); }
        case 50u: { return spark_mask(uv, px); }
        case 52u: {
            // Counter-rotating filigree, with fine ticks dropping out at distance.
            let w = length(px);
            let a = polar_angle(centred.y, centred.x) + seed * TAU + time * 0.66;
            let edge = stroke(d - 0.85, 0.011, w) + 0.64 * stroke(d - 0.91, 0.007, w);
            let scallop = stroke(d - 0.56 - 0.16 * cos(6.0 * a), 0.012, w);
            let petals = stroke(d - 0.55 + 0.16 * cos(6.0 * a), 0.009, w);
            let ticks = stroke(sin(24.0 * (a - time)), 0.28, 24.0 * w)
                      * stroke(d - 0.77, 0.046, w) * falloff(0.016, 0.085, w);
            let gems = stroke(sin(6.0 * a), 0.19, 6.0 * w) * stroke(d - 0.85, 0.076, w);
            return vec2f((edge + scallop + petals + ticks + gems) * falloff(0.93, 1.0, d),
                         0.24 + 0.52 * gems + 0.32 * scallop);
        }
        case 53u: {
            let w = length(px);
            let p = abs(centred);
            let rays = stroke(p.y, 0.010, w) * falloff(0.0, 1.0, p.x)
                     + stroke(p.x, 0.014, w) * falloff(0.0, 0.68, p.y)
                     + 0.56 * stroke(p.x - p.y, 0.015, w) * falloff(0.0, 0.49, d);
            let ember = stroke(d, 0.108, w);
            return vec2f((1.47 * rays + ember + 0.34 * exp(-5.2 * d)) * falloff(0.84, 1.0, d),
                          0.15 + 0.92 * ember + 0.44 * rays);
        }
        case 56u: {
            // A tapered, faceted ice splinter, with a lit ridge along one face.
            let q = vec2f(centred.x,centred.y);
            let facet = abs(q.x) + abs(q.y) * 1.13;
            let rim = stroke(facet-0.88,0.065,length(px));
            let face = falloff(0.81,1.0,facet);
            let glint = stroke(q.y - q.x*0.09,0.06,px.y);
            return vec2f(face*0.78+rim*0.73,0.08 + 0.34*step(q.y,0.0)+0.55*glint+0.37*rim);
        }
        case 57u: {
            let n = noise(vec2f(uv.x*29.0-time*16.0,uv.y*5.0+seed*33.0));
            let stream = centred.y + (n - 0.5)*0.23;
            let core = stroke(stream,0.068,length(px));
            let veil = stroke(stream,0.39,px.y);
            let filaments = stroke(abs(stream)-0.13-n*0.32,0.046,px.y);
            return vec2f((core+veil*(0.28+n*0.35)+filaments*0.64)*falloff(0.77,1.0,across),
                          core*0.85+filaments*0.27);
        }
        case 58u: {
            let a = polar_angle(centred.y,centred.x);
            let fracture = sin(a*11.0+seed*4.0)*0.07 + sin(a*27.0)*0.04;
            let edge = d + fracture*life;
            let rim = stroke(edge-0.76,0.038,length(px));
            let echo = stroke(edge-0.58,0.015,length(px));
            return vec2f((rim+0.54*echo+0.3*stroke(edge-0.68,0.17,px.y))*falloff(0.89,1.0,d),rim*0.55);
        }
        case 54u: {
            let w = length(px);
            let a = polar_angle(centred.y, centred.x) + seed * TAU;
            let ripple = sin(7.0*a + life*5.0) + 0.46 * sin(17.0*a - life*8.0);
            let delta = d - 0.74 - ripple * (0.025 + 0.054 * life);
            let rim = stroke(delta, 0.016, w);
            let mist = stroke(delta + 0.078, 0.106, w);
            let spokes = pow(abs(cos(11.0*a + ripple)), 8.0) * falloff(0.15, 0.85, d);
            return vec2f((rim + 0.31 * mist + spokes * (1.0-life)) * falloff(0.82, 0.99, d),
                         0.11 + rim * 0.47 + spokes * 0.53);
        }
        default: { // wall
            let cover = (1.0 - uv.y * 0.8) * smoothstep(0.0, 0.05, uv.x)
                * falloff(0.95, 1.0, uv.x);
            return vec2f(cover, 1.0 - uv.y);
        }
    }
}

// A small moving point with two soft rays. Both fade before crossing the
// cell boundary, even where several cells project to one screen pixel.
fn motes(at: vec2f, pixel: f32) -> f32 {
    let cell = floor(at);
    let h = hash2(cell);
    let q = fract(at) - 0.5 - (vec2f(h, fract(h * 11.3)) - 0.5) * 0.39;
    let d = length(q);
    let rays = stroke(min(abs(q.x), abs(q.y)), 0.021, pixel);
    return (stroke(d, 0.093, pixel) + 0.51 * rays) * falloff(0.07, 0.30, d) * smoothstep(0.25, 0.7, h);
}

// Rising spell particles (Rise and the sustained spell). The upright mask
// shapes the element itself, not a rectangle of coloured noise.
fn rising(shader: u32, uv: vec2f, seed: f32, time: f32, px: vec2f) -> vec3f {
    let x = uv.x * 2.0 - 1.0;
    let y = uv.y;
    let envelope = smoothstep(0.0, 0.055, y) * falloff(0.66, 1.0, y) * falloff(0.66, 1.0, abs(x));
    let t = time + seed * 19.0;
    let curl = 0.31 * sin(y * 5.7 - t * 2.2) + 0.12 * sin(y * 10.0 - t * 2.9);
    let along = x - curl * (0.22 + y);
    let pixel = 2.0 * px.x + px.y;
    var light = 0.0;
    var heat = 0.0;
    var shade = 0.0;
    switch shader {
        case 0u: { // A rolling column splits into tongues as the hot gas lifts.
            let gas = fbm(vec2f(2.5 * along + seed * 7.0, 3.1 * y - t * 2.0));
            let fuel = 1.03 - abs(along) * 1.04 - y + (gas - 0.47) * 1.56;
            let fire = smoothstep(0.02, 0.44, fuel);
            let ember = motes(vec2f(uv.x * 4.0 + seed, y * 5.0 - t * 2.8), length(px) * 4.5);
            light = 0.14 * smoothstep(-0.3, 0.08, fuel) + 0.72 * fire + ember;
            heat = smoothstep(0.18, 1.0, fuel) + ember;
            shade = 0.39 * fire;
        }
        case 1u: { // Clear blue crystal, with a slower secondary shard.
            let tilt = (seed - 0.5) * 0.84;
            let q = x - tilt * y;
            let edge = max(abs(q) + y * 0.49 - 0.40, abs(q) * 0.40 - y - 0.025);
            let facet = falloff(-0.025, 0.025 + 0.5 * pixel, edge);
            let ridge = stroke(edge, 0.025, pixel) + stroke(q, 0.015, pixel) * facet;
            let glint = stroke(y - 0.47 - q * 0.45 - 0.4 * sin(t * 1.7), 0.046, px.y) * facet;
            let flakes = motes(vec2f(uv.x * 3.5, y * 4.0 + t * 0.65), length(px) * 4.0);
            light = facet * (0.27 + 0.20 * smoothstep(-0.02, 0.02, q)) + 0.58 * ridge + 0.39 * glint + flakes;
            heat = 0.15 * facet + 0.65 * ridge + glint + flakes;
            shade = 0.30 * facet;
        }
        case 6u, 5u: { // Dark winding vapour rimmed in violet or venom.
            let cloud = fbm(vec2f(along * 1.8, y * 3.7 - t));
            let rim = abs(along + (cloud - 0.42) * 0.74) - (0.56 - y * 0.58);
            let edge = stroke(rim, 0.071, pixel);
            let body = falloff(-0.25, 0.13, rim) * smoothstep(0.16, 0.56, cloud);
            light = edge * 0.73 + body * select(0.15, 0.62, shader == 5u);
            heat = edge * 0.68 + body * 0.26;
            shade = body * 1.45 + edge * 0.6;
        }
        default: {
            let path = x - curl;
            let width = select(0.043, 0.093, shader == 10u);
            let thread = stroke(path, width, pixel);
            let veil = stroke(path, 0.36, pixel);
            let stars = motes(vec2f(uv.x * 2.7 + seed, y * 4.1 - t * 1.28), length(px) * 3.7);
            light = 0.22 * veil + 0.49 * thread + stars;
            heat = 0.48 * thread + stars;
            if shader == 11u {
                let lozenge = abs(x) * 0.55 + abs(y - 0.44 - 0.21 * sin(t * 1.8));
                let jewel = stroke(lozenge - 0.13, 0.016, length(px));
                light += jewel * 0.71;
                heat += jewel;
            } else if shader == 7u {
                light += 0.59 * stroke(x, 0.074, pixel);
            } else if shader == 3u {
                light *= 0.28 + 0.92 * squared(0.5 + 0.5 * cos(y * 22.0 - t * 6.0));
            }
        }
    }
    return vec3f(light * envelope, heat, shade * envelope);
}

// Family pattern across all gameplay shapes. x filters the light, y is
// colour temperature, z is the proportion of smoke or occluding shadow.
fn pattern(shader: u32, uv: vec2f, heat: f32, seed: f32, time: f32, px: vec2f) -> vec3f {
    let p = uv * 4.0 + vec2f(seed * 31.0, seed * 17.0);
    let centred = uv * 2.0 - 1.0;
    let d = length(centred);
    let pixel = length(px);
    switch shader {
        case 0u: {
            let bend = noise(p * 0.85 - vec2f(0.0, time * 1.1));
            let gas = fbm(p + vec2f(bend * 1.6, -time * 2.15));
            let flame = smoothstep(0.24, 0.80, gas + 0.30 * heat);
            return vec3f(0.16 + 0.86 * flame, 0.16 * flame + 0.72 * heat * flame, (1.0 - flame) * 0.54);
        }
        case 1u: { // Prismatic, six-sided facets with a glint sliding across them.
            let q = abs(centred);
            let facet = max(q.x, dot(q, vec2f(0.5, 0.866)));
            let seam = stroke(abs(q.y - q.x * 0.577), 0.028, pixel)
                + stroke(q.x, 0.018, pixel);
            let glint = stroke(facet + centred.x * 0.62 - 0.48 - 0.37 * sin(time * 2.6 + seed), 0.044, pixel);
            return vec3f(0.56 + seam * 0.31 + 0.42 * glint, heat * 0.51 + seam * 0.23 + glint, 0.1);
        }
        case 2u: { // Individual arcs, separated by deep blue coronas.
            let bend = fbm(vec2f(d * 5.6, time * 4.6 + seed * 19.0)) - 0.44;
            let angle = polar_angle(centred.y, centred.x);
            let delta = sin(3.0 * angle + seed * 4.0 + bend * 4.8) * d;
            let fork = stroke(delta, 0.063, pixel * 4.0);
            let corona = stroke(delta, 0.24, pixel * 4.0);
            let point = exp(-squared(d / 0.13));
            return vec3f(0.10 + 0.8 * fork + 0.20 * corona + point, 0.68 * fork + point, 0.0);
        }
        case 3u: {
            let rings = squared(0.5 + 0.5 * sin(d * 18.0 - time * 8.0));
            return vec3f(0.35 + 0.65 * rings, rings * heat, 0.15);
        }
        case 4u: {
            let at = p * 1.5 + vec2f(0.0, -time * 0.4);
            let pop = 0.5 + 0.5 * sin(time * 5.0 + hash2(floor(at)) * 6.28);
            let bubble = stroke(length(fract(at) - 0.5) - 0.27, 0.09, pixel * 6.0) * pop;
            let drip = smoothstep(0.5, 1.0, fbm(vec2f(uv.x * 9.0, uv.y * 2.0 - time * 1.5)));
            return vec3f(0.45 + bubble + drip * 0.5, bubble * 0.8 + heat * 0.3, 0.25);
        }
        case 5u: {
            let n = fbm(p * 0.8 + vec2f(time * 0.35, time * 0.2));
            let cloud = smoothstep(0.25, 0.75, n);
            return vec3f(cloud, cloud * 0.4, cloud * 0.55);
        }
        case 6u: {
            let q = p + vec2f(0.66 * sin(p.y + time * 2.3), -time * 0.84);
            let n = fbm(q);
            let vein = stroke(n - 0.45, 0.077, 1.6 * pixel);
            return vec3f(0.12 + 0.82 * vein, 0.80 * vein * heat, 0.65 + 0.53 * n);
        }
        case 7u: {
            let angle = polar_angle(centred.y, centred.x);
            let rays = pow(0.5 + 0.5 * sin(angle * 9.0 + time * 1.8 + seed * 6.0), 6.0);
            return vec3f(0.55 + rays * 0.6 + heat * 0.4, heat + rays * 0.4, 0.0);
        }
        case 8u: {
            let q = p * 2.0;
            let hex = abs(fract(q + vec2f(q.y * 0.5, 0.0)) - 0.5);
            let lattice = smoothstep(0.42, 0.5, max(hex.x, hex.y));
            let sheen = smoothstep(0.85, 1.0, sin((uv.x + uv.y) * 6.0 - time * 4.0));
            return vec3f(0.45 + lattice * 0.6 + sheen * 0.5, heat * 0.7 + sheen, 0.05);
        }
        case 9u: {
            let ripples = 0.5 + 0.5 * sin(d * 28.0 - time * 7.0 + fbm(p) * 3.0);
            return vec3f(0.35 + ripples * 0.65, ripples * heat, 0.1);
        }
        case 10u: { // A petal-shaped aureole and rising pollen.
            let petals = sin(polar_angle(centred.y, centred.x) * 3.0 - time * 0.84);
            let petal = stroke(d - 0.51 - 0.14 * petals, 0.070, pixel * 2.0);
            let pollen = motes(p + vec2f(0.0, -time * 0.76), pixel * 4.0);
            return vec3f(0.61 + 0.41 * petal + pollen, heat * 0.7 + petal * 0.3 + pollen, 0.0);
        }
        case 11u: {
            let angle = seed * 5.0 + time * 0.53;
            let q = abs(mat2x2f(cos(angle), sin(angle), -sin(angle), cos(angle)) * centred);
            let star = stroke(q.x * q.y, 0.012, pixel * d);
            let prism = stroke(q.x + q.y - 0.51, 0.031, pixel * 2.0);
            return vec3f(0.37 + star * 0.62 + prism * 0.63, star * heat + prism * 0.50, 0.0);
        }
        default: {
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
    let drop = falloff(0.35, 1.0, length(offset * vec2f(1.0, pointed)));
    let trail = falloff(0.0, 0.14, abs(uv.x - x) * columns) * step(y, uv.y) * step(uv.y, top)
        * 0.35 * (1.0 - phase);
    let body = smoothstep(0.12, 0.32, uv.x) * falloff(0.68, 0.88, uv.x);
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
    let drop = falloff(0.45, 1.0, length(offset * vec2f(1.0, pointed)));
    let thread = falloff(0.0, 0.16, abs(uv.x - x) * columns) * step(y, uv.y) * step(uv.y, top)
        * 0.3;
    let sheen = falloff(0.0, 0.4, length(offset - vec2f(-0.3, -0.25))) * drop;
    let fade = smoothstep(0.0, 0.1, phase) * falloff(0.82, 1.0, phase);
    let body = smoothstep(0.25, 0.4, uv.x) * falloff(0.6, 0.75, uv.x);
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

// Ice shards crusting the feet and flakes drifting down (v up).
fn frost_crust(uv: vec2f, seed: f32, time: f32) -> vec3f {
    let shards = 11.0;
    let at = uv.x * shards + seed * 3.0;
    let tall = 0.12 + 0.2 * hash2(vec2f(floor(at), seed));
    let spike = tall * (1.0 - abs(fract(at) - 0.5) * 2.0);
    let sides = smoothstep(0.02, 0.2, uv.x) * falloff(0.8, 0.98, uv.x);
    let crust = falloff(0.0, 0.015, uv.y - spike) * sides;
    let facet = 0.55 + 0.45 * hash2(floor(uv * vec2f(22.0, 30.0)));
    let cell = vec2f(uv.x * 6.0, uv.y * 7.0 + time * 0.35);
    let j = hash2(floor(cell) + vec2f(seed * 5.0, 2.0));
    let flake = falloff(0.0, 0.1, length(fract(cell) - 0.5 - (vec2f(j, fract(j * 3.7)) - 0.5) * 0.5))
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
        let spin = polar_angle(q.y, q.x) + time * 3.0;
        let points = 0.42 * (0.55 + 0.45 * cos(5.0 * spin));
        let shape = falloff(0.0, 0.08, length(q) - points);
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
        let r = x * x + y * y - 1.0;
        let field = r * r * r - x * x * y * y * y;
        let shape = falloff(-0.06, 0.03, field);
        cover = max(cover, shape * sin(phase * PI));
    }
    return vec3f(cover, cover * 0.7, 0.0);
}

// A dizzy spiral over the head.
fn swirl(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let d = length(centred * vec2f(1.0, 1.8));
    let angle = polar_angle(centred.y * 1.8, centred.x);
    let arms = pow(0.5 + 0.5 * sin(angle * 2.0 - d * 13.0 + time * 4.5 + seed * 6.0), 5.0);
    let cover = arms * falloff(0.7, 1.0, d) * smoothstep(0.08, 0.25, d);
    return vec3f(cover, cover * 0.6, 0.0);
}

// A ring of chain links on the floor, turning slowly.
fn chains(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let d = length(centred);
    let links = 16.0;
    let around = (polar_angle(centred.y, centred.x) + time * 0.18 + seed) / TAU * links;
    let link = floor(around);
    let along = fract(around) - 0.5;
    let across = (d - 0.8) / (TAU * 0.8 / links);
    var shape = 0.0;
    if (fract(link * 0.5) < 0.25) {
        let e = length(vec2f(along / 0.5, across / 0.3));
        shape = falloff(0.06, 0.22, abs(e - 0.72));
    } else {
        shape = falloff(0.03, 0.09, abs(across)) * falloff(0.38, 0.55, abs(along));
    }
    let glint = pow(0.5 + 0.5 * sin(around * 0.7 - time * 2.0), 12.0);
    return vec3f(shape * (0.75 + glint), shape * (0.3 + glint), shape * 0.45);
}

// A ring of runes spinning.
fn runes(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let d = length(centred);
    let rims = ring_at(d, 0.95, 0.02) + ring_at(d, 0.66, 0.02) * 0.7;
    let around = (polar_angle(centred.y, centred.x) + time * 0.6) / TAU * 12.0;
    let cell = floor(around);
    let local = vec2f(fract(around), (d - 0.69) / 0.24);
    let g = hash2(vec2f(cell, seed * 7.0 + 3.0));
    let inside = step(0.18, local.x) * step(local.x, 0.82) * step(0.15, local.y) * step(local.y, 0.85);
    let upright_stroke = falloff(0.0, 0.09, abs(local.x - 0.5)) * step(0.25, g);
    let level_stroke = falloff(0.0, 0.09, abs(local.y - 0.25 - 0.5 * fract(g * 7.0)))
        * step(0.4, fract(g * 3.0));
    let slant = falloff(0.0, 0.09, abs(local.x - local.y)) * step(0.5, fract(g * 13.0));
    let glyph = max(max(upright_stroke, level_stroke), slant) * inside;
    let cover = rims * 0.6 + glyph;
    return vec3f(cover, glyph * 0.8 + rims * 0.3, 0.0);
}

// A dark band over the eyes.
fn veil(centred: vec2f) -> vec3f {
    let band = falloff(0.18, 0.32, abs(centred.y)) * falloff(0.7, 1.0, abs(centred.x));
    let edge = band * smoothstep(0.1, 0.3, abs(centred.y));
    return vec3f(edge * 0.4, 0.1, band * 0.85);
}

// Sound rings at the ears, struck through.
fn hush(centred: vec2f, time: f32) -> vec3f {
    let d = length(centred);
    let ears = smoothstep(0.2, 0.6, abs(centred.x) - abs(centred.y) * 0.6);
    let phase = fract(time * 0.7);
    let arcs = (ring_at(d, 0.55, 0.05) + ring_at(d, 0.8, 0.05) * (1.0 - phase)) * ears * 0.7;
    let slash = falloff(0.02, 0.08, abs(centred.y + centred.x * 0.7)) * falloff(0.8, 0.95, d);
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
    let angle = polar_angle(centred.y * 3.2, centred.x);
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
    let line = falloff(0.0, 0.3, behind) * step(0.0, behind)
        * falloff(0.15, 0.5, abs(fract(uv.y * rows) - 0.5) * 2.0) * step(0.45, h);
    let height = smoothstep(0.05, 0.2, uv.y) * falloff(0.8, 1.0, uv.y);
    let cover = line * height;
    return vec3f(cover, cover * 0.8, 0.0);
}

// A crosshair turning slowly over the head, breathing.
fn sigil(centred: vec2f, seed: f32, time: f32) -> vec3f {
    let breath = 1.0 + 0.08 * sin(time * 3.0 + seed * 6.0);
    let p = centred * breath;
    let d = length(p);
    let angle = polar_angle(p.y, p.x) + time * 0.8;
    let rim = ring_at(d, 0.62, 0.06);
    let ticks = step(0.86, fract(angle / TAU * 4.0 + 0.07)) * falloff(0.8, 0.95, d) * step(0.35, d);
    let middle = falloff(0.06, 0.14, d);
    let cover = max(max(rim, ticks), middle);
    return vec3f(cover, cover * 0.7, cover * 0.2);
}

// A shimmering shell with a sheen passing over it.
fn ward(centred: vec2f, time: f32) -> vec3f {
    let d = length(centred);
    let shell = smoothstep(0.7, 0.98, d) * falloff(0.97, 1.0, d);
    let q = centred * 5.0;
    let cells = abs(fract(q + vec2f(q.y * 0.5, 0.0)) - 0.5);
    let lattice = smoothstep(0.4, 0.5, max(cells.x, cells.y)) * step(d, 0.98) * 0.25;
    let sheen = smoothstep(0.85, 1.0, sin((centred.x + centred.y) * 3.0 - time * 2.0)) * step(d, 0.98);
    // Fresnel rim only. The hands and silhouette must still read through the ward.
    let edge = smoothstep(0.60, 0.96, d);
    let cover = shell * 0.34 + edge * (lattice * 0.25 + sheen * 0.08);
    return vec3f(cover, shell * 0.18 + edge * sheen * 0.06, 0.0);
}

fn status_mask(kind: u32, uv: vec2f, seed: f32, time: f32) -> vec3f {
    let centred = uv * 2.0 - 1.0;
    let d = length(centred);
    switch kind {
        case 12u: { return drips(uv, seed, time); }
        case 13u: { return pulse_ring(d, seed, time); }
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

// Keep a little local opacity in the brightest strokes so their colour
// survives over pale stone. Compress peaks above 1.4 smoothly into ~2.5-3.2
// linear HDR so stacked spell particles never clip a flat single-channel plateau.
fn luminous(light: vec3f, opacity: f32) -> vec4f {
    let peak = max(light.r, max(light.g, light.b));
    let scale = 1.0 / (1.0 + 0.35 * max(peak - 1.4, 0.0));
    return vec4f(light * scale, clamp(opacity, 0.0, 0.86));
}

// Trilinear density in emitter space. Adjacent z slices use the same
// integer lattice when they meet, so a camera swing reveals a stable field.
fn vapour(p: vec3f) -> f32 {
    let a = p.xy + vec2f(37.0, 113.0) * floor(p.z);
    return mix(noise(a), noise(a + vec2f(37.0, 113.0)), smoothstep(0.0, 1.0, fract(p.z)));
}

// Clip the camera ray to the side and both caps of the emitter before
// integrating. Scene depth trims the far end even inside the volume.
fn cylinder(eye: vec3f, ray: vec3f, radius: f32, height: f32, scene: f32) -> vec2f {
    var near = 0.0;
    var far = scene;
    let a = dot(ray.xz, ray.xz);
    let c = dot(eye.xz, eye.xz) - radius * radius;
    if a > 1e-8 {
        let b = dot(eye.xz, ray.xz);
        let disc = b * b - a * c;
        if disc <= 0.0 { return vec2f(0.0); }
        let delta = sqrt(disc);
        near = max(near, (-b - delta) / a);
        far = min(far, (-b + delta) / a);
    } else if c > 0.0 { return vec2f(0.0); }
    if abs(ray.y) > 1e-5 {
        let cap = (vec2f(0.0, height) - eye.y) / ray.y;
        near = max(near, min(cap.x, cap.y));
        far = min(far, max(cap.x, cap.y));
    } else if eye.y < 0.0 || eye.y > height { return vec2f(0.0); }
    return vec2f(near, far);
}

// Rising gas wraps a body. Keep a cooler hollow down the middle so
// boots and costume remain visible. Opacity is per metre of optical path.
fn plume(input: PieceOut, family: Family, kind: u32, ray: vec3f, hit: vec2f, px: vec2f) -> vec4f {
    let eye = stage.eye.xyz - input.origin;
    let radius = max(input.extent.x, 1e-4);
    let height = max(input.extent.y, 1e-4);
    let fire = kind == 15u;
    let dust = kind == 51u;
    let life = clamp(input.look.z, 0.0, 1.0);
    let time = stage.eye.w * select(0.72, 2.68, fire);
    let seed = input.look.w;
    let step_count = select(6u, 12u, fire && max(px.x,px.y) < 0.019);
    let dt = (hit.y - hit.x) / f32(step_count);
    let optical_step = dt / radius * input.strength;
    let inv = 1.0 / vec3f(radius, height, radius);
    let start = (eye + ray * (hit.x + 0.5 * dt)) * inv;
    let stride = ray * dt * inv;
    var result = vec4f(0.0);
    for (var i = 0u; i < step_count; i++) {
        let q = start + f32(i) * stride;
        let h = q.y;
        let r = length(q.xz);
        let envelope = smoothstep(0.0, 0.085, h) * falloff(0.48, 1.0, h) * falloff(0.69, 0.99, r);
        let flow = q * vec3f(3.18, 3.8, 3.18) + vec3f(seed * 13.0, -time, seed * 8.0);
        let swell = vapour(flow);
        let curls = vapour(flow * 2.32 + vec3f(swell * 1.6, -time * 0.28, -swell * 2.1));
        let texture = swell * 0.68 + curls * 0.32;
        var extinction = 0.0;
        var colour = family.edge.rgb;
        if fire {
            let ring = abs(r - 0.55 + 0.22 * (curls - 0.5) + 0.15 * h);
            let filament = noise(q.xz * 9.8 + vec2f(h * 2.6 - time * 0.42, swell * 2.8));
            let fuel = 0.31 - ring - 0.55 * h + (texture - 0.49) * 1.44 + (filament - 0.5) * 0.29;
            let flame = smoothstep(-0.075, 0.22, fuel);
            let heat = smoothstep(0.06, 0.51, fuel);
            // The small hottest filaments carry the highlight. Broad red
            // haze stays transparent, including where the far side shows.
            // Break up the column before the cylinder boundary and
            // leave the boots visible through the near side of the fire.
            let curl_radius = r + (curls - 0.5) * 0.32 + h * 0.16;
            let fringe = falloff(0.49, 0.94, curl_radius);
            let hollow = smoothstep(0.12, 0.40, r);
            // Behind the bearer keep the rim bright. On the near side
            // let the planted foot and the contact shadow read through.
            let near_side = smoothstep(-0.16, 0.24, -dot(q.xz, ray.xz));
            let clear_boot = near_side * (1.0 - smoothstep(0.17, 0.46, h));
            extinction = 0.78 * flame * envelope * fringe * hollow * (1.0 - 0.76 * clear_boot);
            let rim = family.edge.rgb * 0.59;
            let core = mix(family.core.rgb, vec3f(3.4, 1.13, 0.09), 0.27);
            colour = mix(rim, core, heat * heat);
            // The low-intensity persistent rage aura shares the flame
            // volume with burning. Show only small amber tongues on its
            // perimeter, keeping the legs free of the blood palette.
            if input.strength < 0.5 {
                extinction *= smoothstep(0.06, 0.35, fuel) * (1.0 - 0.78 * near_side);
                colour = mix(vec3f(0.74, 0.16, 0.012), vec3f(3.6, 1.56, 0.18), heat);
            }
        } else if dust {
            let d = length(vec3f(q.x, h * 2.0 - 0.71 - life * 0.25, q.z));
            let shape = falloff(0.28, 0.96, d / (0.45 + 0.55 * sqrt(life)) + 0.57 * (texture - 0.5));
            extinction = envelope * shape * (1.0 - life) * 0.97;
            colour = DUST * (0.38 + 0.53 * h + 0.28 * texture);
        } else {
            let wisp = kind == 14u;
            let curl = smoothstep(0.36, 0.76, texture) * falloff(0.37 + h * 0.38, 0.97, r);
            extinction = envelope * curl * select(1.65, 0.98, wisp);
            colour = mix(family.edge.rgb, family.core.rgb, 0.47 * texture) * select(0.28, 0.81, wisp);
        }
        let alpha = (1.0 - result.a) * (1.0 - exp(-extinction * optical_step));
        result += vec4f(colour, 1.0) * alpha;
    }
    return luminous(result.rgb, result.a);
}

// The ray through a glowing sphere or a tubular trail has a shorter
// chord at its edges. Integrate a parabolic density profile over just
// the part in front of the first opaque surface. Its CDF is smoothstep.
fn path_weight(side2: f32, radius: f32, clearance: f32) -> f32 {
    let chord = sqrt(max(0.0, 1.0 - side2));
    let half = max(0.0001, radius * chord);
    return smoothstep(-half, half, clearance) * chord;
}

@fragment fn fs_piece(input: PieceOut) -> @location(0) vec4f {
    let px = fwidth(input.uv);
    let family = stage.families[u32(input.look.x + 0.5)];
    let kind = u32(input.look.y + 0.5);
    let delta = input.world - stage.eye.xyz;
    let range = max(length(delta), 1e-5);
    let ray = delta / range;
    let near = stage.size.z;
    let far = stage.size.w;
    let depth = textureLoad(scene_depth, vec2i(input.position.xy), 0);
    let linear = near * far / (near + (1.0 - depth) * (far - near));
    let scene = linear * input.position.w * range;
    let mode = u32(input.extent.z + 0.5);
    let radius = max(input.extent.x, 1e-4);
    let clearance = scene - range;
    let span = length(input.shutter);
    var strength = input.strength;
    var sample_uv = input.uv;
    let local = input.uv * 2.0 - 1.0;
    if mode == 0u {
        // Surface runes, contact shadows and tactical tiles retain a
        // narrow depth bias across the discontinuous scan.
        strength *= smoothstep(-DECAL_TOWARD_EYE_M, 0.0, clearance);
    } else if mode == 2u {
        strength *= path_weight(local.y * local.y, radius, clearance);
    } else if mode == 3u {
        let eye = stage.eye.xyz - input.origin;
        let height = max(input.extent.y, 1e-4);
        let hit = cylinder(eye, ray, radius, height, scene);
        if hit.y <= hit.x { return vec4f(0.0); }
        if kind == 14u || kind == 15u || kind == 49u || kind == 51u {
            return plume(input, family, kind, ray, hit, px);
        }
        // Shafts, motes and crusts use the visible chord and its midpoint
        // in object space. Near a cap the path shortens naturally.
        let mid = eye + ray * ((hit.x + hit.y) * 0.5);
        let along = length(mid.xz) / radius;
        let side = select(-1.0, 1.0, mid.x * eye.z >= mid.z * eye.x);
        sample_uv = clamp(vec2f(0.5 + 0.5 * along * side, mid.y / height), vec2f(0.0), vec2f(1.0));
        strength *= min(1.0, (hit.y - hit.x) / (2.0 * radius)) * falloff(0.79, 1.0, along);
    } else if span < 0.001 {
        let nearest = dot(input.origin - stage.eye.xyz, ray);
        let offset = (input.origin - stage.eye.xyz) - ray * nearest;
        let r2 = dot(offset, offset) / (radius * radius);
        strength *= path_weight(r2, radius, scene - nearest);
    }
    if strength < 0.0001 { return vec4f(0.0); }
    if (kind >= 12u && kind < 40u) {
        let shape = status_mask(kind, sample_uv, input.look.w, stage.eye.w);
        let cover = clamp(shape.x, 0.0, 2.0) * strength;
        let heat = clamp(shape.y, 0.0, 1.5);
        let colour = mix(family.edge.rgb, family.core.rgb, clamp(heat, 0.0, 1.0))
            * (1.0 + max(heat - 1.0, 0.0));
        return vec4f(colour * cover, clamp(shape.z * strength, 0.0, 0.9));
    }
    let shader = u32(family.core.w + 0.5);
    let seed = input.look.w;
    let time = stage.eye.w;
    if kind == 10u {
        let rise = rising(shader, sample_uv, seed, time, px);
        let tint = mix(family.edge.rgb, family.core.rgb, clamp(rise.y, 0.0, 1.0));
        let opacity = (rise.z * family.edge.w + rise.x * 0.33) * strength;
        return luminous(tint * rise.x * strength, opacity);
    }
    let life = clamp(input.look.z, 0.0, 1.0);
    if span < 0.001 {
        // Let the lens pass through foreground flame and smoke without
        // magnifying a ribbon segment into a translucent screen-sized panel.
        // Fragment position.w is reciprocal clip depth (metres in this view).
        let plume = kind == 59u || kind == 55u || kind == 62u || kind == 65u;
        let visibility = select(1.0, 1.0 - smoothstep(0.18,0.43,input.position.w), plume);
        return shade_piece(kind, shader, family, sample_uv, life, seed, time, px, strength * visibility);
    }
    // Integrate premultiplied light AND coverage, never background pixels.
    // Adaptive midpoint samples, with sub-stride details prefiltered; even
    // a fast, tiny inscription turns into continuous light, not repetitions.
    let count = u32(clamp(ceil(span * 23.0), 2.0, 18.0));
    let step_uv = input.shutter / f32(count);
    let footprint = sqrt(px * px + step_uv * step_uv * 1.64);
    // A small, screen-stable stagger breaks up repeated thin rims. Keep
    // both shutter endpoints fixed and every sample inside its own stratum.
    let noise_at_pixel = fract(52.982 * fract(dot(floor(input.position.xy), vec2f(0.06711, 0.00584))));
    let jitter = (noise_at_pixel - 0.5) * 0.86 * smoothstep(0.08, 0.55, span);
    var integrated = vec4f(0.0);
    for (var i = 0u; i < count; i++) {
        let uv = input.uv - (f32(i) + 0.5 + jitter) * step_uv;
        // Disc and seal both feather to zero before the radial boundary.
        if dot(uv - 0.5, uv - 0.5) < 0.25 {
            let stride = (f32(i) + 0.5 + jitter) / f32(count);
            let q = uv * 2.0 - 1.0;
            let attenuation = path_weight(dot(q, q), radius, clearance - stride * input.extent.w);
            integrated += shade_piece(kind, shader, family, uv, life, seed, time, footprint, strength * attenuation);
        }
    }
    return integrated / f32(count);
}

fn shade_piece(kind: u32, shader: u32, family: Family, uv: vec2f, life: f32, seed: f32,
    time: f32, px: vec2f, strength: f32) -> vec4f {
    // Combustion is evaluated in flow coordinates. A tongue, its smoke
    // and its white-hot sheet move in the same warped velocity field.
    if kind == 55u || kind == 59u || kind == 62u || kind == 65u {
        let stream = kind == 59u;
        let q = uv*2.0-1.0;
        let w = select(uv.y,uv.x,stream);
        let v = select(q.x,q.y,stream);
        let phase = vec2f(time*3.65+seed*11.0,seed*37.0);
        let p = vec2f(w*select(2.6,6.8,stream),v*2.4);
        let eddy = fbm(p*0.71 + phase*0.72) - 0.44;
        let drift = vec2f(eddy*2.8,eddy*2.9 + 0.49*sin(w*13.0+time*5.0));
        let swirl = fbm(p+drift+phase);
        let detail = noise(p*vec2f(2.7,4.2)+drift*4.1+phase*3.2);
        let curl = noise(p*vec2f(6.0,8.0)+drift*3.3+phase*4.4);
        let lacuna = swirl*0.59+detail*0.26+curl*0.15;
        let boundary = abs(v+0.42*eddy);
        let limits = smoothstep(0.0,0.095,w)*falloff(0.89,1.0,w)*falloff(0.74,0.99,abs(v));
        let rim = select(0.55-length(vec2f(q.x*0.93,q.y-0.08))*0.78,
                           0.04+0.61*w-boundary-0.22*(1.0-w),stream);
        let front = rim+1.43*(lacuna-0.47)+0.23*eddy;
        let burn = smoothstep(-0.015,0.12,front);
        let mist = smoothstep(-0.28,0.10,front);
        if kind == 62u {
            let smoke = limits*strength*mist*(0.25+swirl);
            return vec4f(vec3f(0.047,0.028,0.022)*smoke,smoke*0.62);
        }
        let edge = smoothstep(-0.16,0.18,front);
        let hot = smoothstep(0.05,0.68,front+0.30*(lacuna-0.44));
        let sheets = stroke(front-0.18,0.048,length(px));
        let peak = smoothstep(0.51,0.87,front+0.26*detail);
        var flame = mix(vec3f(0.07,0.006,0.001),vec3f(1.64,0.084,0.003),edge);
        flame = mix(flame,vec3f(3.55,1.38,0.034),hot);
        flame += vec3f(1.7,1.56,0.78)*peak + vec3f(0.67,0.18,0.002)*sheets;
        let broken = smoothstep(-0.025,0.11,front + 0.72*(curl-0.5) + 0.62*(swirl-0.5));
        if kind == 65u {
            let flamelet = strength * limits * burn * broken * (1.0 - life*life);
            let coals = mix(flame,vec3f(1.82,0.096,0.004),smoothstep(0.09,0.71,life));
            return luminous(coals*flamelet,0.48*flamelet);
        }
        let fuel = strength*limits*select(1.0,smoothstep(0.02,0.76,w)*(0.08+0.92*broken),stream);
        flame += vec3f(0.87,1.04,0.28)*hot*hot;
        let veil = 0.06*mist+0.79*burn;
        return luminous(flame*fuel*(0.12*mist+0.88*burn),fuel*veil);
    }
    if kind == 69u {
        // One expanding sheet under the lifted tongues. Advect in the
        // radial direction so eddies stay coherent across the entire blast.
        let q = uv*2.0-1.0;
        let d = length(q);
        if d > 1.0 { return vec4f(0.0); }
        let dir = q/max(0.12,d);
        let phase = vec2f(17.3,31.9)*seed;
        let flow = q*4.1 - dir*life*1.7 + phase;
        let warp = fbm(flow) - 0.46;
        let folds = fbm(flow*2.7 + vec2f(5.0,-3.8)*warp - dir*life*4.2);
        let lace = noise(flow*8.1 + dir*(folds*5.8-life*12.0));
        let rim = d + 0.37*warp + 0.16*(folds-0.5);
        let heat = 0.42 + warp + 0.69*(folds-0.45) + 0.37*(lace-0.5);
        let cover = falloff(0.70,0.91,rim)*falloff(0.88,1.0,d);
        let sheet = smoothstep(0.03,0.48,heat-0.43*life);
        let crest = stroke(rim-0.69,0.084,length(px))*smoothstep(0.16,0.56,heat);
        let fuel = strength*cover*(0.16+0.70*sheet+0.47*crest);
        let hot = smoothstep(0.37,0.84,heat + 0.12*crest - life*0.29);
        let light = mix(vec3f(0.58,0.024,0.002),vec3f(3.5,1.27,0.092),hot);
        return luminous(light*fuel,0.64*fuel);
    }
    if kind == 68u {
        let q = uv*2.0-1.0;
        let d = length(q);
        let flicker = noise(q*5.7 + vec2f(seed*31.0,time*3.1));
        let ragged = d + (flicker-0.5)*0.19;
        let spill = strength*falloff(0.18,0.99,d)*falloff(0.62,1.0,ragged);
        let glow = mix(vec3f(0.65,0.064,0.006),vec3f(1.63,0.55,0.071),
                       falloff(0.0,0.68,ragged));
        return luminous(glow*spill*(0.83+0.34*flicker),0.09*spill);
    }
    if kind == 67u {
        // A hot front with a ragged, optically dense orange envelope.
        // Keep it legible on a sunlit field even when the wake is blurred.
        let q = uv*2.0-1.0;
        let whirl = noise(q*3.9+vec2f(seed*71.0,time*6.5));
        let d = length(q)+0.28*(whirl-0.5);
        let shell = falloff(0.38,0.79,d)*falloff(0.77,0.98,length(q));
        let core = falloff(0.11,0.44,d);
        let light = mix(vec3f(1.84,0.127,0.001),vec3f(5.3,3.93,1.07),core);
        let hot = strength*shell;
        return luminous(light*hot,min(0.96,hot*1.28));
    }
    if kind == 60u {
        // Single conductive core, blue ionisation sheath and wide violet spill.
        let d = abs(uv.y*2.0-1.0);
        let width = max(0.001,px.y*2.0);
        let channel = stroke(d,0.105,width);
        let ion = stroke(d,0.235,width);
        let halo = stroke(d,0.56,width)*falloff(0.75,1.0,d);
        // Compress the sheath separately so the centre can expose white.
        // The ionised air fades last. Do not leave a grey wire at low power.
        let live = strength*smoothstep(0.007,0.095,strength);
        let shell = luminous((vec3f(0.025,0.28,2.75)*ion
                  + vec3f(0.038,0.04,0.82)*halo)*live,(0.88*ion+0.38*halo)*live);
        let core = channel*live*smoothstep(0.09,0.58,live);
        return vec4f(shell.rgb+vec3f(6.6,8.1,8.5)*core,min(0.92,shell.a+core));
    }
    if kind == 66u {
        let q = uv*2.0-1.0;
        let pool = exp(-dot(q,q)*4.7)*falloff(0.68,1.0,length(q))*strength;
        return vec4f(vec3f(0.08,0.23,0.95)*pool,pool*0.28);
    }
    if kind == 70u {
        // The sphere has already been clipped to the visible chord.
        // Concentrate the hot core nearest the metal and cool the fringe.
        let q = uv * 2.0 - 1.0;
        let r2 = dot(q, q);
        let hot = exp(-r2 * (98.0 + 92.0 * life));
        let halo = exp(-r2 * 6.2) * falloff(0.48, 1.0, r2);
        let light = vec3f(6.5, 4.05, 1.8) * hot + vec3f(1.6, 0.53, 0.095) * halo;
        return luminous(light * strength, (0.38 * hot + 0.07 * halo) * strength);
    }
    if kind == 64u {
        let d = length(uv*2.0-1.0);
        let grain = fbm(uv*14.0+vec2f(seed*13.0));
        let charred = d + 0.46*(grain-0.44);
        let ash = falloff(0.42,0.88,charred)*falloff(0.81,0.98,d);
        let flicker = noise(uv*27.0+vec2f(time*2.8,seed));
        let ember = smoothstep(0.56,0.84,grain)*flicker*falloff(0.03,0.39,life);
        return vec4f((vec3f(0.017,0.008,0.002)+vec3f(2.1,0.22,0.006)*ember)*ash*strength,0.39*ash*strength);
    }
    if kind == 63u {
        let d = length(uv*2.0-1.0);
        let intensity = exp(-d*d*5.8)*strength*falloff(0.82,1.0,d);
        return luminous(family.edge.rgb*intensity*0.31,0.055*intensity);
    }
    if kind == 61u {
        let ember = stroke(uv.y*2.0-1.0,0.42,px.y*2.0)*smoothstep(0.0,0.94,uv.x);
        return luminous(mix(vec3f(1.22,0.054,0.0),vec3f(4.0,1.62,0.09),uv.x)*ember*strength,ember*strength);
    }
    let shape = mask(kind, uv, life, time, seed, px);
    if kind >= 52u {
        let heat = clamp(shape.y, 0.0, 1.0);
        var tint = mix(family.edge.rgb, family.core.rgb, heat);
        let energy = shape.x * strength;
        if shader == 0u {
            tint = mix(vec3f(0.88,0.037,0.002),vec3f(2.9,1.12,0.09),heat*heat);
        } else if shader == 1u {
            tint = mix(vec3f(0.03,0.42,1.25),vec3f(0.55,1.50,1.80),heat);
            return luminous(tint * energy * (1.0 + 0.38 * heat), energy * 0.36);
        }
        return luminous(tint * energy * (1.25 + 0.62 * heat), energy * 0.43);
    }
    var look = vec3f(1.0, shape.y, 0.0);
    if kind != 46u && kind != 50u {
        look = pattern(shader, uv, shape.y, seed, time, px);
    }
    // The crisp masks (and a trail) keep their lines: the family's pattern shades them without
    // cutting them. A smear, sparks and grit keep their own look: the pattern only grains them.
    let crisp = kind >= 40u || kind == 3u || kind == 9u || kind == 1u;
    let clean = kind == 40u || kind >= 50u;
    let grain = select(0.55 + 0.45 * clamp(look.x, 0.0, 1.0), 0.8 + 0.2 * clamp(look.x, 0.0, 1.0), clean);
    let texture = select(look.x, grain, crisp);
    let cover = clamp(shape.x * texture, 0.0, 2.0) * strength;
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
    let darkening = look.z * family.edge.w;
    let shadow = clamp(shape.x * darkening, 0.0, 0.9) * strength;
    let emission = colour * cover;
    let opacity = max(shadow, cover * select(0.34, 0.58, shader == 6u));
    return luminous(emission, opacity);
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
        var outward = vec2f(0.0);
        for (var tap = 0u; tap < 8u; tap = tap + 1u) {
            let angle = f32(tap) * 0.785398;
            let around = textureSampleLevel(
                sprite_art, sprite_sampler, uv + vec2f(cos(angle), sin(angle)) * reach, input.layer, 0.0,
            ).a;
            open = min(open, around);
            outward += vec2f(cos(angle), sin(angle)) * (1.0 - around);
        }
        let edge = 1.0 - smoothstep(0.2, 0.9, open);
        // Reuse the silhouette taps to orient a softbox and cool bounce.
        // Keep the allegiance tint and a dark centre for fallback figures.
        let key = clamp(dot(outward,vec2f(-0.58,-0.81))*0.36,-1.0,1.0);
        let sweep = 1.0 - smoothstep(0.07,0.94,uv.y);
        let artwork = dot(texel.rgb,vec3f(0.2126,0.7152,0.0722));
        let fill = input.tint.rgb * (0.043 + 0.31 * artwork) * (0.42 + 0.76 * sweep);
        let rim = mix(vec3f(0.62,0.79,1.0), vec3f(1.0,0.9,0.72), 0.5 + 0.5*key);
        base = fill + edge * rim * (0.62 + 0.43*sweep + 0.38*key) * input.tint.rgb;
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
    let response = 0.05 + 0.16 * sqrt(clamp(dot(base, vec3f(0.2126,0.7152,0.0722)), 0.0, 1.0));
    let lit = base + flash * (input.tint.a * response);
    out.colour = vec4f(lit, 1.0);
    out.velocity = velocity(input.now, input.before);
    return out;
}
