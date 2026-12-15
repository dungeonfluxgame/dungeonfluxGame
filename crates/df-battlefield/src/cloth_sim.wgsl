// Ultra-optimized WebGPU compute implementation of NeDO (Neural Deformable Optimizer) cloth
// simulation (`vendor/nedo`), running 100% GPU-resident with zero CPU readbacks and zero float
// atomics.
//
// Predict the moving cut, then run NeDO energy, four-vertex encoder and graph
// tiles, and fused scale/update. Advance each substep, constrain against the
// skinned body and ordered garment layers, then calculate normals and tangents.

struct CapsuleCollider {
    // xyz = endpoint A (current), w = capsule radius
    a_now_r: vec4f,
    // xyz = endpoint B (current), w = >0 when active
    b_now_f: vec4f,
    // xyz = endpoint A (previous substep)
    a_prev: vec4f,
    // xyz = endpoint B (previous substep)
    b_prev: vec4f,
};

struct PropSection {
    center: vec4f,
    previous: vec4f,
    extent: vec4f,
};

struct SimParams {
    // x = n_verts, y = n_faces, z = n_hinges, w = n_reduce_wgs
    counts: vec4<u32>,
    // offsets inside mesh_topo (u32 indices):
    // x = tri_ptr_off, y = tri_inc_off, z = faces_off, w = hinge_ptr_off
    topo0: vec4<u32>,
    // x = hinge_inc_off, y = hinges_off, z = nbr_ptr_off, w = nbr_ids_off
    topo1: vec4<u32>,
    // x = pin_meta_off (in mesh_topo), y = face_dm_off (in mesh_geom),
    // z = hinge_weight_off (in mesh_geom), w = uv_mat_off (in mesh_geom)
    topo2: vec4<u32>,
    // x = garment_phys_off (in mesh_geom), y = collider_count, z = cape start, w = cape size
    topo3: vec4<u32>,
    // x = dt, y = gravity, z = damping_exp, w = floor_y
    phys0: vec4f,
    // x = body_radius, y = body_stiffness, z = friction, w = friction_eps_dt
    phys1: vec4f,
    // x = wind_x, y = wind_y, z = wind_z, w = wind_time_s
    wind0: vec4f,
    // x = wind_gust_amp, y = max_step_disp, z = max_log_scale, w = min_log_scale
    wind1: vec4f,
    // xyz = chest forward, w = layer separation (metres)
    facing: vec4f,
    // x = weight, y = stiffness, z = hem travel, w = height (metres)
    fabric: vec4f,
    // Analytical body colliders derived from the character's live Mixamo skeleton.
    colliders: array<CapsuleCollider, 20>,
    // x = number of occupied rigid sections, y = prop clearance in metres.
    prop: vec4f,
    sections: array<PropSection, 24>,
};

struct ClothVertex {
    // xyz = world position, w = 1.0
    pos: vec4f,
    // xyz = unit world normal, w = 0.0
    normal: vec4f,
    // xyz = unit world tangent, w = bitangent sign
    tangent: vec4f,
    // xy = uv, z = garment_id (as f32), w = pin_weight
    uv_meta: vec4f,
    previous_pos: vec4f,
};

@group(0) @binding(0) var<uniform> params: SimParams;
@group(0) @binding(1) var<storage, read> mesh_topo: array<u32>;
@group(0) @binding(2) var<storage, read> mesh_geom: array<f32>;
@group(0) @binding(3) var<storage, read> weights: array<u32>;

@group(1) @binding(0) var<storage, read_write> state_vec: array<vec4f>;
@group(1) @binding(1) var<storage, read_write> act_fp16: array<u32>;
@group(1) @binding(2) var<storage, read_write> aux_f32: array<f32>;
@group(1) @binding(3) var<storage, read_write> pool_i32: array<atomic<i32>, 96>;
@group(1) @binding(4) var<storage, read_write> render_verts: array<ClothVertex>;

// Packed NeDO v2 weight offsets (in u32 words, matching development/nedo-convert.py v2 output:
// ALL THREE LayerNorms folded into downstream matrices + all 7 matrices packed in coalesced fp16).
const OFF_W1: u32 = 0u;
const OFF_B1: u32 = 480u;
const OFF_W2: u32 = 576u;
const OFF_B2: u32 = 5184u;
const OFF_P: u32 = 5280u;
const OFF_BP: u32 = 9888u;
const OFF_W3: u32 = 9984u;
const OFF_B3: u32 = 28416u;
const OFF_W4: u32 = 28800u;
const OFF_B4: u32 = 47232u;
const OFF_D1: u32 = 47328u;
const OFF_BD1: u32 = 51936u;
const OFF_D2: u32 = 52032u;
const OFF_BD2: u32 = 52320u;
const OFF_S1: u32 = 52324u;
const OFF_BS1: u32 = 56932u;
const OFF_S2: u32 = 57028u;
const OFF_BS2: u32 = 57316u;

const WIDTH: u32 = 96u;
const NORM_EPS: f32 = 1e-5;
const TINY: f32 = 1e-30;
// Fixed-point scale for deterministic atomic pool accumulation (fits safely in i32 for <=10k verts).
const POOL_SCALE: f32 = 32768.0;
const INV_POOL_SCALE: f32 = 1.0 / 32768.0;
const INV_SQRT2: f32 = 0.7071067811865476;

// Slots inside state_vec (each block has length n_verts):
// 0: pos, 1: vel, 2: prev_guide, 3: inertial, 4: candidate, 5: raw_grad,
// 6: last_grad, 7: last_update, 8: direction, 9: pin_targets
fn slot_pos(i: u32) -> u32 { return i; }
fn slot_vel(i: u32) -> u32 { return params.counts.x + i; }
fn slot_prev_guide(i: u32) -> u32 { return params.counts.x * 2u + i; }
fn slot_inertial(i: u32) -> u32 { return params.counts.x * 3u + i; }
fn slot_cand(i: u32) -> u32 { return params.counts.x * 4u + i; }
fn slot_raw_grad(i: u32) -> u32 { return params.counts.x * 5u + i; }
fn slot_last_grad(i: u32) -> u32 { return params.counts.x * 6u + i; }
fn slot_last_upd(i: u32) -> u32 { return params.counts.x * 7u + i; }
fn slot_dir(i: u32) -> u32 { return params.counts.x * 8u + i; }
fn slot_pin(i: u32) -> u32 { return params.counts.x * 9u + i; }

fn is_pinned(i: u32) -> bool {
    return (mesh_topo[params.topo2.x + i] & 1u) != 0u;
}

fn garment_of(i: u32) -> u32 {
    return (mesh_topo[params.topo2.x + i] >> 8u) & 255u;
}

// Only the free mid-cape has a nonzero ridge. Under pressure a pleat
// compresses to roughly a third of its cut height. The troughs still
// contact the measured body and the layers below directly.
fn fold_relief(i: u32) -> f32 {
    let ridge = (mesh_topo[params.topo2.x + i] >> 4u) & 15u;
    return f32(ridge) * (0.011 / 15.0) * params.fabric.w;
}

fn soft_clip(v: f32) -> f32 {
    return 10.0 * tanh(clamp(v * 0.1, -15.0, 15.0));
}

fn silu(x: f32) -> f32 {
    return x / (1.0 + exp(-clamp(x, -20.0, 20.0)));
}

fn silu4(x: vec4f) -> vec4f {
    return x / (vec4f(1.0) + exp(-clamp(x, vec4f(-20.0), vec4f(20.0))));
}

// Fast accurate tanh-based GELU (max error < 3e-4 vs erf GELU, vectorized across 4 vertices).
fn gelu4(x: vec4f) -> vec4f {
    let xc = clamp(x, vec4f(-12.0), vec4f(12.0));
    let inner = 0.7978845608 * (xc + 0.044715 * xc * xc * xc);
    return 0.5 * xc * (vec4f(1.0) + tanh(inner));
}

// Exact NeDO contact potential (vendor/nedo/nedo/energy/contact.py).
fn contact_potential(distance: f32, radius: f32, stiffness: f32) -> vec2f {
    let pen = max(radius - distance, 0.0);
    let load = stiffness * (pen / max(radius, 1e-5)) * pen;
    return vec2f(load * pen / 3.0, load);
}

// Exact NeDO smooth Coulomb friction gradient (vendor/nedo/nedo/energy/contact.py).
fn friction_gradient(relative: vec3f, normal: vec3f, load: f32, eps: f32) -> vec3f {
    let tangent = relative - dot(relative, normal) * normal;
    let dist = length(tangent);
    if (dist <= 1e-8 || load <= 0.0) {
        return vec3f(0.0);
    }
    let ratio = min(dist / max(eps, 1e-6), 1.0);
    var deriv = load;
    if (dist < eps) {
        deriv = load * ratio * (2.0 - ratio);
    }
    var g = deriv * (tangent / dist);
    g -= dot(g, normal) * normal;
    return g;
}

// Projects point p out of all active analytical body capsules (plus per-garment shell clearance)
// and the ground plane. Two passes guarantee simultaneous clearance when a vertex sits between
// adjacent capsules (e.g. chest + forearm + hand).
fn project_outside_body(p_in: vec3f, layer_offset: f32) -> vec3f {
    var p = p_in;
    let count = min(params.topo3.y, 20u);
    let margin = params.phys1.x + layer_offset;
    for (var pass_i: u32 = 0u; pass_i < 2u; pass_i = pass_i + 1u) {
        var displaced = false;
        for (var c: u32 = 0u; c < count; c = c + 1u) {
            let col = params.colliders[c];
            if (col.b_now_f.w <= 0.0) {
                continue;
            }
            let a = col.a_now_r.xyz;
            let b = col.b_now_f.xyz;
            let r = col.a_now_r.w + margin;
            let ab = b - a;
            let ab_len2 = dot(ab, ab);
            var t = 0.0;
            if (ab_len2 > 1e-8) {
                t = clamp(dot(p - a, ab) / ab_len2, 0.0, 1.0);
            }
            let closest = a + ab * t;
            let diff = p - closest;
            let d2 = dot(diff, diff);
            if (d2 < r * r) {
                let d = sqrt(max(d2, 1e-10));
                let n = select(vec3f(0.0, 1.0, 0.0), diff / d, d > 1e-5);
                p = closest + n * r;
                displaced = true;
            }
        }
        if (!displaced) { break; }
    }
    let floor_limit = params.phys0.w + 0.03 + layer_offset * 0.4;
    if (p.y < floor_limit) {
        p.y = floor_limit;
    }
    return p;
}

// Coherent fronts travel downwind and down the hanging panel. Evaluate in
// the wind frame so changing azimuth also rotates the transverse eddies.
fn wind_force_at(p: vec3f, wind_scale: f32) -> vec3f {
    let base = params.wind0.xyz;
    let speed = length(base.xz);
    if (speed < 1e-5) { return vec3f(0.0); }
    let along = base.xz / speed;
    let across = vec2f(-along.y,along.x);
    let distance = dot(along,p.xz);
    let t = params.wind0.w;
    let swell = sin(1.65*t - 1.35*distance + 1.3*p.y);
    let phase = 3.6*t - 2.5*distance + 4.1*p.y + 1.5*dot(across,p.xz);
    let eddy = sin(phase);
    let turbulence = params.wind1.x;
    let gust = max(0.0,1.0 + turbulence*(0.55*swell + 0.24*eddy));
    let transverse = across * (0.29*swell + 0.22*eddy);
    let flutter = vec3f(transverse.x,0.16*cos(phase),transverse.y);
    return (base*gust + flutter*(speed*turbulence))*wind_scale;
}

