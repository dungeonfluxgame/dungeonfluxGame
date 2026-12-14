//! Pack just the battle performances. Keep provenance in the index and avoid dozens of
//! blocking fetches during model load. The viewer and host share the same validated database.
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from("../../assets/battle/models");
    let manifest = root.join("motions.json");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("Missing OUT_DIR")?);
    if !manifest.try_exists()? {
        println!("cargo:warning=Optional battle performance library absent, using manifest clips");
        fs::write(output.join("battle_motions.json"), [])?;
        fs::write(output.join("battle_motions.deflate"), [])?;
        return Ok(());
    }
    let mut index: serde_json::Value = serde_json::from_slice(&fs::read(manifest)?)?;
    let clips = index["clips"]
        .as_array_mut()
        .ok_or("Invalid battle motion manifest")?;
    clips.retain(|record| {
        matches!(
            record["move"].as_str(),
            Some(
                "guard"
                    | "equip"
                    | "stow"
                    | "strike_left_to_right"
                    | "strike_right_to_left"
                    | "heavy"
                    | "parry"
                    | "spell_bolt"
                    | "flick_forward"
                    | "circle_cast"
                    | "slash"
                    | "thrust"
                    | "unarmed_guard"
                    | "hook"
                    | "jab"
                    | "aim_and_fire"
                    | "overhand_throw"
            )
        )
    });
    let mut pack = Vec::new();
    for record in clips {
        let id = record["id"]
            .as_str()
            .ok_or("Invalid battle motion manifest")?;
        if !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("Invalid battle motion id".into());
        }
        let file = root.join("motions").join(format!("{id}.clip.json"));
        println!("cargo:rerun-if-changed={}", file.display());
        let data = miniz_oxide::deflate::compress_to_vec(&fs::read(file)?, 5);
        pack.extend_from_slice(&u32::try_from(data.len())?.to_le_bytes());
        pack.extend(data);
    }
    fs::write(
        output.join("battle_motions.json"),
        serde_json::to_vec(&index)?,
    )?;
    fs::write(output.join("battle_motions.deflate"), pack)?;
    Ok(())
}
