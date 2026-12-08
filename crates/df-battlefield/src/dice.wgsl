// The dice tray (crate::dice_stage): a veil over the battle, then the felt, the brass rim, the
// dice's shadows, the dice and their printed numbers, lit by one warm key light and a cool fill.
// Materials are the vertex's material field (crate::dice_mesh::Material).

struct Globals {
    view_projection: mat4x4<f32>,
    // xyz: the camera's eye; w: seconds, wrapped hourly.
    eye: vec4<f32>,
    // x: the veil's darkness; y: the held breath, 0 to 1; z: the reveal's flash; w: unused.
    moment: vec4<f32>,
};

struct Die {
    model: mat4x4<f32>,
    // rgb: the die's body; a: how present it is (a set-aside die fades).
    body: vec4<f32>,
    // rgb: its numbers' ink; a: its glow (the kept die at rest, a natural 20).
    ink: vec4<f32>,
    // x: gold (a natural 20); y: cracks (a natural 1); z: lift of its shadow; w: unused.
    look: vec4<f32>,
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
            // Flat on the felt under the die, wherever it is turned.
            world = vec3<f32>(model[3].x + input.position.x, 0.003, model[3].z + input.position.z);
        } else {
            world = (model * vec4<f32>(input.position, 1.0)).xyz;
            normal = (model * vec4<f32>(input.normal, 0.0)).xyz;
        }
    }
    output.clip = globals.view_projection * vec4<f32>(world, 1.0);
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

const KEY_DIRECTION = vec3<f32>(-0.45, 0.85, 0.35);
const KEY_COLOUR = vec3<f32>(1.0, 0.9, 0.74);
const FILL_COLOUR = vec3<f32>(0.32, 0.4, 0.62);

fn lit(base: vec3<f32>, normal: vec3<f32>, world: vec3<f32>, shine: f32, roughness: f32) -> vec3<f32> {
    let key = normalize(KEY_DIRECTION);
    let toward_eye = normalize(globals.eye.xyz - world);
    let diffuse = max(dot(normal, key), 0.0);
    let fill = 0.5 + 0.5 * normal.y;
    let half_way = normalize(key + toward_eye);
    let specular = pow(max(dot(normal, half_way), 0.0), mix(160.0, 18.0, roughness)) * shine;
    let rim = pow(1.0 - max(dot(normal, toward_eye), 0.0), 3.0) * 0.25;
    return base * (KEY_COLOUR * diffuse * 0.95 + FILL_COLOUR * fill * 0.55)
        + KEY_COLOUR * specular + vec3<f32>(0.95, 0.8, 0.55) * rim * shine;
}

@fragment
fn fragment_main(input: Varying) -> @location(0) vec4<f32> {
    let normal = normalize(input.normal);
    // Sampled before any branch: sampling needs uniform control flow.
    let coverage = textureSample(atlas, atlas_sampler, input.texture).a;
    switch input.material {
        case 2u: {
            // Oxblood baize: a fine weave and loose fibres, a pool of lamp light, a gold stitched
            // border a hand inside the rim, and shadow gathering toward the walls. The felt's
            // texture place runs -1 to 1 along its length and width.
            let place = input.texture;
            let metres = input.world.xz;
            let weave = 0.5 + 0.5 * sin(metres.x * 140.0) * sin(metres.y * 140.0);
            let fibres = noise(metres * 38.0) * 0.55 + noise(metres * 7.0) * 0.45;
            let pool = 1.0 - smoothstep(0.15, 1.25, length(place * vec2<f32>(0.85, 0.7)));
            // From the nearest wall, as a share of the half length (the width is shorter).
            let inside = min(1.0 - abs(place.x), (1.0 - abs(place.y)) * 0.6);
            let walls = smoothstep(0.0, 0.22, inside);
            var felt = mix(vec3<f32>(0.05, 0.008, 0.014), vec3<f32>(0.22, 0.038, 0.05), pool);
            felt = felt * (0.78 + 0.22 * weave) * (0.8 + 0.4 * fibres);
            var colour = lit(felt, normal, input.world, 0.0, 1.0) * (0.45 + 0.7 * pool) * (0.35 + 0.65 * walls);
            let stitch_line = 1.0 - smoothstep(0.0, 0.006, abs(inside - 0.07));
            let stitch_dash = step(0.45, fract((metres.x + metres.y) * 9.0));
            colour = mix(colour, vec3<f32>(0.55, 0.38, 0.16) * (0.6 + 0.6 * pool), stitch_line * stitch_dash * 0.8);
            return vec4<f32>(colour, 1.0);
        }
        case 3u: {
            // Brass: brushed along the rim, bright on its top edge.
            let brushed = noise(vec2<f32>(input.world.x * 3.0 + input.world.z * 3.0, input.world.y * 160.0));
            let base = mix(vec3<f32>(0.2, 0.1, 0.02), vec3<f32>(0.66, 0.42, 0.12), 0.45 + 0.4 * brushed);
            // Brass is mostly what it reflects: dark where it faces away, hot along the lit edge.
            let colour = lit(base, normal, input.world, 1.6, 0.3) * 0.8;
            return vec4<f32>(colour, 1.0);
        }
        case 4u: {
            let die = dice[input.die];
            let reach = length(input.texture - vec2<f32>(0.5)) * 2.0;
            let height = max(die.model[3].y - 0.25, 0.0);
            let softness = 1.0 / (1.0 + height * 1.8);
            let darkness = (1.0 - smoothstep(0.25, 1.0, reach)) * 0.62 * softness * die.body.a;
            return vec4<f32>(0.03, 0.0, 0.01, darkness);
        }
        default: {}
    }
    let die = dice[input.die];
    let glow = die.ink.a;
    let gold = die.look.x;
    let cracks = die.look.y;
    if (input.material == NUMERAL) {
        if (coverage < 0.5) {
            discard;
        }
        let ink = mix(die.ink.rgb, vec3<f32>(1.0, 0.86, 0.45), gold);
        let shown = ink * (0.75 + 0.25 * max(dot(normal, normalize(KEY_DIRECTION)), 0.0))
            + ink * glow * 1.6;
        return vec4<f32>(shown, die.body.a);
    }
    // The body: worn edges a shade lighter, a soft marble cloud, gold or cracked when the roll
    // calls for it.
    let edge = 1.0 - smoothstep(0.0, 0.16, input.inner);
    let cloud = noise(input.local.xz * 9.0 + input.local.y * 5.0);
    var base = die.body.rgb * (0.9 + 0.16 * cloud) + vec3<f32>(0.1, 0.08, 0.05) * edge;
    base = mix(base, vec3<f32>(0.95, 0.72, 0.28), gold);
    let crack_lines = 1.0 - smoothstep(0.0, 0.035, abs(noise(input.local.xy * 13.0 + input.local.z * 7.0) - 0.5));
    base = mix(base, mix(base, vec3<f32>(0.25, 0.25, 0.27), 0.65), cracks);
    base = base * (1.0 - crack_lines * cracks * 0.85);
    var colour = lit(base, normal, input.world, mix(0.55, 1.2, gold), mix(0.4, 0.2, gold));
    colour = colour + die.body.rgb * glow * 0.35 + vec3<f32>(1.0, 0.8, 0.4) * gold * glow * 0.4;
    return vec4<f32>(colour * die.body.a + vec3<f32>(0.02, 0.03, 0.06) * (1.0 - die.body.a), die.body.a);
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