// --- Pass 1: Semi-implicit inertial prediction & pin placement ---

@compute @workgroup_size(64)
fn cs_predict(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    let n = params.counts.x;
    // Gently pull adaptive NeDO log_scale back toward trained initial range each substep so
    // step size never drifts into high-amplitude limit-cycle jitter across frames.
    if (i == 0u) {
        let base_ls = vec3f(-7.6);
        let cur_ls = vec3f(aux_f32[3], aux_f32[4], aux_f32[5]);
        let damped_ls = mix(cur_ls, base_ls, 0.45);
        aux_f32[0] = damped_ls.x;
        aux_f32[1] = damped_ls.y;
        aux_f32[2] = damped_ls.z;
        aux_f32[3] = damped_ls.x;
        aux_f32[4] = damped_ls.y;
        aux_f32[5] = damped_ls.z;
    }
    if (i >= n) {
        return;
    }
    let dt = params.phys0.x;
    let damp = params.phys0.z;
    let pos = state_vec[slot_pos(i)].xyz;
    let vel = state_vec[slot_vel(i)].xyz;
    let guide = state_vec[slot_pin(i)];
    let change = guide.xyz - state_vec[slot_prev_guide(i)].xyz;
    state_vec[slot_prev_guide(i)] = guide;
    let pinned = is_pinned(i);

    if (pinned) {
        let pin_pos = state_vec[slot_pin(i)].xyz;
        state_vec[slot_inertial(i)] = vec4f(pin_pos, 0.0);
        state_vec[slot_cand(i)] = vec4f(pin_pos, 0.0);
        state_vec[slot_pos(i)] = vec4f(pin_pos, 0.0);
        state_vec[slot_vel(i)] = vec4f(0.0);
        return;
    }

    let g_id = garment_of(i);
    let layer_off = mesh_geom[params.topo3.x + g_id * 8u + 4u];
    // Transport the sewn end with the pose but allow the hem to lag a step.
    let freedom = smoothstep(0.0,0.066*params.fabric.w,abs(guide.w));
    let moved = pos + change * (1.0 - freedom);
    state_vec[slot_pos(i)] = vec4f(moved, 0.0);
    let inert = moved + (dt * damp) * vel;
    let cand = predict_panel(i, inert, layer_off);
    state_vec[slot_inertial(i)] = vec4f(inert, 0.0);
    state_vec[slot_cand(i)] = vec4f(cand, 0.0);
    // Reset per-substep NeDO optimizer history smoothly so previous frames don't excite oscillation.
    state_vec[slot_last_grad(i)] = vec4f(0.0);
    state_vec[slot_last_upd(i)] = vec4f(0.0);
}

// --- Pass 2: Vertex-centric physical energy gradient + workgroup free-RMS reduction ---

var<workgroup> wg_peak: array<f32, 64>;
var<workgroup> wg_sumsq: array<f32, 64>;
var<workgroup> wg_free: array<f32, 64>;

fn stretching_grad_corner(
    corner: u32,
    a: vec3f,
    b: vec3f,
    dm00: f32,
    dm10: f32,
    dm01: f32,
    dm11: f32,
    area: f32,
    mu: f32,
    bulk: f32,
    slope: f32,
) -> vec3f {
    let f0 = a * dm00 + b * dm10;
    let f1 = a * dm01 + b * dm11;
    let c = cross(f0, f1);
    let det = dot(c, c);
    let ratio = sqrt(max(det, 1e-20));
    var deriv = (bulk * (ratio - 1.0) - mu) / (2.0 * ratio);
    if (det < 1e-20) {
        deriv = slope;
    }
    let p0 = area * (mu * f0 + 2.0 * deriv * cross(f1, c));
    let p1 = area * (mu * f1 + 2.0 * deriv * cross(c, f0));
    let g1 = p0 * dm00 + p1 * dm01;
    let g2 = p0 * dm10 + p1 * dm11;
    if (corner == 0u) {
        return -g1 - g2;
    }
    if (corner == 1u) {
        return g1;
    }
    return g2;
}

fn normal_deriv(n: vec3f, len: f32, g: vec3f) -> vec3f {
    return (g - n * dot(n, g)) / len;
}

fn bending_grad_corner(
    corner: u32,
    x0: vec3f,
    x1: vec3f,
    x2: vec3f,
    x3: vec3f,
    weight: f32,
) -> vec3f {
    let a = x2 - x0;
    let b = x3 - x0;
    let c = x3 - x1;
    let d = x2 - x1;
    let first = cross(a, b);
    let second = cross(c, d);
    let edge = x3 - x2;
    let al = length(first);
    let bl = length(second);
    let el = length(edge);
    if (al < 1e-6 || bl < 1e-6 || el < 1e-6) {
        return vec3f(0.0);
    }
    let n1 = first / al;
    let n2 = second / bl;
    let tang = edge / el;
    let cr = cross(n1, n2);
    let cosine = dot(n1, n2);
    let sine = dot(tang, cr);
    let angle = atan2(sine, cosine);
    let denom = max(cosine * cosine + sine * sine, 1e-12);
    let scale = weight * angle / denom;
    let dc = -sine * scale;
    let ds = cosine * scale;
    let g1 = normal_deriv(n1, al, dc * n2 + ds * cross(n2, tang));
    let g2 = normal_deriv(n2, bl, dc * n1 + ds * cross(tang, n1));
    let ge = normal_deriv(tang, el, ds * cr);
    let ga = cross(b, g1);
    let gb = cross(g1, a);
    let gc = cross(d, g2);
    let gd = cross(g2, c);
    if (corner == 0u) {
        return -ga - gb;
    }
    if (corner == 1u) {
        return -gc - gd;
    }
    if (corner == 2u) {
        return ga + gd - ge;
    }
    return gb + gc + ge;
}

@compute @workgroup_size(64)
fn cs_energy_and_reduce(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wgid: vec3<u32>,
) {
    let i = gid.x;
    let lane = lid.x;
    let n = params.counts.x;

    // Clear the 96-element atomic pool and commit double-buffered log_scale from previous iter
    // (runs in parallel with gradient gather — zero extra dispatch or race condition!).
    if (wgid.x == 0u) {
        atomicStore(&pool_i32[lane], 0);
        if (lane < 32u) {
            atomicStore(&pool_i32[lane + 64u], 0);
        }
        if (lane < 3u) {
            aux_f32[lane] = aux_f32[3u + lane];
        }
    }

    var raw = vec3f(0.0);
    var is_free = 0.0;

    if (i < n) {
        let pinned = is_pinned(i);
        if (!pinned) {
            is_free = 1.0;
            let dt = params.phys0.x;
            let inv_dt2 = 1.0 / (dt * dt);
            let m = mesh_geom[i] * params.fabric.x;
            let x_i = state_vec[slot_cand(i)].xyz;
            let inert_i = state_vec[slot_inertial(i)].xyz;
            let prev_i = state_vec[slot_pos(i)].xyz;

            // Garment physical parameters (8 floats per garment).
            let g_id = garment_of(i);
            let gp = params.topo3.x + g_id * 8u;
            let mu = mesh_geom[gp];
            let bulk = mesh_geom[gp + 1u];
            let slope = mesh_geom[gp + 2u];
            let bend_scale = mesh_geom[gp + 3u] * params.fabric.y;
            let layer_off = mesh_geom[gp + 4u];


            // 1. Inertia + Gravity + Wind
            var total = m * (x_i - inert_i) * inv_dt2;
            total -= panel_acceleration(i,x_i) * m;

            // 2. Analytical skeleton capsule body contact + Coulomb friction + floor
            let col_count = min(params.topo3.y, 20u);
            let b_rad = params.phys1.x;
            let b_k = params.phys1.y;
            let fric = params.phys1.z;
            let f_eps = params.phys1.w;
            for (var c: u32 = 0u; c < col_count; c = c + 1u) {
                let col = params.colliders[c];
                if (col.b_now_f.w <= 0.0) {
                    continue;
                }
                let a = col.a_now_r.xyz;
                let b = col.b_now_f.xyz;
                let cap_r = col.a_now_r.w + layer_off;
                let ab = b - a;
                let ab_len2 = dot(ab, ab);
                var t = 0.0;
                if (ab_len2 > 1e-8) {
                    t = clamp(dot(x_i - a, ab) / ab_len2, 0.0, 1.0);
                }
                let closest_now = a + ab * t;
                let diff = x_i - closest_now;
                let dist = length(diff);
                let gap = dist - cap_r;
                if (gap < b_rad) {
                    let normal = select(vec3f(0.0, 1.0, 0.0), diff / max(dist, 1e-6), dist > 1e-6);
                    let pot = contact_potential(gap, b_rad, b_k);
                    let load = pot.y;
                    if (load > 0.0) {
                        total -= load * normal;
                        let closest_prev = col.a_prev.xyz + (col.b_prev.xyz - col.a_prev.xyz) * t;
                        let rel = (x_i - prev_i) - (closest_now - closest_prev);
                        total += friction_gradient(rel, normal, fric * load, f_eps);
                    }
                }
            }
            // Ground floor plane contact
            let floor_gap = x_i.y - params.phys0.w;
            if (floor_gap < b_rad * 4.0) {
                let pot = contact_potential(floor_gap, b_rad * 4.0, b_k);
                if (pot.y > 0.0) {
                    let fn_dir = vec3f(0.0, 1.0, 0.0);
                    total -= pot.y * fn_dir;
                    total += friction_gradient(x_i - prev_i, fn_dir, fric * pot.y, f_eps);
                }
            }

            // 3. Vertex-gathered exact NeDO Neo-Hookean cloth stretching
            let t_start = mesh_topo[params.topo0.x + i];
            let t_end = mesh_topo[params.topo0.x + i + 1u];
            let tri_inc_off = params.topo0.y;
            let faces_off = params.topo0.z;
            let dm_off = params.topo2.y;
            for (var e: u32 = t_start; e < t_end; e = e + 1u) {
                let packed = mesh_topo[tri_inc_off + e];
                let f_idx = packed >> 2u;
                let corner = packed & 3u;
                let f_base = faces_off + f_idx * 3u;
                let v0 = mesh_topo[f_base];
                let v1 = mesh_topo[f_base + 1u];
                let v2 = mesh_topo[f_base + 2u];
                let p0 = state_vec[slot_cand(v0)].xyz;
                let p1 = state_vec[slot_cand(v1)].xyz;
                let p2 = state_vec[slot_cand(v2)].xyz;
                let d_base = dm_off + f_idx * 5u;
                total += stretching_grad_corner(
                    corner,
                    p1 - p0,
                    p2 - p0,
                    mesh_geom[d_base],
                    mesh_geom[d_base + 1u],
                    mesh_geom[d_base + 2u],
                    mesh_geom[d_base + 3u],
                    mesh_geom[d_base + 4u],
                    mu,
                    bulk,
                    slope,
                );
            }

            // 4. Vertex-gathered exact NeDO dihedral hinge bending
            let h_start = mesh_topo[params.topo0.w + i];
            let h_end = mesh_topo[params.topo0.w + i + 1u];
            let h_inc_off = params.topo1.x;
            let hinges_off = params.topo1.y;
            let hw_off = params.topo2.z;
            for (var e: u32 = h_start; e < h_end; e = e + 1u) {
                let packed = mesh_topo[h_inc_off + e];
                let h_idx = packed >> 2u;
                let corner = packed & 3u;
                let h_base = hinges_off + h_idx * 4u;
                let x0 = state_vec[slot_cand(mesh_topo[h_base])].xyz;
                let x1 = state_vec[slot_cand(mesh_topo[h_base + 1u])].xyz;
                let x2 = state_vec[slot_cand(mesh_topo[h_base + 2u])].xyz;
                let x3 = state_vec[slot_cand(mesh_topo[h_base + 3u])].xyz;
                total += bending_grad_corner(
                    corner,
                    x0,
                    x1,
                    x2,
                    x3,
                    mesh_geom[hw_off + h_idx] * bend_scale,
                );
            }

            raw = total;
        }
        state_vec[slot_raw_grad(i)] = vec4f(raw, 0.0);
    }

    // Workgroup reduction for free_rms(raw_gradient, pinned).
    let a = abs(raw);
    wg_peak[lane] = max(a.x, max(a.y, a.z));
    wg_free[lane] = is_free;
    workgroupBarrier();

    for (var s: u32 = 32u; s > 0u; s = s >> 1u) {
        if (lane < s) {
            wg_peak[lane] = max(wg_peak[lane], wg_peak[lane + s]);
            wg_free[lane] += wg_free[lane + s];
        }
        workgroupBarrier();
    }

    let local_peak = wg_peak[0];
    let inv_peak = select(1.0, 1.0 / local_peak, local_peak > 0.0);
    let sc = raw * inv_peak;
    wg_sumsq[lane] = dot(sc, sc);
    workgroupBarrier();

    for (var s: u32 = 32u; s > 0u; s = s >> 1u) {
        if (lane < s) {
            wg_sumsq[lane] += wg_sumsq[lane + s];
        }
        workgroupBarrier();
    }

    if (lane == 0u) {
        let base = 8u + wgid.x * 3u;
        aux_f32[base] = local_peak;
        aux_f32[base + 1u] = wg_sumsq[0];
        aux_f32[base + 2u] = wg_free[0];
    }
}

