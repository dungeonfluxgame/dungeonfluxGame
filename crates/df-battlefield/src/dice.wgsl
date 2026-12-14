// The dice tray (crate::dice_stage): a veil over the battle, then the felt, the brass rim, the
// dice's shadows, the dice and their printed numbers, lit by one warm key light and a cool fill.
// Materials are the vertex's material field (crate::dice_mesh::Material).

struct Globals {
    view_projection: mat4x4<f32>,
    // xyz: the camera's eye; w: seconds, wrapped hourly.
    eye: vec4<f32>,
    // x: the veil's darkness; y: the held breath, 0 to 1; z: the reveal's flash; w: unused.
    moment: vec4<f32>,
    // Direction toward the level sun and 1 for a world-space throw.
    sun: vec4f,
    viewport: vec4f,
};

struct Die {
    model: mat4x4<f32>,
    // rgb: the die's body; a: how present it is (a set-aside die fades).
    body: vec4<f32>,
    // rgb: its numbers' ink; a: its glow (the kept die at rest, a natural 20).
    ink: vec4<f32>,
    // x: gold (a natural 20); y: cracks (a natural 1); z: floor; w: world metres per track metre.
    look: vec4<f32>,
    previous_clip: mat4x4f,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<uniform> dice: array<Die, 12>;
@group(0) @binding(2) var atlas: texture_2d<f32>;
@group(0) @binding(3) var atlas_sampler: sampler;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) texture: vec2<f32>,
    @location(3) inner: f32,
    @location(4) material: f32,
    @location(5) die: f32,
};

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) texture: vec2<f32>,
    @location(3) inner: f32,
    @location(4) @interpolate(flat) material: u32,
    @location(5) @interpolate(flat) die: u32,
    @location(6) local: vec3<f32>,
    @location(7) before: vec4f,
    @location(8) now: vec4f,
};

const FELT = 2u;
const BRASS = 3u;
const SHADOW = 4u;
const NUMERAL = 1u;
const TRAY_PIECE = 255u;

@vertex
fn vertex_main(input: Vertex) -> Varying {
    var output: Varying;
    let die = u32(input.die + 0.5);
    let material = u32(input.material + 0.5);
    var world = input.position;
    var normal = input.normal;
    if (die != TRAY_PIECE) {
        let model = dice[die].model;
        if (material == SHADOW) {
            let floor_y = dice[die].look.z;
            let scale = dice[die].look.w;
            let above = max(model[3].y-floor_y-0.22*scale,0.0);
            let shift = globals.sun.xz / max(globals.sun.y,0.45) * above * globals.sun.w;
            let centre = model[3].xz - shift;
            let extent = scale + globals.sun.w * (0.08*scale + 0.22*above);
            world = vec3f(centre.x, floor_y + mix(0.003,0.015,globals.sun.w), centre.y)
                    + input.position * extent;
        } else {
            world = (model * vec4<f32>(input.position, 1.0)).xyz;
            normal = (model * vec4<f32>(input.normal, 0.0)).xyz;
        }
    }
    output.clip = globals.view_projection * vec4<f32>(world, 1.0);
    output.now = output.clip;
    output.before = output.clip;
    if (die != TRAY_PIECE && material != SHADOW) {
        output.before = dice[die].previous_clip * vec4f(input.position,1.0);
    }
    output.world = world;
    output.normal = normal;
    output.texture = input.texture;
    output.inner = input.inner;
    output.material = material;
    output.die = die;
    output.local = input.position;
    return output;
}

