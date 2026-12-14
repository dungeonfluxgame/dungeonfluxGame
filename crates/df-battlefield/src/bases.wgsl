// The ground under each figure (`bases`): per instance, a pool of curling smoke with slow mist
// rings on the floor (vertices 0-5) and a low wisp rising at the feet, an upright quad turned to
// the eye (vertices 6-11). Procedural noise only; no textures, so no sampling rule applies.

struct Camera {
    view_projection: mat4x4<f32>,
    // the eye, then how far toward it each vertex is drawn
    eye: vec4f,
    previous: mat4x4<f32>,
    size: vec4f,
};
@group(0) @binding(0) var<uniform> camera: Camera;

const TAU: f32 = 6.2831853;
// The pool sits this far over the floor, in metres.
const FLOOR_LIFT_M: f32 = 0.02;
// The wisp's width and height as shares of the pool's radius.
const WISP_WIDTH_SHARE: f32 = 0.45;
const WISP_HEIGHT_SHARE: f32 = 0.9;
// How dense the wisp gets beside the pool.
const WISP_SHARE: f32 = 0.6;
// A mist ring rises out of the middle every this many seconds; this many fit across the radius.
const RING_LOOP_S: f32 = 7.0;
const RINGS_ACROSS: f32 = 1.8;
// The smoke turns once in about this many seconds.
const TURN_S: f32 = 90.0;
// The acting figure's base: this much denser, breathing this much more over this many seconds.
const ACTING_GAIN: f32 = 0.4;
const ACTING_PULSE: f32 = 0.2;
const PULSE_S: f32 = 2.6;

struct BaseOut {
    @builtin(position) position: vec4f,
    // the pool: -1 to 1 across the floor; the wisp: -1 to 1 across, then 0 to 1 up
    @location(0) local: vec2f,
    @location(1) tint: vec4f,
    // its clock (s), acting (0 to 1), drained to grey (0 to 1), and 1 on the wisp
    @location(2) look: vec4f,
};

@vertex fn vs_base(
    @builtin(vertex_index) index: u32,
    @location(0) centre_radius: vec4f,
    @location(1) tint: vec4f,
    @location(2) look: vec3f,
) -> BaseOut {
    var corners = array<vec2f, 6>(
        vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0), vec2f(1.0, 1.0), vec2f(-1.0, 1.0),
    );
    let corner = corners[index % 6u];
    let is_wisp = index >= 6u;
    let centre = centre_radius.xyz;
    let radius = centre_radius.w;
    var out: BaseOut;
    var position = centre + vec3f(corner.x * radius, FLOOR_LIFT_M, corner.y * radius);
    out.local = corner;
    if (is_wisp) {
        // Upright, turned about the vertical to face the eye.
        let toward = camera.eye.xz - centre.xz;
        let facing = select(vec2f(0.0, 1.0), toward / max(length(toward), 1e-3), length(toward) > 1e-3);
        let right = vec2f(facing.y, -facing.x) * corner.x * radius * WISP_WIDTH_SHARE;
        let up = corner.y * 0.5 + 0.5;
        position = centre + vec3f(right.x, FLOOR_LIFT_M + up * radius * WISP_HEIGHT_SHARE, right.y);
        out.local = vec2f(corner.x, up);
    }
    let delta = camera.eye.xyz - position;
    let nearer = position + delta * (camera.eye.w / max(length(delta), 1e-5));
    out.position = camera.view_projection * vec4f(nearer, 1.0);
    out.tint = tint;
    out.look = vec4f(look, select(0.0, 1.0, is_wisp));
    return out;
}

// 0 to 1 for each whole cell, from its integer coordinates, so it stays exact far from the origin.
fn hash(cell: vec2f) -> f32 {
    let bits = bitcast<vec2u>(vec2i(cell));
    var mixed = (bits.x * 1597334677u) ^ (bits.y * 3812015801u);
    mixed = (mixed ^ (mixed >> 16u)) * 2246822519u;
    mixed = mixed ^ (mixed >> 13u);
    return f32(mixed) / 4294967295.0;
}

fn value_noise(point: vec2f) -> f32 {
    let cell = floor(point);
    let inside = fract(point);
    let eased = inside * inside * (3.0 - 2.0 * inside);
    let bottom = mix(hash(cell), hash(cell + vec2f(1.0, 0.0)), eased.x);
    let top = mix(hash(cell + vec2f(0.0, 1.0)), hash(cell + vec2f(1.0, 1.0)), eased.x);
    return mix(bottom, top, eased.y);
}