// --- Pass 3: TILE_V=4 Register-Tiled Coalesced NeDO Encoder (4 vertices/wg, 3.2 KB shmem) ---

// One global normalization per iteration, shared by every encoder tile.
// The arithmetic order matches the original per-tile normalization. Load
// partials in parallel, then reduce in increasing order on a single lane.
var<workgroup> rms_partials: array<vec3f,256>;
@compute @workgroup_size(32)
fn cs_nedo_gradient_scale(@builtin(local_invocation_index) lane: u32) {
    let count = params.counts.w;
    for (var p = lane; p < count; p += 32u) {
        let base = 8u + p * 3u;
        rms_partials[p] = vec3f(aux_f32[base],aux_f32[base+1u],aux_f32[base+2u]);
    }
    workgroupBarrier();
    if (lane != 0u) { return; }
    var peak = 0.0;
    var free = 0.0;
    for (var p = 0u; p < count; p++) {
        peak = max(peak, rms_partials[p].x);
        free += rms_partials[p].z;
    }
    let inv_peak = select(1.0, 1.0 / peak, peak > 0.0);
    var sum = 0.0;
    for (var p = 0u; p < count; p++) {
        let r = rms_partials[p].x * inv_peak;
        sum += rms_partials[p].y * r * r;
    }
    let mean_sq = sum / max(3.0 * free, 1.0);
    let rms = max(peak * sqrt(max(mean_sq,TINY)),TINY);
    aux_f32[6] = 1.0 / rms;
}
var<workgroup> enc_feat: array<vec4f, 10>;
// Aliased shared buffer: [0..96] = h1 / red_sum / pack_tmp, [96..192] = red_sq
var<workgroup> enc_buf: array<vec4f, 192>;

@compute @workgroup_size(96)
fn cs_nedo_encode(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let c = lid.x;
    let n = params.counts.x;
    let base_v = wgid.x * 4u;
    let last_v = n - 1u;
    let v0 = min(base_v, last_v);
    let v1 = min(base_v + 1u, last_v);
    let v2 = min(base_v + 2u, last_v);
    let v3 = min(base_v + 3u, last_v);

    // Step 1: Lanes 0..3 build the 4 vertices' 9-channel features in parallel, then transpose
    // into enc_feat[0..10]: vec4f (so matmul broadcasts all 4 vertices in 1 shared read!).
    if (c < 4u) {
        let vi = min(base_v + c, last_v);
        let inv_rms = aux_f32[6];
        let pinned = is_pinned(vi);
        let rg = state_vec[slot_raw_grad(vi)].xyz;
        let lg = select(state_vec[slot_last_grad(vi)].xyz, vec3f(0.0), pinned);
        let lu = select(state_vec[slot_last_upd(vi)].xyz, vec3f(0.0), pinned);
        let ls = vec3f(aux_f32[0], aux_f32[1], aux_f32[2]);
        let u_scale = max(exp(ls), vec3f(TINY));
        // Stash 3 vec4f chunks per vertex in enc_buf[c*3 .. c*3+3].
        enc_buf[c * 3u] = vec4f(
            soft_clip(rg.x * inv_rms),
            soft_clip(rg.y * inv_rms),
            soft_clip(rg.z * inv_rms),
            soft_clip(lg.x * inv_rms),
        );
        enc_buf[c * 3u + 1u] = vec4f(
            soft_clip(lg.y * inv_rms),
            soft_clip(lg.z * inv_rms),
            soft_clip(lu.x / u_scale.x),
            soft_clip(lu.y / u_scale.y),
        );
        enc_buf[c * 3u + 2u] = vec4f(soft_clip(lu.z / u_scale.z), 0.0, 0.0, 0.0);
    }
    workgroupBarrier();
    if (c < 10u) {
        let word = c >> 2u;
        let comp = c & 3u;
        let f0 = enc_buf[word][comp];
        let f1 = enc_buf[3u + word][comp];
        let f2 = enc_buf[6u + word][comp];
        let f3 = enc_buf[9u + word][comp];
        enc_feat[c] = vec4f(f0, f1, f2, f3);
    }
    workgroupBarrier();

    // Step 2: Linear(9 -> 96) + SiLU across all 4 vertices (1 weight load -> 8 FMAs!).
    var h1 = vec4f(bitcast<f32>(weights[OFF_B1 + c]));
    for (var k2: u32 = 0u; k2 < 5u; k2 = k2 + 1u) {
        let w = unpack2x16float(weights[OFF_W1 + k2 * 96u + c]);
        h1 = fma(enc_feat[k2 * 2u], vec4f(w.x), fma(enc_feat[k2 * 2u + 1u], vec4f(w.y), h1));
    }
    enc_buf[c] = silu4(h1);
    workgroupBarrier();

    // Step 3: Linear(96 -> 96) 4x K-unrolled across 4 vertices (4 loads -> 32 FMAs per iter!).
    var h0 = vec4f(bitcast<f32>(weights[OFF_B2 + c]));
    for (var k2: u32 = 0u; k2 < 48u; k2 = k2 + 4u) {
        let base_w = OFF_W2 + k2 * 96u + c;
        let w0 = unpack2x16float(weights[base_w]);
        let w1 = unpack2x16float(weights[base_w + 96u]);
        let w2 = unpack2x16float(weights[base_w + 192u]);
        let w3 = unpack2x16float(weights[base_w + 288u]);
        let k = k2 * 2u;
        h0 = fma(enc_buf[k], vec4f(w0.x), fma(enc_buf[k + 1u], vec4f(w0.y), h0));
        h0 = fma(enc_buf[k + 2u], vec4f(w1.x), fma(enc_buf[k + 3u], vec4f(w1.y), h0));
        h0 = fma(enc_buf[k + 4u], vec4f(w2.x), fma(enc_buf[k + 5u], vec4f(w2.y), h0));
        h0 = fma(enc_buf[k + 6u], vec4f(w3.x), fma(enc_buf[k + 7u], vec4f(w3.y), h0));
    }
    workgroupBarrier();

    // Step 4: Store H0 (all 96 lanes active!) + Single-pass 3-way LayerNorm (6 barriers total
    // across 4 vertices = 1.5 barriers/vertex!). norm1 gamma/beta are folded into P/BP.
    enc_buf[c] = h0;
    enc_buf[96u + c] = h0 * h0;
    workgroupBarrier();

    // 100%-lane-active fp16 store of H0 for all 4 vertices while enc_buf[0..96] holds H0!
    {
        let ch_pair = c % 48u;
        let lo = enc_buf[ch_pair * 2u];
        let hi = enc_buf[ch_pair * 2u + 1u];
        if (c < 48u) {
            act_fp16[v0 * 48u + ch_pair] = pack2x16float(vec2f(lo.x, hi.x));
            if (base_v + 1u < n) {
                act_fp16[v1 * 48u + ch_pair] = pack2x16float(vec2f(lo.y, hi.y));
            }
        } else {
            if (base_v + 2u < n) {
                act_fp16[v2 * 48u + ch_pair] = pack2x16float(vec2f(lo.z, hi.z));
            }
            if (base_v + 3u < n) {
                act_fp16[v3 * 48u + ch_pair] = pack2x16float(vec2f(lo.w, hi.w));
            }
        }
    }
    workgroupBarrier();

    // 3-way first step: 96 -> 32 -> 16 -> 8 -> 4 -> 2 -> 1 for both sum & sum_sq simultaneously!
    if (c < 32u) {
        enc_buf[c] += enc_buf[c + 32u] + enc_buf[c + 64u];
        enc_buf[96u + c] += enc_buf[96u + c + 32u] + enc_buf[96u + c + 64u];
    }
    workgroupBarrier();
    for (var s: u32 = 16u; s > 0u; s = s >> 1u) {
        if (c < s) {
            enc_buf[c] += enc_buf[c + s];
            enc_buf[96u + c] += enc_buf[96u + c + s];
        }
        workgroupBarrier();
    }
    let inv96 = 1.0 / 96.0;
    let mean = enc_buf[0] * inv96;
    let var4 = max(enc_buf[96] * inv96 - mean * mean, vec4f(0.0));
    let inv_std = inverseSqrt(var4 + vec4f(NORM_EPS));
    let v_norm = (h0 - mean) * inv_std;

    // 100%-lane-active fp16 store of parameter-free V for all 4 vertices!
    // Lane zero must not replace the sum until all lanes have read it.
    workgroupBarrier();
    enc_buf[c] = v_norm;
    workgroupBarrier();
    {
        let ch_pair = c % 48u;
        let lo = enc_buf[ch_pair * 2u];
        let hi = enc_buf[ch_pair * 2u + 1u];
        let v_base = n * 48u;
        if (c < 48u) {
            act_fp16[v_base + v0 * 48u + ch_pair] = pack2x16float(vec2f(lo.x, hi.x));
            if (base_v + 1u < n) {
                act_fp16[v_base + v1 * 48u + ch_pair] = pack2x16float(vec2f(lo.y, hi.y));
            }
        } else {
            if (base_v + 2u < n) {
                act_fp16[v_base + v2 * 48u + ch_pair] = pack2x16float(vec2f(lo.z, hi.z));
            }
            if (base_v + 3u < n) {
                act_fp16[v_base + v3 * 48u + ch_pair] = pack2x16float(vec2f(lo.w, hi.w));
            }
        }
    }
}