fn hash(point: vec2<f32>) -> f32 {
    return fract(sin(dot(point, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn noise(point: vec2<f32>) -> f32 {
    let cell = floor(point);
    let inside = fract(point);
    let smooth_inside = inside * inside * (3.0 - 2.0 * inside);
    let a = hash(cell);
    let b = hash(cell + vec2<f32>(1.0, 0.0));
    let c = hash(cell + vec2<f32>(0.0, 1.0));
    let d = hash(cell + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, smooth_inside.x), mix(c, d, smooth_inside.x), smooth_inside.y);
}

const KEY_COLOUR = vec3<f32>(1.0, 0.9, 0.74);
const FILL_COLOUR = vec3<f32>(0.32, 0.4, 0.62);

fn lit(base: vec3<f32>, normal: vec3<f32>, world: vec3<f32>, shine: f32, roughness: f32) -> vec3<f32> {
    let key = normalize(globals.sun.xyz);
    let toward_eye = normalize(globals.eye.xyz - world);
    let diffuse = max(dot(normal, key), 0.0);
    let fill = 0.5 + 0.5 * normal.y;
    let half_way = normalize(key + toward_eye);
    let specular = pow(max(dot(normal, half_way), 0.0), mix(160.0, 18.0, roughness)) * shine;
    let rim = pow(1.0 - max(dot(normal, toward_eye), 0.0), 3.0) * 0.25;
    return base * (KEY_COLOUR * diffuse * 0.95 + FILL_COLOUR * fill * 0.55)
        + KEY_COLOUR * specular + vec3<f32>(0.95, 0.8, 0.55) * rim * shine;
}

fn surface_colour(input: Varying, coverage: f32) -> vec4f {
    let normal = normalize(input.normal);
    let ink_softness = clamp(fwidth(coverage) * 0.55, 0.06, 0.5);
    let world_pixel = fwidth(input.world);
    let tray_pixel = max(world_pixel.x,world_pixel.z);
    let face_pixel = max(fwidth(input.inner), 0.001);
    switch input.material {
        case 2u: {
            // Oxblood baize: a fine weave and loose fibres, a pool of lamp light, a gold stitched
            // border a hand inside the rim, and shadow gathering toward the walls. The felt's
            // texture place runs -1 to 1 along its length and width.
            let place = input.texture;
            let metres = input.world.xz;
            let resolved = 1.0 - smoothstep(0.009,0.027,tray_pixel);
            let weave = 0.5 + 0.5 * resolved * sin(metres.x * 140.0) * sin(metres.y * 140.0);
            let fibres = noise(metres * 38.0) * 0.55 + noise(metres * 7.0) * 0.45;
            let pool = 1.0 - smoothstep(0.15, 1.25, length(place * vec2<f32>(0.85, 0.7)));
            // From the nearest wall, as a share of the half length (the width is shorter).
            let inside = min(1.0 - abs(place.x), (1.0 - abs(place.y)) * 0.6);
            let walls = smoothstep(0.0, 0.22, inside);
            var felt = mix(vec3<f32>(0.05, 0.008, 0.014), vec3<f32>(0.22, 0.038, 0.05), pool);
            felt = felt * (0.78 + 0.22 * weave) * (0.8 + 0.4 * fibres);
            var colour = lit(felt, normal, input.world, 0.0, 1.0) * (0.45 + 0.7 * pool) * (0.35 + 0.65 * walls);
            let stitch_line = 1.0 - smoothstep(0.0, 0.006, abs(inside - 0.07));
            let phase = abs(fract((metres.x + metres.y) * 9.0) - 0.5);
            let aa = clamp(tray_pixel * 5.0,0.01,0.25);
            let stitch_dash = mix(1.0 - smoothstep(0.275-aa,0.275+aa,phase),0.55,
                                   smoothstep(0.035,0.095,tray_pixel));
            colour = mix(colour, vec3<f32>(0.55, 0.38, 0.16) * (0.6 + 0.6 * pool), stitch_line * stitch_dash * 0.8);
            // A narrow pair of woven gold pinstripes flanks the stitched seam.
            let edge_width = max(tray_pixel * 0.10,0.0012);
            let line = 1.0 - smoothstep(0.0008,0.0017 + edge_width,abs(abs(inside-0.07)-0.013));
            colour += vec3f(0.49,0.29,0.076) * line * (0.0017/(0.0017 + edge_width));
            return vec4<f32>(colour, 1.0);
        }
        case 3u: {
            // Brass: brushed along the rim, bright on its top edge.
            let grain = noise(vec2<f32>(input.world.x * 3.0 + input.world.z * 3.0, input.world.y * 160.0));
            let brushed = mix(grain,0.5,smoothstep(0.003,0.012,world_pixel.y));
            let base = mix(vec3<f32>(0.2, 0.1, 0.02), vec3<f32>(0.66, 0.42, 0.12), 0.45 + 0.4 * brushed);
            // Brass is mostly what it reflects: dark where it faces away, hot along the lit edge.
            let r = reflect(normalize(input.world - globals.eye.xyz),normal);
            let band = smoothstep(0.46,0.92,r.y) + 0.38 * smoothstep(0.87,1.0,abs(r.x));
            let colour = lit(base, normal, input.world, 1.6, 0.3) * 0.8 + band*base*0.72;
            return vec4<f32>(colour, 1.0);
        }
        case 4u: {
            let die = dice[input.die];
            let reach = length(input.texture - vec2<f32>(0.5)) * 2.0;
            let height = max((die.model[3].y - die.look.z) / max(0.01,die.look.w) - 0.25, 0.0);
            let softness = 1.0 / (1.0 + height * 1.8);
            let core = 1.0 - smoothstep(0.08,0.52,reach);
            let darkness = min(0.97, (1.0 - smoothstep(0.42, 1.0, reach)) * 0.84
                + core * globals.sun.w * 0.18) * softness * die.body.a;
            return vec4<f32>(0.03, 0.0, 0.01, darkness);
        }
        default: {}
    }
    let die = dice[input.die];
    let glow = die.ink.a;
    let gold = die.look.x;
    let cracks = die.look.y;
    // Let the upward face catch a brass glint only when the roll settles.
    // The attack can hand off to damage on its reveal frame. Keep the
    // front-facing engraving from outshining the upward reading during the
    // last tumble, independent of the number on either face.
    let settling = smoothstep(0.22,0.67,globals.moment.y) * globals.sun.w;
    let top_facet = smoothstep(0.95,0.998,normal.y);
    let up = top_facet * saturate(glow * 2.3 + cracks) * globals.sun.w;
    if (input.material == NUMERAL) {
        let ink_alpha = smoothstep(0.41 - ink_softness, 0.41 + ink_softness, coverage);
        if (ink_alpha <= 0.0) {
            discard;
        }
        // Keep the enamel legible as the die turns. Gold faces need dark
        // engraving even before the upward face has fully settled.
        let ivory = smoothstep(0.26, 0.64, die.body.g);
        let dark = max(up, max(gold, ivory));
        let ink = mix(die.ink.rgb, vec3f(0.009, 0.014, 0.032), dark);
        let shown = ink * (0.85 + 0.15 * max(dot(normal, normalize(globals.sun.xyz)), 0.0))
            + ink * glow * 1.3 * (1.0 - dark);
        // The upward number and its matching tag carry the result. Side
        // numbers stay legible at rest without competing with that face.
        let settled = saturate(glow * 2.3 + cracks) * globals.sun.w;
        // At a shallow camera angle a side facet may project several times
        // larger than the upward result. Retain some ink until the result replaces it.
        let side_fade = max(0.64 * settled * (1.0 - up), 0.47 * settling * (1.0 - top_facet));
        let contrast = 1.0 - side_fade;
        return vec4<f32>(shown, die.body.a * ink_alpha * contrast);
    }
    // The body: worn edges a shade lighter, a soft marble cloud, gold or cracked when the roll
    // calls for it.
    let edge = 1.0 - smoothstep(0.0, 0.16, input.inner);
    // A polished bevel picks up a thin strip of broad studio light.
    let bevel = 1.0 - smoothstep(0.0,0.04 + face_pixel,input.inner);
    let reflected = reflect(normalize(input.world - globals.eye.xyz),normal);
    let softbox = smoothstep(0.35,0.92,dot(reflected,normalize(vec3f(-0.7,0.65,0.4))));
    let bevel_glint = bevel * (0.055 + 0.52 * softbox) * 0.04/(0.04 + face_pixel);
    let cloud = noise(input.local.xz * 9.0 + input.local.y * 5.0);
    var base = die.body.rgb * (0.9 + 0.16 * cloud) + vec3<f32>(0.1, 0.08, 0.05) * edge;
    base = mix(base, vec3<f32>(0.95, 0.72, 0.28), gold);
    let crack_lines = 1.0 - smoothstep(0.0, 0.035, abs(noise(input.local.xy * 13.0 + input.local.z * 7.0) - 0.5));
    base = mix(base, mix(base, vec3<f32>(0.25, 0.25, 0.27), 0.65), cracks);
    base = base * (1.0 - crack_lines * cracks * 0.85);
    var colour = lit(base, normal, input.world, mix(0.55, 1.2, gold), mix(0.4, 0.2, gold));
    colour += mix(vec3f(0.85,0.92,1.0),vec3f(1.0,0.72,0.26),gold) * bevel_glint;
    colour = colour + die.body.rgb * glow * 0.35 + vec3<f32>(1.0, 0.8, 0.4) * gold * glow * 0.4;
    // Pick out a dark die against the scanned shadow without flattening its faces.
    colour += vec3f(0.18, 0.128, 0.063) * bevel * globals.sun.w;
    let resolved = saturate(glow * 2.3 + cracks) * globals.sun.w;
    // Preserve the material and engraving through the brass reveal.
    let side = resolved * (1.0 - up);
    colour = mix(colour, colour * vec3f(0.76,0.74,0.72) + bevel * vec3f(0.09,0.07,0.04), side);
    colour += vec3f(0.35,0.25,0.13)*top_facet*settling;
    colour = mix(colour, vec3f(1.25,0.66,0.11) + bevel * 0.45, up * 0.98);
    return vec4<f32>(colour * die.body.a + vec3<f32>(0.02, 0.03, 0.06) * (1.0 - die.body.a), die.body.a);
}

@fragment
fn fragment_main(input: Varying) -> @location(0) vec4f {
    let coverage = textureSample(atlas, atlas_sampler, input.texture).a;
    return surface_colour(input, coverage);
}

struct FieldOutput {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};

@fragment
fn fragment_field(input: Varying) -> FieldOutput {
    let coverage = textureSample(atlas, atlas_sampler, input.texture).a;
    let colour = surface_colour(input, coverage);
    if (colour.a < 0.005) { discard; }
    // The shutter reads object and camera motion together, in framebuffer pixels.
    let current = input.now.xy / max(input.now.w, 0.0001);
    let before = input.before.xy / max(input.before.w, 0.0001);
    let motion = (current-before)*globals.viewport.xy*vec2f(0.5,-0.5);
    let velocity = vec4f(motion,input.now.w,0.0);
    return FieldOutput(colour,velocity);
}

struct VeilVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) place: vec2<f32>,
};

@vertex
fn veil_vertex(@builtin(vertex_index) index: u32) -> VeilVarying {
    var output: VeilVarying;
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    output.clip = vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
    output.place = corner;
    return output;
}

@fragment
fn veil_fragment(input: VeilVarying) -> @location(0) vec4<f32> {
    // Darker toward the edges and the bottom, where the tray stands.
    let centred = input.place - vec2<f32>(0.5, 0.42);
    let vignette = smoothstep(0.2, 0.85, length(centred * vec2<f32>(1.0, 1.4)));
    let darkness = globals.moment.x * (0.75 + 0.35 * vignette) + globals.moment.y * 0.12;
    return vec4<f32>(0.01, 0.02, 0.05, clamp(darkness, 0.0, 0.92));
}
