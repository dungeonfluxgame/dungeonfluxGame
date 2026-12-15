// Tasteful linear-HDR World Atmosphere & League-of-Legends Line-of-Sight Fog of War (`atmosphere.rs`).
//
// Runs directly on the linear-HDR scene buffer (`SCENE_FORMAT`) using the hardware depth buffer
// (`gpu.depth`), right after Gaussian splats, PBR characters, NeDO cloth, and VFX, and before
// ACES Filmic grading (`post.wgsl`):
// 1. `vs_atmo` / `fs_atmosphere`:
//    - Reconstructs exact 3D world position from hardware depth via `inv_view_proj`.
//    - Analytical exponential height fog + gentle drifting 3D FBM ground mist hugging `floor_y_m`
//      + Henyey-Greenstein directional sun in-scattering from `PbrLight`.
//    - League-of-Legends Line-of-Sight Fog of War: 9-tap Gaussian-filtered, organically edge-warped
//      projection of the server-authoritative `R8Unorm` visibility grid (`0` unexplored, `0.5`
//      explored dimmed twilight shroud, `1.0` live visible) with delicate drifting rim mist.
// 2. `vs_dust` / `fs_dust`:
//    - Instanced 3D world-space dust motes wrapped seamlessly around the camera focus volume,
//      occluded and soft-faded against `scene_depth`, backlit by forward Mie sun scattering, and
//      attenuated inside out-of-sight fog of war.

struct SpellLight {
    position_radius: vec4f,
    colour_gain: vec4f,
};

struct Atmo {
    inv_view_proj: mat4x4<f32>,
    view_proj: mat4x4<f32>,
    // xyz = camera eye world pos, w = elapsed seconds
    eye_time: vec4f,
    // xyz = 3D dust volume anchor (hero / camera target), w = dust_amount (0..1.5)
    focus_dust: vec4f,
    // xyz = unit key sun direction, w = sun in-scattering strength
    sun_dir_scatter: vec4f,
    // xyz = key sun linear RGB colour, w = dust drift speed
    sun_colour_dust_speed: vec4f,
    // xyz = ambient atmospheric fog linear RGB tint, w = fog density
    fog_colour_density: vec4f,
    // x = floor_y_m, y = height_falloff, z = fog_start_m, w = ground_mist_amount
    fog_height_params: vec4f,
    // x = grid_origin_x, y = grid_origin_z, z = inv_grid_width_m, w = inv_grid_depth_m
    fow_grid: vec4f,
    // x = fow_enabled (0/1), y = explored_shroud_strength, z = unexplored_strength, w = rim_mist
    fow_style: vec4f,
    // xy = wind xz unit/scaled vector, z = dust_size_scale, w = aspect ratio (width / height)
    wind_size: vec4f,
    // w = 0 battlefield, 1 portrait, 2 tabletop with a depthless scan
    volume: vec4f,
    lights: array<SpellLight, 4>,
};

@group(0) @binding(0) var<uniform> atmo: Atmo;
@group(0) @binding(1) var scene_tex: texture_2d<f32>;
@group(0) @binding(2) var scene_depth: texture_depth_2d;
@group(0) @binding(3) var fow_tex: texture_2d<f32>;
@group(0) @binding(4) var linear_sampler: sampler;

struct FullOut {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
};

