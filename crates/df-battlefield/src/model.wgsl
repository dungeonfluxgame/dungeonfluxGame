// The battlefield's rigged figures (`model_stage.rs`), drawn after the figures' bases and before
// the effects, into the linear-light scene picture, its velocity and its depth. Each vertex is
// skinned by up to four joints; the joint matrices of this frame and of the last one are in the
// figure's storage buffer, so the motion blur sees the limbs move. Lit to sit in the scene: a sky
// and ground ambient, the key light (the bases' direction, `figures.rs`) with the model's own
// normal map and roughness, and a rim light in its side's colour so it reads against busy grass
// and stone. Dressed in its conditions' body looks (`status::BodyLook`) in body space, then
// greyed, tinted, flashed and faded as the sprites are (`vfx.wgsl`).
//
// Anti-aliased (`aa.rs`, planning/battle-models.md, "Anti-aliasing"): `fs_model` draws a figure
// one sample a pixel; with multisampling on, `fs_model_layer` shades it into the figures' own
// four-sample layer, hidden pixel by pixel by the scene's depth, `aa.wgsl` lays the resolved layer
// over the scene, and `fs_model_motion` writes its depth and velocity one sample a pixel. Either
// way the highlight may be widened where the surface turns faster than a pixel can show.

struct Camera {
    view_projection: mat4x4<f32>,
    previous: mat4x4<f32>,
    // the eye, then the clock in seconds
    eye: vec4f,
    // the view's width and height in pixels, then whether highlights are widened (`aa`)
    size: vec4f,
};

struct Figure {
    model: mat4x4<f32>,
    previous: mat4x4<f32>,
    // the tint, then how strongly it flashes
    tint: vec4f,
    // the flash's colour, then how much of it turns grey
    flash: vec4f,
    // how much of it shows, its joint count, how strongly its edges shimmer
    looks: vec4f,
    // where its feet are in its own space, then one over its height there
    frame: vec4f,
    // its rim light's colour, then its strength
    rim: vec4f,
    // its body looks (`BodyLook::ALL`'s order): each colour, then strength
    body: array<vec4f, 5>,
};

struct Out {
    @builtin(position) position: vec4f,
    // at a sample the triangle covers, so a multisampled edge never reads past its UV island
    @location(0) @interpolate(perspective, centroid) uv: vec2f,
    @location(1) normal: vec3f,
    @location(2) now: vec4f,
    @location(3) before: vec4f,
    @location(4) tangent: vec4f,
    @location(5) world: vec3f,
    // where on its body, in heights from its feet
    @location(6) body: vec3f,
};