// --- Pass 4: TILE_V=4 Register-Tiled NeDO Graph Block + Folded MLP + Pool + Direction Head ---
// Shared memory is aliased down to ONLY 7.5 KB (96*16 + 384*16 = 7,680 B) for max SM occupancy!

var<workgroup> gu_x: array<vec4f, 96>;
// Aliased: holds 384-ch MLP activations during W3/W4, and [0..192]/[0..288] during reductions!
var<workgroup> gu_mlp: array<vec4f, 384>;

fn gather_nbr_pair(v: u32, half_c: u32, v_base_off: u32) -> vec2f {
    let n_start = mesh_topo[params.topo1.z + v];
    let n_end = mesh_topo[params.topo1.z + v + 1u];
    let nbr_off = params.topo1.w;
    var acc = vec2f(0.0);
    for (var e: u32 = n_start; e < n_end; e = e + 1u) {
        let nbr = mesh_topo[nbr_off + e];
        let pair = unpack2x16float(act_fp16[v_base_off + nbr * 48u + half_c]);
        acc += pair;
    }
    return acc / max(f32(n_end - n_start), 1.0);
}

fn load_h0_scalar(v: u32, half_c: u32, is_hi: bool) -> f32 {
    let pair = unpack2x16float(act_fp16[v * 48u + half_c]);
    return select(pair.x, pair.y, is_hi);
}

@compute @workgroup_size(96)
fn cs_nedo_graph_update(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let c = lid.x;
    let n = params.counts.x;
    let base_v = wgid.x * 4u;
    let last_v = n - 1u;
    let v0 = min(base_v, last_v);
    let v1 = min(base_v + 1u, last_v);
    let v2 = min(base_v + 2u, last_v);
    let v3 = min(base_v + 3u, last_v);
    let half_c = c >> 1u;
    let is_hi = (c & 1u) != 0u;
    let v_base_off = n * 48u;

    // Fetch both channels of each fp16 word exactly once. Lanes 0..47
    // process vertices 0/1, lanes 48..95 process 2/3. Reassemble the
    // four-vertex vectors on the broadcast read in the projection below.
    let channel_pair = c % 48u;
    let upper_vertices = c >= 48u;
    gu_x[c] = vec4f(
        gather_nbr_pair(select(v0,v2,upper_vertices), channel_pair, v_base_off),
        gather_nbr_pair(select(v1,v3,upper_vertices), channel_pair, v_base_off),
    );
    workgroupBarrier();

    // 2. Folded-norm1 Projection Linear(96 -> 96) + residual H0 (4x K-unrolled, 32 FMAs/iter!).
    let h0_c = vec4f(
        load_h0_scalar(v0, half_c, is_hi),
        load_h0_scalar(v1, half_c, is_hi),
        load_h0_scalar(v2, half_c, is_hi),
        load_h0_scalar(v3, half_c, is_hi),
    );
    var r_c = h0_c + vec4f(bitcast<f32>(weights[OFF_BP + c]));
    for (var k2: u32 = 0u; k2 < 48u; k2 = k2 + 4u) {
        let base_w = OFF_P + k2 * 96u + c;
        let w0 = unpack2x16float(weights[base_w]);
        let w1 = unpack2x16float(weights[base_w + 96u]);
        let w2 = unpack2x16float(weights[base_w + 192u]);
        let w3 = unpack2x16float(weights[base_w + 288u]);
        let lo0 = gu_x[k2 + 0u];
        let hi0 = gu_x[k2 + 48u];
        r_c = fma(vec4f(lo0.xz, hi0.xz), vec4f(w0.x), fma(vec4f(lo0.yw, hi0.yw), vec4f(w0.y), r_c));
        let lo1 = gu_x[k2 + 1u];
        let hi1 = gu_x[k2 + 49u];
        r_c = fma(vec4f(lo1.xz, hi1.xz), vec4f(w1.x), fma(vec4f(lo1.yw, hi1.yw), vec4f(w1.y), r_c));
        let lo2 = gu_x[k2 + 2u];
        let hi2 = gu_x[k2 + 50u];
        r_c = fma(vec4f(lo2.xz, hi2.xz), vec4f(w2.x), fma(vec4f(lo2.yw, hi2.yw), vec4f(w2.y), r_c));
        let lo3 = gu_x[k2 + 3u];
        let hi3 = gu_x[k2 + 51u];
        r_c = fma(vec4f(lo3.xz, hi3.xz), vec4f(w3.x), fma(vec4f(lo3.yw, hi3.yw), vec4f(w3.y), r_c));
    }

    // 3. Single-pass 3-way Parameter-free LayerNorm #2 (norm2 folded into W3/B3).
    gu_mlp[c] = r_c;
    gu_mlp[96u + c] = r_c * r_c;
    workgroupBarrier();
    if (c < 32u) {
        gu_mlp[c] += gu_mlp[c + 32u] + gu_mlp[c + 64u];
        gu_mlp[96u + c] += gu_mlp[96u + c + 32u] + gu_mlp[96u + c + 64u];
    }
    workgroupBarrier();
    for (var s: u32 = 16u; s > 0u; s = s >> 1u) {
        if (c < s) {
            gu_mlp[c] += gu_mlp[c + s];
            gu_mlp[96u + c] += gu_mlp[96u + c + s];
        }
        workgroupBarrier();
    }
    let inv96 = 1.0 / 96.0;
    let mean2 = gu_mlp[0] * inv96;
    let var2 = max(gu_mlp[96] * inv96 - mean2 * mean2, vec4f(0.0));
    gu_x[c] = (r_c - mean2) * inverseSqrt(var2 + vec4f(NORM_EPS));
    workgroupBarrier();

    // 4. MLP Linear(96 -> 384) + GELU: 4 strided neurons x 4 vertices = 16 accumulators/lane,
    // 2x K-unrolled (64 FMAs per loop step, 100% coalesced across all 96 lanes!).
    var a0 = vec4f(bitcast<f32>(weights[OFF_B3 + c]));
    var a1 = vec4f(bitcast<f32>(weights[OFF_B3 + c + 96u]));
    var a2 = vec4f(bitcast<f32>(weights[OFF_B3 + c + 192u]));
    var a3 = vec4f(bitcast<f32>(weights[OFF_B3 + c + 288u]));
    for (var k2: u32 = 0u; k2 < 48u; k2 = k2 + 2u) {
        let k = k2 * 2u;
        let x0 = gu_x[k];
        let x1 = gu_x[k + 1u];
        let row0 = OFF_W3 + k2 * 384u + c;
        let w00 = unpack2x16float(weights[row0]);
        let w01 = unpack2x16float(weights[row0 + 96u]);
        let w02 = unpack2x16float(weights[row0 + 192u]);
        let w03 = unpack2x16float(weights[row0 + 288u]);
        a0 = fma(x0, vec4f(w00.x), fma(x1, vec4f(w00.y), a0));
        a1 = fma(x0, vec4f(w01.x), fma(x1, vec4f(w01.y), a1));
        a2 = fma(x0, vec4f(w02.x), fma(x1, vec4f(w02.y), a2));
        a3 = fma(x0, vec4f(w03.x), fma(x1, vec4f(w03.y), a3));

        let x2 = gu_x[k + 2u];
        let x3 = gu_x[k + 3u];
        let row1 = row0 + 384u;
        let w10 = unpack2x16float(weights[row1]);
        let w11 = unpack2x16float(weights[row1 + 96u]);
        let w12 = unpack2x16float(weights[row1 + 192u]);
        let w13 = unpack2x16float(weights[row1 + 288u]);
        a0 = fma(x2, vec4f(w10.x), fma(x3, vec4f(w10.y), a0));
        a1 = fma(x2, vec4f(w11.x), fma(x3, vec4f(w11.y), a1));
        a2 = fma(x2, vec4f(w12.x), fma(x3, vec4f(w12.y), a2));
        a3 = fma(x2, vec4f(w13.x), fma(x3, vec4f(w13.y), a3));
    }
    gu_mlp[c] = gelu4(a0);
    gu_mlp[c + 96u] = gelu4(a1);
    gu_mlp[c + 192u] = gelu4(a2);
    gu_mlp[c + 288u] = gelu4(a3);
    workgroupBarrier();

    // 5. MLP Linear(384 -> 96) + residual r_c (4x K-unrolled, 32 FMAs per loop step!).
    var m_c = r_c + vec4f(bitcast<f32>(weights[OFF_B4 + c]));
    for (var k2: u32 = 0u; k2 < 192u; k2 = k2 + 4u) {
        let base_w = OFF_W4 + k2 * 96u + c;
        let w0 = unpack2x16float(weights[base_w]);
        let w1 = unpack2x16float(weights[base_w + 96u]);
        let w2 = unpack2x16float(weights[base_w + 192u]);
        let w3 = unpack2x16float(weights[base_w + 288u]);
        let k = k2 * 2u;
        m_c = fma(gu_mlp[k], vec4f(w0.x), fma(gu_mlp[k + 1u], vec4f(w0.y), m_c));
        m_c = fma(gu_mlp[k + 2u], vec4f(w1.x), fma(gu_mlp[k + 3u], vec4f(w1.y), m_c));
        m_c = fma(gu_mlp[k + 4u], vec4f(w2.x), fma(gu_mlp[k + 5u], vec4f(w2.y), m_c));
        m_c = fma(gu_mlp[k + 6u], vec4f(w3.x), fma(gu_mlp[k + 7u], vec4f(w3.y), m_c));
    }
    workgroupBarrier();

    // 6. Single-pass 3-way Parameter-free output_norm (folded into D1/BD1 & S1/BS1).
    gu_mlp[c] = m_c;
    gu_mlp[96u + c] = m_c * m_c;
    workgroupBarrier();
    if (c < 32u) {
        gu_mlp[c] += gu_mlp[c + 32u] + gu_mlp[c + 64u];
        gu_mlp[96u + c] += gu_mlp[96u + c + 32u] + gu_mlp[96u + c + 64u];
    }
    workgroupBarrier();
    for (var s: u32 = 16u; s > 0u; s = s >> 1u) {
        if (c < s) {
            gu_mlp[c] += gu_mlp[c + s];
            gu_mlp[96u + c] += gu_mlp[96u + c + s];
        }
        workgroupBarrier();
    }
    let mean3 = gu_mlp[0] * inv96;
    let var3 = max(gu_mlp[96] * inv96 - mean3 * mean3, vec4f(0.0));
    let out_c = (m_c - mean3) * inverseSqrt(var3 + vec4f(NORM_EPS));
    gu_x[c] = out_c;

    // 4x reduced atomic contention: pre-sum all valid vertices in this tile before ONE atomicAdd!
    let clamped_out = clamp(out_c, vec4f(-16.0), vec4f(16.0));
    let valid_mask = vec4f(
        1.0,
        select(0.0, 1.0, base_v + 1u < n),
        select(0.0, 1.0, base_v + 2u < n),
        select(0.0, 1.0, base_v + 3u < n),
    );
    let q_sum = i32(round(dot(clamped_out, valid_mask) * POOL_SCALE));
    atomicAdd(&pool_i32[c], q_sum);
    workgroupBarrier();

    // 7. Direction Head: Linear(96 -> 96) 4x K-unrolled + SiLU -> Linear(96 -> 3) + tanh.
    var d1 = vec4f(bitcast<f32>(weights[OFF_BD1 + c]));
    for (var k2: u32 = 0u; k2 < 48u; k2 = k2 + 4u) {
        let base_w = OFF_D1 + k2 * 96u + c;
        let w0 = unpack2x16float(weights[base_w]);
        let w1 = unpack2x16float(weights[base_w + 96u]);
        let w2 = unpack2x16float(weights[base_w + 192u]);
        let w3 = unpack2x16float(weights[base_w + 288u]);
        let k = k2 * 2u;
        d1 = fma(gu_x[k], vec4f(w0.x), fma(gu_x[k + 1u], vec4f(w0.y), d1));
        d1 = fma(gu_x[k + 2u], vec4f(w1.x), fma(gu_x[k + 3u], vec4f(w1.y), d1));
        d1 = fma(gu_x[k + 4u], vec4f(w2.x), fma(gu_x[k + 5u], vec4f(w2.y), d1));
        d1 = fma(gu_x[k + 6u], vec4f(w3.x), fma(gu_x[k + 7u], vec4f(w3.y), d1));
    }
    let d1_act = silu4(d1);
    gu_mlp[c] = d1_act * bitcast<f32>(weights[OFF_D2 + c]);
    gu_mlp[96u + c] = d1_act * bitcast<f32>(weights[OFF_D2 + 96u + c]);
    gu_mlp[192u + c] = d1_act * bitcast<f32>(weights[OFF_D2 + 192u + c]);
    workgroupBarrier();

    // 3-way parallel reduction for all 3 direction axes x 4 vertices simultaneously (6 barriers!).
    if (c < 32u) {
        gu_mlp[c] += gu_mlp[c + 32u] + gu_mlp[c + 64u];
        gu_mlp[96u + c] += gu_mlp[96u + c + 32u] + gu_mlp[96u + c + 64u];
        gu_mlp[192u + c] += gu_mlp[192u + c + 32u] + gu_mlp[192u + c + 64u];
    }
    workgroupBarrier();
    for (var s: u32 = 16u; s > 0u; s = s >> 1u) {
        if (c < s) {
            gu_mlp[c] += gu_mlp[c + s];
            gu_mlp[96u + c] += gu_mlp[96u + c + s];
            gu_mlp[192u + c] += gu_mlp[192u + c + s];
        }
        workgroupBarrier();
    }

    if (c < 4u) {
        let vi = base_v + c;
        if (vi < n) {
            let dx = tanh(clamp(gu_mlp[0][c] + bitcast<f32>(weights[OFF_BD2]), -15.0, 15.0));
            let dy = tanh(clamp(gu_mlp[96][c] + bitcast<f32>(weights[OFF_BD2 + 1u]), -15.0, 15.0));
            let dz = tanh(clamp(gu_mlp[192][c] + bitcast<f32>(weights[OFF_BD2 + 2u]), -15.0, 15.0));
            state_vec[slot_dir(vi)] = vec4f(dx, dy, dz, 0.0);
        }
    }
}

