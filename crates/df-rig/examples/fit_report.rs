//! Prints a rigged model's rig fit: how its bones were found, its axes, rest pose and body, both
//! hands, and every check with its outcome and numbers.
//!
//! Usage:
//!   cargo run -p df-rig --example fit_report -- <skeletons.json> <model.glb> <height_m> \
//!     [outline|json]
//!
//! `outline` also prints the skeleton's outline (what an advisor is shown); `json` prints the fit
//! as JSON instead of the report.

use std::env;
use std::fs;
use std::process;

use df_rig::{Conventions, FitSource, FittedHand, RigFit, fit_rig, skeleton_outline};

const USAGE: &str = "usage: fit_report <skeletons.json> <model.glb> <height_m> [outline|json]";

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    process::exit(2);
}

fn hand_line(name: &str, hand: &FittedHand) {
    match hand {
        FittedHand::Measured { measure } => println!(
            "{name}: length_cm {:.1}  finger_thick_cm {:.1}  finger_places {}  thumb_places {}  \
             thumb_side_agrees {}  palm_side_agrees {}",
            measure.length_m * 100.0,
            measure.finger_thickness_m * 100.0,
            measure.finger_places,
            measure.thumb_places,
            measure.thumb_side_agrees,
            measure.palm_side_agrees,
        ),
        FittedHand::Unmeasured { cause } => println!("{name}: not measured ({cause:?})"),
    }
}

fn report(fit: &RigFit) {
    let source = match &fit.source {
        FitSource::Convention { name } => format!("convention {name}"),
        FitSource::Inferred => "inferred from structure".to_owned(),
        FitSource::Advised => "advised".to_owned(),
    };
    println!(
        "fit: {}  ({source})",
        if fit.passes() {
            "passes"
        } else {
            "does not pass"
        }
    );
    let axis = |axis: Option<df_rig::Axis>| axis.map_or("untold", df_rig::Axis::key);
    println!("up {}  facing {}", axis(fit.up), axis(fit.facing));
    for (bone, node) in &fit.bones {
        let tips: Vec<&str> = fit
            .tips
            .get(bone)
            .into_iter()
            .flatten()
            .map(|tip| tip.name.as_str())
            .collect();
        println!(
            "  {:<16} node {:>3} {}  {}",
            bone.key(),
            node.node,
            node.name,
            tips.join(" ")
        );
    }
    if let Some(measures) = &fit.measures {
        let body = &measures.body;
        println!(
            "rest {:?} (arms {:.1} deg below level)  unit_m {:.5}  hip_height_m {:.3}  \
             shoulder_width_m {:.3}  hip_width_m {:.3}  arm_span_m {:.3}  sockets {}",
            measures.rest_pose,
            measures.arm_drop_deg,
            body.unit_m,
            body.hip_height_m,
            body.shoulder_width_m,
            body.hip_width_m,
            body.arm_span_m,
            measures.sockets.len(),
        );
        hand_line("left hand", &measures.left_hand);
        hand_line("right hand", &measures.right_hand);
    }
    for check in &fit.report.checks {
        let numbers: Vec<String> = check
            .numbers
            .iter()
            .map(|(name, value)| format!("{name} {value:.4}"))
            .collect();
        println!(
            "{:<14} {:?}  {}",
            check.id.key(),
            check.outcome,
            numbers.join("  ")
        );
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let [table, model, height, rest @ ..] = &args[..] else {
        fail(USAGE);
    };
    let read =
        |path: &str| fs::read(path).unwrap_or_else(|error| fail(&format!("{path}: {error}")));
    let conventions = Conventions::from_json(&read(table))
        .unwrap_or_else(|error| fail(&format!("{table}: {error}")));
    let height_m: f32 = height.parse().unwrap_or_else(|_| fail(USAGE));
    let glb = read(model);
    let fit = fit_rig(&glb, height_m, &conventions, None)
        .unwrap_or_else(|error| fail(&format!("{model}: {error}")));
    match rest.first().map(String::as_str) {
        Some("json") => println!("{}", fit.to_json()),
        Some("outline") => {
            let outline =
                skeleton_outline(&glb).unwrap_or_else(|error| fail(&format!("{model}: {error}")));
            for node in &outline.nodes {
                println!(
                    "node {:>3} parent {:>3} joint {} length {:.4} vertices {:>6}  {}",
                    node.node,
                    node.parent.map_or(-1, |parent| parent as i64),
                    u8::from(node.is_joint),
                    node.length,
                    node.skinned_vertices,
                    node.name,
                );
            }
            report(&fit);
        }
        Some(_) => fail(USAGE),
        None => report(&fit),
    }
}