struct Drawn {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var colour_map: texture_2d_array<f32>;
@group(1) @binding(1) var colour_sampler: sampler;
// the normal map, then the metallic-roughness picture, both linear
@group(1) @binding(2) var material_map: texture_2d_array<f32>;
@group(2) @binding(0) var<uniform> figure: Figure;
// this frame's joint matrices, then the last frame's
@group(2) @binding(1) var<storage, read> joints: array<mat4x4<f32>>;
// the scene's depth so far (splats, bases), which hides the figures' layer (`fs_model_layer`)
@group(3) @binding(0) var scene_depth: texture_depth_2d;

// The key light's direction, as the bases' (`figures::LIGHT`), and its warm colour.
const LIGHT: vec3f = vec3f(0.38, 0.84, 0.38);
const KEY: vec3f = vec3f(1.0, 0.95, 0.86);
// The ambient share (`figures::AMBIENT`), from a cool sky above and the warm ground below.
const AMBIENT: f32 = 0.42;
const SKY: vec3f = vec3f(1.04, 1.06, 1.12);
const GROUND: vec3f = vec3f(0.78, 0.7, 0.6);
// How strong the rim light is at a grazing edge, and how tight to the edge it stays.
const RIM: f32 = 0.55;
const RIM_TIGHTNESS: f32 = 4.0;
// How far toward the eye figures are drawn, so the floor scan never hides their feet (metres), as
// the sprites' (`FIGURE_TOWARD_EYE_M` in `vfx.wgsl`).
const TOWARD_EYE_M: f32 = 0.08;
// The body looks' slots.
const BLOOD: u32 = 0u;
const VEINS: u32 = 1u;
const EMBERS: u32 = 2u;
const FROST: u32 = 3u;
const SHIMMER: u32 = 4u;
// Specular anti-aliasing (`aa::widened_alpha2`): the share of a pixel a normal's change across it
// spreads over, and the most a highlight is widened, in alpha squared.
const NORMAL_SPREAD: f32 = 0.25;
const MOST_WIDENING: f32 = 0.18;

fn toward_eye(position: vec3f) -> vec3f {
    return position + normalize(camera.eye.xyz - position) * TOWARD_EYE_M;
}

fn skin(joint: vec4<u32>, weight: vec4f, first: u32) -> mat4x4<f32> {
    return joints[first + joint.x] * weight.x + joints[first + joint.y] * weight.y
        + joints[first + joint.z] * weight.z + joints[first + joint.w] * weight.w;
}

fn velocity(now: vec4f, before: vec4f) -> vec4f {
    let moved = (now.xy / now.w - before.xy / max(before.w, 1e-4)) * vec2f(0.5, -0.5)
        * camera.size.xy;
    return vec4f(moved, now.w, 0.0);
}

fn hash2(point: vec2f) -> f32 {
    return fract(sin(dot(point, vec2f(12.9898, 78.233))) * 43758.5453);
}

@vertex fn vs_model(
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(5) tangent: vec4f,
    @location(2) uv: vec2f,
    @location(3) joint: vec4<u32>,
    @location(4) weight: vec4f,
) -> Out {
    let count = u32(figure.looks.y + 0.5);
    let now = figure.model * skin(joint, weight, 0u);
    let before = figure.previous * skin(joint, weight, count);
    let world = (now * vec4f(position, 1.0)).xyz;
    let was = (before * vec4f(position, 1.0)).xyz;
    var out: Out;
    out.position = camera.view_projection * vec4f(toward_eye(world), 1.0);
    out.now = out.position;
    out.before = camera.previous * vec4f(toward_eye(was), 1.0);
    out.normal = (now * vec4f(normal, 0.0)).xyz;
    out.tangent = vec4f((now * vec4f(tangent.xyz, 0.0)).xyz, tangent.w);
    out.uv = uv;
    out.world = world;
    out.body = (position - figure.frame.xyz) * figure.frame.w;
    return out;
}

// The squared change of a vector across one pixel, from its changes to the right and down.
fn spread(across: vec3f, down: vec3f) -> f32 {
    return dot(across, across) + dot(down, down);
}

// The highlight's alpha squared widened by `change`, its normals' squared change across a pixel
// (`aa::widened_alpha2`).
fn widened_alpha2(alpha2: f32, change: f32) -> f32 {
    return min(alpha2 + min(2.0 * NORMAL_SPREAD * max(change, 0.0), MOST_WIDENING), 1.0);
}

fn hash3(point: vec3f) -> f32 {
    return fract(sin(dot(point, vec3f(127.1, 311.7, 74.7))) * 43758.5453);
}

// Smooth value noise, 0 to 1.
fn noise3(point: vec3f) -> f32 {
    let cell = floor(point);
    let along = fract(point);
    let eased = along * along * (3.0 - 2.0 * along);
    let corner = vec2f(0.0, 1.0);
    let low = mix(
        mix(hash3(cell), hash3(cell + corner.yxx), eased.x),
        mix(hash3(cell + corner.xyx), hash3(cell + corner.yyx), eased.x),
        eased.y,
    );
    let high = mix(
        mix(hash3(cell + corner.xxy), hash3(cell + corner.yxy), eased.x),
        mix(hash3(cell + corner.xyy), hash3(cell + corner.yyy), eased.x),
        eased.y,
    );
    return mix(low, high, eased.z);
}

// Its surface normal, bent by `mapped`, its normal map's direction at this fragment.
fn surface_normal(input: Out, front: bool, mapped: vec3f) -> vec3f {
    var normal = normalize(input.normal);
    var tangent = input.tangent.xyz - normal * dot(input.tangent.xyz, normal);
    if (!front) {
        normal = -normal;
    }
    if (dot(tangent, tangent) < 1e-8) {
        return normal;
    }
    tangent = normalize(tangent);
    let bitangent = cross(normal, tangent) * select(1.0, -1.0, input.tangent.w < 0.0);
    return normalize(tangent * mapped.x + bitangent * mapped.y + normal * mapped.z);
}

// What the body looks paint over `base`, at `body` (heights from its feet) facing `normal` (its
// outline's normal `outline`) seen from `view`, at `seconds`, and the light they give off.
struct Dressed {
    colour: vec3f,
    glow: vec3f,
};

fn dress(base: vec3f, body: vec3f, normal: vec3f, outline: vec3f, view: vec3f, seconds: f32)
    -> Dressed {
    var colour = base;
    var glow = vec3f(0.0);
    let around = atan2(body.x, body.z) / 6.2831853 + 0.5;
    let grazing = 1.0 - abs(dot(outline, view));
    // Blood: thin runs down from wounds on the body, a few dark spatters.
    let blood = figure.body[BLOOD];
    if (blood.a > 0.0) {
        let column = floor(around * 60.0);
        let across = abs(fract(around * 60.0) - 0.5);
        let top = 0.35 + 0.42 * hash3(vec3f(column, 1.0, 0.0));
        let run = 0.05 + 0.2 * hash3(vec3f(column, 2.0, 0.0));
        let down = (top - body.y) / run;
        let runs = step(hash3(vec3f(column, 3.0, 0.0)), 0.3);
        let width = mix(0.22, 0.08, clamp(down, 0.0, 1.0)) + 0.14 * smoothstep(0.88, 1.0, down);
        var mark = runs * step(0.0, down) * step(down, 1.0) * step(across, width);
        let spatter = smoothstep(0.76, 0.8, noise3(body * 30.0)) * step(0.3, body.y)
            * step(body.y, 0.82);
        mark = max(mark, spatter * 0.85) * blood.a;
        colour = mix(colour, blood.rgb * 0.16 + vec3f(0.02, 0.0, 0.0), mark);
    }
    // Poison: sickly veins that pulse under a sallow cast.
    let veins = figure.body[VEINS];
    if (veins.a > 0.0) {
        let ridge = abs(noise3(body * 11.0) - 0.5) + 0.5 * abs(noise3(body * 23.0 + 3.1) - 0.5);
        let vein = 1.0 - smoothstep(0.025, 0.07, ridge);
        let pulse = 0.5 + 0.5 * sin(seconds * 3.2 - body.y * 6.0);
        colour = mix(colour, colour * vec3f(0.82, 1.0, 0.7), 0.4 * veins.a);
        colour = mix(colour, veins.rgb * 0.3, vein * 0.7 * veins.a);
        glow += veins.rgb * vein * pulse * 0.8 * veins.a;
    }
    // Burning: scorch, embers rising off it and a low glow at its edges.
    let embers = figure.body[EMBERS];
    if (embers.a > 0.0) {
        let rising = body * vec3f(22.0, 16.0, 22.0) - vec3f(0.0, seconds * 2.4, 0.0);
        let cell = floor(rising);
        let spot = length(fract(rising) - 0.5);
        let lit = step(0.8, hash3(cell)) * (1.0 - smoothstep(0.12, 0.32, spot));
        let flicker = 0.6 + 0.4 * sin(seconds * 9.0 + hash3(cell + 7.0) * 30.0);
        let scorch = smoothstep(0.5, 0.7, noise3(body * 9.0));
        colour = mix(colour, colour * 0.2, scorch * 0.7 * embers.a);
        glow += embers.rgb * (lit * flicker * 2.5 * (0.4 + scorch)
            + pow(grazing, 3.0) * 0.5 * (1.0 - body.y)) * embers.a;
    }
    // Frozen: frost crusting its upper faces and edges, a cold cast and a few glints.
    let frost = figure.body[FROST];
    if (frost.a > 0.0) {
        let crust = smoothstep(0.45, 0.85,
            normal.y * 0.6 + 0.55 * noise3(body * 34.0) + pow(grazing, 2.0) * 0.4);
        let ice = mix(frost.rgb, vec3f(1.0), 0.6);
        let cold = colour * mix(vec3f(1.0), ice, 0.45);
        let frosted = mix(cold, ice * 0.8, crust * 0.85);
        colour = mix(colour, frosted, frost.a);
        let glint = step(0.97, hash3(floor(body * 90.0))) * crust;
        glow += ice * glint * (0.6 + 0.4 * sin(seconds * 5.0 + body.y * 40.0)) * frost.a;
    }
    // Invisible or blessed: a wavering light at its outline.
    let shimmer = figure.body[SHIMMER];
    let wavering = max(shimmer.a, figure.looks.z);
    if (wavering > 0.0) {
        let wave = 0.5 + 0.5 * sin(body.y * 28.0 - seconds * 4.0 + around * 12.0);
        let edge = pow(grazing, 3.0) * (0.35 + 0.65 * wave);
        let hue = select(vec3f(0.8, 0.9, 1.1), shimmer.rgb, shimmer.a > 0.0);
        glow += hue * edge * 1.2 * wavering;
    }
    return Dressed(colour, glow);
}

// Whether a fragment is not drawn: cut out by its picture's alpha, or dithered away while faded, a
// fixed pattern on the screen, so the figure stays solid in depth.
fn hidden(alpha: f32, position: vec4f) -> bool {
    let fade = figure.looks.x;
    return alpha < 0.5 || (fade < 0.999 && hash2(floor(position.xy * 0.5)) > fade);
}

// The lit, dressed figure at this fragment, from its `texel`, normal map direction `mapped`,
// `roughness`, `metallic` and its normals' squared `change` across a pixel; discards a hidden
// fragment.
fn shade(
    input: Out,
    front: bool,
    texel: vec4f,
    mapped: vec3f,
    roughness: f32,
    metallic: f32,
    change: f32,
) -> vec4f {
    if (hidden(texel.a, input.position)) {
        discard;
    }
    let normal = surface_normal(input, front, mapped);
    // The rim follows the figure's outline, not the normal map's folds.
    let outline = select(-1.0, 1.0, front) * normalize(input.normal);
    let view = normalize(camera.eye.xyz - input.world);
    let toward = normalize(LIGHT);
    let seconds = camera.eye.w;
    let dressed = dress(texel.rgb * figure.tint.rgb, input.body, normal, outline, view, seconds);
    // A cool sky above and the warm ground below, the key light and its highlight by roughness,
    // widened (and dimmed at its peak, reflecting the same light) where the surface turns fast.
    let ambient = AMBIENT * mix(GROUND, SKY, normal.y * 0.5 + 0.5);
    let diffuse = (1.0 - AMBIENT) * max(dot(normal, toward), 0.0) * KEY;
    let rough4 = roughness * roughness * roughness * roughness;
    let alpha2 = select(rough4, widened_alpha2(rough4, change), camera.size.z > 0.5);
    let power = 2.0 / alpha2 + 2.0;
    let peak = (power + 2.0) / (2.0 / rough4 + 4.0);
    let shine = pow(max(dot(normal, normalize(toward + view)), 0.0), power) * peak;
    let spec_tint = mix(KEY, dressed.colour * KEY, metallic);
    let highlight = spec_tint * shine * (1.0 - roughness) * mix(0.5, 0.95, metallic);
    let rim = figure.rim.rgb * figure.rim.a * RIM
        * pow(1.0 - max(dot(outline, view), 0.0), RIM_TIGHTNESS);
    let diffuse_scale = 1.0 - metallic * 0.65;
    var base = dressed.colour * diffuse_scale * (ambient + diffuse) + highlight + rim + dressed.glow;
    let grey = dot(base, vec3f(0.2126, 0.7152, 0.0722));
    base = mix(base, vec3f(grey), clamp(figure.flash.w, 0.0, 1.0));
    // A hit flashes the figure in its blow's colour, toward white at its height, as a sprite.
    let core = figure.flash.rgb;
    let hottest = max(max(core.r, core.g), max(core.b, 1e-3));
    let flash = mix(core / hottest * 2.4, vec3f(2.4, 2.3, 2.2), figure.tint.a * 0.5);
    return vec4f(mix(base, flash, figure.tint.a), 1.0);
}

// One sample a pixel, straight into the scene, its velocity and its depth.
@fragment fn fs_model(input: Out, @builtin(front_facing) front: bool) -> Drawn {
    // Every texture is sampled and every derivative taken first, before any branch or call:
    // they must stay in uniform control flow, and a browser's compiler rejects the whole shader
    // otherwise.
    let texel = textureSample(colour_map, colour_sampler, input.uv, 0);
    let mapped = textureSample(material_map, colour_sampler, input.uv, 0).xyz * 2.0 - 1.0;
    let material_mr = textureSample(material_map, colour_sampler, input.uv, 1);
    let roughness = clamp(material_mr.g, 0.25, 1.0);
    let metallic = clamp(material_mr.b, 0.0, 1.0);
    let outline = normalize(input.normal);
    let change = spread(dpdx(outline), dpdy(outline)) + spread(dpdx(mapped), dpdy(mapped));
    var out: Drawn;
    out.colour = shade(input, front, texel, mapped, roughness, metallic, change);
    out.velocity = velocity(input.now, input.before);
    return out;
}

// Into the figures' four-sample layer, cleared transparent, with its own depth: the scene drawn
// so far hides a fragment pixel by pixel, the layer's depth sorts the figures sample by sample.
@fragment fn fs_model_layer(input: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let texel = textureSample(colour_map, colour_sampler, input.uv, 0);
    let mapped = textureSample(material_map, colour_sampler, input.uv, 0).xyz * 2.0 - 1.0;
    let material_mr = textureSample(material_map, colour_sampler, input.uv, 1);
    let roughness = clamp(material_mr.g, 0.25, 1.0);
    let metallic = clamp(material_mr.b, 0.0, 1.0);
    let outline = normalize(input.normal);
    let change = spread(dpdx(outline), dpdy(outline)) + spread(dpdx(mapped), dpdy(mapped));
    let scene = textureLoad(scene_depth, vec2<i32>(input.position.xy), 0);
    if (input.position.z > scene) {
        discard;
    }
    return shade(input, front, texel, mapped, roughness, metallic, change);
}

// After the layer, one sample a pixel: only the figure's depth, for the effects drawn after it,
// and its velocity, for the motion blur. Its colour target is masked off.
@fragment fn fs_model_motion(input: Out) -> Drawn {
    let texel = textureSample(colour_map, colour_sampler, input.uv, 0);
    if (hidden(texel.a, input.position)) {
        discard;
    }
    var out: Drawn;
    out.colour = vec4f(0.0);
    out.velocity = velocity(input.now, input.before);
    return out;
}