// --- Pass 5: FUSED Scale Head (fp16 4x unrolled) + Apply Update + Colliders + History ---
// Eliminates an entire compute dispatch & GPU UAV pipeline barrier on EVERY NeDO iteration!

var<workgroup> sa_pool: array<f32, 96>;
var<workgroup> sa_s0: array<f32, 96>;
var<workgroup> sa_s1: array<f32, 96>;
var<workgroup> sa_s2: array<f32, 96>;
var<workgroup> sa_step_scale: vec3f;

@compute @workgroup_size(96)
fn cs_nedo_scale_and_apply(
    @builtin(workgroup_id) wgid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let c = lid.x;
    let n = params.counts.x;
    let inv_n = 1.0 / max(f32(n), 1.0);
    sa_pool[c] = f32(atomicLoad(&pool_i32[c])) * INV_POOL_SCALE * inv_n;
    workgroupBarrier();

    // 4x K-unrolled coalesced fp16 Scale Head S1 (96 -> 96) + SiLU -> S2 (96 -> 3).
    var y = bitcast<f32>(weights[OFF_BS1 + c]);
    for (var k2: u32 = 0u; k2 < 48u; k2 = k2 + 4u) {
        let base_w = OFF_S1 + k2 * 96u + c;
        let w0 = unpack2x16float(weights[base_w]);
        let w1 = unpack2x16float(weights[base_w + 96u]);
        let w2 = unpack2x16float(weights[base_w + 192u]);
        let w3 = unpack2x16float(weights[base_w + 288u]);
        let k = k2 * 2u;
        y = fma(sa_pool[k], w0.x, fma(sa_pool[k + 1u], w0.y, y));
        y = fma(sa_pool[k + 2u], w1.x, fma(sa_pool[k + 3u], w1.y, y));
        y = fma(sa_pool[k + 4u], w2.x, fma(sa_pool[k + 5u], w2.y, y));
        y = fma(sa_pool[k + 6u], w3.x, fma(sa_pool[k + 7u], w3.y, y));
    }
    let y_act = silu(y);
    sa_s0[c] = y_act * bitcast<f32>(weights[OFF_S2 + c]);
    sa_s1[c] = y_act * bitcast<f32>(weights[OFF_S2 + 96u + c]);
    sa_s2[c] = y_act * bitcast<f32>(weights[OFF_S2 + 192u + c]);
    workgroupBarrier();

    if (c < 32u) {
        sa_s0[c] += sa_s0[c + 32u] + sa_s0[c + 64u];
        sa_s1[c] += sa_s1[c + 32u] + sa_s1[c + 64u];
        sa_s2[c] += sa_s2[c + 32u] + sa_s2[c + 64u];
    }
    workgroupBarrier();
    for (var s: u32 = 16u; s > 0u; s = s >> 1u) {
        if (c < s) {
            sa_s0[c] += sa_s0[c + s];
            sa_s1[c] += sa_s1[c + s];
            sa_s2[c] += sa_s2[c + s];
        }
        workgroupBarrier();
    }

    if (c == 0u) {
        let z = vec3f(
            sa_s0[0] + bitcast<f32>(weights[OFF_BS2]),
            sa_s1[0] + bitcast<f32>(weights[OFF_BS2 + 1u]),
            sa_s2[0] + bitcast<f32>(weights[OFF_BS2 + 2u]),
        );
        let ctrl = 2.0 * tanh(clamp(z * 0.5, vec3f(-15.0), vec3f(15.0))) - vec3f(1.0);
        let prev_ls = vec3f(aux_f32[0], aux_f32[1], aux_f32[2]);
        let next_ls = clamp(prev_ls + ctrl, vec3f(params.wind1.w), vec3f(params.wind1.z));
        sa_step_scale = exp(next_ls);
        // Write into double-buffered aux_f32[3..5] so concurrent workgroups reading aux_f32[0..2]
        // never race on log_scale!
        if (wgid.x == 0u) {
            aux_f32[3] = next_ls.x;
            aux_f32[4] = next_ls.y;
            aux_f32[5] = next_ls.z;
        }
    }
    workgroupBarrier();

    // Immediately apply scaled NeDO update, pins, 2-pass colliders, and History in the SAME dispatch!
    let i = wgid.x * 96u + c;
    if (i >= n) {
        return;
    }
    let current = state_vec[slot_cand(i)].xyz;
    let raw_g = state_vec[slot_raw_grad(i)].xyz;

    if (is_pinned(i)) {
        let pin_pos = state_vec[slot_pin(i)].xyz;
        state_vec[slot_cand(i)] = vec4f(pin_pos, 0.0);
        state_vec[slot_last_grad(i)] = vec4f(0.0);
        state_vec[slot_last_upd(i)] = vec4f(0.0);
        return;
    }

    let g_id = garment_of(i);
    let layer_off = mesh_geom[params.topo3.x + g_id * 8u + 4u];
    var delta = sa_step_scale * state_vec[slot_dir(i)].xyz;
    // DAT-style single-iteration displacement ceiling for unconditional real-time stability.
    let max_d = params.wind1.y;
    let d_len = length(delta);
    if (d_len > max_d) {
        delta *= max_d / d_len;
    }
    let proposal = project_outside_body(current + delta, layer_off);
    state_vec[slot_cand(i)] = vec4f(proposal, 0.0);
    state_vec[slot_last_grad(i)] = vec4f(raw_g, 0.0);
    state_vec[slot_last_upd(i)] = vec4f(proposal - current, 0.0);
}

// The CPU uploads the exact posed skin profile after the pin array. Work in
// chest coordinates so a panel can slide sideways and still meet a moving tail.
fn layer_span(layer: u32) -> vec2u {
    return vec2u(state_vec[params.counts.x * 10u + layer].xy);
}

fn in_layer(i: u32, layer: u32) -> bool {
    let span = layer_span(layer);
    return i >= span.x && i < span.y;
}

fn side_of(i: u32) -> f32 {
    let bits = mesh_topo[params.topo2.x + i] & 6u;
    return select(select(0.0, 1.0, bits == 4u), -1.0, bits == 2u);
}

fn band_depth(first: u32, row: f32, rows: u32) -> f32 {
    let lo = u32(row);
    let hi = min(lo+1u, rows-1u);
    let a = state_vec[first + lo/4u][lo%4u];
    let b = state_vec[first + hi/4u][hi%4u];
    return mix(a,b,fract(row));
}

// The upper cloth uses a finer measured surface than the dynamic limb
// envelope. Merge into free drape below the shoulder instead of applying
// both offsets at the same point.
fn drape_release(i: u32) -> f32 {
    let neck = state_vec[params.counts.x * 10u + 5u].xyz;
    let depth = dot(neck-state_vec[slot_pin(i)].xyz,torso_up())/params.fabric.w;
    return smoothstep(0.045,0.235,depth);
}

// The packed form ends with its shoulder axis. A horizontal forward
// projection degenerates during a fall onto the back or chest.
fn torso_right() -> vec3f {
    let header = params.counts.x*10u+5u;
    let grid = state_vec[header+1u];
    return state_vec[header+2u+(u32(grid.y)+1u)*u32(grid.w)].xyz;
}

fn torso_up() -> vec3f {
    return cross(params.facing.xyz,torso_right());
}

// Closest point on the finite collider axis, including short hand spheres.
fn capsule_delta(p: vec3f, c: u32) -> vec3f {
    let cap = params.colliders[c];
    let line = cap.b_now_f.xyz-cap.a_now_r.xyz;
    let v = p-cap.a_now_r.xyz;
    return v-line*clamp(dot(v,line)/max(1e-8,dot(line,line)),0.0,1.0);
}

