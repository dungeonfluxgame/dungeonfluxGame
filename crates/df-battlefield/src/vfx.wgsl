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
    families: array<Family, 16>,
};

@group(0) @binding(0) var<uniform> stage: Stage;
@group(0) @binding(1) var sprite_art: texture_2d_array<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;

// How far toward the eye pieces are drawn, so the floor scan never hides them (metres).
const DECAL_TOWARD_EYE_M: f32 = 0.25;
const PIECE_TOWARD_EYE_M: f32 = 0.1;
const FIGURE_TOWARD_EYE_M: f32 = 0.08;
const PI: f32 = 3.14159265;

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

// The shape a piece is cut to: x its cover (0 to 1), y its heat (how near its core).
fn mask(kind: u32, uv: vec2f, life: f32, time: f32) -> vec2f {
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
        case 3u: { // trail
            let cover = pow(clamp(1.0 - across, 0.0, 1.0), 2.0) * pow(max(uv.x, 0.0), 1.5);
            return vec2f(cover, uv.x * (1.0 - across));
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

@fragment fn fs_piece(input: PieceOut) -> @location(0) vec4f {
    let family = stage.families[u32(input.look.x + 0.5)];
    let shape = mask(u32(input.look.y + 0.5), input.uv, input.look.z, stage.eye.w);
    let shader = u32(family.core.w + 0.5);
    let look = pattern(shader, input.uv, input.world, shape.y, input.look.w, stage.eye.w);
    let cover = clamp(shape.x * look.x, 0.0, 2.0) * input.strength;
    let heat = clamp(look.y, 0.0, 1.5);
    let colour = mix(family.edge.rgb, family.core.rgb, clamp(heat, 0.0, 1.0))
        * (1.0 + max(heat - 1.0, 0.0));
    // Smoke and shadow cover what is behind; the glow adds to it.
    let shadow = clamp(shape.x * look.z * family.edge.w, 0.0, 0.9) * input.strength;
    return vec4f(colour * cover, shadow);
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
};

@vertex fn vs_sprite(
    @location(0) position: vec3f,
    @location(1) uv: vec2f,
    @location(2) layer: f32,
    @location(3) tint: vec4f,
    @location(4) previous: vec3f,
) -> SpriteOut {
    var out: SpriteOut;
    out.position = stage.view_projection * vec4f(toward_eye(position, FIGURE_TOWARD_EYE_M), 1.0);
    out.now = out.position;
    out.before = stage.previous * vec4f(toward_eye(previous, FIGURE_TOWARD_EYE_M), 1.0);
    out.uv = uv;
    out.layer = u32(layer + 0.5);
    out.tint = tint;
    return out;
}

@fragment fn fs_sprite(input: SpriteOut) -> Drawn {
    let texel = textureSample(sprite_art, sprite_sampler, input.uv, input.layer);
    if (texel.a < 0.45) {
        discard;
    }
    var out: Drawn;
    // A hit flashes the figure toward white, brighter than the scene so the tone map keeps it.
    let lit = mix(texel.rgb * input.tint.rgb, vec3f(2.2, 2.1, 2.0), input.tint.a);
    out.colour = vec4f(lit, 1.0);
    out.velocity = velocity(input.now, input.before);
    return out;
}
