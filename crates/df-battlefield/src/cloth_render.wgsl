// Physically-Based Fabric Renderer for GPU-simulated NeDO cloth garments (`cloth_stage.rs`).
//
// Shares the battle engine's linear-HDR scene target (`SCENE_FORMAT`), velocity target, depth
// buffer, and HDR Image-Based Lighting (`PbrLight` + prefiltered cubemap) with `model.wgsl`.
// Adds fabric-specific PBR shading:
// - Cook-Torrance GGX specular + Smith height-correlated visibility + Schlick Fresnel
// - Estevez-Kulla Charlie microfiber sheen NDF + Neubelt visibility (velvet, wool, silk)
// - Procedural twill/plain/brocade micro-weave normal perturbation & metallic gold hem trim
// - Thin-cloth subsurface transmission/wrap backscatter when lit from behind
// - Double-sided normal flipping with darker interior lining tint for capes/cloaks

struct Camera {
    view_projection: mat4x4<f32>,
    previous: mat4x4<f32>,
    eye: vec4f,
    size: vec4f,
};

struct PbrLight {
    key_dir_intensity: vec4f,
    key_colour_ibl: vec4f,
    fill_dir_intensity: vec4f,
    fill_colour_ao: vec4f,
    overrides: vec4f,
    sweat: vec4f,
    cinema: vec4f,
    sh: array<vec4f, 9>,
};

struct GarmentMaterial {
    // linear RGB base albedo (xyz), roughness (w)
    albedo_roughness: vec4f,
    // linear RGB sheen tint (xyz), sheen strength (w)
    sheen_colour_strength: vec4f,
    // linear RGB hem trim / brocade accent (xyz), trim width in UV (w)
    trim_colour_width: vec4f,
    // x = metallic, y = weave_freq, z = weave_depth, w = subsurface_strength
    fabric_params: vec4f,
    // textile ID, panel width and length in metres, Warden cut
    pattern: vec4f,
    // scale, relief, sheen, trim strength
    surface: vec4f,
};

struct ClothUniform {
    garments: array<GarmentMaterial, 8>,
};

struct VsOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) tangent: vec4f,
    @location(3) uv_meta: vec4f,
    @location(4) now: vec4f,
    @location(5) before: vec4f,
};

struct Drawn {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};

@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<uniform> pbr: PbrLight;
@group(0) @binding(2) var ibl_cube: texture_cube<f32>;
@group(0) @binding(3) var ibl_sampler: sampler;
@group(1) @binding(0) var<uniform> cloth_mat: ClothUniform;

const PI: f32 = 3.14159265359;
const IBL_MAX_MIP: f32 = 5.0;
// Match model.wgsl's toward-eye bias plus deterministic per-garment layer depth offset (normal.w)
// so layered cloth (cape -> tabard -> sash -> mantle -> scarf) never z-fights with body or itself.
const TOWARD_EYE_M: f32 = 0.08;

fn toward_eye(position: vec3f, bias_m: f32) -> vec3f {
    return position + normalize(camera.eye.xyz - position) * bias_m;
}

@vertex fn vs_cloth(
    @location(0) pos: vec4f,
    @location(1) normal: vec4f,
    @location(2) tangent: vec4f,
    @location(3) uv_meta: vec4f,
    @location(4) previous_pos: vec4f,
) -> VsOut {
    var out: VsOut;
    let biased = toward_eye(pos.xyz, TOWARD_EYE_M + normal.w);
    out.position = camera.view_projection * vec4f(biased, 1.0);
    out.now = out.position;
    let was = toward_eye(previous_pos.xyz, TOWARD_EYE_M + normal.w);
    out.before = camera.previous * vec4f(was, 1.0);
    out.world = pos.xyz;
    out.normal = normal.xyz;
    out.tangent = tangent;
    out.uv_meta = uv_meta;
    return out;
}

fn v_smith_ggx_correlated(n_dot_v: f32, n_dot_l: f32, alpha2: f32) -> f32 {
    let ggx_v = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - alpha2) + alpha2);
    let ggx_l = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - alpha2) + alpha2);
    return 0.5 / max(ggx_v + ggx_l, 1e-5);
}