// The knot follows the fitted hip surface. Only local thigh contacts
// can lift the tails. The chest's envelope is unrelated in a deep bow.
fn belt_contact(i: u32, p: vec3f) -> vec3f {
    let guide = state_vec[slot_pin(i)];
    let across = params.colliders[4].a_now_r.xyz-params.colliders[5].a_now_r.xyz;
    let front = normalize(cross(across,torso_up()));
    var q = p+front*max(0.0,dot(guide.xyz-p,front));
    for (var c = 14u; c < min(params.topo3.y,18u); c++) {
        let delta = capsule_delta(q,c);
        let r = params.colliders[c].a_now_r.w+params.phys1.x;
        let d = length(delta);
        if (d < r) {
            let radial = delta + front*max(0.003*params.fabric.w-dot(delta,front),0.0);
            q += normalize(radial)*(r-d);
        }
    }
    let change = q-guide.xyz;
    let stretch = min(1.0,abs(guide.w)*1.65/max(length(change),1e-6));
    return guide.xyz+change*stretch;
}

fn skin_contact(i: u32, p: vec3f) -> vec3f {
    let side = side_of(i);
    if (side == 0.0 || is_pinned(i)) { return p; }
    if (in_layer(i,3u)) { return belt_contact(i,p); }
    let header = params.counts.x * 10u + 5u;
    let origin = state_vec[header];
    let grid = state_vec[header+1u];
    let forward = params.facing.xyz;
    let lateral = torso_right();
    let delta = p - origin.xyz;
    let row_raw = -dot(delta,torso_up())/origin.w;
    let row = clamp(row_raw, 0.0, grid.z-1.0);
    let col = clamp(dot(delta,lateral)/grid.x + 0.5*(grid.y-1.0), 0.0,grid.y-1.0);
    let x = select(grid.y,col,side<0.0);
    let first = header + 2u + u32(x)*u32(grid.w);
    let second = first + select(0u,u32(grid.w),side<0.0 && x<grid.y-1.0);
    let depth = mix(band_depth(first,row,u32(grid.z)),
                    band_depth(second,row,u32(grid.z)),fract(x));
    let outward = side * forward;
    let padding = select(0.0,0.004*params.fabric.w,side<0.0);
    let guide = state_vec[slot_pin(i)].xyz;
    let release = drape_release(i);
    let direct = dot(guide-origin.xyz,outward);
    let support = mix(direct,depth+params.phys1.x+padding+fold_relief(i),release);
    // Broad phase arm and chest capsules can only displace loose cloth while standing.
    // When fallen (especially prone, where outward points +Y), release the guide snap and
    // fade out the extruded rear heightfield push so the cape drapes onto the body and ground.
    let fallen = 1.0 - smoothstep(0.25, 0.55, torso_up().y);
    let resting = mix(guide, p, mix(0.09 + 0.91 * release, 1.0, fallen));
    let past_grid = smoothstep(grid.z - 1.5, grid.z - 0.5, row_raw);
    let lift_fade = 1.0 - fallen * max(past_grid, smoothstep(0.25, 0.65, outward.y));
    let correction = max(0.0, support - dot(resting - origin.xyz, outward)) * lift_fade;
    return resting + outward*correction;
}

// A forearm or hand can sweep over a front panel without carrying its
// entire width forward. Slide the affected free points along the chest
// tangent; this preserves the final front depth and the layer spacing.
// Capsule pairs correspond to the lower arms and hands in body_colliders.
fn tuck_under_arms(i: u32, p: vec3f) -> vec3f {
    if (is_pinned(i) || side_of(i) <= 0.0) { return p; }
    let right = torso_right();
    var shift = 0.0;
    for (var c = 9u; c < min(14u, params.topo3.y); c++) {
        if (c == 11u) { continue; }
        let cap = params.colliders[c];
        let axis = cap.b_now_f.xyz - cap.a_now_r.xyz;
        let v = p - cap.a_now_r.xyz;
        let t = clamp(dot(v,axis)/max(1e-8,dot(axis,axis)),0.0,1.0);
        let delta = v - t*axis;
        let r = cap.a_now_r.w + params.phys1.x;
        if (dot(delta,delta) < r*r) {
            let side = select(1.0,-1.0,c < 11u);
            let inward = dot(delta,right)*side;
            let other = delta - right*(side*inward);
            let edge = sqrt(max(0.0,r*r-dot(other,other)));
            // Stay on the near side of each sleeve. Ease the clearance at
            // grazing incidence to avoid a snap when the hand passes by.
            let weight = smoothstep(0.0,0.25*r,edge-abs(inward));
            let correction = side*(edge-inward)*weight;
            if (abs(correction) > abs(shift)) { shift = correction; }
        }
    }
    let travel = min(params.fabric.w*0.031,abs(state_vec[slot_pin(i)].w));
    return p + right*clamp(shift,-travel,travel);
}

// Slide a loose cape edge *around* a long object when simply lifting
// would pull the edge along its length. Use the reference cut for the
// contact decision, so last frame's displacement cannot toggle contact.
fn slide_cape_edge(i: u32, p: vec3f, right: vec3f, outward: vec3f) -> vec3f {
    let uv = params.topo2.w + i*4u;
    let u = mesh_geom[uv];
    let weight = (1.0-smoothstep(0.0,0.30,min(u,1.0-u)))*drape_release(i);
    if (weight <= 0.0) { return p; }
    let h = params.fabric.w;
    let guide = state_vec[slot_pin(i)].xyz;
    let inward = select(-right,right,u>0.5);
    // Estimate the seam from the adjacent rest samples in this row. All
    // columns take a share of the same shift, preserving triangle width.
    let width = params.topo3.w;
    let columns = u32(round(sqrt(f32(width))));
    let first = i - (i-params.topo3.z)%columns;
    let row_edge = first + select(0u,columns-1u,u>0.5);
    let edge = state_vec[slot_pin(row_edge)].xyz;
    let pad = params.prop.y + 0.010*h;
    var slide = 0.0;
    for (var j = 0u; j < u32(params.prop.x); j++) {
        let section = params.sections[j];
        let delta = section.center.xyz - edge;
        let ext = section.extent.xyz;
        let inset = dot(delta,inward)+ext.x+pad;
        let dy = abs(dot(delta,torso_up()))-ext.y;
        let dz = dot(delta,outward);
        let broad = smoothstep(0.05*h,0.10*h,max(ext.x,max(ext.y,ext.z)));
        let contact = (1.0-smoothstep(0.018*h,0.096*h,dy))
                    * (1.0-smoothstep(0.040*h,0.115*h,abs(dz)-ext.z))
                    * (1.0-smoothstep(0.074*h,0.145*h+0.19*h*broad,inset));
        slide = max(slide,min((0.075+0.037*broad)*h,inset)*contact);
    }
    if (slide <= 0.0) { return p; }
    let shift = max(0.0,weight*slide-dot(p-guide,inward));
    return p + inward*min(shift,weight*slide);
}

// An outside object may trap the panel against the torso. Let the free
// cloth gather sideways as a continuous fold instead of trying to drive
// individual points through the body or flipping sides between sections.
fn slide_under_prop(i: u32, p: vec3f, right: vec3f, outward: vec3f) -> vec3f {
    let h = params.fabric.w;
    let guide = state_vec[slot_pin(i)];
    let count = u32(params.prop.x);
    // Keep all sections on the grip side of the garment, even when a
    // moving extremity crosses the chest axis. The creator holds its prop
    // in the right hand (negative lateral rig coordinates).
    let inward = right;
    let pad = params.prop.y + 0.013*h;
    var pressure = 0.0;
    for (var j = 0u; j < count; j++) {
        let obj = params.sections[j];
        let delta = obj.center.xyz - guide.xyz;
        let current = obj.center.xyz - p;
        let size = obj.extent.xyz;
        let x = dot(delta,inward);
        let depth = dot(delta,outward);
        let gap = min(abs(vec3f(x,dot(delta,torso_up()),depth)),
                      abs(vec3f(dot(current,inward),dot(current,torso_up()),dot(current,outward)))) - size;
        if (gap.y>0.080*h || gap.x>0.130*h || gap.z>0.085*h) {continue;}
        let side_room = 1.0-smoothstep(0.045*h,0.130*h,gap.x);
        let reach = 1.0-smoothstep(0.020*h,0.080*h,gap.y);
        let depth_room = 1.0-smoothstep(0.020*h,0.085*h,gap.z);
        let overlap = x + size.x + pad;
        pressure = max(pressure,overlap*side_room*reach*depth_room);
    }
    // The back of the tabard has little room between pelvis and cape.
    let rear_tabard = in_layer(i,0u) && side_of(i) < 0.0;
    let limit = h*min(select(0.125,0.055,rear_tabard),0.020+abs(guide.w)/h*3.8);
    let shift = clamp(pressure,0.0,limit);
    let travel = dot(p-guide.xyz,inward);
    return p + inward*min(shift,max(0.0,shift-travel));
}

