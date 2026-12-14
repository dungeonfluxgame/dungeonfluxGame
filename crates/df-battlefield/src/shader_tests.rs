//! The page's own WGSL, checked natively before a browser sees it.
//!
//! naga 30 parses and validates it, but its uniformity analysis is switched off for fragment
//! derivatives (`DISABLE_UNIFORMITY_REQ_FOR_FRAGMENT_STAGE` in its analyzer), so it accepts a
//! `textureSample` under a branch that Chrome's compiler (Tint) rejects, and a rejected model
//! shader blanks the whole page. So this also holds every shader to a stricter, simpler rule of
//! its own: a sample with implicit derivatives appears only at the top of a fragment entry point,
//! before any branch, loop, call, discard or return, and never in a helper function.

use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::{Block, Expression, Function, Module, Statement};

const SHADERS: [(&str, &str); 12] = [
    ("creator/swing.wgsl", include_str!("creator/swing.wgsl")),
    ("creator/shadows.wgsl", include_str!("creator/shadows.wgsl")),
    ("aa.wgsl", include_str!("aa.wgsl")),
    ("atmosphere.wgsl", include_str!("atmosphere.wgsl")),
    ("bases.wgsl", include_str!("bases.wgsl")),
    ("cloth_render.wgsl", include_str!("cloth_render.wgsl")),
    ("cloth_sim.wgsl", include_str!("cloth_sim.wgsl")),
    ("dice.wgsl", include_str!("dice.wgsl")),
    ("grid.wgsl", include_str!("grid.wgsl")),
    ("model.wgsl", include_str!("model.wgsl")),
    ("post.wgsl", include_str!("post.wgsl")),
    ("vfx.wgsl", include_str!("vfx.wgsl")),
];

/// The vendored renderer's sort shaders, which the page's view cut extends (`view_cut`); one that
/// fails to compile leaves every splat frame invalid.
const SORT_SHADERS: [(&str, &str); 3] = [
    (
        "depth_keys.wgsl",
        include_str!("../../../vendor/countersplat/crates/render/src/shaders/depth_keys.wgsl"),
    ),
    (
        "depth_range.wgsl",
        include_str!("../../../vendor/countersplat/crates/render/src/shaders/depth_range.wgsl"),
    ),
    (
        "draw_args.wgsl",
        include_str!("../../../vendor/countersplat/crates/render/src/shaders/draw_args.wgsl"),
    ),
];

/// The expressions in `function` that sample with implicit derivatives.
fn implicit_samples(function: &Function) -> Vec<naga::Handle<Expression>> {
    function
        .expressions
        .iter()
        .filter_map(|(handle, expression)| match expression {
            Expression::ImageSample { level, .. } if level.implicit_derivatives() => Some(handle),
            _ => None,
        })
        .collect()
}

/// Whether every one of `samples` is evaluated in `body` before its first statement that could
/// make control flow non-uniform.
fn sampled_before_any_branch(body: &Block, samples: &[naga::Handle<Expression>]) -> bool {
    let mut early = Vec::new();
    for statement in body.iter() {
        match statement {
            Statement::Emit(range) => early.extend(range.clone()),
            Statement::Store { .. } => {}
            _ => break,
        }
    }
    samples.iter().all(|sample| early.contains(sample))
}

fn check(name: &str, module: &Module) {
    for (_, function) in module.functions.iter() {
        let samples = implicit_samples(function);
        assert!(
            samples.is_empty(),
            "{name}: {:?} samples with implicit derivatives inside a helper function; sample at \
             the top of the entry point and pass the value in",
            function.name,
        );
    }
    for entry in &module.entry_points {
        let samples = implicit_samples(&entry.function);
        assert!(
            sampled_before_any_branch(&entry.function.body, &samples),
            "{name}: {} samples with implicit derivatives after a branch; sample every texture \
             first or use textureSampleLevel",
            entry.name,
        );
    }
}

#[test]
fn every_shader_validates_and_samples_only_in_uniform_control_flow() {
    for (name, source) in SHADERS.into_iter().chain(SORT_SHADERS) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
        check(name, &module);
    }
}

#[test]
fn a_sample_under_a_branch_on_a_varying_is_caught() {
    let source = "
        @group(0) @binding(0) var art: texture_2d<f32>;
        @group(0) @binding(1) var art_sampler: sampler;
        fn bent(uv: vec2f) -> vec4f {
            if (uv.x < 0.5) {
                return vec4f(0.0);
            }
            return textureSample(art, art_sampler, uv);
        }
        @fragment fn in_helper(@location(0) uv: vec2f) -> @location(0) vec4f {
            return bent(uv);
        }
        @fragment fn after_branch(@location(0) uv: vec2f) -> @location(0) vec4f {
            var colour = vec4f(1.0);
            if (uv.y < 0.5) {
                colour = textureSample(art, art_sampler, uv);
            }
            return colour;
        }
    ";
    let module = naga::front::wgsl::parse_str(source).expect("the sample shader parses");
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .expect("naga alone accepts it, which is why the stricter rule exists");
    assert!(
        module
            .functions
            .iter()
            .any(|(_, function)| !implicit_samples(function).is_empty()),
        "the sample in the helper is found",
    );
    let entry = module
        .entry_points
        .iter()
        .find(|entry| entry.name == "after_branch")
        .expect("the entry point is there");
    assert!(!sampled_before_any_branch(
        &entry.function.body,
        &implicit_samples(&entry.function)
    ));
}