@vertex fn vs_atmo(@builtin(vertex_index) idx: u32) -> FullOut {
    let uv = vec2f(f32((idx << 1u) & 2u), f32(idx & 2u));
    var out: FullOut;
    out.position = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn hash31(p: vec3f) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn hash13(n: f32) -> vec3f {
    var p3 = fract(vec3f(n) * vec3f(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.xxy + p3.yzz) * p3.zyx);
}

fn noise3(p: vec3f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let e = vec2f(0.0, 1.0);
    let a = mix(
        mix(hash31(i + e.xxx), hash31(i + e.yxx), u.x),
        mix(hash31(i + e.xyx), hash31(i + e.yyx), u.x),
        u.y,
    );
    let b = mix(
        mix(hash31(i + e.xxy), hash31(i + e.yxy), u.x),
        mix(hash31(i + e.xyy), hash31(i + e.yyy), u.x),
        u.y,
    );
    return mix(a, b, u.z);
}

fn mist_fbm(p: vec3f) -> f32 {
    return noise3(p) * 0.62 + noise3(p * 2.13 + vec3f(17.3, 5.7, 11.1)) * 0.38;
}

// Smooth 9-tap Gaussian-filtered sampling of the server-authoritative Fog-of-War grid, with
// subtle organic wind-drifting domain warp so tactical grid cells dissolve into silky LoS curves.
fn sample_fow_smooth(world_xz: vec2f, seconds: f32) -> f32 {
    let grid_uv = (world_xz - atmo.fow_grid.xy) * atmo.fow_grid.zw;
    let dims = vec2f(textureDimensions(fow_tex, 0));
    let texel = vec2f(1.0) / max(dims, vec2f(1.0));

    // Gentle organic boundary warp (~0.18 of one square) so sight cones look hand-painted.
    let wind = atmo.wind_size.xy * seconds * 0.12;
    let warp_n = vec2f(
        noise3(vec3f(world_xz * 0.42 + wind, seconds * 0.08)) - 0.5,
        noise3(vec3f(world_xz * 0.42 - wind + vec2f(13.7, 9.1), seconds * 0.08)) - 0.5,
    );
    let base_uv = grid_uv + warp_n * texel * 0.32;

    // 9-tap separable-equivalent Gaussian footprint (~0.62 squares radius).
    let r = texel * 0.62;
    var acc = 0.0;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv, 0.0).r * 0.25;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv + vec2f(r.x, 0.0), 0.0).r * 0.125;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv - vec2f(r.x, 0.0), 0.0).r * 0.125;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv + vec2f(0.0, r.y), 0.0).r * 0.125;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv - vec2f(0.0, r.y), 0.0).r * 0.125;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv + vec2f(r.x, r.y), 0.0).r * 0.0625;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv + vec2f(-r.x, r.y), 0.0).r * 0.0625;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv + vec2f(r.x, -r.y), 0.0).r * 0.0625;
    acc += textureSampleLevel(fow_tex, linear_sampler, base_uv + vec2f(-r.x, -r.y), 0.0).r * 0.0625;

    // The finite encounter grid ends inside the scan. Outside it the
    // background is scenery. Feather the veil itself across the border
    // after the visibility thresholds so they cannot harden this edge.
    return acc;
}

// Re-light a visible surface in linear space before haze and the visibility
// veil. World-space distances prevent a foreground bolt lighting a far wall.
// The soft source has finite radiance at contact and a C1 cutoff at its edge.
fn reflected_light(base: vec3f, world: vec3f, eye_ray: vec3f, floor_hit: bool) -> vec3f {
    let dx = dpdx(world);
    let dy = dpdy(world);
    let n = cross(dy, dx);
    let facing = select(n, -n, dot(n, eye_ray) > 0.0);
    let normal = select(facing * inverseSqrt(max(dot(n,n),1e-18)), vec3f(0,1,0), floor_hit);
    // A depth discontinuity is not a surface tangent. Use wrapped fill
    // there instead of a thin, flickering rim between adjacent silhouettes.
    let reliable = 1.0 - smoothstep(0.001, 0.018, max(dot(dx,dx), dot(dy,dy)));
    var irradiance = vec3f(0.0);
    for (var i = 0u; i < 4u; i++) {
        let light = atmo.lights[i];
        let radius = light.position_radius.w;
        if radius <= 0.0 { break; }
        let delta = light.position_radius.xyz - world;
        let d2 = dot(delta,delta);
        let r2 = radius * radius;
        if d2 < r2 {
            let falloff = 1.0 - d2/r2;
            let direction = delta * inverseSqrt(d2 + 0.012);
            let diffuse = clamp(0.35 + dot(normal,direction) * 0.65, 0.0, 1.0);
            let visibility = mix(0.48, 0.18 + diffuse * 0.82, reliable);
            // Only the broad area sheet exceeds 3.6 m. Its luminous
            // surface extends outward, so soften the point-source falloff.
            let extent = max(radius - 3.65, 0.0);
            let power = light.colour_gain.w * falloff * falloff / (1.0 + 2.2*d2/(1.0 + 0.86*extent*extent));
            irradiance += light.colour_gain.rgb * power * visibility;
        }
    }
    // Infer reflectance from the shaded receiver. Retain textile detail,
    // compress very bright speculars, and leave truly black gaps black.
    let colour = max(base, vec3f(0));
    let reflectance = sqrt(colour / (colour + 0.42));
    return irradiance * (1.12 * reflectance + 0.08 * reflectance.g);
}

