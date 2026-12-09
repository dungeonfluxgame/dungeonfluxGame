// The figures' resolved four-sample layer (`aa.rs`, `model_stage.rs`) laid over the scene: its
// colour is premultiplied by each pixel's coverage, so the pipeline blends it as one over one
// minus its alpha, and a half-covered edge pixel is half figure, half scene. Drawn only inside the
// figures' screen rectangle (`aa::screen_rect`); the velocity target is masked off.

@group(0) @binding(0) var layer: texture_2d<f32>;

struct Laid {
    @location(0) colour: vec4f,
    @location(1) velocity: vec4f,
};

// One triangle over the whole screen.
@vertex fn vs_layer(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4f(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs_layer(@builtin(position) position: vec4f) -> Laid {
    var out: Laid;
    out.colour = textureLoad(layer, vec2<i32>(position.xy), 0);
    out.velocity = vec4f(0.0);
    return out;
}