fn f_schlick(cos_theta: f32, f0: vec3f) -> vec3f {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    return f0 + (vec3f(1.0) - f0) * (t2 * t2 * t);
}

fn f_schlick_roughness(cos_theta: f32, f0: vec3f, roughness: f32) -> vec3f {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    let max_f = max(vec3f(1.0 - roughness), f0);
    return f0 + (max_f - f0) * (t2 * t2 * t);
}

// Estevez & Kulla (2017) Charlie microfiber distribution for velvet/wool/silk fabric sheen.
fn d_charlie(roughness: f32, n_dot_h: f32) -> f32 {
    let inv_r = 1.0 / max(roughness, 0.08);
    let cos2h = n_dot_h * n_dot_h;
    let sin2h = max(1.0 - cos2h, 0.0078125);
    return (2.0 + inv_r) * pow(sin2h, inv_r * 0.5) / (2.0 * PI);
}

fn v_neubelt(n_dot_v: f32, n_dot_l: f32) -> f32 {
    return 1.0 / max(4.0 * (n_dot_l + n_dot_v - n_dot_l * n_dot_v), 1e-4);
}

fn env_brdf_approx(f0: vec3f, roughness: f32, n_dot_v: f32) -> vec3f {
    let c0 = vec4f(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4f(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2f(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + vec3f(ab.y);
}

fn rotate_env(dir: vec3f, angle: f32) -> vec3f {
    let s = sin(angle);
    let c = cos(angle);
    return vec3f(c * dir.x - s * dir.z, dir.y, s * dir.x + c * dir.z);
}

fn sh_irradiance(n: vec3f) -> vec3f {
    let col = pbr.sh[0].rgb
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

fn direct_cloth(
    n: vec3f,
    v: vec3f,
    l: vec3f,
    radiance: vec3f,
    albedo: vec3f,
    metallic: f32,
    alpha2: f32,
    f0: vec3f,
    sheen_col: vec3f,
    sheen_rough: f32,
    subsurface: f32,
    n_dot_v: f32,
    tangent: vec3f,
    aniso: f32,
) -> vec3f {
    let raw_nl = dot(n, l);
    let n_dot_l = max(raw_nl, 0.0);
    var out = vec3f(0.0);
    if (n_dot_l > 0.0) {
        let h = normalize(v + l);
        let n_dot_h = max(dot(n, h), 0.0);
        let v_dot_h = max(dot(v, h), 0.0);
        // Anisotropic GGX. The ratio of tangent and bitangent widths
        // changes while their product stays constant.
        let ratio = 1.0 - 0.88 * aniso;
        let ht = dot(h, tangent);
        let hb = dot(h, cross(n, tangent));
        let ellipse = ht*ht*ratio + hb*hb/ratio + alpha2*n_dot_h*n_dot_h;
        let d = alpha2 / max(PI*ellipse*ellipse, 1e-7);
        let vis = v_smith_ggx_correlated(n_dot_v, n_dot_l, alpha2);
        let f = f_schlick(v_dot_h, f0);
        let spec = (d * vis) * f;
        let sheen = sheen_col * (d_charlie(sheen_rough, n_dot_h) * v_neubelt(n_dot_v, n_dot_l));
        let kd = (vec3f(1.0) - f) * (1.0 - metallic);
        let diff = kd * albedo / PI;
        out += (diff + spec + sheen) * radiance * n_dot_l;
    }
    // Thin-fabric backlit subsurface transmission glow.
    if (subsurface > 0.0) {
        let wrap = clamp((raw_nl + 0.35) / 1.35, 0.0, 1.0);
        let back = pow(clamp(dot(v, -l), 0.0, 1.0), 3.0) * 0.45 + wrap * 0.18;
        out += albedo * radiance * back * subsurface * (1.0 - metallic);
    }
    return out;
}

// All detail is anchored in panel space. Metric UVs keep yarn size independent
// of camera distance and let a narrow ribbon use the same weave as a cape.
fn hash2(cell: vec2f) -> vec2f {
    var a = fract(vec3f(cell.xyx) * vec3f(0.1031, 0.1030, 0.0973));
    a += dot(a, a.yzx + 33.33);
    return fract((a.xx + a.yz) * a.zy);
}

fn fleck(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0*f);
    return mix(mix(hash2(i).x, hash2(i+vec2f(1,0)).x, s.x),
               mix(hash2(i+vec2f(0,1)).x, hash2(i+vec2f(1,1)).x, s.x), s.y) - 0.5;
}

// Fade unresolved repeats to their mean before the Nyquist limit.
fn visibility(footprint: f32) -> f32 {
    return 1.0 - smoothstep(0.19, 0.51, footprint);
}

fn ribbon(dist: f32, radius: f32, aa: f32) -> f32 {
    return 1.0 - smoothstep(radius-aa, radius+aa, abs(dist));
}

// Worn hide has irregular pebble boundaries. The two closest grain centres
// control the raised centre of the grain and its recessed, matte crevices.
fn leather_grain(p: vec2f) -> f32 {
    var nearest = vec2f(5.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let cell = vec2f(f32(x),f32(y));
            let d = cell + 0.14 + 0.72*hash2(floor(p)+cell) - fract(p);
            let d2 = dot(d,d);
            nearest = vec2f(min(d2,nearest.x), min(max(d2,nearest.x),nearest.y));
        }
    }
    return smoothstep(0.0,0.125,nearest.y-nearest.x) * (1.0 - 0.27*nearest.x);
}

// A repeating mirrored ogee with a central bud, curved stems, paired lance
// leaves and seed pearls. The metallic weft only appears on the raised design.
fn jacquard(p: vec2f, px: f32) -> f32 {
    let q = abs(fract(p + 0.5) - 0.5);
    let arch = 0.25 + 0.245*cos(2.0*PI*q.y);
    let braid = max(ribbon(q.x-arch,0.014,px),
                    ribbon(q.x-arch+0.046,0.007,px));
    let stem = 0.045 + 0.120*sin(PI*q.y*2.0);
    let curl = ribbon(q.x-stem,0.011,px)*(1.0-smoothstep(0.27,0.31,q.y));
    let leaf = q - vec2f(0.204,0.122);
    let blade = vec2f(leaf.x+0.48*leaf.y,leaf.y-0.48*leaf.x);
    let veins = max(ribbon(blade.y,0.009,px),0.62);
    let sprig = smoothstep(-px,px,0.053-abs(blade.y)-4.5*blade.x*blade.x) * veins;
    let bud = ribbon(length(q*vec2f(1.0,0.65))-0.086,0.019,px);
    let seed = ribbon(length(q),0.032,px);
    let pearl = ribbon(length(q-vec2f(0.352,0.064)),0.019,px);
    return max(max(braid, max(bud,seed)),max(max(curl,sprig),pearl));
}

struct Finish {
    colour: vec3f,
    rough: f32,
    metal: f32,
    relief: f32,
    occlusion: f32,
    aniso: f32,
    sheen: f32,
};

fn textile(mat: GarmentMaterial, p: vec2f, footprint: f32, view_grain: f32) -> Finish {
    let kind = u32(mat.pattern.x);
    let base = mat.albedo_roughness.rgb;
    var f = Finish(base, mat.albedo_roughness.w, mat.fabric_params.x, 0.0, 1.0, 0.0, 1.0);
    let yarn = mat.fabric_params.y;
    let mottle = fleck(p*7.0) + 0.5*fleck(p*16.0+2.3);
    let fine = fleck(p*168.0) * visibility(footprint*112.0);
    let strand = sin(2.0*PI*p.x*yarn)*visibility(footprint*yarn);
    let mid = fleck(p*vec2f(63,41))*visibility(footprint*45.0);
    switch kind {
        case 0u: {
            // Brushed velvet. Long, irregular comb tracks turn from deep dye
            // to soft bloom as the viewer looks against the nap.
            let brush = fleck(p*vec2f(24,4)+mottle*0.6) + 0.28*mid;
            let pile = clamp(0.5+brush*0.65+0.28*view_grain,0.0,1.0);
            f.colour = base*(0.56+0.85*pile+0.22*mottle+0.17*fine);
            f.rough -= 0.20*pile;
            f.relief = 0.0019*brush+0.00049*fine+0.00016*strand;
            f.sheen = 0.55+1.42*pile;
            f.occlusion = 0.83 + 0.17*pile;
            f.aniso = 0.38;
        }
        case 1u: {
            // Heathered wool. Diagonal twill reverses over each warp stripe.
            let turn = abs(fract(p.x*19.2+0.06*mottle)-0.5);
            let chevron = sin((p.y*yarn*1.6+turn*3.0+0.20*mid)*2.0*PI)
                * visibility(footprint*yarn*2.0);
            let nub = smoothstep(0.26,0.47,fine+0.15*mid);
            let heather = fleck(p*vec2f(63,118))*visibility(footprint*87.0);
            f.colour = base*(1.01+0.12*chevron+0.15*mottle+0.31*heather);
            f.colour = mix(f.colour,sqrt(base),0.135*nub);
            f.relief = 0.00030*chevron+0.00036*nub+0.00048*heather;
            f.rough -= 0.04*chevron;
            f.occlusion = 0.94+0.05*chevron;
            f.sheen = 0.89+0.28*nub;
        }
        case 2u: {
            // Satin floats give a long highlight across the warp. A shallow
            // undulation breaks the highlight into travelling ribbons.
            let wave = sin(2.0*PI*(p.x*7.0+p.y*1.4+mottle*0.48));
            let satin = 0.5+0.5*cos(wave*1.88-2.4*view_grain);
            f.colour = base*(0.90+0.23*satin+0.035*strand);
            f.rough += 0.045*wave;
            f.relief = 0.00195*wave+0.000056*strand+0.00010*fine;
            f.aniso = 0.76;
            f.sheen = 0.48+0.86*satin;
            f.occlusion = 0.96+0.04*satin;
        }
        case 3u: {
            // Flax has an uneven gauge along each yarn. Warp and weft vary
            // independently, with long slubs visible beyond the weave limit.
            let slub = fleck(p*vec2f(83,11))*visibility(footprint*61.0);
            let cross_slub = fleck(p*vec2f(13,69))*visibility(footprint*52.0);
            let warp_freq = yarn*2.25;
            let weft_freq = yarn*1.97;
            let warp = sin((p.x*warp_freq+0.54*mottle+0.24*slub)*2.0*PI)
                *visibility(footprint*warp_freq);
            let fill = sin((p.y*weft_freq+0.38*cross_slub+0.19*mid)*2.0*PI)
                *visibility(footprint*weft_freq);
            let crossing = max(warp+0.25*slub,fill+0.25*cross_slub);
            let flax = slub + 0.65*cross_slub;
            f.colour = mix(base,sqrt(base),0.14)*(0.99+0.20*flax+0.11*crossing+0.15*mid);
            f.relief = 0.00030*crossing+0.00068*flax;
            f.occlusion = 0.945+0.047*crossing;
            f.rough += 0.068*flax;
        }
        case 4u: {
            let pattern = jacquard(p*vec2f(7.0,5.3),max(0.003,footprint*4.3));
            let gold = mix(0.24,pattern,visibility(footprint*8.0));
            let thread = sin(2.0*PI*(p.y-p.x)*yarn)*visibility(footprint*yarn);
            let foil = mat.trim_colour_width.rgb*vec3f(1.65,1.42,1.15)*(1.15+0.23*thread);
            f.colour = mix(base*(0.86+0.24*mottle+0.12*strand),foil,gold);
            f.rough = mix(f.rough,0.31+0.07*thread,gold);
            f.metal = mix(f.metal,0.83,gold);
            f.relief = 0.00135*gold+0.00017*thread;
            f.occlusion = 0.83+0.17*gold;
            f.aniso = 0.45*gold;
        }
        default: {
            // Broken pore lines in a gently stretched hide. Grain remains
            // much shallower than the stitched edge, even up close.
            let warp = vec2f(mottle+0.25*fine,mid+0.46*mottle);
            let pebble = leather_grain(p*vec2f(106,124)+warp*0.69);
            let grain = mix(0.77,pebble,visibility(footprint*112.0)*(0.68+0.46*mid));
            let burnish = smoothstep(-0.23,0.52,mottle+0.4*mid);
            f.colour = mix(base*0.74,base*vec3f(1.35,1.13,0.97),burnish)
                       *(0.90+0.13*grain+0.16*fine);
            f.rough += 0.095*(1.0-grain)-0.18*burnish;
            f.relief = 0.00037*grain+0.00037*mid+0.00017*fine;
            f.occlusion = 0.91+0.09*grain;
            f.sheen = 0.46+burnish;
        }
    }
    return f;
}

// Distances for piping, twin welt and saddle stitching are measured in panel
// units. The folded edge still has a soft bevel between individual stitches.
fn tailor(f: Finish, mat: GarmentMaterial, uv: vec2f, pixel: f32) -> Finish {
    var out = f;
    let size = mat.pattern.yz;
    let du = min(uv.x,1.0-uv.x)*size.x;
    let dv = (1.0-uv.y)*size.y;
    let edge = min(du,dv);
    let along = select(uv.x*size.x,uv.y*size.y,du<dv);
    let width = min(mat.trim_colour_width.w, size.x*0.093);
    let aa = max(0.0001,0.53*pixel);
    let welt = ribbon(edge-width*0.62,width*0.40,aa);
    let stitch_spacing = max(0.009,width*0.94);
    let phase = fract(along/stitch_spacing)-0.5;
    let dash = mix(0.57,ribbon(phase,0.30,0.08),visibility(pixel/stitch_spacing));
    let seam = ribbon(edge-width*1.42,0.0013,aa);
    let leather = u32(mat.pattern.x)==5u;
    let strength = mat.surface.w;
    let trim = clamp(strength*(select(0.90,0.20,leather)*welt+seam*dash),0.0,1.0);
    out.colour = mix(out.colour,mat.trim_colour_width.rgb*(1.0+0.22*dash),trim);
    out.rough = mix(out.rough,select(0.4,0.76,leather),trim);
    out.metal = mix(out.metal,select(0.5,0.0,leather),trim);
    out.relief += strength*(0.0014*welt+0.0009*seam*dash);
    out.occlusion *= 1.0-0.21*seam*(1.0-dash)*strength;
    if (mat.pattern.w > 0.5) {
        // The waist is row 14 of 25 on the fitted surcoat. Carry the
        // nine gathers of its rest mesh down to the moving hem.
        let skirt = smoothstep(0.48,0.78,uv.y);
        let fold = 0.5 + 0.5*cos(uv.x*18.0*PI + 1.45*(uv.y-0.56));
        let pleat = skirt * visibility(pixel * 9.0 / size.x);
        out.relief += 0.0062*pleat*fold;
        out.occlusion *= 1.0 - 0.27*pleat*(1.0-fold)*(1.0-fold);
        // A deep facing, two narrow woven bands and small lozenges of
        // raised thread. Integrate the repeat at long camera distances.
        let hem = 1.0-uv.y;
        let filter_uv = aa/size.y;
        let facing = 1.0-smoothstep(0.094-filter_uv,0.094+filter_uv,hem);
        let rules = ribbon(hem-0.078,0.005,filter_uv)+ribbon(hem-0.014,0.005,filter_uv);
        let lattice = abs(fract(uv.x*18.0)-0.5)*0.056+abs(hem-0.046);
        let stitch = ribbon(lattice-0.019,0.0045,filter_uv);
        let detail = mix(0.16*facing,stitch,visibility(pixel*18.0/size.x));
        let thread = clamp((rules+detail)*strength,0.0,1.0);
        let dyed = out.colour*(1.0-0.48*facing*min(strength,1.0));
        out.colour = mix(dyed,mat.trim_colour_width.rgb*1.34,thread);
        out.relief += 0.0018*thread;
        out.rough = mix(out.rough,0.44,thread);
        out.metal = mix(out.metal,0.34,thread);
    }
    return out;
}

@fragment fn fs_cloth(input: VsOut, @builtin(front_facing) front: bool) -> Drawn {
    let g_idx = min(u32(input.uv_meta.z + 0.5), 7u);
    let mat = cloth_mat.garments[g_idx];
    let uv = input.uv_meta.xy;
    let view = normalize(camera.eye.xyz - input.world);
    let panel = uv * mat.pattern.yz;
    let pixel = max(length(dpdx(panel)), length(dpdy(panel)));
    let scale = max(0.25, mat.surface.x);
    let dx = dpdx(input.world);
    let dy = dpdy(input.world);
    let face_n = normalize(cross(dy,dx));
    let smooth_n = select(input.normal, -input.normal, !front);
    let base = select(face_n, normalize(smooth_n), dot(smooth_n,smooth_n)>1e-6);
    let base_n = select(-base,base,dot(base,view)>0.0);
    let raw_t = input.tangent.xyz-base_n*dot(base_n,input.tangent.xyz);
    let tangent = normalize(select(dx, raw_t, dot(raw_t,raw_t)>1e-7));
    let grain = dot(view, cross(base_n,tangent));
    let material = textile(mat, panel/scale, pixel/scale, grain);
    let cloth = tailor(material,mat,uv,pixel);

    // Screen-space surface gradient using the same filtered relief as the
    // albedo. Take all derivatives outside the varying textile branches.
    let height = cloth.relief*mat.surface.y*(0.5+mat.fabric_params.z*4.0);
    let r1 = cross(dy,base_n);
    let r2 = cross(base_n,dx);
    let det = dot(dx,r1);
    let gradient = (dpdx(height)*r1 + dpdy(height)*r2)*sign(det)/max(abs(det),1e-10);
    let normal = normalize(base_n - gradient*min(1.0,0.78/max(length(gradient),1e-5))*pbr.overrides.z);
    let fibre = normalize(tangent-normal*dot(tangent,normal));
    let albedo = cloth.colour;
    // Integrate the distribution of thread normals within a pixel into
    // the GGX lobe. Bright embroidery keeps a continuous reflection as
    // the fabric recedes rather than breaking into single-pixel glints.
    let slope_x = dpdx(normal);
    let slope_y = dpdy(normal);
    let variance = min(0.085, 0.16 * (dot(slope_x,slope_x) + dot(slope_y,slope_y)));
    let intrinsic = clamp(cloth.rough * pbr.overrides.x,0.16,1.0);
    let roughness = min(1.0, sqrt(sqrt(intrinsic*intrinsic*intrinsic*intrinsic + variance)));
    let metallic = clamp(cloth.metal + pbr.overrides.y,0.0,1.0);
    let n_dot_v = clamp(dot(normal,view),1e-4,1.0);
    let alpha = roughness * roughness;
    let alpha2 = max(alpha * alpha, 1e-4);
    let f0 = mix(vec3f(0.032), albedo, metallic);
    let sheen_col = mat.sheen_colour_strength.rgb * mat.sheen_colour_strength.w
        * mat.surface.z * cloth.sheen * (1.0-metallic);
    let sheen_rough = clamp(roughness * 0.85, 0.15, 0.95);
    let subsurface = mat.fabric_params.w;

    let key_dir = normalize(pbr.key_dir_intensity.xyz);
    let key_rad = pbr.key_colour_ibl.rgb * pbr.key_dir_intensity.w;
    let fill_dir = normalize(pbr.fill_dir_intensity.xyz);
    let fill_rad = pbr.fill_colour_ao.rgb * pbr.fill_dir_intensity.w;
    let cloth_aniso = clamp(cloth.aniso * (0.45 + 0.85 * pbr.cinema.x), 0.0, 0.92);
    let direct = direct_cloth(
        normal, view, key_dir, key_rad, albedo, metallic, alpha2, f0,
        sheen_col, sheen_rough, subsurface, n_dot_v, fibre, cloth_aniso,
    ) + direct_cloth(
        normal, view, fill_dir, fill_rad, albedo, metallic, alpha2, f0,
        sheen_col, sheen_rough, subsurface * 0.5, n_dot_v, fibre, cloth_aniso,
    );

    let env_rot = pbr.overrides.w;
    let env_n = rotate_env(normal, env_rot);
    let stretched = normalize(normal + fibre * dot(view,fibre) * cloth_aniso * 0.56);
    let refl_world = reflect(-view, stretched);
    let refl = rotate_env(refl_world, env_rot);
    let ks_ibl = f_schlick_roughness(n_dot_v, f0, roughness);
    let kd_ibl = (vec3f(1.0) - ks_ibl) * (1.0 - metallic);
    let ibl_diffuse = sh_irradiance(env_n) * albedo * kd_ibl;
    let mip = clamp(roughness * IBL_MAX_MIP, 0.0, IBL_MAX_MIP);
    let prefiltered = textureSampleLevel(ibl_cube, ibl_sampler, refl, mip).rgb;
    let spec_brdf = env_brdf_approx(f0, roughness, n_dot_v);
    let horizon = clamp(1.0 + dot(refl_world, base_n), 0.0, 1.0);
    let grazing = pow(1.0 - n_dot_v, 3.5);
    let ibl_sheen = sh_irradiance(env_n) * sheen_col * grazing * 0.45;
    let ibl = (ibl_diffuse + prefiltered * spec_brdf * (horizon * horizon) + ibl_sheen)
        * pbr.key_colour_ibl.w;

    // Stochastic silk & gilded-thread microfacet glints feeding Cinema Bloom.
    var glint_light = vec3f(0.0);
    let glint_eligible = clamp(metallic * 0.95 + cloth_aniso * 0.55, 0.0, 1.0);
    let k_ndl = max(dot(normal, key_dir), 0.0);
    if (pbr.cinema.y > 0.001 && glint_eligible > 0.05 && k_ndl > 0.02) {
        let h_vec = normalize(view + key_dir);
        let ndh = max(dot(normal, h_vec), 0.0);
        if (ndh > 0.55) {
            let b_vec = normalize(cross(normal, fibre));
            let h_ts = vec2f(dot(fibre, h_vec), dot(b_vec, h_vec)) / max(ndh, 0.25);
            let cell = floor(panel * 190.0);
            let local = fract(panel * 190.0) - 0.5;
            var q = fract(vec3f(cell.xyx) * vec3f(0.1031, 0.1030, 0.0973));
            q += dot(q, q.yzx + 33.33);
            let r = fract((q.xx + q.yz) * q.zy);
            let slope = (r - 0.5) * (0.48 * roughness + 0.10);
            let facet = 1.0 - smoothstep(0.02, 0.11, dot(local, local));
            let align = exp(-dot(h_ts - slope, h_ts - slope) * 180.0);
            let aa = 1.0 - smoothstep(0.35, 1.15, pixel * 190.0);
            let tint = mix(vec3f(1.0, 0.96, 0.88), albedo * 1.5, metallic);
            glint_light = key_rad * tint * (facet * align * aa * k_ndl * pbr.cinema.y * glint_eligible * 3.6);
        }
    }

    // Gentle crease darkening near pinned collar/waist roots for grounded visual depth.
    let root_ao = mix(1.0, 0.66, input.uv_meta.w);
    let colour = (direct + ibl + glint_light) * root_ao * cloth.occlusion * input.tangent.w;

    let moved = (input.now.xy / input.now.w - input.before.xy / max(input.before.w, 1e-4))
        * vec2f(0.5, -0.5) * camera.size.xy;
    var out: Drawn;
    out.colour = vec4f(colour, 1.0);
    out.velocity = vec4f(moved, input.now.w, 0.0);
    return out;
}
