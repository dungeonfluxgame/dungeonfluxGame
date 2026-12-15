// The battlefield's rigged figures (`model_stage.rs`), drawn after the figures' bases and before
// the effects, into the linear-light scene picture, its velocity and its depth. Each vertex is
// skinned by up to four joints; the joint matrices of this frame and of the last one are in the
// figure's storage buffer, so the motion blur sees the limbs move.
//
// Physically-Based Rendering (glTF 2.0 Metallic-Roughness):
// - Direct lighting: Cook-Torrance GGX NDF (with Kaplanyan/Toksvig specular AA widening),
//   height-correlated Smith GGX visibility, Schlick Fresnel, energy-conserving Lambertian diffuse,
//   driven by a configurable key directional sun and soft opposite-side fill light.
// - Indirect Image-Based Lighting (IBL): 9-band L2 Spherical Harmonics diffuse irradiance and
//   roughness-mipped HDR cubemap specular reflections with Karis's analytical Environment BRDF.
// - Material channels: sRGB albedo, tangent-space normal map with scale, glTF metallic-roughness
//   (G=roughness, B=metallic, R=ambient occlusion), emissive factor, plus condition body looks.
//
// Anti-aliased (`aa.rs`, planning/battle-models.md, "Anti-aliasing"): `fs_model` draws a figure
// one sample a pixel; with multisampling on, `fs_model_layer` shades it into the figures' own
// four-sample layer, hidden pixel by pixel by the scene's depth, `aa.wgsl` lays the resolved layer
// over the scene, and `fs_model_motion` writes its depth and velocity one sample a pixel.

struct Camera {
    view_projection: mat4x4<f32>,
    previous: mat4x4<f32>,
    // the eye, then the clock in seconds
    eye: vec4f,
    // the view's width and height in pixels, then whether highlights are widened (`aa`)
    size: vec4f,
};

struct PbrLight {
    // key light unit direction (xyz) and radiance intensity (w)
    key_dir_intensity: vec4f,
    // key light linear RGB (xyz) and IBL intensity multiplier (w)
    key_colour_ibl: vec4f,
    // soft fill light unit direction (xyz) and radiance intensity (w)
    fill_dir_intensity: vec4f,
    // fill light linear RGB (xyz) and AO strength multiplier (w)
    fill_colour_ao: vec4f,
    // roughness_scale, metallic_bias, normal_scale, env_rotation_rad
    overrides: vec4f,
    // skin sweat & wetness: intensity, beads, flow_speed, skin_focus
    sweat: vec4f,
    // cinema PBR: anisotropy, microfacet_glints, lacquer_clearcoat, unused
    cinema: vec4f,
    // 9-band L2 Spherical Harmonics diffuse irradiance from the active HDR skybox
    sh: array<vec4f, 9>,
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
    // metallic_factor, roughness_factor, normal_scale, occlusion_strength
    pbr_factors: vec4f,
    // linear emissive RGB (xyz), short-blade light, hafted head or stowed shaft (w)
    emissive: vec4f,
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
    // bind-pose normal for seamless gravity-aligned triplanar skin sweat & pore projection
    @location(7) bind_normal: vec3f,
};

struct Drawn {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> pbr: PbrLight;
@group(0) @binding(2) var ibl_cube: texture_cube<f32>;
@group(0) @binding(3) var ibl_sampler: sampler;
@group(1) @binding(0) var colour_map: texture_2d_array<f32>;
@group(1) @binding(1) var colour_sampler: sampler;
// layer 0: tangent-space normal map, layer 1: occlusion (R) / roughness (G) / metallic (B)
@group(1) @binding(2) var material_map: texture_2d_array<f32>;
@group(2) @binding(0) var<uniform> figure: Figure;
// this frame's joint matrices, then the last frame's
@group(2) @binding(1) var<storage, read> joints: array<mat4x4<f32>>;
// the scene's depth so far (splats, bases), which hides the figures' layer (`fs_model_layer`)
@group(3) @binding(0) var scene_depth: texture_depth_2d;

const PI: f32 = 3.14159265359;
const IBL_MAX_MIP: f32 = 5.0;
// Physical water Fresnel reflectance at normal incidence: ((1.333 - 1) / (1.333 + 1))^2.
const WATER_F0: vec3f = vec3f(0.0204);
// Dielectric lacquer / enamel / polished varnish clearcoat F0 (IOR ~1.5).
const LACQUER_F0: vec3f = vec3f(0.04);
// How strong the tactical rim light is at a grazing edge, and how tight to the edge it stays.
const RIM: f32 = 0.22;
const RIM_TIGHTNESS: f32 = 3.6;
// How far toward the eye figures are drawn, so the floor scan never hides their feet (metres).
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
    // Rigid props have a single transform. Mark their pixels without
    // changing the velocity used for the trailing edge or debug view.
    return vec4f(moved, now.w, select(0.0, 1.0, figure.looks.y < 1.5));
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
    out.bind_normal = normalize(normal);
    return out;
}

fn spread(across: vec3f, down: vec3f) -> f32 {
    return dot(across, across) + dot(down, down);
}

fn widened_alpha2(alpha2: f32, change: f32) -> f32 {
    return min(alpha2 + min(2.0 * NORMAL_SPREAD * max(change, 0.0), MOST_WIDENING), 1.0);
}

fn hash3(point: vec3f) -> f32 {
    return fract(sin(dot(point, vec3f(127.1, 311.7, 74.7))) * 43758.5453);
}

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

// Its surface normal, bent by `mapped` scaled by normal strength.
fn surface_normal(input: Out, front: bool, mapped: vec3f, normal_scale: f32) -> vec3f {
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
    let scaled = normalize(vec3f(mapped.xy * normal_scale, max(mapped.z, 1e-4)));
    return normalize(tangent * scaled.x + bitangent * scaled.y + normal * scaled.z);
}

// --- Cook-Torrance GGX PBR primitives ---

fn d_ggx(n_dot_h: f32, alpha2: f32) -> f32 {
    let d = n_dot_h * n_dot_h * (alpha2 - 1.0) + 1.0;
    return alpha2 / (PI * d * d + 1e-7);
}

// Height-correlated Smith GGX visibility function V = G / (4 * NdotL * NdotV).
fn v_smith_ggx_correlated(n_dot_v: f32, n_dot_l: f32, alpha2: f32) -> f32 {
    let ggx_v = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - alpha2) + alpha2);
    let ggx_l = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - alpha2) + alpha2);
    return 0.5 / max(ggx_v + ggx_l, 1e-5);
}

// Burley / Heitz Anisotropic GGX NDF for brushed metal, machined steel, and silky reflections.
fn d_ggx_aniso(t_dot_h: f32, b_dot_h: f32, n_dot_h: f32, at: f32, ab: f32) -> f32 {
    let a2 = at * ab;
    let v = vec3f(ab * t_dot_h, at * b_dot_h, a2 * n_dot_h);
    let v2 = dot(v, v);
    let w2 = a2 / max(v2, 1e-7);
    return a2 * w2 * w2 * (1.0 / PI);
}

// Height-correlated Anisotropic Smith GGX visibility (Heitz 2014).
fn v_smith_ggx_aniso(
    t_dot_v: f32,
    b_dot_v: f32,
    n_dot_v: f32,
    t_dot_l: f32,
    b_dot_l: f32,
    n_dot_l: f32,
    at: f32,
    ab: f32,
) -> f32 {
    let lambda_v = n_dot_l * length(vec3f(at * t_dot_v, ab * b_dot_v, n_dot_v));
    let lambda_l = n_dot_v * length(vec3f(at * t_dot_l, ab * b_dot_l, n_dot_l));
    return 0.5 / max(lambda_v + lambda_l, 1e-5);
}