// Resolve a moving held object against a panel in its local tangent plane.
// Each section is small enough to support one contact patch. Include a skirt
// around the section so a thin end cannot pass between adjacent cloth points.
fn prop_contact(i: u32, input_pos: vec3f, after_layers: bool) -> vec3f {
    let side = side_of(i);
    let count = u32(params.prop.x);
    if (count == 0u || side == 0.0 || is_pinned(i)) { return input_pos; }
    let h = params.fabric.w;
    let outward = side*params.facing.xyz;
    let right = torso_right();
    let cape = i >= params.topo3.z && i < params.topo3.z+params.topo3.w;
    var p = input_pos;
    if (cape) { p = slide_cape_edge(i,p,right,outward); }
    if (side>0.0 || in_layer(i,0u)) {
        p = slide_under_prop(i,p,right,outward);
    }
    let margin = params.prop.y;
    let footprint = select(0.017,0.026,cape)*h;
    let guide = state_vec[slot_pin(i)].xyz;
    var lift = 0.0;
    var compress = 0.0;
    var tuck = 0.0;
    let neck = state_vec[params.counts.x*10u+5u].xyz;
    for (var j = 0u; j < count; j++) {
        let section = params.sections[j];
        let half_size = section.extent.xyz;
        let delta = section.center.xyz - p;
        let off = vec3f(dot(delta,right),dot(delta,torso_up()),dot(delta,outward));
        let travel = section.center.xyz - section.previous.xyz;
        let sweep = vec3f(dot(travel,right),dot(travel,torso_up()),dot(travel,outward));
        let speed2 = dot(sweep,sweep);
        // Sweep the short interval between displayed poses, never the jump
        // between clips or an entirely different placement.
        let t = select(0.0,clamp(dot(off,sweep)/max(speed2,1e-8),0.0,1.0),speed2 < 0.035*h*h);
        let nearest = off - t*sweep;
        let gap = min(abs(nearest),abs(off)) - half_size;
        if (max(gap.x,gap.y) > 0.085*h || gap.z > margin+0.055*h) { continue; }
        let tangent = length(max(abs(off.xy)-half_size.xy,vec2f(0.0)));
        let skirt = max(0.0,tangent-footprint);
        let fall = skirt*(0.55+skirt/footprint);
        let far = off.z+half_size.z+margin;
        let near = off.z-half_size.z-margin;
        let old_near = near-sweep.z;
        let crossed = speed2 < 0.035*h*h && old_near > 0.0 && near < old_near;
        // Handheld objects in front usually approach from outside. Press
        // back to the body limit, then let the free edge slide past the
        // nearer side. Do not pull a tabard over an object in the hand.
        if (side > 0.0 || (crossed && !cape)) {
            if (!after_layers && (far>0.0 || crossed)) { compress = max(compress,-near-fall); }
            let contact = smoothstep(0.0,footprint,min(far,-near)-fall);
            if (contact > 0.0) {
                let inward = select(-1.0,1.0,side > 0.0 || dot(section.center.xyz-neck,right)<0.0);
                let distance = half_size.x + margin + inward*off.x;
                let shift = inward*max(0.0,distance)*contact;
                if (abs(shift) > abs(tuck)) { tuck = shift; }
            }
            continue;
        }
        // Limit support to the vicinity of the guide so a departing object
        // does not drag an entire panel along with it.
        let away = near + dot(p-guide,outward);
        let local = 1.0-smoothstep(0.055*h,0.13*h,away);
        let support = 1.0-smoothstep(0.0,select(0.038,0.073,cape)*h,near);
        lift = max(lift,(far-fall)*local*support);
    }
    var pos = p + outward*lift;
    if (lift <= 0.0 && compress > 0.0) {
        pos = skin_contact(i,p-outward*min(compress,0.05*h));
    }
    if (lift <= 0.0 && tuck != 0.0) {
        // Bound slide relative to the cut, including a second layer pass.
        let room = select(0.074,0.055,in_layer(i,0u) && side<0.0);
        let available = max(0.0,room*h-sign(tuck)*dot(pos-guide,right));
        pos += right*clamp(tuck,-available,available);
    }
    // Sliding a point over the hip can change its underlying body depth.
    // Sample the displaced column before the outer layers settle onto it.
    if (in_layer(i,0u) && abs(dot(pos-input_pos,right))>0.0001) {
        return skin_contact(i,pos);
    }
    return pos;
}

// Resolve against a completed inner layer, including the garment's sewn edge.
// Use a finite lateral footprint so a coarse triangle cannot pass through the
// next layer between samples. A sloping skirt avoids rectangular silhouettes.
fn over_layer(i: u32, p: vec3f, outward: vec3f, layer: u32, gap: f32) -> vec3f {
    let span = layer_span(layer);
    // Attachments have a smaller footprint so lower draping folds do not
    // stand the collar off the neck or lift the belt off the waist.
    let broad = select(0.024,0.031,layer == 2u);
    let release = drape_release(i);
    let footprint = params.fabric.w * mix(0.018,select(broad,0.019,is_pinned(i)),release);
    let separation = gap * mix(0.23,1.0,release) + fold_relief(i) * release;
    var lift = 0.0;
    for (var j = span.x; j < span.y; j++) {
        let delta = state_vec[slot_pos(j)].xyz - p;
        let depth = dot(delta,outward);
        let lateral = delta - depth*outward;
        let r2 = dot(lateral,lateral);
        if (r2 < footprint*footprint*9.0) {
            let falloff = max(0.0,sqrt(r2)-footprint)/footprint;
            lift = max(lift,depth+separation-footprint*falloff*(1.0+falloff));
        }
    }
    return p + outward*lift;
}

// Compress the existing flutes against the floor. The folds spread out
// toward the hem and flatten again where the torso and limbs bear weight.
// All offsets follow the cut so they stay attached as the body turns.
fn ground_load(p: vec3f) -> f32 {
    let h = params.fabric.w;
    var gap = h;
    for (var c = 0u; c < params.topo3.y; c++) {
        let cap = params.colliders[c];
        let d = capsule_delta(p,c);
        gap = min(gap,length(d)-cap.a_now_r.w);
    }
    return 1.0-smoothstep(-0.018*h,0.070*h,gap);
}

fn ground_drape(i: u32, p: vec3f) -> vec3f {
    let h = params.fabric.w;
    let floor = params.phys0.w+0.006;
    var q = vec3f(p.x,max(p.y,floor),p.z);
    if (p.y > floor+0.055*h || is_pinned(i) || !in_layer(i,1u)) { return q; }
    let uv = params.topo2.w + i*4u;
    let u = mesh_geom[uv];
    let v = mesh_geom[uv+1u];
    let press = 1.0-smoothstep(0.0,0.055*h,p.y-floor);
    let loose = press*smoothstep(0.08,0.52,v)*(1.0-ground_load(q));
    let wave = 23.0*u+3.6*v+1.35*sin(7.0*v-4.8*u);
    let ridge = 0.5+0.5*cos(wave);
    let curl = 0.5+0.5*sin(17.0*v+6.0*u);
    let edge = 1.0-smoothstep(0.0,0.19,min(u,1.0-u));
    let fold = 0.026*ridge*ridge+0.013*edge*curl;
    q.y = max(q.y,floor+h*loose*fold);
    let right = torso_right();
    let up = torso_up();
    let gather = right*((u-0.5)*(0.070+0.061*curl)+0.009*sin(wave))
               + up*(0.023*ridge + 0.025*curl*edge);
    q += vec3f(gather.x,0.0,gather.z)*(h*loose);
    return q;
}

fn settle_layer(i: u32, layered: vec3f) {
    var pos = prop_contact(i,layered,true);
    pos.y = max(pos.y,params.phys0.w+0.006);
    let correction = pos - state_vec[slot_pos(i)].xyz;
    if (dot(correction,correction)>1e-10) {
        let n = normalize(correction);
        let v = state_vec[slot_vel(i)].xyz;
        state_vec[slot_vel(i)] = vec4f(v - n * min(0.0,dot(v,n)),0.0);
        state_vec[slot_pos(i)] = vec4f(pos,0.0);
    }
}

@compute @workgroup_size(64)
fn cs_belt_layers(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i>=params.counts.x || !(in_layer(i,1u) || in_layer(i,3u))) { return; }
    let outward = params.facing.xyz * select(-1.0,1.0,in_layer(i,3u));
    let p = state_vec[slot_pos(i)].xyz;
    let pos = over_layer(i,p,outward,0u,params.facing.w);
    settle_layer(i,tuck_under_arms(i,pos));
}

@compute @workgroup_size(64)
fn cs_mantle_layer(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i>=params.counts.x || !in_layer(i,2u)) { return; }
    let side = side_of(i);
    if (side == 0.0) { return; }
    let p = state_vec[slot_pos(i)].xyz;
    let outward = side * params.facing.xyz;
    let inner = over_layer(i,p,outward,0u,params.facing.w);
    settle_layer(i,over_layer(i,inner,outward,select(3u,1u,side<0.0),params.facing.w));
}

@compute @workgroup_size(64)
fn cs_scarf_layer(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    if (i>=params.counts.x || !in_layer(i,4u)) { return; }
    let side = side_of(i);
    let gap = params.facing.w;
    var p = state_vec[slot_pos(i)].xyz;
    let torso = layer_span(0u);
    let coat = torso.y>torso.x && (mesh_topo[params.topo2.x+torso.x] & 8u) != 0u;
    if (side == 0.0) {
        // The wrap turns over the top of the sewn shoulder strap before
        // following the front of the lapel. Its two ends stay under the hair.
        if (coat) {
            let neck = state_vec[params.counts.x*10u+5u].xyz;
            let arc = smoothstep(0.022,0.057,dot(p-neck,params.facing.xyz)/params.fabric.w);
            let normal = normalize(mix(torso_up(),params.facing.xyz,arc));
            let contact = over_layer(i,p,normal,0u,gap);
            settle_layer(i,p+normal*min(dot(contact-p,normal),0.021*params.fabric.w));
        }
        return;
    }
    let outward = side*params.facing.xyz;
    if (side < 0.0) {
        if (coat) { p = over_layer(i,p,outward,0u,gap); }
        p = over_layer(i,p,outward,1u,gap);
    } else {
        p = over_layer(i,p,outward,0u,gap);
        p = over_layer(i,p,outward,3u,gap);
    }
    p = over_layer(i,p,outward,2u,gap);
    settle_layer(i,tuck_under_arms(i,p));
}

// Apply the same loads in the predictor and in NeDO's energy. A transverse
// gust catches loose hems, while weight and stiffness control their response.
fn panel_acceleration(i: u32, p: vec3f) -> vec3f {
    let guide = state_vec[slot_pin(i)];
    let gp = params.topo3.x + garment_of(i) * 8u;
    let freedom = smoothstep(0.0,0.069*params.fabric.w,abs(guide.w));
    // A moving hem sheds pressure as it catches up to the gust. Use the
    // prior solved velocity, held fixed throughout the NeDO iterations.
    let flow = wind_force_at(p,mesh_geom[gp+5u]);
    let relative = flow - state_vec[slot_vel(i)].xyz * min(0.65,0.42*length(flow));
    let speed = length(relative);
    let outward = params.facing.xyz * side_of(i);
    let gust_lift = max(0.0,speed-3.0);
    let lift = vec3f(0.0,1.0,0.0)*gust_lift*1.85 + outward*gust_lift*1.55;
    var pressure = (relative * (0.8+0.105*speed) + lift) / params.fabric.x;
    if (i >= params.topo3.z && i < params.topo3.z + params.topo3.w) {
        // Wind spills around the free edges. The windward half catches
        // more of a crossflow than the sheltered side. Use the same
        // signed lateral axis as the cape pattern and measured skin.
        let uv = params.topo2.w + i*4u;
        let span = 1.0 - 2.0*mesh_geom[uv];
        let right = torso_right();
        let crossflow = dot(relative,right)/max(0.1,speed);
        let spill = 0.18*smoothstep(0.50,1.0,abs(span)) + 0.12*span*crossflow;
        let neck = state_vec[params.counts.x*10u+5u].xyz;
        let loose = smoothstep(0.28,0.62,mesh_geom[uv+1u])
                  * smoothstep(0.142,0.225,dot(neck-guide.xyz,torso_up())/params.fabric.w);
        pressure *= 1.0 - loose * spill;
    }
    let fallen = 1.0 - smoothstep(0.25, 0.55, torso_up().y);
    let unpinned = select(0.0, 1.0, abs(guide.w) > 1e-5);
    let return_rate = mix(135.0,34.0,freedom) * params.fabric.y * mix(1.0, 0.02, fallen * unpinned);
    let pull = (guide.xyz-p)*return_rate;
    return pressure*(0.20+0.95*freedom)+pull-vec3f(0.0,params.phys0.y,0.0);
}

fn predict_panel(i: u32, inert: vec3f, layer: f32) -> vec3f {
    let dt = params.phys0.x;
    return project_outside_body(inert + panel_acceleration(i,inert)*dt*dt, layer);
}

