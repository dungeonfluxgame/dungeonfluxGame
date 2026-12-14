// Camera-projected swept strip in the HDR scene. No velocity target or
// depth writes. The current model, clothing and stage all occlude the arc.
struct Arc {
    @builtin(position) clip: vec4f,
    @location(0) sweep: vec3f,
}
@vertex fn vs_arc(@location(0) clip: vec4f, @location(1) sweep: vec3f) -> Arc {
    return Arc(clip, sweep);
}
@fragment fn fs_arc(in: Arc) -> @location(0) vec4f {
    let span = in.sweep.x;
    let age = in.sweep.y;
    let speed = in.sweep.z;
    // Older light narrows toward the tip. Keep a soft, narrow highlight
    // at the end with a broader translucent wash down the blade.
    let body = smoothstep(0.20 + 0.48 * age, 1.0, span);
    let feather = 1.0 - smoothstep(0.97, 1.045, span);
    let glint = smoothstep(0.88, 0.997, span) * feather;
    let fade = 1.0 - smoothstep(0.0, 1.0, age);
    let alpha = min(0.84, speed * fade * (0.25 * body * feather + 0.53 * glint));
    let silver = vec3f(1.20, 1.42, 1.63);
    let gold = vec3f(3.10, 2.38, 1.31);
    let light = mix(silver, gold, min(1.0, 1.45 * glint));
    return vec4f(light * alpha, alpha);
}
