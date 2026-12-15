// Project world-space casters onto the calibrated stage plane. R is the
// silhouette union, G the highest blocker, B the near-ground footprint.
// MAX blending keeps overlapping layers from multiplying the darkness.
struct Frame {
    inverse_vp: mat4x4f,
    eye: vec4f,
    centre: vec4f, // xz, floor y, key strength
    extent: vec4f, // width, length, strength, softness
    slope: vec4f,  // shift per metre of height, metres per texel, terrain mode
    contacts: array<vec4f, 64>,
}
@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var linear_sampler: sampler;
// Match the prefix of model.wgsl for both skinned and rigid casters.
struct Figure {
    model: mat4x4f,
    previous: mat4x4f,
    tint: vec4f,
    flash: vec4f,
    looks: vec4f,
}
@group(1) @binding(0) var<uniform> figure: Figure;
@group(1) @binding(1) var<storage, read> joints: array<mat4x4f>;
@group(1) @binding(2) var mask: texture_2d<f32>;
@group(2) @binding(0) var scan: texture_2d<f32>;
@group(2) @binding(1) var scan_depth: texture_depth_2d;

struct Caster {
    @builtin(position) pos: vec4f,
    @location(0) height: f32,
    @location(1) @interpolate(flat) opacity: f32,
}
fn ground_uv(xz: vec2f) -> vec2f {
    return (xz - frame.centre.xy) / frame.extent.xy + 0.5;
}
fn project(world: vec3f) -> Caster {
    let h = select(max(world.y - frame.centre.z, 0.0), world.y - frame.centre.z, frame.slope.w > 0.5);
    let uv = ground_uv(world.xz + frame.slope.xy * h);
    return Caster(vec4f((uv - 0.5) * vec2f(2, -2), 0.5, 1), h, 1.0);
}
@vertex fn skinned(@location(0) position: vec3f, @location(1) joint: vec4u,
                   @location(2) weight: vec4f) -> Caster {
    let skin = joints[joint.x] * weight.x + joints[joint.y] * weight.y
             + joints[joint.z] * weight.z + joints[joint.w] * weight.w;
    var caster = project((figure.model * (skin * vec4f(position, 1))).xyz);
    caster.opacity = clamp(figure.looks.x, 0.0, 1.0);
    return caster;
}
@vertex fn procedural(@location(0) position: vec3f) -> Caster { return project(position); }
@vertex fn garment(@location(0) position: vec4f) -> Caster {
    return project(position.xyz);
}
@fragment fn silhouette(in: Caster) -> @location(0) vec4f {
    if frame.slope.w > 0.5 {
        // The composite divides weighted blocker height by coverage.
        // Fade both together to keep the penumbra stable through a cut.
        return vec4f(in.opacity, in.opacity * clamp((in.height + 5.0) / 12.0, 0.0, 1.0), 0, 1);
    }
    return vec4f(in.opacity * vec3f(1, min(in.height / 3.0, 1.0), 1.0 - smoothstep(0.01, 0.17, in.height)), 1);
}

// Paint the ambient footprint independently in blue. When a long cast shadow
// crosses a foot, its highest blocker cannot overwrite that foot's contact.
struct Boot { @builtin(position) pos: vec4f, @location(0) local: vec2f }
@vertex fn boot(@builtin(vertex_index) vertex: u32, @builtin(instance_index) i: u32) -> Boot {
    let corner = array<vec2f, 6>(vec2f(-1,-1), vec2f(1,-1), vec2f(-1,1), vec2f(-1,1), vec2f(1,-1), vec2f(1,1))[vertex];
    let sole = frame.contacts[i];
    let caster = project(sole.xyz + vec3f(corner.x, 0, corner.y) * sole.w);
    return Boot(caster.pos, corner);
}
@fragment fn boot_shadow(in: Boot) -> @location(0) vec4f {
    let r2 = dot(in.local, in.local);
    return vec4f(0, 0, exp(-4.3 * r2) * (1.0 - smoothstep(0.64, 1.0, r2)), 1);
}

struct Screen { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
@vertex fn full(@builtin(vertex_index) i: u32) -> Screen {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(uv * vec2f(2,-2) + vec2f(-1,1), 0, 1), uv);
}
@fragment fn reduce(in: Screen) -> @location(0) vec4f {
    return textureSampleLevel(mask, linear_sampler, in.uv, 0.0);
}

// The splat depth pass has holes. Only suppress a projected shadow when the
// local neighbourhood is consistently in front of the ground receiver.
fn obstruction(pixel: vec2i, ndc: vec2f) -> f32 {
    let z = textureLoad(scan_depth, clamp(pixel, vec2i(0), vec2i(textureDimensions(scan_depth))-1), 0);
    let hit = frame.inverse_vp * vec4f(ndc, z, 1);
    let elevation = hit.y / max(hit.w, 0.00001) - frame.centre.z;
    return select(smoothstep(0.14, 0.46, elevation), 0.0, z > 0.99998);
}