// Soft smoke: three octaves, each turned against the last, 0 to 1.
fn smoke(point: vec2f) -> f32 {
    var total = 0.0;
    var amplitude = 0.5;
    var at = point;
    for (var octave = 0; octave < 3; octave++) {
        total += amplitude * value_noise(at);
        at = mat2x2f(1.6, 1.2, -1.2, 1.6) * at;
        amplitude *= 0.5;
    }
    return total / 0.875;
}

// The pool's density at `local` (-1 to 1): smoke curling slowly round the middle, its inside
// faster than its rim, and mist rings drifting out, fading to nothing at the radius.
fn pool(local: vec2f, clock: f32, fallen: f32) -> f32 {
    let reach = length(local);
    let falloff = pow(1.0 - smoothstep(0.15, 1.0, reach), 1.5);
    let turn = fract(clock / TURN_S) * TAU + (1.0 - reach) * 1.3;
    let swirled = mat2x2f(cos(turn), sin(turn), -sin(turn), cos(turn)) * local;
    let drift = vec2f(sin(clock * 0.05), cos(clock * 0.04)) * 0.6;
    let wisps = smoke(swirled * 2.3 + drift + vec2f(clock * 0.03, 0.0));
    let wave = sin(TAU * (reach * RINGS_ACROSS - fract(clock / RING_LOOP_S)) + wisps * 2.0);
    let rings = pow(0.5 + 0.5 * wave, 4.0) * smoothstep(0.05, 0.35, reach) * (1.0 - 0.8 * fallen);
    return falloff * (0.55 * wisps + 0.45 * rings * (0.5 + wisps));
}

// The wisp's density at `local` (-1 to 1 across, 0 to 1 up): a soft column that leans and curls
// as it rises, thinning to nothing at its top.
fn wisp(local: vec2f, clock: f32) -> f32 {
    let up = local.y;
    let sway = sin(up * 3.2 - clock * 0.45) * 0.22 * up + sin(clock * 0.17) * 0.08;
    let across = abs(local.x - sway) / (0.5 + 0.4 * up);
    let column = 1.0 - smoothstep(0.0, 1.0, across);
    let grain = smoke(vec2f(local.x * 1.6, up * 2.2 - clock * 0.22));
    let rise = smoothstep(0.0, 0.15, up) * pow(max(1.0 - up, 0.0), 1.6);
    let feather = 1.0 - smoothstep(0.67, 1.0, abs(local.x));
    return column * grain * rise * WISP_SHARE * feather;
}

// Filled by the side tint supplied by BaseLooks. On the acting figure
// two slowly opposing slivers catch the light outside the standing ring.
fn line(delta: f32, width: f32, pixel: f32) -> f32 {
    let variance = width * width + 0.24 * pixel * pixel;
    return exp(-delta * delta / variance) * width * inverseSqrt(variance);
}

@fragment fn fs_base(input: BaseOut) -> @location(0) vec4f {
    let clock = input.look.x;
    let acting = input.look.y;
    let fallen = input.look.z;
    let radius = length(input.local);
    let pixel = fwidth(radius);
    var trim = 0.0;
    var density: f32;
    if (input.look.w > 0.5) {
        density = wisp(input.local, clock);
    } else {
        density = 0.80 * pool(input.local, clock, fallen);
        let axis = vec2f(cos(clock * 0.51), sin(clock * 0.51));
        let arc = abs(dot(input.local, axis)) / max(radius, 1e-4);
        let highlight = smoothstep(0.58, 0.94, arc);
        let rim = line(radius - 0.805, 0.026, pixel);
        let outer = line(radius - 0.903, 0.016, pixel) * highlight;
        let halo = line(radius - 0.81, 0.091, pixel);
        trim = (rim * (0.95 + acting * 0.36 * highlight) + 0.22 * halo + acting * outer)
            * (1.0 - smoothstep(0.925, 1.0, radius)) * (1.0 - fallen);
    }
    let pulse = 1.0 + acting * (ACTING_GAIN + ACTING_PULSE * sin(fract(clock / PULSE_S) * TAU));
    let alpha = clamp(input.tint.a * (density + trim) * pulse, 0.0, 0.78);
    let colour = input.tint.rgb * (0.85 + 0.3 * density + 0.52 * trim) * (1.0 + 0.2 * acting);
    return vec4f(colour, alpha);
}