fn f_schlick(cos_theta: f32, f0: vec3f) -> vec3f {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    return f0 + (vec3f(1.0) - f0) * (t2 * t2 * t);
}

// Roughness-attenuated Schlick Fresnel for IBL energy conservation (Lagarde).
fn f_schlick_roughness(cos_theta: f32, f0: vec3f, roughness: f32) -> vec3f {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    let max_f = max(vec3f(1.0 - roughness), f0);
    return f0 + (max_f - f0) * (t2 * t2 * t);
}

// Karis (Unreal Engine 4) analytical split-sum BRDF scale/bias `(A, B)`.
fn env_brdf_ab(roughness: f32, n_dot_v: f32) -> vec2f {
    let c0 = vec4f(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4f(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    return vec2f(-1.04, 1.04) * a004 + r.zw;
}

fn env_brdf_approx(f0: vec3f, roughness: f32, n_dot_v: f32) -> vec3f {
    let ab = env_brdf_ab(roughness, n_dot_v);
    return f0 * ab.x + vec3f(ab.y);
}

// Turquin / Kulla-Conty multi-scattering GGX energy compensation so rough & brushed metals keep
// their luminous cinema brightness instead of darkening at moderate-to-high roughness.
fn multi_scatter_gain(f0: vec3f, roughness: f32, n_dot_v: f32) -> vec3f {
    let ab = env_brdf_ab(roughness, n_dot_v);
    let ess = max(ab.x + ab.y, 0.08);
    return vec3f(1.0) + f0 * (1.0 / ess - 1.0);
}

// Rotates a world direction by the active skybox's Y rotation to align IBL with the sky.
fn rotate_env(dir: vec3f, angle: f32) -> vec3f {
    let s = sin(angle);
    let c = cos(angle);
    return vec3f(c * dir.x - s * dir.z, dir.y, s * dir.x + c * dir.z);
}

// Evaluates pre-convolved L2 Spherical Harmonics diffuse irradiance / PI.
fn sh_irradiance(n: vec3f) -> vec3f {
    var col = pbr.sh[0].rgb
        + pbr.sh[1].rgb * n.y
        + pbr.sh[2].rgb * n.z
        + pbr.sh[3].rgb * n.x
        + pbr.sh[4].rgb * (n.x * n.y)
        + pbr.sh[5].rgb * (n.y * n.z)
        + pbr.sh[6].rgb * (3.0 * n.z * n.z - 1.0)
        + pbr.sh[7].rgb * (n.x * n.z)
        + pbr.sh[8].rgb * (n.x * n.x - n.y * n.y);
    return max(col, vec3f(0.0));
}

// Adaptive subsurface blood/dermal scatter tint: warm oxygenated hemoglobin for human skin
// tones, smoothly adapting to rich saturated dermal tones for fantasy races (tiefling, orc).
fn skin_scatter_colour(albedo: vec3f) -> vec3f {
    let warmth = smoothstep(-0.04, 0.14, albedo.r - albedo.b);
    let tinted = max(albedo * vec3f(1.22, 0.90, 0.86), vec3f(0.05));
    let fantasy = tinted / max(max(tinted.r, max(tinted.g, tinted.b)), 0.05);
    return mix(fantasy, vec3f(1.0, 0.34, 0.16), warmth);
}

// Anatomical + dielectric skin confidence mask for Pre-Integrated Skin SSS and dual-lobe sebum.
fn eval_skin_mask(
    body: vec3f,
    bind_n_raw: vec3f,
    albedo: vec3f,
    raw_rough: f32,
    metallic: f32,
) -> f32 {
    let bn = normalize(bind_n_raw);
    let dielectric = 1.0 - smoothstep(0.06, 0.22, metallic);
    let luma = dot(albedo, vec3f(0.2126, 0.7152, 0.0722));
    let not_black = smoothstep(0.015, 0.065, luma);
    let not_heavy_cloth = 1.0 - smoothstep(0.84, 0.96, raw_rough) * 0.65;
    let head_face = smoothstep(0.76, 0.84, body.y) * (1.0 - smoothstep(0.955, 0.995, body.y));
    let crown_hair = smoothstep(0.91, 0.96, body.y) * smoothstep(0.35, 0.75, bn.y);
    let neck_chest = smoothstep(0.58, 0.68, body.y) * (1.0 - smoothstep(0.82, 0.89, body.y));
    let arms = smoothstep(0.42, 0.52, body.y) * (1.0 - smoothstep(0.76, 0.84, body.y))
        * smoothstep(0.10, 0.20, abs(body.x));
    let zone = clamp(
        max(max(head_face * (1.0 - crown_hair * 0.82), neck_chest * 0.88), arms * 0.78),
        0.0,
        1.0,
    );
    return zone * dielectric * not_black * not_heavy_cloth;
}

fn direct_pbr(
    n: vec3f,
    outline: vec3f,
    t: vec3f,
    b: vec3f,
    v: vec3f,
    l: vec3f,
    radiance: vec3f,
    albedo: vec3f,
    metallic: f32,
    alpha: f32,
    alpha2: f32,
    aniso: f32,
    f0: vec3f,
    n_dot_v: f32,
    ms_gain: vec3f,
    sss_weight: f32,
    sss_colour: vec3f,
    curvature: f32,
    sebum_weight: f32,
    sebum_alpha2: f32,
) -> vec3f {
    let n_dot_l = max(dot(n, l), 0.0);
    let n_soft = normalize(mix(n, outline, 0.52));
    let soft_ndl = dot(n_soft, l);
    let wrap_w = 0.24 + 0.26 * curvature;
    let wrapped = clamp((soft_ndl + wrap_w) / (1.0 + wrap_w), 0.0, 1.0);
    if (n_dot_l <= 0.0 && (sss_weight <= 1e-4 || wrapped <= 1e-4)) {
        return vec3f(0.0);
    }

    var specular = vec3f(0.0);
    var kd = vec3f(1.0 - metallic);
    if (n_dot_l > 0.0) {
        let h = normalize(v + l);
        let n_dot_h = max(dot(n, h), 0.0);
        let v_dot_h = max(dot(v, h), 0.0);
        let f = f_schlick(v_dot_h, f0);
        var spec_term = 0.0;
        if (aniso > 0.01) {
            let aspect = sqrt(max(1.0 - 0.9 * aniso, 0.08));
            let at = max(alpha / aspect, 0.002);
            let ab = max(alpha * aspect, 0.002);
            let d = d_ggx_aniso(dot(t, h), dot(b, h), n_dot_h, at, ab);
            let vis = v_smith_ggx_aniso(
                dot(t, v), dot(b, v), n_dot_v,
                dot(t, l), dot(b, l), n_dot_l,
                at, ab,
            );
            spec_term = d * vis;
        } else {
            spec_term = d_ggx(n_dot_h, alpha2) * v_smith_ggx_correlated(n_dot_v, n_dot_l, alpha2);
        }
        specular = (spec_term * f * ms_gain) * n_dot_l;
        // Subtle secondary epidermal oil/sebum micro-lobe on dry skin (dual-lobe skin BRDF).
        if (sebum_weight > 1e-4) {
            let ds = d_ggx(n_dot_h, sebum_alpha2);
            let vs = v_smith_ggx_correlated(n_dot_v, n_dot_l, sebum_alpha2);
            specular += (ds * vs) * f * (sebum_weight * n_dot_l);
        }
        kd = (vec3f(1.0) - f) * (1.0 - metallic);
    }

    // Pre-Integrated Skin Subsurface Scattering: RGB-split soft normal diffuse + curvature-driven
    // hemoglobin wrap across the terminator + subtle backlit thin-feature translucency.
    var diffuse_lit = vec3f(n_dot_l);
    if (sss_weight > 1e-4) {
        let scatter_band = max(wrapped - n_dot_l, 0.0) * (0.42 + 0.58 * curvature);
        let soft_fill = max(soft_ndl, 0.0) - n_dot_l;
        let backlit = pow(clamp(dot(v, -(l + outline * 0.35)), 0.0, 1.0), 3.2) * curvature * 0.24;
        let skin_term = max(
            vec3f(n_dot_l) * (1.0 - 0.18 * sss_weight)
                + sss_colour * (scatter_band * 0.85 + backlit)
                + vec3f(max(soft_fill, 0.0) * 0.24),
            vec3f(0.0),
        );
        diffuse_lit = mix(diffuse_lit, skin_term, sss_weight);
    }
    let diffuse = kd * albedo / PI * diffuse_lit;
    return (diffuse + specular) * radiance;
}

// --- Hyper-realistic physically-based skin sweat & liquid droplet clearcoat ---

fn hash21(p: vec2f) -> f32 {
    var q = fract(p * vec2f(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn hash22(p: vec2f) -> vec2f {
    var q = fract(vec3f(p.xyx) * vec3f(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yzx + 33.33);
    return fract((q.xx + q.yz) * q.zy);
}

fn fbm3(p: vec3f) -> f32 {
    return noise3(p) * 0.54
        + noise3(p * 2.07 + vec3f(11.3, 7.1, 19.7)) * 0.30
        + noise3(p * 4.19 + vec3f(3.7, 23.9, 5.3)) * 0.16;
}

// Clinging hemispherical sweat beads with gravity sag and analytical dome gradients.
// Returns (grad_u, grad_v, bead_mask, dome_height).
fn sweat_static_beads(p: vec2f, density: f32, slope: f32, seed: f32) -> vec4f {
    let cell = floor(p);
    let local = fract(p) - 0.5;
    let keep = hash21(cell * 1.37 + vec2f(seed, seed * 0.71));
    let present = smoothstep(0.0, 0.28, density - keep);
    if (present <= 1e-4) {
        return vec4f(0.0);
    }
    let rnd = hash22(cell + seed);
    let center = (rnd - 0.5) * 0.50;
    let rad = mix(0.085, 0.215, hash21(cell * 2.17 + vec2f(seed * 1.3, 4.1)))
        * (0.52 + 0.48 * present);
    let d = local - center;
    // Gravity pulls clinging drops slightly fuller at the bottom lip on steep surfaces.
    let sag_y = mix(1.0, select(0.90, 1.16, d.y < 0.0), slope);
    let sag_x = mix(1.0, 1.07, slope);
    let ds = vec2f(d.x * sag_x, d.y * sag_y) / max(rad, 1e-4);
    let r2 = dot(ds, ds);
    if (r2 >= 1.0) {
        return vec4f(0.0);
    }
    let h = sqrt(max(1.0 - r2, 0.0));
    let contact = smoothstep(1.0, 0.64, r2);
    let grad = (-ds / max(h, 0.22)) * contact * present;
    let mask = smoothstep(1.0, 0.76, r2) * present;
    return vec4f(grad.x, grad.y, mask, h * present);
}

// Stick-slip gravity-driven sweat rivulets: meandering teardrop heads, evaporating wet trails,
// and stranded satellite micro-beads running strictly downward (-Y) along body-space gravity.
// Returns (grad_u, grad_v, drop_mask, trail_mask).
fn sweat_rivulets(p: vec2f, activity: f32, seconds: f32, flow: f32, seed: f32) -> vec4f {
    let uv = vec2f(p.x, p.y * 0.26);
    let col = floor(uv.x);
    let col_seed = hash21(vec2f(col, seed));
    let yv = uv.y + col_seed * 13.7;
    let row = floor(yv);
    let local = vec2f(fract(uv.x) - 0.5, fract(yv) - 0.5);

    let speed = (0.14 + 0.19 * hash21(vec2f(col, row + seed * 1.7))) * max(flow, 0.0);
    let t_col = seconds * speed + hash21(vec2f(col * 3.1, row * 2.3 + seed)) * 9.0;
    let cycle = floor(t_col);
    let phase = fract(t_col);
    // Stick-slip progression: surface tension holds the drop until mass overcomes friction.
    let slide = phase - 0.135 * sin(phase * 6.2831853);
    let drop_y = 0.41 - slide * 0.82;

    let col_keep = hash21(vec2f(col * 1.9 + seed, row * 5.7 + cycle * 3.1));
    let activity_mask = smoothstep(0.0, 0.28, activity - col_keep);
    let life = smoothstep(0.0, 0.12, phase) * smoothstep(1.0, 0.78, phase) * activity_mask;
    if (life <= 1e-4) {
        return vec4f(0.0);
    }

    let path_phase = hash21(vec2f(col, cycle + seed * 2.1)) * 6.2831853;
    let wiggle = 0.19 * sin(yv * 4.2 + path_phase) + 0.065 * sin(yv * 10.5 + col * 2.7);
    let dx = local.x - wiggle;
    let dy = local.y - drop_y;

    // Elongated teardrop head: rounded fuller belly below, tapered neck above.
    let hd = vec2f(dx / 0.115, dy / select(0.048, 0.032, dy < 0.0));
    let hr2 = dot(hd, hd);
    let hh = sqrt(max(1.0 - hr2, 0.0));
    let head_mask = smoothstep(1.0, 0.68, hr2) * life;
    let head_grad = (-hd / max(hh, 0.24)) * smoothstep(1.0, 0.55, hr2) * life * 1.25;

    // Evaporating wet rivulet streak trailing above the sliding drop.
    let above = local.y - drop_y;
    let trail_t = clamp(above / 0.65, 0.0, 1.0);
    let trail_w = mix(0.062, 0.015, trail_t);
    let trail_env = smoothstep(0.0, 0.025, above) * smoothstep(0.68, 0.06, above) * life;
    let trail_mask = smoothstep(trail_w, trail_w * 0.22, abs(dx)) * trail_env;
    let trail_grad = vec2f(-dx / max(trail_w, 0.01) * 0.42 * trail_mask, 0.0);

    // Stranded satellite micro-beads clinging along the fresh wet trail.
    let sat_y = fract(yv * 8.0) - 0.5;
    let sat_id = floor(yv * 8.0);
    let sat_on = step(0.42, hash21(vec2f(col + sat_id * 0.37, cycle + 11.1)));
    let sat_d = vec2f(dx / 0.048, sat_y / 0.28);
    let sat_r2 = dot(sat_d, sat_d);
    let sat_h = sqrt(max(1.0 - sat_r2, 0.0));
    let sat_mask = smoothstep(1.0, 0.60, sat_r2) * trail_env * sat_on * 0.85;
    let sat_grad = (-sat_d / max(sat_h, 0.28)) * sat_mask * 0.80;

    let grad = head_grad + trail_grad + sat_grad;
    return vec4f(grad.x, grad.y, clamp(max(head_mask, sat_mask), 0.0, 1.0), clamp(trail_mask, 0.0, 1.0));
}

struct SweatSample {
    coat_normal: vec3f,
    coat_weight: f32,
    coat_roughness: f32,
    wet_film: f32,
    bead_height: f32,
    bead_rim: f32,
};

fn eval_skin_sweat(
    body: vec3f,
    bind_n_raw: vec3f,
    normal: vec3f,
    albedo: vec3f,
    raw_rough: f32,
    metallic: f32,
    seconds: f32,
    body_foot: f32,
) -> SweatSample {
    let intensity = pbr.sweat.x;
    let beads_amt = pbr.sweat.y;
    let flow = pbr.sweat.z;
    let skin_focus = pbr.sweat.w;

    let bn = normalize(bind_n_raw);
    // Dielectric & surface calibration: metals stay dry unless full-body rain mode is chosen;
    // ultra-dark boots/straps and ultra-matte cloth attenuate softly while keeping all fantasy
    // skin hues (blue tiefling, green orc, dark/pale human) fully responsive.
    let dielectric = 1.0 - smoothstep(0.08, 0.26, metallic);
    let luma = dot(albedo, vec3f(0.2126, 0.7152, 0.0722));
    let not_dark_leather = smoothstep(0.012, 0.055, luma);
    let not_heavy_cloth = 1.0 - smoothstep(0.86, 0.97, raw_rough) * 0.55;
    let material_skin = dielectric * mix(0.25, 1.0, not_dark_leather) * not_heavy_cloth;

    // Anatomical perspiration zones in normalized body height (0 = feet, 1 = crown).
    let head_face = smoothstep(0.76, 0.84, body.y) * (1.0 - smoothstep(0.955, 0.995, body.y));
    let crown_hair = smoothstep(0.91, 0.96, body.y) * smoothstep(0.35, 0.75, bn.y);
    let neck_chest = smoothstep(0.58, 0.68, body.y) * (1.0 - smoothstep(0.82, 0.89, body.y));
    let arms = smoothstep(0.42, 0.52, body.y) * (1.0 - smoothstep(0.76, 0.84, body.y))
        * smoothstep(0.10, 0.20, abs(body.x));
    let lower_body = smoothstep(0.24, 0.56, body.y) * 0.42;
    let anatomical = clamp(
        max(max(head_face * (1.0 - crown_hair * 0.78), neck_chest * 0.94), max(arms * 0.82, lower_body)),
        0.08,
        1.0,
    );
    let zone_mask = mix(1.0, anatomical * material_skin, skin_focus);

    // Organic 3-octave FBM perspiration blotch map: real sweat pools in hot spots before merging.
    let patch_n = fbm3(body * vec3f(7.5, 6.5, 7.5) + vec3f(1.3, -0.4, 2.7));
    let hot_spot = smoothstep(0.68 - intensity * 0.62, 0.96 - intensity * 0.38, patch_n);
    let sheen_base = clamp((hot_spot * 0.75 + intensity * 0.35) * intensity, 0.0, 1.0) * zone_mask;

    // High-frequency epidermal micro-pore sparkle breaks the sheen into organic skin texture.
    let pore_a = noise3(body * 240.0);
    let pore_b = noise3(body * 410.0 + vec3f(7.3, 13.1, 5.9));
    let pore_h = pore_a * 0.6 + pore_b * 0.4;
    let pore_aa = 1.0 - smoothstep(0.0022, 0.0075, body_foot);
    let pore_grad = vec2f(
        (noise3(body * 240.0 + vec3f(0.15, 0.0, 0.0)) - pore_a),
        (noise3(body * 240.0 + vec3f(0.0, 0.15, 0.0)) - pore_a),
    ) * (2.6 * pore_aa * sheen_base);

    // Seamless bind-pose triplanar weights (XY front/back, ZY left/right, XZ upward pools).
    let tw_raw = pow(abs(bn), vec3f(4.0));
    let tw = tw_raw / max(tw_raw.x + tw_raw.y + tw_raw.z, 1e-4);
    let slope = sqrt(max(1.0 - normal.y * normal.y, 0.0));
    // Consistent horizontal sign so left/right/front/back droplet normals align with world gravity.
    let uv_xy = vec2f(body.x * select(-1.0, 1.0, bn.z >= 0.0), body.y);
    let uv_zy = vec2f(-body.z * select(-1.0, 1.0, bn.x >= 0.0), body.y);
    let uv_xz = vec2f(body.x, body.z);

    // Band-limit each droplet scale using screen-space body footprint so distant views never shimmer.
    let micro_scale = 145.0;
    let med_scale = 54.0;
    let riv_scale = 26.0;
    let aa_micro = 1.0 - smoothstep(0.28, 0.95, body_foot * micro_scale);
    let aa_med = 1.0 - smoothstep(0.32, 1.05, body_foot * med_scale);
    let aa_riv = 1.0 - smoothstep(0.35, 1.15, body_foot * riv_scale);

    let bead_drive = clamp(sheen_base * (0.45 + 0.75 * beads_amt), 0.0, 1.0);
    let riv_drive = clamp((intensity - 0.18) * 1.25 * zone_mask * (0.35 + 0.65 * beads_amt) * slope, 0.0, 1.0);

    // Layer A: dense dewy micro-beads across all three triplanar axes.
    let micro_xy = sweat_static_beads(uv_xy * micro_scale, bead_drive * 0.88, slope, 1.7);
    let micro_zy = sweat_static_beads(uv_zy * micro_scale, bead_drive * 0.88, slope, 4.3);
    let micro_xz = sweat_static_beads(uv_xz * micro_scale, bead_drive * 0.92, 0.0, 7.9);
    let micro = micro_xy * tw.z + micro_zy * tw.x + micro_xz * tw.y;

    // Layer B: medium clinging sweat drops (slightly larger on brow, shoulders, cheekbones).
    let med_xy = sweat_static_beads(uv_xy * med_scale, bead_drive * 0.62, slope, 13.1);
    let med_zy = sweat_static_beads(uv_zy * med_scale, bead_drive * 0.62, slope, 19.3);
    let med_xz = sweat_static_beads(uv_xz * med_scale, bead_drive * 0.72, 0.0, 23.7);
    let med = med_xy * tw.z + med_zy * tw.x + med_xz * tw.y;

    // Layer C: dynamic stick-slip gravity rivulets + trails on vertical faces (XY and ZY).
    let vert_w = max(tw.z + tw.x, 1e-4);
    let riv_xy = sweat_rivulets(uv_xy * riv_scale, riv_drive, seconds, flow, 31.4);
    let riv_zy = sweat_rivulets(uv_zy * riv_scale, riv_drive, seconds, flow, 47.2);
    let riv = (riv_xy * tw.z + riv_zy * tw.x) * (1.0 - tw.y) / vert_w * (tw.z + tw.x);

    // World-space gravity tangent basis so every droplet dome faces the sky & key light accurately.
    let up_ref = select(vec3f(0.0, 1.0, 0.0), vec3f(0.0, 0.0, 1.0), abs(normal.y) > 0.985);
    let grav_up = normalize(up_ref - normal * dot(up_ref, normal));
    let grav_right = normalize(cross(grav_up, normal));

    let bead_strength = beads_amt * (0.45 + 0.55 * intensity);
    let grad = pore_grad * 0.22
        + micro.xy * (0.36 * aa_micro * bead_strength)
        + med.xy * (0.68 * aa_med * bead_strength)
        + riv.xy * (0.82 * aa_riv * bead_strength);
    let coat_normal = normalize(normal + grav_right * grad.x + grav_up * grad.y);

    let bead_mask = clamp(
        max(max(micro.z * 0.65, med.z * 0.95), riv.z) * bead_strength,
        0.0,
        1.0,
    );
    let trail_mask = clamp(riv.w * bead_strength, 0.0, 1.0);
    let bead_height = clamp(max(max(micro.w * 0.45, med.w * 0.85), riv.z * 0.95) * bead_strength, 0.0, 1.0);
    // Subtle dark meniscus contact ring right around the outer perimeter of larger beads.
    let bead_rim = clamp(smoothstep(0.05, 0.35, bead_mask) * (1.0 - smoothstep(0.28, 0.72, bead_height)), 0.0, 1.0);

    // Sub-pixel droplets gracefully fold their micro-normal variance into clearcoat roughness.
    let subpixel_var = (1.0 - aa_micro) * 0.055 * bead_strength + (1.0 - aa_med) * 0.045 * bead_strength;
    let film_rough = mix(0.27, 0.13, clamp(sheen_base * 0.9 + pore_h * 0.25, 0.0, 1.0));
    let drop_rough = 0.032;
    let trail_rough = 0.078;
    let base_coat_rough = mix(mix(film_rough, trail_rough, trail_mask), drop_rough, bead_mask);
    let coat_roughness = clamp(base_coat_rough + subpixel_var, 0.03, 0.42);

    let coat_weight = clamp(
        sheen_base * (0.62 + 0.38 * pore_h) + trail_mask * 0.78 + bead_mask * 1.0,
        0.0,
        1.0,
    );
    let wet_film = clamp(sheen_base * 0.82 + trail_mask * 0.65 + bead_mask * 0.90, 0.0, 1.0);

    return SweatSample(coat_normal, coat_weight, coat_roughness, wet_film, bead_height, bead_rim);
}

fn clearcoat_direct(
    nc: vec3f,
    v: vec3f,
    l: vec3f,
    radiance: vec3f,
    coat_alpha2: f32,
    c_ndv: f32,
    coat_f0: vec3f,
) -> vec3f {
    let c_ndl = max(dot(nc, l), 0.0);
    if (c_ndl <= 0.0) {
        return vec3f(0.0);
    }
    let h = normalize(v + l);
    let c_ndh = max(dot(nc, h), 0.0);
    let c_vdh = max(dot(v, h), 0.0);
    let d = d_ggx(c_ndh, coat_alpha2);
    let vis = v_smith_ggx_correlated(c_ndv, c_ndl, coat_alpha2);
    let f = f_schlick(c_vdh, coat_f0);
    return (d * vis) * f * radiance * c_ndl;
}

// Stochastic microfacet glint kernel (Deliot/Belcour-inspired): evaluates discrete micro-normals
// on a seamless 3D bind-space grid against the sun half-vector `H` with screen-space footprint
// band-limiting so forged steel, polished armor edges, gold trim, and wet beads sparkle crisply
// in HDR (feeding Cinema Bloom) without static aliasing noise.
fn glint_layer(
    p: vec2f,
    h_ts: vec2f,
    slope_spread: f32,
    sharpness: f32,
    seed: f32,
) -> f32 {
    let cell = floor(p);
    let f = fract(p) - 0.5;
    let rnd = hash22(cell + seed);
    let rnd2 = hash22(cell * 1.91 + vec2f(seed * 1.7, 7.3));
    // Microfacet centroid inside the cell and random normal slope inside the roughness cone.
    let center = (rnd - 0.5) * 0.56;
    let facet_r2 = dot(f - center, f - center);
    let facet_mask = 1.0 - smoothstep(0.015, 0.095, facet_r2);
    let micro_slope = (rnd2 - 0.5) * 2.0 * slope_spread;
    let dh = h_ts - micro_slope;
    let align = exp(-dot(dh, dh) * sharpness);
    let spark_prob = step(0.46, hash21(cell * 2.71 + seed));
    return facet_mask * align * spark_prob;
}

fn eval_microfacet_glints(
    body: vec3f,
    bind_n_raw: vec3f,
    n: vec3f,
    t: vec3f,
    b: vec3f,
    v: vec3f,
    l: vec3f,
    roughness: f32,
    body_foot: f32,
) -> f32 {
    let n_dot_l = max(dot(n, l), 0.0);
    if (n_dot_l <= 0.02) {
        return 0.0;
    }
    let h = normalize(v + l);
    let n_dot_h = max(dot(n, h), 0.0);
    if (n_dot_h <= 0.45) {
        return 0.0;
    }
    // Project half-vector into the surface's tangent slope plane.
    let h_ts = vec2f(dot(t, h), dot(b, h)) / max(n_dot_h, 0.25);
    let bn = normalize(bind_n_raw);
    let tw_raw = pow(abs(bn), vec3f(4.0));
    let tw = tw_raw / max(tw_raw.x + tw_raw.y + tw_raw.z, 1e-4);

    let spread = clamp(roughness * 0.55 + 0.06, 0.08, 0.48);
    // Two spatial scales (fine forged grain + crisp specular facets) band-limited by pixel footprint.
    let s1 = 165.0;
    let s2 = 310.0;
    let aa1 = 1.0 - smoothstep(0.32, 1.10, body_foot * s1);
    let aa2 = 1.0 - smoothstep(0.32, 1.05, body_foot * s2);
    let sharp = mix(240.0, 95.0, clamp(body_foot * 140.0, 0.0, 1.0));

    let g1 = glint_layer(body.xy * s1, h_ts, spread, sharp, 3.1) * tw.z
        + glint_layer(body.zy * s1, h_ts, spread, sharp, 8.7) * tw.x
        + glint_layer(body.xz * s1, h_ts, spread, sharp, 14.3) * tw.y;
    let g2 = glint_layer(body.xy * s2, h_ts, spread * 0.85, sharp * 1.25, 21.9) * tw.z
        + glint_layer(body.zy * s2, h_ts, spread * 0.85, sharp * 1.25, 29.5) * tw.x
        + glint_layer(body.xz * s2, h_ts, spread * 0.85, sharp * 1.25, 37.1) * tw.y;

    return (g1 * aa1 * 0.72 + g2 * aa2 * 0.55) * n_dot_l;
}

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
        // Stay in bind space. A radial mask used to paint an entire sleeve
        // or boot in a single column. Confine the wear to the ribs, preserve
        // the underlying albedo and feather each narrow trail at TV distance.
        let chest = (body.xy - vec2f(0.019,0.678)) / vec2f(0.118,0.139);
        let grain = noise3(body*98.0);
        let region = 1.0 - smoothstep(0.39,1.04,length(chest)+0.21*(grain-0.5));
        let lane = body.x*94.0 + (noise3(body*28.0)-0.5)*0.29;
        let column = floor(lane);
        let top = 0.67 + 0.069*hash3(vec3f(column,1.0,0.0));
        let run = 0.041 + 0.12*hash3(vec3f(column,2.0,0.0));
        let down = (top-body.y)/run;
        let band = smoothstep(-0.08,0.1,down)*(1.0-smoothstep(0.75,1.0,down));
        let line = 1.0-smoothstep(0.07,0.27,abs(fract(lane)-0.5)+0.11*down);
        let runs = step(0.62,hash3(vec3f(column,3.0,0.0)))*line*band;
        let flecks = smoothstep(0.64,0.86,grain)*smoothstep(0.33,0.62,noise3(body*36.0));
        let mark = region*max(runs,flecks)*blood.a;
        let stain = colour*vec3f(0.34,0.08,0.07)+blood.rgb*0.035;
        colour=mix(colour,stain,mark*0.87);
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

fn hidden(alpha: f32, position: vec4f) -> bool {
    let fade = figure.looks.x;
    return alpha < 0.5 || (fade < 0.999 && hash2(floor(position.xy)) > fade);
}

fn shade(
    input: Out,
    front: bool,
    texel: vec4f,
    mapped: vec3f,
    occlusion: f32,
    roughness_in: f32,
    metallic_in: f32,
    change: f32,
    body_foot: f32,
    curvature: f32,
) -> vec4f {
    if (hidden(texel.a, input.position)) {
        discard;
    }
    let normal_scale = figure.pbr_factors.z * pbr.overrides.z;
    let normal = surface_normal(input, front, mapped, normal_scale);
    let outline = select(-1.0, 1.0, front) * normalize(input.normal);
    let view = normalize(camera.eye.xyz - input.world);
    let n_dot_v = max(dot(normal, view), 1e-4);
    let seconds = camera.eye.w;
    let dressed = dress(texel.rgb * figure.tint.rgb, input.body, normal, outline, view, seconds);

    // Strip near-zero metallic noise (0.02..0.07) baked into auto-textured skin/cloth maps while
    // keeping genuine metallic armor & blades (>= 0.16) untouched, then apply user metallic bias.
    let raw_metal = clamp(metallic_in * figure.pbr_factors.x, 0.0, 1.0);
    let clean_metal = raw_metal * smoothstep(0.06, 0.16, raw_metal);
    let metallic = clamp(clean_metal + pbr.overrides.y, 0.0, 1.0);

    // Auto-textured GLBs bake matte organic surfaces (skin, fabric) overly glossy (~0.42).
    // Lift dielectric roughness softly into the natural skin/matte range while keeping metals crisp.
    let raw_rough = clamp(roughness_in * figure.pbr_factors.y, 0.04, 1.0);
    let dielectric = 1.0 - smoothstep(0.12, 0.35, metallic);
    let calibrated_rough = mix(raw_rough, mix(0.58, 1.0, raw_rough), dielectric * 0.62);
    var roughness = clamp(calibrated_rough * pbr.overrides.x, 0.06, 1.0);

    // Pre-Integrated Skin Subsurface Scattering & subtle natural sebum micro-lobe (skinned
    // characters only; rigid weapons and bare metal armor stay opaque Cook-Torrance PBR).
    let is_character = figure.looks.y > 1.5;
    let sss_weight = select(
        0.0,
        eval_skin_mask(input.body, input.bind_normal, dressed.colour, raw_rough, metallic),
        is_character,
    );
    let sss_colour = skin_scatter_colour(dressed.colour);
    let sebum_weight = sss_weight * 0.14;
    let sebum_a = 0.28 * 0.28;
    let sebum_a2_raw = max(sebum_a * sebum_a, 1e-4);
    let sebum_alpha2 = select(sebum_a2_raw, widened_alpha2(sebum_a2_raw, change), camera.size.z > 0.5);

    // Physically-based skin sweat & liquid droplets (skinned characters only; rigid weapons stay dry).
    let sweat_active = pbr.sweat.x > 0.001 && is_character;
    var albedo = dressed.colour;
    var sweat = SweatSample(normal, 0.0, 0.25, 0.0, 0.0, 0.0);
    if (sweat_active) {
        sweat = eval_skin_sweat(
            input.body,
            input.bind_normal,
            normal,
            albedo,
            raw_rough,
            metallic,
            seconds,
            body_foot,
        );
        // Porous wet darkening + deeper saturation via total internal reflection in the water film,
        // plus a delicate meniscus contact shadow rim around raised sweat droplets.
        let wet = sweat.wet_film;
        albedo = pow(max(albedo, vec3f(1e-4)), vec3f(1.0 + wet * 0.14)) * (1.0 - wet * 0.16);
        albedo *= (1.0 - sweat.bead_rim * 0.14);
        // Keep base skin naturally matte so the clearcoat water layer provides the sharp glint.
        roughness = mix(roughness, max(roughness * 0.86, 0.42), wet * 0.45);
    }

    let ao_amount = clamp(figure.pbr_factors.w * pbr.fill_colour_ao.w, 0.0, 1.0);
    let ao = mix(1.0, occlusion, ao_amount);
    // Colored multi-bounce skin occlusion prevents facial crevices from turning dead grey.
    let ao_skin = mix(vec3f(ao), pow(vec3f(max(ao, 1e-3)), vec3f(1.0) - sss_colour * 0.45), sss_weight * 0.65);

    let alpha = roughness * roughness;
    let alpha2_raw = max(alpha * alpha, 1e-4);
    let alpha2 = select(alpha2_raw, widened_alpha2(alpha2_raw, change), camera.size.z > 0.5);
    // Soft dielectric F0 = 0.028 (natural skin IOR ~1.4) smoothly blending to albedo for metals.
    let f0 = mix(vec3f(0.028), albedo, metallic);
    // Turquin / Kulla-Conty multi-scattering GGX energy compensation keeps rough metals luminous.
    let ms_gain = multi_scatter_gain(f0, roughness, n_dot_v);

    // Orthonormal surface tangent frame for anisotropic brushed-metal highlights & microfacet glints.
    let raw_t = input.tangent.xyz - normal * dot(input.tangent.xyz, normal);
    let fallback_t = select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 0.0, 1.0), abs(normal.x) > 0.9);
    let surf_t = normalize(select(
        fallback_t - normal * dot(fallback_t, normal),
        raw_t,
        dot(raw_t, raw_t) > 1e-7,
    ));
    let surf_b = normalize(cross(normal, surf_t) * select(1.0, -1.0, input.tangent.w < 0.0));
    // Anisotropic brushed metal / machined steel activates on metallic armor, weapons, and buckles.
    let metal_mask = smoothstep(0.18, 0.55, metallic);
    let aniso = clamp(
        pbr.cinema.x * metal_mask * (1.0 - smoothstep(0.68, 0.96, roughness)),
        0.0,
        0.92,
    );

    // Direct Cook-Torrance Anisotropic/Multi-Scatter GGX + Pre-Integrated Skin SSS.
    let key_dir = normalize(pbr.key_dir_intensity.xyz);
    let key_rad = pbr.key_colour_ibl.rgb * pbr.key_dir_intensity.w;
    let fill_dir = normalize(pbr.fill_dir_intensity.xyz);
    let fill_rad = pbr.fill_colour_ao.rgb * pbr.fill_dir_intensity.w;
    let direct = direct_pbr(
        normal, outline, surf_t, surf_b, view, key_dir, key_rad, albedo, metallic, alpha, alpha2,
        aniso, f0, n_dot_v, ms_gain, sss_weight, sss_colour, curvature, sebum_weight, sebum_alpha2,
    ) + direct_pbr(
        normal, outline, surf_t, surf_b, view, fill_dir, fill_rad, albedo, metallic, alpha, alpha2,
        aniso, f0, n_dot_v, ms_gain, sss_weight, sss_colour, curvature, sebum_weight, sebum_alpha2,
    );

    // Indirect HDR Image-Based Lighting: energy-conserving SH diffuse + 128px 6-mip GGX specular
    // with Lagarde anisotropic reflection bending and multi-scattering compensation.
    let env_rot = pbr.overrides.w;
    let diffuse_n = normalize(mix(normal, outline, sss_weight * 0.45));
    let env_n = rotate_env(diffuse_n, env_rot);
    var ibl_n = normal;
    if (aniso > 0.01) {
        let aniso_t = cross(surf_b, view);
        if (dot(aniso_t, aniso_t) > 1e-6) {
            let bent = normalize(cross(normalize(aniso_t), surf_b));
            ibl_n = normalize(mix(normal, bent, aniso * clamp(5.0 * roughness, 0.0, 1.0) * 0.62));
        }
    }
    let refl_world = reflect(-view, ibl_n);
    let refl = rotate_env(refl_world, env_rot);
    let ks_ibl = f_schlick_roughness(n_dot_v, f0, roughness);
    let kd_ibl = (vec3f(1.0) - ks_ibl) * (1.0 - metallic);
    let ibl_diffuse = sh_irradiance(env_n) * albedo * kd_ibl * ao_skin;
    let mip = clamp(roughness * IBL_MAX_MIP, 0.0, IBL_MAX_MIP);
    let prefiltered = textureSampleLevel(ibl_cube, ibl_sampler, refl, mip).rgb;
    let spec_brdf = env_brdf_approx(f0, roughness, n_dot_v) * ms_gain;
    // Horizon specular occlusion prevents grazing normal-map bumps from picking up sky leaks.
    let horizon = clamp(1.0 + dot(refl_world, outline), 0.0, 1.0);
    let spec_occ = horizon * horizon * mix(1.0, ao, 0.5);
    var ibl_spec = prefiltered * spec_brdf * spec_occ * ao;
    if (sebum_weight > 1e-4) {
        let sebum_env = textureSampleLevel(ibl_cube, ibl_sampler, refl, 0.28 * IBL_MAX_MIP).rgb;
        ibl_spec += sebum_env * env_brdf_approx(vec3f(0.028), 0.28, n_dot_v) * spec_occ * ao * sebum_weight;
    }
    let ibl = (ibl_diffuse + ibl_spec) * pbr.key_colour_ibl.w;

    var lit = direct + ibl;

    // Stochastic microfacet HDR glints on forged steel, polished armor edges, frost, and wet beads.
    let glint_eligible = clamp(
        metal_mask * (1.0 - smoothstep(0.65, 0.92, roughness))
            + sweat.bead_height * 0.85
            + figure.body[FROST].a * 0.85,
        0.0,
        1.0,
    );
    if (pbr.cinema.y > 0.001 && glint_eligible > 0.02) {
        let g_key = eval_microfacet_glints(
            input.body, input.bind_normal, normal, surf_t, surf_b, view, key_dir, roughness, body_foot,
        );
        let glint_tint = mix(vec3f(1.0), f0 * 1.45, metal_mask);
        // True HDR peak radiance (> 2.0) feeds Cinema Bloom into crisp photographic sparkles.
        lit += key_rad * glint_tint * (g_key * pbr.cinema.y * glint_eligible * 1.45);
    }

    // Unified Energy-Conserving Clearcoat (KHR_materials_clearcoat):
    // - Skin sweat uses water IOR (F0 = 0.0204) with perturbed droplet/rivulet dome normals.
    // - Hard painted/enameled/metallic armor & weapons use lacquer IOR (F0 = 0.04) when clearcoat > 0.
    // Dry matte skin (`sss_weight`) and matte cloth stay strictly free of lacquer.
    let hard_surface = (1.0 - sss_weight)
        * (metal_mask * 0.85 + (1.0 - smoothstep(0.45, 0.72, raw_rough)) * 0.65);
    let lacquer_weight = clamp(pbr.cinema.z * hard_surface, 0.0, 0.85);
    let use_wet_coat = sweat_active && sweat.coat_weight > lacquer_weight;
    let total_coat_weight = select(lacquer_weight, sweat.coat_weight, use_wet_coat);
    if (total_coat_weight > 1e-4) {
        let coat_n = select(normal, sweat.coat_normal, use_wet_coat);
        let coat_rough = select(0.068, sweat.coat_roughness, use_wet_coat);
        let coat_f0 = select(LACQUER_F0, WATER_F0, use_wet_coat);
        let c_ndv = max(dot(coat_n, view), 1e-4);
        let c_alpha = coat_rough * coat_rough;
        let c_a2_raw = max(c_alpha * c_alpha, 2e-5);
        let c_a2 = select(c_a2_raw, widened_alpha2(c_a2_raw, change * 0.45), camera.size.z > 0.5);
        let coat_direct = clearcoat_direct(coat_n, view, key_dir, key_rad, c_a2, c_ndv, coat_f0)
            + clearcoat_direct(coat_n, view, fill_dir, fill_rad, c_a2, c_ndv, coat_f0);

        let coat_refl_w = reflect(-view, coat_n);
        let coat_refl = rotate_env(coat_refl_w, env_rot);
        let coat_mip = clamp(coat_rough * IBL_MAX_MIP, 0.0, IBL_MAX_MIP);
        let coat_env = textureSampleLevel(ibl_cube, ibl_sampler, coat_refl, coat_mip).rgb;
        let coat_brdf = env_brdf_approx(coat_f0, coat_rough, c_ndv);
        let coat_horizon = clamp(1.0 + dot(coat_refl_w, outline), 0.0, 1.0);
        let coat_occ = coat_horizon * coat_horizon * mix(1.0, ao, 0.35);
        let coat_ibl = coat_env * coat_brdf * coat_occ * pbr.key_colour_ibl.w * ao;

        var wet_extra = vec3f(0.0);
        if (sweat_active && sweat.wet_film > 1e-4) {
            let caustic_dir = max(dot(sweat.coat_normal, key_dir) - dot(normal, key_dir), 0.0);
            let caustic = albedo * key_rad * (sweat.bead_height * pow(caustic_dir, 1.25) * 0.48);
            let raw_ndl = dot(normal, key_dir);
            let wrap = clamp((raw_ndl + 0.38) / 1.38, 0.0, 1.0) - max(raw_ndl, 0.0);
            let sss_tint = mix(albedo, albedo * vec3f(1.18, 0.96, 0.88), 0.5);
            let wet_sss = sss_tint * key_rad * (wrap * sweat.wet_film * 0.14 * (1.0 - metallic));
            wet_extra = caustic + wet_sss;
        }

        // Attenuate base layer by clearcoat Fresnel transmission so energy stays conserved.
        let coat_f = f_schlick(c_ndv, coat_f0).x;
        let transmit = 1.0 - total_coat_weight * coat_f;
        lit = lit * transmit + (coat_direct + coat_ibl) * total_coat_weight + wet_extra;
    }

    // Subtle tactical rim light so figures stay legible against dark splat geometry.
    let rim = figure.rim.rgb * figure.rim.a * RIM
        * pow(1.0 - max(dot(outline, view), 0.0), RIM_TIGHTNESS);

    // A soft bounce near the lens picks up a cheek or brow in the shade.
    // Gate it by the existing diffuse response to avoid flattening sunlit
    // faces or adding a second highlight to polished props.
    let shade_level = dot(lit, vec3f(0.2126, 0.7152, 0.0722));
    let in_shade = 1.0 - smoothstep(0.06, 0.38, shade_level);
    let bounce_dir = normalize(view + vec3f(0.0, 0.48, 0.0));
    let wrap = clamp(0.36 + 0.64 * dot(diffuse_n, bounce_dir), 0.0, 1.0);
    let ground_bounce = max(-diffuse_n.y, 0.0) * vec3f(0.24, 0.27, 0.14);
    let bounce = albedo * (vec3f(0.135, 0.149, 0.175) * wrap + ground_bounce) * in_shade
        * (1.0 - metallic) * ao_skin * (0.55 + 1.2 * sss_weight);
    // Soft, warm return on shadowed faces. Position is measured on the
    // bind body so the light stays on the face when a character crouches.
    let face_zone = smoothstep(0.78, 0.87, input.body.y)
        * (1.0 - smoothstep(0.95, 1.0, input.body.y));
    // Generated face maps can contain baked shade below the skin
    // classifier's threshold. A broad card near the lens still reflects
    // on those surfaces. Preserve hue and scale with reflected albedo.
    let card = select(0.0, face_zone * dielectric * in_shade, is_character);
    let relief = 0.30 + 0.70 * max(0.0, dot(diffuse_n, bounce_dir));
    let fill = sqrt(max(albedo, vec3f(0.0))) * vec3f(0.225, 0.175, 0.125);
    let return_light = albedo * vec3f(0.42, 0.33, 0.24)
        * (face_zone * sss_weight * in_shade * wrap * ao_skin)
        + fill * (card * relief * (0.48 + 0.52 * ao));
    // Broad, directional backlight on hair and shoulders. Follow the
    // world key through camera cuts and use the mesh normal so normal-map
    // grain does not make highlights twinkle as the model moves.
    let crown = smoothstep(0.53, 0.90, input.body.y);
    let backlight = max(0.0, dot(outline, normalize(vec3f(-key_dir.x, 0.42, -key_dir.z))));
    let grazing_angle = 1.0 - clamp(dot(view, outline), 0.0, 1.0);
    let contour = grazing_angle * grazing_angle;
    let edge = select(0.0, crown * backlight * contour * in_shade, is_character);
    let hair_light = (vec3f(0.15, 0.125, 0.095) + 0.36 * albedo) * edge * ao_skin;
    var base = lit + bounce + return_light + hair_light + rim + dressed.glow + figure.emissive.rgb;
    // Short blades can project to just a few samples. A broad strip
    // of reflected sky picks up the moving steel, leaving the grip dark.
    let cue = figure.emissive.w;
    if (!is_character && cue > 1.5) {
        // Reflect a broad cool strip across bevels against warm stone.
        // Follow geometric normals so rotation reads without glitter
        // from the fine normal map. Keep the grip and haft unlit here.
        let head = smoothstep(0.38, 0.56, input.body.y);
        let card_normal = normalize(vec3f(-0.32, 0.81, 0.48));
        let reflection = reflect(-view, outline);
        let strip = 1.0 - smoothstep(0.04, 0.32, abs(dot(reflection, card_normal) - 0.36));
        let glint = (0.32 * strip + 0.48 * contour) * (0.24 + 0.76 * in_shade);
        base += vec3f(0.68, 0.84, 1.0) * head * (glint + 0.035 * in_shade);
    } else if (!is_character && cue > 0.0) {
        let steel = smoothstep(0.12, 0.20, input.body.y);
        let sweep = 1.0 - smoothstep(0.01, 0.20, abs(input.body.y - (0.14 + cue * 0.46)));
        let grazing = pow(1.0 - clamp(n_dot_v, 0.0, 1.0), 2.0);
        let sheen = 0.20 + 0.52 * grazing + 0.78 * sweep;
        base += vec3f(0.82, 0.94, 1.0) * steel * sheen * cue;
    } else if (!is_character && cue < 0.0) {
        // The stowed shaft lies in the shade of its harness.
        base *= vec3f(0.62, 0.60, 0.58);
    }
    // Soft-clamp only extreme fireflies on held props while allowing steel bevels (up to 2.2)
    // to legitimately trigger cinema bloom glints.
    if (!is_character) {
        let peak = max(max(base.r, base.g), base.b);
        let over = max(0.0, peak - 2.2);
        let rolled = min(peak, 2.2) + over / (1.0 + 0.85 * over);
        base *= select(1.0, rolled / max(peak, 1e-4), peak > 2.2);
    }
    let grey = dot(base, vec3f(0.2126, 0.7152, 0.0722));
    base = mix(base, vec3f(grey), clamp(figure.flash.w, 0.0, 1.0));
    let core = figure.flash.rgb;
    let hottest = max(max(core.r, core.g), max(core.b, 1e-3));
    let flash = mix(core / hottest * 2.4, vec3f(2.4, 2.3, 2.2), figure.tint.a * 0.5);
    // A hit catches the contour and surface relief without replacing
    // the whole figure with a solid, untextured white silhouette.
    let response = 0.004 + 0.043 * contour + 0.016 * sqrt(clamp(grey, 0.0, 1.0));
    return vec4f(base + flash * (response * figure.tint.a), 1.0);
}

// One sample a pixel, straight into the scene, its velocity and its depth.
@fragment fn fs_model(input: Out, @builtin(front_facing) front: bool) -> Drawn {
    let texel = textureSample(colour_map, colour_sampler, input.uv, 0);
    let mapped = textureSample(material_map, colour_sampler, input.uv, 0).xyz * 2.0 - 1.0;
    let material_mr = textureSample(material_map, colour_sampler, input.uv, 1);
    let occlusion = clamp(material_mr.r, 0.0, 1.0);
    let roughness = clamp(material_mr.g, 0.04, 1.0);
    let metallic = clamp(material_mr.b, 0.0, 1.0);
    let outline = normalize(input.normal);
    let change = spread(dpdx(outline), dpdy(outline)) + spread(dpdx(mapped), dpdy(mapped));
    let body_foot = length(dpdx(input.body)) + length(dpdy(input.body));
    let dn = length(dpdx(outline)) + length(dpdy(outline));
    let dp = max(length(dpdx(input.world)) + length(dpdy(input.world)), 1e-4);
    let curvature = clamp((dn / dp) * 0.022, 0.0, 1.0);
    var out: Drawn;
    out.colour = shade(input, front, texel, mapped, occlusion, roughness, metallic, change, body_foot, curvature);
    out.velocity = velocity(input.now, input.before);
    return out;
}

// Into the figures' four-sample layer, cleared transparent, with its own depth.
@fragment fn fs_model_layer(input: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let texel = textureSample(colour_map, colour_sampler, input.uv, 0);
    let mapped = textureSample(material_map, colour_sampler, input.uv, 0).xyz * 2.0 - 1.0;
    let material_mr = textureSample(material_map, colour_sampler, input.uv, 1);
    let occlusion = clamp(material_mr.r, 0.0, 1.0);
    let roughness = clamp(material_mr.g, 0.04, 1.0);
    let metallic = clamp(material_mr.b, 0.0, 1.0);
    let outline = normalize(input.normal);
    let change = spread(dpdx(outline), dpdy(outline)) + spread(dpdx(mapped), dpdy(mapped));
    let body_foot = length(dpdx(input.body)) + length(dpdy(input.body));
    let dn = length(dpdx(outline)) + length(dpdy(outline));
    let dp = max(length(dpdx(input.world)) + length(dpdy(input.world)), 1e-4);
    let curvature = clamp((dn / dp) * 0.022, 0.0, 1.0);
    let scene = textureLoad(scene_depth, vec2<i32>(input.position.xy), 0);
    if (input.position.z > scene) {
        discard;
    }
    return shade(input, front, texel, mapped, occlusion, roughness, metallic, change, body_foot, curvature);
}

// After the layer, one sample a pixel: only the figure's depth and velocity.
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