// A depth sample between Gaussian cores can be metres behind the
// visible ground. Interpolate the actual support heights of nearby feet
// instead. Measure distance at each support plane for low camera angles.
fn support_height(xz: vec2f, slope: vec2f) -> f32 {
    if frame.eye.w < 0.025 { return 0.0; }
    var heights = 0.0;
    var weights = 0.0;
    for (var k = 0u; k < 64u; k++) {
        let point = frame.contacts[k];
        if point.w <= 0.0 { break; }
        let h = point.y - frame.centre.z;
        let d = xz + slope * h - point.xz;
        let w = 1.0 / (0.24 + dot(d, d));
        heights += h * w * w;
        weights += w * w;
    }
    return heights / max(weights, 0.0000001);
}
@fragment fn composite(in: Screen) -> @location(0) vec4f {
    let pixel = vec2i(in.pos.xy);
    let colour = textureLoad(scan, pixel, 0);
    let ndc = in.uv * vec2f(2,-2) + vec2f(-1,1);
    let world = frame.inverse_vp * vec4f(ndc, 0.5, 1.0);
    let ray = world.xyz - frame.eye.xyz * world.w;
    if ray.y >= -0.000001 { return colour; }
    let floor_xz = frame.eye.xz + ray.xz * ((frame.centre.z - frame.eye.y) / ray.y);
    var receiver_y = 0.0;
    if frame.slope.w > 0.5 {
        receiver_y = support_height(floor_xz, ray.xz / ray.y);
    }
    let uv = ground_uv(floor_xz + receiver_y * (ray.xz / ray.y + frame.slope.xy));
    if any(uv <= vec2f(0)) || any(uv >= vec2f(1)) { return colour; }

    // Estimate blocker distance from a wide neighbourhood even just outside
    // a silhouette. Four rotated samples soften coarse mip transitions.
    let texel = frame.slope.z;
    let overview = textureSampleLevel(mask, linear_sampler, uv, clamp(log2(0.075 / texel), 1.0, 5.0));
    if max(overview.r, overview.b) < 0.0001 { return colour; }
    let blocker = overview.g / max(overview.r, 0.001);
    let height = select(blocker * 3.0, blocker * 12.0 - 5.0 - receiver_y, frame.slope.w > 0.5);
    if height < -0.04 && overview.b < 0.0001 { return colour; }
    let penumbra = mix(0.014, 0.044, step(0.5, frame.slope.w));
    let radius = (0.005 + max(0.0, height) * penumbra) * frame.extent.w;
    let lod = clamp(log2(max(radius / texel, 1.0)), 0.0, 5.0);
    let offset = radius / frame.extent.xy;
    let u = offset * vec2f(0.47, 0.18);
    let v = offset * vec2f(-0.18, 0.47);
    let cover = 0.25 * (textureSampleLevel(mask, linear_sampler, uv + u, lod).r
                      + textureSampleLevel(mask, linear_sampler, uv - u, lod).r
                      + textureSampleLevel(mask, linear_sampler, uv + v, lod).r
                      + textureSampleLevel(mask, linear_sampler, uv - v, lod).r);
    var contact = textureSampleLevel(mask, linear_sampler, uv, max(0.0, log2(0.023 / texel))).b;
    if cover + contact < 0.001 { return colour; }
    var receiver = 1.0;
    if frame.slope.w <= 0.5 {
        var wall = obstruction(pixel, ndc);
        wall += obstruction(pixel + vec2i(2,0), ndc) + obstruction(pixel - vec2i(2,0), ndc);
        wall += obstruction(pixel + vec2i(0,2), ndc) + obstruction(pixel - vec2i(0,2), ndc);
        receiver = 1.0 - smoothstep(0.8, 4.4, wall);
    } else {
        receiver = max(step(0.001, contact), smoothstep(-0.04, 0.01, height));
        contact = max(contact, cover * (1.0 - smoothstep(0.05, 0.32, height)));
    }
    // Estimate the direct light available in the baked scan. Contact still
    // occludes ambient illumination under a boot in existing shade.
    let luminance = dot(colour.rgb, vec3f(0.2126,0.7152,0.0722));
    let lit = max(0.0, 1.0 - 0.040 / max(luminance, 0.001));
    let direct = cover * mix(0.17, 1.0, lit) * frame.centre.w
        * select(1., 0.87, frame.slope.w > 0.5);
    let occlusion = (1.0 - (1.0 - direct) * (1.0 - 0.78 * contact))
                  * receiver * frame.extent.z;
    let tint = mix(vec3f(1.0), vec3f(1.0,0.985,0.949), lit);
    return vec4f(colour.rgb * (1.0 - occlusion * tint), colour.a);
}