@fragment fn fs_atmosphere(input: FullOut) -> @location(0) vec4f {
    let pixel = vec2<i32>(input.position.xy);
    let src = textureLoad(scene_tex, pixel, 0);
    let raw_depth = textureLoad(scene_depth, pixel, 0);

    let ndc_xy = vec2f(input.uv.x * 2.0 - 1.0, (1.0 - input.uv.y) * 2.0 - 1.0);
    let eye = atmo.eye_time.xyz;
    let seconds = atmo.eye_time.w;
    let sun_dir = normalize(atmo.sun_dir_scatter.xyz);
    let sun_scatter = atmo.sun_dir_scatter.w;
    let sun_col = atmo.sun_colour_dust_speed.rgb;
    let fog_col_base = atmo.fog_colour_density.rgb;
    let fog_density = atmo.fog_colour_density.w;
    let floor_y = atmo.fog_height_params.x;
    let height_falloff = atmo.fog_height_params.y;
    let fog_start_m = atmo.fog_height_params.z;
    let mist_amount = atmo.fog_height_params.w;

    let portrait = atmo.volume.w == 1.0;
    let missing = raw_depth >= 0.99998;
    let clip_pos = vec4f(ndc_xy, select(raw_depth, 0.9999, missing), 1.0);
    let world_h = atmo.inv_view_proj * clip_pos;
    var world_pos = world_h.xyz / max(world_h.w, 1e-5);
    let to_surf = world_pos - eye;
    var dist = length(to_surf);
    let ray_dir = to_surf / max(dist, 1e-4);

    var spill = vec3f(0.0);
    if atmo.lights[0].position_radius.w > 0.0 {
        // The creator removes backdrop depth for the party. In the portrait
        // and tabletop only, let downward rays receive light on the known
        // stage floor. Never illuminate the sky or infer a battlefield floor.
        let floor_hit = missing && atmo.volume.w > 0.5 && ray_dir.y < -0.001 && eye.y > floor_y;
        let ground_t = (eye.y - floor_y) / max(-ray_dir.y, 0.001);
        let receiver = select(world_pos, eye + ground_t * ray_dir, floor_hit);
        let lit = reflected_light(src.rgb, receiver, ray_dir, floor_hit);
        spill = select(lit, vec3f(0.0), missing && !floor_hit);
    }

    // Splats blend colour but only opaque cores write depth. Use a continuous
    // floor and cylindrical backdrop for portrait fog so those cores and the
    // gaps between them receive the same haze. Retain measured depth around
    // the performer. This never changes the depth used for occlusion.
    var surface_share = select(1.0, 0.0, missing);
    if (portrait) {
        let focus = atmo.focus_dust.xz;
        let origin = eye.xz - focus;
        let radius = max(4.1, length(origin) + 0.5);
        let a = max(dot(ray_dir.xz, ray_dir.xz), 1e-6);
        let b = dot(origin, ray_dir.xz);
        let c = dot(origin, origin) - radius * radius;
        let wall_dist = (-b + sqrt(max(b * b - a * c, 0.0))) / a;
        let floor_dist = max(eye.y - floor_y, 0.01) / max(-ray_dir.y, 1e-6);
        let backdrop_dist = min(wall_dist, floor_dist);
        let backdrop_h = eye.y - floor_y + ray_dir.y * backdrop_dist;
        let actor = (1.0 - smoothstep(0.9, 1.5, length(world_pos.xz - focus)))
            * (1.0 - smoothstep(2.35, 2.9, world_pos.y - floor_y))
            * smoothstep(0.045, 0.13, world_pos.y - floor_y) * surface_share;
        surface_share = max(actor, 1.0 - smoothstep(2.7, 5.2, backdrop_h));
        dist = mix(backdrop_dist, dist, actor);
        world_pos = eye + ray_dir * dist;
    }

    // The tactical mask is a 2D map. A blended Gaussian covers many
    // pixels, only a few of which write depth. Evaluate the veil on a
    // continuous plane, including between those cores. Keep the real
    // depth for figure occlusion, contact light and particles.
    let battlefield = atmo.volume.w < 0.5;
    let ground_ray = max(-ray_dir.y, 0.001);
    let plane_t = max(eye.y - floor_y, 0.0) / ground_ray;
    let plane_pos = eye + ray_dir * min(plane_t, 100.0);
    let plane_share = smoothstep(0.035, 0.22, -ray_dir.y)
        * (1.0 - smoothstep(55.0, 95.0, plane_t))
        * smoothstep(0.0, 0.45, eye.y - floor_y);
    if (battlefield) {
        // Preserve real hardware depth for foreground figures so aerial fog never washes out
        // heroes standing 2-6 m from the lens; fall back to the floor plane in splat holes.
        let backdrop = clamp(length(atmo.focus_dust.xyz - eye) + 9.0, 9.0, 40.0);
        let haze_t = mix(backdrop, min(plane_t, backdrop), plane_share);
        let has_depth = raw_depth < 0.99998;
        dist = select(haze_t, min(dist, haze_t), has_depth);
        world_pos = eye + ray_dir * dist;
        surface_share = max(plane_share, smoothstep(-0.18, 0.08, -ray_dir.y));
    }

    // Keep the horizon continuous where the portrait floor recedes into sky.
    var horizon = src.rgb;
    if (surface_share < 1.0) {
        if (fog_density > 1e-4) {
            let band = pow(1.0 - clamp(abs(ray_dir.y) * 4.5, 0.0, 1.0), 2.4);
            let mie = pow(max(dot(ray_dir, sun_dir), 0.0), 5.0) * sun_scatter;
            let haze_col = mix(fog_col_base, sun_col * 0.85, clamp(mie * 0.65, 0.0, 0.72));
            horizon = mix(src.rgb, haze_col, clamp(band * fog_density * 14.0, 0.0, 0.42));
        }
        if (surface_share <= 0.0) {
            return vec4f(horizon + spill, src.a);
        }
    }

    var col = src.rgb + spill;

    // 1. Tasteful Volumetric Exponential Height Fog + Low Swirling Ground Mist.
    if (fog_density > 1e-4 || mist_amount > 1e-4) {
        let eff_dist = max(dist - fog_start_m, 0.0);
        let start_fade = smoothstep(0.0, 3.2, eff_dist);

        // Analytical vertical exponential height integral (Crytek / Quilez closed-form).
        let h_eye = max(eye.y - floor_y, 0.0);
        let h_surf = max(world_pos.y - floor_y, 0.0);
        let dh = (h_surf - h_eye) * height_falloff;
        let exp_eye = exp(-h_eye * height_falloff);
        let height_int = select(
            exp_eye,
            (exp_eye - exp(-h_surf * height_falloff)) / dh,
            abs(dh) > 1e-3,
        );
        let aerial_tau = fog_density * eff_dist * clamp(height_int, 0.05, 1.6) * start_fade;

        // Low-lying animated 3D FBM ground mist hugging cobblestones & character feet (0..1.7 m).
        let wind_drift = vec3f(atmo.wind_size.x, 0.0, atmo.wind_size.y) * (seconds * 0.16);
        let mist_h = exp(-max(world_pos.y - floor_y, 0.0) * 1.45);
        let mist_n = mist_fbm(world_pos * vec3f(0.28, 0.55, 0.28) - wind_drift);
        let mist_wisps = smoothstep(0.32, 0.82, mist_n);
        let mist_dist = smoothstep(select(1.2, 0.4, portrait), select(6.5, 2.8, portrait), dist)
            * (1.0 - exp(-dist * select(0.085, 0.34, portrait)));
        let mist_tau = mist_amount * mist_h * mist_wisps * mist_dist * 0.72;

        let fog_factor = clamp(1.0 - exp(-(aerial_tau + mist_tau)), 0.0, 0.78);
        let cos_sun = max(dot(ray_dir, sun_dir), 0.0);
        let mie = pow(cos_sun, 5.5) * sun_scatter + pow(cos_sun, 1.8) * sun_scatter * 0.22;
        let fog_col = mix(fog_col_base, sun_col * 0.92, clamp(mie * 0.60, 0.0, 0.78));
        col = mix(col, fog_col, fog_factor);
    }

    // 2. League-of-Legends Line-of-Sight Fog of War Shroud.
    if (atmo.fow_style.x > 0.5) {
        let veil_pos = select(world_pos, plane_pos, battlefield);
        let vis = sample_fow_smooth(veil_pos.xz, seconds);
        let live_vis = smoothstep(0.55, 0.88, vis);
        let explored_vis = smoothstep(0.05, 0.40, vis);
        let shroud_str = atmo.fow_style.y;
        let unexplored_str = atmo.fow_style.z;
        let rim_mist_str = atmo.fow_style.w;

        // Explored but currently out-of-LoS terrain: cool desaturated twilight shroud.
        let luma = dot(col, vec3f(0.2126, 0.7152, 0.0722));
        let desat = mix(col, vec3f(luma), 0.44);
        let explored_col = mix(col, desat * vec3f(0.29, 0.35, 0.48), shroud_str);

        // Unexplored room veil: deep atmospheric midnight-indigo shroud with subtle rolling wisps.
        let fog_drift = vec3f(atmo.wind_size.x, 0.0, atmo.wind_size.y) * (seconds * 0.11);
        let veil_n = mist_fbm(veil_pos * vec3f(0.24, 0.35, 0.24) + fog_drift);
        let veil_col = vec3f(0.024, 0.034, 0.058) * (0.72 + 0.56 * veil_n);
        let unexplored_col = mix(explored_col, veil_col, unexplored_str);

        var fow_col = mix(unexplored_col, explored_col, explored_vis);
        fow_col = mix(fow_col, col, live_vis);

        // Delicate drifting mist wisp tracing the active League-of-Legends vision boundary.
        let rim = 4.0 * live_vis * (1.0 - live_vis);
        let rim_wisp = smoothstep(0.36, 0.84, veil_n);
        let rim_tint = mix(vec3f(0.14, 0.20, 0.32), fog_col_base * 0.75, 0.45);
        fow_col = mix(fow_col, rim_tint, rim * rim_wisp * rim_mist_str * 0.36);

        let map_uv = (veil_pos.xz - atmo.fow_grid.xy) * atmo.fow_grid.zw;
        let edge = min(map_uv, vec2f(1.0) - map_uv) * vec2f(textureDimensions(fow_tex, 0));
        let margin = min(edge.x, edge.y) + (veil_n - 0.5) * 1.5;
        // A spectator can see the scanned landscape beyond the board.
        // Combatant visibility is still determined by the host.
        let soft_edge = smoothstep(-2.0, 2.1, margin);
        let coverage = select(1.0, plane_share * soft_edge * 0.52, battlefield);
        col = mix(col, fow_col, coverage);
    }

    return vec4f(mix(horizon, col, surface_share), src.a);
}