// Integrate quadratic resistance in the soft zone over actual substep time.
// A fast display receives more solver calls, each taking less of the slack.
// Retain a hard travel ceiling even on sudden guide and camera cuts.
fn soft_travel(distance: f32, free: f32, limit: f32) -> f32 {
    let slack = max(0.0,distance-free);
    let rate = params.phys0.x*120.0;
    let s = slack / max(limit-free,1e-7);
    let resistance = rate*s*(1.0+s)/(1.0+max(1.0,rate)*s);
    return min(limit,min(distance,free)+slack/(1.0+resistance));
}

// The elliptical motion budget softens at its edge. Keep vertical sag
// separate from lateral movement so gravity cannot pin the hem in place.
fn limit_panel(i: u32, p: vec3f) -> vec3f {
    let guide = state_vec[slot_pin(i)];
    let loose = smoothstep(0.009,0.065,abs(guide.w)/params.fabric.w);
    let radius = abs(guide.w)*params.fabric.z*(1.0+0.13*loose);
    if (radius < 1e-6) { return guide.xyz; }
    let offset = p - guide.xyz;
    let d = length(offset.xz);
    let soft = soft_travel(d,radius*0.72,radius);
    let horizontal = offset.xz * soft/max(d,1e-6);
    // Allow small vertical excursions without attenuating them every
    // substep. The lower bound remains tighter while standing to avoid
    // stretching hems, but opens freely downward when fallen so prone capes
    // drop past the elevated guide onto the body and ground without stalling.
    let fallen = 1.0 - smoothstep(0.25, 0.55, torso_up().y);
    let down_cap = mix(radius * 0.15, max(radius * 3.0, 0.55 * params.fabric.w), fallen);
    let capacity = select(down_cap, radius * 0.62, offset.y > 0.0);
    let free_y = mix(capacity * 0.22 * loose, capacity, fallen * select(1.0, 0.0, offset.y > 0.0));
    let vertical = sign(offset.y)*soft_travel(abs(offset.y),free_y,capacity);
    var next = guide.xyz + vec3f(horizontal.x,vertical,horizontal.y);
    next.y = max(next.y,params.phys0.w+0.018);
    return next;
}

// Read the completed candidate buffer, never neighboring positions that are
// being updated in this dispatch. Apply strain smoothing to displacement only,
// preserving pleats in the garment cut and avoiding shrinkage at open edges.
fn smooth_panel(i: u32, raw: vec3f, elapsed: f32) -> vec3f {
    let guide = state_vec[slot_pin(i)];
    let start = mesh_topo[params.topo1.z + i];
    let end = mesh_topo[params.topo1.z + i + 1u];
    var avg = vec3f(0.0);
    for (var e = start; e < end; e++) {
        let j = mesh_topo[params.topo1.w + e];
        avg += limit_panel(j, state_vec[slot_cand(j)].xyz) - state_vec[slot_pin(j)].xyz;
    }
    let loose = smoothstep(0.009,0.065,abs(guide.w)/params.fabric.w);
    let regularity = clamp(0.35+0.22*params.fabric.y-0.13*loose,0.0,0.86);
    // This pass runs once per displayed frame. Use the total elapsed
    // time of its substeps, with a bound for the one-ring Jacobi filter.
    let time = 60.0*elapsed;
    let fallen = 1.0 - smoothstep(0.25, 0.55, torso_up().y);
    let blend = min(0.86,regularity*time/(1.0-regularity+regularity*time)) * (1.0 - 0.85 * fallen);
    return mix(raw,guide.xyz + avg/f32(max(1u,end-start)),blend);
}

fn body_contact(i: u32, p: vec3f) -> vec3f {
    let guide = state_vec[slot_pin(i)];
    // Body contact must be last: the motion budget or smoothing could undo
    // an earlier collision when the surface rotates underneath the cloth.
    if ((mesh_topo[params.topo2.x+i] & 8u) != 0u) {
        // The coat encircles the hips. Its guide follows the measured leg
        // contour in each direction, including the sides of a lifted knee.
        let hip = 0.5*(params.colliders[4].a_now_r.xyz+params.colliders[5].a_now_r.xyz);
        let axis = guide.xyz-hip;
        let projected = axis - torso_up()*dot(axis,torso_up());
        let radial = projected / max(1e-6,length(projected));
        let slide = tuck_under_arms(i,p);
        return slide+radial*max(0.0,dot(guide.xyz-slide,radial));
    }
    let cleared = skin_contact(i,p);
    if (in_layer(i,0u)) { return tuck_under_arms(i,cleared); }
    return cleared;
}

fn advance_panel(i: u32, last: bool) {
    let dt = params.phys0.x;
    let prev_pos = state_vec[slot_pos(i)].xyz;
    let previous = state_vec[slot_vel(i)];
    // The spare velocity lane is private to this vertex. Count substeps
    // without a global counter or cross-workgroup synchronization.
    let elapsed = previous.w + dt;
    var next = state_vec[slot_pin(i)].xyz;
    var velocity = vec3f(0.0);
    if (!is_pinned(i)) {
        let limited = limit_panel(i,state_vec[slot_cand(i)].xyz);
        var free = limited;
        next = limited;
        if (last) {
            free = smooth_panel(i,limited,elapsed);
            next = prop_contact(i,body_contact(i,free),false);
        }
        // Reconstruct momentum before contact. A boot or prop can move a
        // vertex several centimetres without launching it across the panel.
        // Spread the one-per-frame strain correction over the whole frame.
        let damped = previous.xyz * params.phys0.z;
        let motion = (limited-prev_pos)/dt + 0.24*(free-limited)/elapsed;
        let change = motion - damped;
        velocity = damped + change*min(0.76,58.0*dt/max(length(change),1e-6));
        let correction = next-free;
        let length2 = dot(correction,correction);
        if (length2>1e-10) {
            // Reject velocity into the contact while preserving tangent slip.
            velocity -= correction * (min(0.0,dot(velocity,correction))/length2);
        }
        velocity *= min(1.0,2.8/max(length(velocity),1e-5));
    }
    // A ragdoll can trap a seam between its shoulders and the floor.
    if (last) {
        next = ground_drape(i,next);
    } else {
        next.y = max(next.y,params.phys0.w+0.006);
    }
    state_vec[slot_vel(i)] = vec4f(velocity,select(elapsed,0.0,last));
    state_vec[slot_pos(i)] = vec4f(next, 0.0);
}

@compute @workgroup_size(64)
fn cs_advance_and_predict(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if (i >= params.counts.x) { return; }
    if (i == 0u) {
        for (var c = 0u; c < 3u; c++) {
            aux_f32[3u+c] = mix(aux_f32[3u+c], -7.6, 0.45);
        }
    }
    advance_panel(i, false);
    let inert = state_vec[slot_pos(i)].xyz + params.phys0.x * params.phys0.z * state_vec[slot_vel(i)].xyz;
    let layer = mesh_geom[params.topo3.x + garment_of(i) * 8u + 4u];
    var cand = inert;
    if (!is_pinned(i)) {
        cand = predict_panel(i, inert, layer);
    }
    state_vec[slot_inertial(i)] = vec4f(inert, 0.0);
    state_vec[slot_cand(i)] = vec4f(cand, 0.0);
    state_vec[slot_last_grad(i)] = vec4f(0.0);
    state_vec[slot_last_upd(i)] = vec4f(0.0);
}

@compute @workgroup_size(64)
fn cs_advance_substep(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x < params.counts.x) { advance_panel(gid.x, true); }
}

// --- Pass 7b: Compute smooth PBR normals & tangents straight into the render vertex buffer ---

@compute @workgroup_size(64)
fn cs_finalize_normals(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    let n = params.counts.x;
    if (i >= n) {
        return;
    }
    let next_pos = state_vec[slot_pos(i)].xyz;
    let g_id = garment_of(i);
    let layer_off = mesh_geom[params.topo3.x + g_id * 8u + 4u];
    let depth_bias = mesh_geom[params.topo3.x + g_id * 8u + 6u];

    let draw_pos = next_pos;
    let t_start = mesh_topo[params.topo0.x + i];
    let t_end = mesh_topo[params.topo0.x + i + 1u];
    let tri_inc_off = params.topo0.y;
    let faces_off = params.topo0.z;
    let uv_off = params.topo2.w;

    var n_acc = vec3f(0.0);
    var t_acc = vec3f(0.0);
    for (var e: u32 = t_start; e < t_end; e = e + 1u) {
        let f_idx = mesh_topo[tri_inc_off + e] >> 2u;
        let f_base = faces_off + f_idx * 3u;
        let v0 = mesh_topo[f_base];
        let v1 = mesh_topo[f_base + 1u];
        let v2 = mesh_topo[f_base + 2u];
        let p0 = state_vec[slot_pos(v0)].xyz;
        let p1 = state_vec[slot_pos(v1)].xyz;
        let p2 = state_vec[slot_pos(v2)].xyz;
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        n_acc += cross(e1, e2);

        let uv0 = vec2f(mesh_geom[uv_off + v0 * 4u], mesh_geom[uv_off + v0 * 4u + 1u]);
        let uv1 = vec2f(mesh_geom[uv_off + v1 * 4u], mesh_geom[uv_off + v1 * 4u + 1u]);
        let uv2 = vec2f(mesh_geom[uv_off + v2 * 4u], mesh_geom[uv_off + v2 * 4u + 1u]);
        let duv1 = uv1 - uv0;
        let duv2 = uv2 - uv0;
        let det = duv1.x * duv2.y - duv2.x * duv1.y;
        if (abs(det) > 1e-8) {
            t_acc += (e1 * duv2.y - e2 * duv1.y) / det;
        }
    }
    let n_len = length(n_acc);
    let normal = select(vec3f(0.0, 0.0, 1.0), n_acc / n_len, n_len > 1e-7);
    let t_orth = t_acc - normal * dot(t_acc, normal);
    let t_len = length(t_orth);
    let tangent = select(vec3f(1.0, 0.0, 0.0), t_orth / t_len, t_len > 1e-7);

    let uv_base = uv_off + i * 4u;
    var out_v: ClothVertex;
    out_v.pos = vec4f(draw_pos, 1.0);
    // This pass runs once per displayed frame, after all solver substeps.
    // WebGPU zero-initializes rebuilt buffers, so the first frame has no trail.
    let last_draw = render_verts[i].pos;
    out_v.previous_pos = select(out_v.pos, last_draw, last_draw.w > 0.5);
    // Pack deterministic garment depth bias in normal.w for z-fighting-free layered rendering.
    out_v.normal = vec4f(normal, depth_bias);
    // The spare tangent lane carries local contact occlusion. Compute
    // once per grounded vertex instead of sampling capsules per pixel.
    var visibility = 1.0;
    let height = (draw_pos.y-params.phys0.w)/params.fabric.w;
    if (height < 0.105) {
        let load = ground_load(draw_pos);
        let valley = 1.0-smoothstep(0.004,0.025,height);
        visibility -= (0.64*load+0.21*valley)*(1.0-smoothstep(0.028,0.105,height));
    }
    out_v.tangent = vec4f(tangent, visibility);
    out_v.uv_meta = vec4f(
        mesh_geom[uv_base],
        mesh_geom[uv_base + 1u],
        mesh_geom[uv_base + 2u],
        mesh_geom[uv_base + 3u],
    );
    render_verts[i] = out_v;
}
