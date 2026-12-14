//! Normalizes a raw weapon GLB into canonical grip-origin SRD metres and emits paired High-Poly
//! and UV-preserving QEM-decimated Low-Poly PBR GLBs plus JSON [`WeaponMeta`].
//!
//! Usage:
//!   cargo run --release -p df-rig --example bake_weapon -- \
//!     --in raw.glb --id greatsword --class two_handed_blade --length 1.42 \
//!     --high-out high.glb --low-out low.glb --low-tris 3000 --meta-out meta.json
//!
//! `--roll-z-deg <deg>` and `--flip-primary` turn a weapon the normalizer oriented wrongly (a
//! roll about `Z`, then end for end); the grip is then found again on the turned mesh, so the
//! handle is at the origin and the meta is measured whatever was turned.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

use df_rig::{
    Quat, RigidMesh, Vec3, WeaponClass, decimate_weapon_glb, measure_weapon_handle,
    normalize_weapon_glb, regrip_weapon_glb,
};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut input: Option<PathBuf> = None;
    let mut id: Option<String> = None;
    let mut class: Option<WeaponClass> = None;
    let mut length_m: Option<f32> = None;
    let mut high_out: Option<PathBuf> = None;
    let mut low_out: Option<PathBuf> = None;
    let mut meta_out: Option<PathBuf> = None;
    let mut low_tris: usize = 5500;
    let mut roll_z_deg: f32 = 0.0;
    let mut flip_primary = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--in" => {
                i += 1;
                input = Some(PathBuf::from(&args[i]));
            }
            "--id" => {
                i += 1;
                id = Some(args[i].clone());
            }
            "--class" => {
                i += 1;
                class = WeaponClass::from_key(&args[i]);
                if class.is_none() {
                    eprintln!("unknown weapon class: {}", args[i]);
                    process::exit(2);
                }
            }
            "--length" => {
                i += 1;
                length_m = args[i].parse::<f32>().ok();
            }
            "--high-out" => {
                i += 1;
                high_out = Some(PathBuf::from(&args[i]));
            }
            "--low-out" => {
                i += 1;
                low_out = Some(PathBuf::from(&args[i]));
            }
            "--meta-out" => {
                i += 1;
                meta_out = Some(PathBuf::from(&args[i]));
            }
            "--low-tris" => {
                i += 1;
                low_tris = args[i].parse::<usize>().unwrap_or(5500);
            }
            "--roll-z-deg" => {
                i += 1;
                roll_z_deg = args[i].parse::<f32>().unwrap_or(0.0);
            }
            "--flip-primary" => {
                flip_primary = true;
            }
            other => {
                eprintln!("unexpected arg: {other}");
                process::exit(2);
            }
        }
        i += 1;
    }

    let input = input.expect("--in required");
    let class = class.expect("--class required");
    let length_m = length_m.unwrap_or_else(|| class.default_length_m());
    let raw = fs::read(&input).unwrap_or_else(|e| {
        eprintln!("read {}: {e}", input.display());
        process::exit(1);
    });

    let (mut high_glb, mut meta) =
        normalize_weapon_glb(&raw, class, length_m).unwrap_or_else(|e| {
            eprintln!("normalize {}: {e}", input.display());
            process::exit(1);
        });
    if roll_z_deg.abs() > 1e-3 || flip_primary {
        let mut q = Quat::IDENTITY;
        if roll_z_deg.abs() > 1e-3 {
            q = Quat::from_axis_angle(Vec3::new(0.0, 0.0, 1.0), roll_z_deg.to_radians());
        }
        if flip_primary {
            // End for end about the axis that keeps the weapon's up (a crossbow's `+Y`) or
            // its thickness (`X`), as the normalizer's own flips do.
            let axis = match class {
                WeaponClass::Crossbow => Vec3::UP,
                _ => Vec3::new(1.0, 0.0, 0.0),
            };
            q = (Quat::from_axis_angle(axis, std::f32::consts::PI) * q).normalized();
        }
        let mut m = RigidMesh::from_glb(&high_glb).expect("parse normalized GLB");
        for p in &mut m.positions {
            *p = q.rotate(Vec3::from_array(*p)).to_array();
        }
        for n in &mut m.normals {
            *n = q
                .rotate(Vec3::from_array(*n))
                .normalized()
                .unwrap_or(Vec3::UP)
                .to_array();
        }
        for t in &mut m.tangents {
            let v = Vec3::new(t[0], t[1], t[2]);
            if v.length() > 1e-6 {
                let r = q.rotate(v).normalized().unwrap_or(Vec3::ZERO);
                *t = [r.x, r.y, r.z, t[3]];
            }
        }
        let turned = df_rig::pack_rigid_mesh_glb(&m).expect("repack transformed GLB");
        let (regripped_glb, mut regripped) =
            regrip_weapon_glb(&turned, class).unwrap_or_else(|e| {
                eprintln!("regrip {}: {e}", input.display());
                process::exit(1);
            });
        // The turn keeps the length; the mesh's own extent differs from it only by rounding.
        regripped.length_m = meta.length_m;
        high_glb = regripped_glb;
        meta = regripped;
    }
    if let Some(weapon_id) = id {
        meta.id = weapon_id;
    }

    let high_mesh = RigidMesh::from_glb(&high_glb).expect("re-parse high GLB");
    let high_tris = high_mesh.indices.len() / 3;

    if let Some(ref p) = high_out {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(p, &high_glb).expect("write high GLB");
    }

    let low_glb = decimate_weapon_glb(&high_glb, low_tris).unwrap_or_else(|e| {
        eprintln!("decimate {}: {e}", input.display());
        process::exit(1);
    });
    let low_mesh = RigidMesh::from_glb(&low_glb).expect("re-parse low GLB");
    let actual_low_tris = low_mesh.indices.len() / 3;

    if let Some(ref p) = low_out {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(p, &low_glb).expect("write low GLB");
    }

    // The battle draws the low-poly mesh, so the manifest carries the handle sizes of that one
    // (decimation can take a centimetre of studs and wrap off a haft).
    let high_half_m = meta.primary_handle_half_m;
    let low_fit = measure_weapon_handle(&low_glb, &meta).expect("measure low GLB");
    meta.primary_handle_half_m = low_fit.primary_handle_half_m;
    meta.secondary_handle_half_m = low_fit.secondary_handle_half_m;
    meta.handle_run_m = low_fit.handle_run_m;

    if let Some(ref p) = meta_out {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let json = serde_json::to_string_pretty(&meta).expect("serialize meta");
        fs::write(p, format!("{json}\n")).expect("write meta");
    }

    let cm = |pair: Option<[f32; 2]>| match pair {
        Some([first, second]) => format!("{:.1}/{:.1}", first * 100.0, second * 100.0),
        None => "-".to_owned(),
    };
    println!(
        "baked {}: high={} tris ({} KB) -> low={} tris ({} KB), len={:.2}m, \
         handle half x/z cm {} (high {}), off hand {} at {:?}, run below/above cm {}, \
         on handle {}/{:?}",
        meta.id,
        high_tris,
        high_glb.len() / 1024,
        actual_low_tris,
        low_glb.len() / 1024,
        meta.length_m,
        cm(meta.primary_handle_half_m),
        cm(high_half_m),
        cm(meta.secondary_handle_half_m),
        meta.secondary_grip_m,
        cm(meta.handle_run_m),
        low_fit.primary_on_handle,
        low_fit.secondary_on_handle,
    );
}
