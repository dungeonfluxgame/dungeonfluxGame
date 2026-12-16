use std::io::Read;
use std::process::ExitCode;

use df_anim::MotionDatabase;
use df_rig::{Conventions, Rig, RigProfile, RiggedModel, WeaponClass};
use serde_json::Value;

use crate::duel::render_duel;
use crate::render::render;
use crate::scenarios::{SCENARIOS, scenario};
use crate::spec::{DatabaseSpec, DuelFigureSpec, StdinRequest, parse_stdin};

pub(crate) fn main() -> ExitCode {
    match run_cli(std::env::args().skip(1).collect()) {
        Ok(output) => {
            println!("{output}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("df_anim_preview: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Command-line options.
#[derive(Default)]
struct Options {
    scenario: Option<String>,
    height_m: Option<f32>,
    rig_glb: Option<String>,
    skeletons: Option<String>,
    convention: Option<String>,
    list: bool,
}

fn parse_options(args: Vec<String>) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--scenario" => options.scenario = Some(value()?),
            "--height" => {
                let text = value()?;
                let height = text
                    .parse::<f32>()
                    .ok()
                    .filter(|height| height.is_finite() && *height > 0.1)
                    .ok_or_else(|| format!("--height {text} is not a height in metres"))?;
                options.height_m = Some(height);
            }
            "--rig" => options.rig_glb = Some(value()?),
            "--skeletons" => options.skeletons = Some(value()?),
            "--convention" => options.convention = Some(value()?),
            "--list" => options.list = true,
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(options)
}

pub(crate) fn run_cli(args: Vec<String>) -> Result<String, String> {
    let options = parse_options(args)?;
    if options.list {
        return Ok(Value::from(SCENARIOS.to_vec()).to_string());
    }
    let request =
        match &options.scenario {
            Some(name) => StdinRequest::Preview(Box::new(scenario(name).ok_or_else(|| {
                format!("unknown scenario {name}; one of {}", SCENARIOS.join(", "))
            })?)),
            None => {
                let mut text = String::new();
                std::io::stdin()
                    .read_to_string(&mut text)
                    .map_err(|error| format!("reading stdin: {error}"))?;
                parse_stdin(&text).map_err(|error| error.to_string())?
            }
        };
    let convention = options.convention.as_deref().unwrap_or("mixamo");
    let rig = match (&options.rig_glb, &options.skeletons) {
        (Some(glb), Some(skeletons)) => Some(load_rig(glb, skeletons, convention)?),
        (None, _) => None,
        (Some(_), None) => return Err("--rig and --skeletons go together".to_owned()),
    };
    match request {
        StdinRequest::Preview(mut request) => {
            if options.skeletons.is_some() && rig.is_none() {
                return Err("--rig and --skeletons go together".to_owned());
            }
            if let Some(height_m) = options.height_m {
                request.height_m = height_m;
            }
            render(&request, rig.as_ref()).map(|output| output.to_string())
        }
        StdinRequest::Duel(duel) => {
            // A figure's own rig is read by the command line's skeleton table.
            let own = |figure: &DuelFigureSpec| match (&figure.rig, &options.skeletons) {
                (Some(glb), Some(skeletons)) => load_rig(glb, skeletons, convention).map(Some),
                (Some(_), None) => Err("duel.figures: a rig needs --skeletons".to_owned()),
                (None, _) => Ok(None),
            };
            let rigs = [own(&duel.figures[0])?.or(rig), own(&duel.figures[1])?];
            render_duel(&duel, [rigs[0].as_ref(), rigs[1].as_ref()])
                .map(|output| output.to_string())
        }
    }
}

pub(crate) fn load_rig(
    glb: &str,
    skeletons: &str,
    convention: &str,
) -> Result<(Rig, RigProfile), String> {
    let bytes = std::fs::read(glb).map_err(|error| format!("reading {glb}: {error}"))?;
    let rig = RiggedModel::from_glb(&bytes)
        .map_err(|error| format!("{glb}: {error}"))?
        .rig;
    let table =
        std::fs::read(skeletons).map_err(|error| format!("reading {skeletons}: {error}"))?;
    let conventions =
        Conventions::from_json(&table).map_err(|error| format!("{skeletons}: {error}"))?;
    let convention = conventions
        .get(convention)
        .map_err(|error| format!("{skeletons}: {error}"))?;
    let profile = RigProfile::new(&rig, convention).map_err(|error| format!("{glb}: {error}"))?;
    Ok((rig, profile))
}

/// The motion database `spec` names, its clip files read from beside its index, and the
/// weapon class to play it with. `owner` is the request field naming it, for errors.
pub(crate) fn load_database(
    spec: &DatabaseSpec,
    owner: &str,
) -> Result<(MotionDatabase, Option<WeaponClass>), String> {
    let weapon = spec
        .weapon_class
        .as_deref()
        .map(|key| {
            WeaponClass::from_key(key).ok_or_else(|| format!("{owner}: unknown weapon class {key}"))
        })
        .transpose()?;
    let index =
        std::fs::read(&spec.index).map_err(|error| format!("{owner}: {}: {error}", spec.index))?;
    let folder = std::path::Path::new(&spec.index)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    let database = MotionDatabase::load(&index, |file| std::fs::read(folder.join(file)).ok())
        .map_err(|error| format!("{owner}: {error}"))?;
    Ok((database, weapon))
}