// --- True 3D World-Space Depth-Tested Soft Dust Motes ---

struct DustOut {
    @builtin(position) position: vec4f,
    @location(0) local: vec2f,
    @location(1) colour_alpha: vec4f,
    @location(2) clip_z: f32,
};

@vertex fn vs_dust(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> DustOut {
    // 2-triangle quad corners in [-1, +1].
    var quad = array<vec2f, 6>(
        vec2f(-1.0, -1.0),
        vec2f(1.0, -1.0),
        vec2f(1.0, 1.0),
        vec2f(-1.0, -1.0),
        vec2f(1.0, 1.0),
        vec2f(-1.0, 1.0),
    );
    let corner = quad[vid];
    let amount = atmo.focus_dust.w;
    if (amount <= 1e-4) {
        var hidden: DustOut;
        hidden.position = vec4f(2.0, 2.0, 2.0, 1.0);
        hidden.local = vec2f(0.0);
        hidden.colour_alpha = vec4f(0.0);
        hidden.clip_z = 1.0;
        return hidden;
    }

    let id = f32(iid) + 1.0;
    let r1 = hash13(id * 1.17);
    let r2 = hash13(id * 3.73 + 19.4);
    let seconds = atmo.eye_time.w * atmo.sun_colour_dust_speed.w;

    let box_size = atmo.volume.xyz;
    let portrait = atmo.volume.w == 1.0;
    let wind = vec3f(atmo.wind_size.x, 0.0, atmo.wind_size.y);
    let base_drift = wind * (0.14 + 0.16 * r2.x) * seconds
        + vec3f(0.0, (r2.y - 0.42) * 0.07 * seconds, 0.0);
    let raw_pos = (r1 - 0.5) * box_size + base_drift;
    let wrapped = (fract((raw_pos - atmo.focus_dust.xyz) / box_size + 0.5) - 0.5) * box_size;
    let curl = vec3f(
        sin(seconds * (0.45 + r2.x * 0.4) + r1.y * 12.0),
        cos(seconds * (0.35 + r2.y * 0.35) + r1.x * 11.0) * 0.55,
        sin(seconds * (0.40 + r2.z * 0.4) + r1.z * 13.0),
    ) * 0.24;
    let world_pos = atmo.focus_dust.xyz + wrapped + curl;

    // Keep dust motes naturally above the floor plane.
    let floor_y = atmo.fog_height_params.x;
    let lifted_y = max(world_pos.y, floor_y + 0.12 + r1.y * 0.4);
    let mote_pos = vec3f(world_pos.x, lifted_y, world_pos.z);

    let eye = atmo.eye_time.xyz;
    let to_mote = mote_pos - eye;
    let dist = length(to_mote);
    let ray_dir = to_mote / max(dist, 1e-4);

    let clip_center = atmo.view_proj * vec4f(mote_pos, 1.0);
    if (clip_center.w <= 0.25) {
        var behind: DustOut;
        behind.position = vec4f(2.0, 2.0, 2.0, 1.0);
        behind.local = vec2f(0.0);
        behind.colour_alpha = vec4f(0.0);
        behind.clip_z = 1.0;
        return behind;
    }

    // Subtle world-space radius (4..14 mm), expanded in NDC preserving screen aspect ratio.
    let radius_m = mix(0.0045, 0.0135, r2.z * r2.z) * atmo.wind_size.z;
    let ndc_radius_y = clamp((radius_m / max(clip_center.w, 0.25)) * 1.9, 0.0014, 0.013);
    let ndc_radius_x = ndc_radius_y / max(atmo.wind_size.w, 0.25);

    // Distance fade near camera lens & volume edges so motes never pop in or out.
    let near_fade = smoothstep(select(0.65, 0.36, portrait), select(1.9, 1.1, portrait), dist);
    let edge_d = abs(wrapped / (box_size * 0.5));
    let box_fade = (1.0 - smoothstep(0.75, 1.0, max(edge_d.x, max(edge_d.y, edge_d.z))));
    let twinkle = 0.62 + 0.38 * sin(seconds * (1.1 + r2.x * 1.4) + id * 2.3);

    // Forward Mie sun glint: dust drifting across sunbeams catches warm golden light.
    let sun_dir = normalize(atmo.sun_dir_scatter.xyz);
    let forward_sun = pow(max(dot(ray_dir, sun_dir), 0.0), 3.5);
    let sun_col = atmo.sun_colour_dust_speed.rgb;
    let ambient_col = mix(atmo.fog_colour_density.rgb * 1.25, vec3f(0.95, 0.90, 0.80), 0.45);
    let mote_col = mix(ambient_col, sun_col * 1.45, clamp(forward_sun * 0.85, 0.0, 0.90));

    // Dim dust naturally inside League-of-Legends Fog of War so unseen rooms stay hushed.
    var fow_att = 1.0;
    if (atmo.fow_style.x > 0.5) {
        let vis = sample_fow_smooth(mote_pos.xz, atmo.eye_time.w);
        fow_att = mix(0.08, 1.0, smoothstep(0.45, 0.85, vis));
    }

    let alpha = clamp(
        amount * (0.12 + 0.24 * forward_sun) * near_fade * box_fade * twinkle * fow_att,
        0.0,
        0.48,
    );

    var out: DustOut;
    let ndc = clip_center.xyz / clip_center.w;
    out.position = vec4f(ndc.xy + corner * vec2f(ndc_radius_x, ndc_radius_y), ndc.z, 1.0);
    out.local = corner;
    // The additive cores need headroom to read against sunlit stone.
    let glint = select(vec3f(1.0), vec3f(4.2, 3.5, 2.4) * (0.6 + r2.z), portrait);
    out.colour_alpha = vec4f(mote_col * glint, alpha);
    out.clip_z = ndc.z;
    return out;
}

@fragment fn fs_dust(input: DustOut) -> @location(0) vec4f {
    let r2 = dot(input.local, input.local);
    if (r2 >= 1.0 || input.colour_alpha.a <= 1e-4) {
        discard;
    }
    let pixel = vec2<i32>(input.position.xy);
    let scene_z = textureLoad(scene_depth, pixel, 0);
    if (input.clip_z > scene_z) {
        discard;
    }
    // Soft depth-margin fade prevents harsh clipping when motes brush near walls or floors.
    let soft_depth = smoothstep(0.0, 0.0018, scene_z - input.clip_z);
    let bokeh = exp(-r2 * 5.2) * (1.0 - r2);
    let a = input.colour_alpha.a * bokeh * soft_depth;
    return vec4f(input.colour_alpha.rgb * a, a);
}
