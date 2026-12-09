//! The release package the production tests boot a host on: stand-in client files over the
//! repository's own page, dice and lobby fixture, with a manifest as the build writes it.

pub mod wasm;

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use df_playground::kit::roll_card::DieArt;

/// The fixture the lobby shows behind itself (`seat::lobby::LOBBY_FIXTURE`), the only one a phone
/// needs before the game starts.
pub const LOBBY_FIXTURE_FILE: &str = "painters_day.json";
/// The manifest's roles for the files `release_package_of` writes.
pub const ROLES: &str = concat!(
    r#"{"page":"index.html","theme":"theme.css","#,
    r#""script":"df_playground.js","module":"df_playground_bg.wasm","#,
    r#""boot":"boot.js","srd":"srd-manifest.json","lobby":"painters_day.json"}"#
);
/// The page of the test package: one external module script and no inline script, as the release
/// page is.
pub const PAGE: &str =
    "<!doctype html><title>t</title><script type=\"module\" src=\"/playground/boot.js\"></script>";
/// The boot module of the test package: it imports the script and runs it, as the release one does.
pub const BOOT: &str = concat!(
    "const { default: init } = await import(\"/playground/pkg/df_playground.js\");",
    "await init();"
);

/// The repository's own playground assets.
pub fn repository_playground() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/playground")
}

/// The manifest entry of `bytes` listed as `name`.
fn entry_of(name: &str, bytes: &[u8]) -> String {
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!(
        r#"{{"name":"{name}","bytes":{},"sha256":"{digest}"}}"#,
        bytes.len()
    )
}

/// The package container's pointer file and the version directory it names.
pub const VERSION: &str = "release-test";

/// A release package container, as the build installs one: the version directory with a real
/// minimal client (a valid module of about `module_bytes` more bytes, and the loader generated for
/// it), a page, a stylesheet, every die picture as a PNG, the lobby fixture and the SRD content of
/// the repository, its manifest, and the `current` pointer naming that version. Returns the
/// container, which is what `--package` takes.
pub fn release_package_of(directory: &Path, module_bytes: usize) -> PathBuf {
    release_package_with(directory, module_bytes, None)
}

/// `release_package_of` whose SRD manifest carries `revision` instead of the repository's, so its
/// ruleset is another one.
pub fn release_package_with(
    directory: &Path,
    module_bytes: usize,
    revision: Option<u32>,
) -> PathBuf {
    let container = directory.join("pkg-release");
    let package = container.join(VERSION);
    std::fs::create_dir_all(&package).expect("a package directory");
    let repository = repository_playground();
    let read = |path: PathBuf| std::fs::read(path).expect("a repository file");
    let dice: Vec<String> = DieArt::ALL
        .iter()
        .map(|art| format!("{}.png", art.key()))
        .collect();
    let mut files = vec![
        (
            "df_playground.js".to_owned(),
            wasm::minimal_loader().into_bytes(),
        ),
        (
            "df_playground_bg.wasm".to_owned(),
            wasm::minimal_module(module_bytes),
        ),
        ("index.html".to_owned(), PAGE.as_bytes().to_vec()),
        ("boot.js".to_owned(), BOOT.as_bytes().to_vec()),
        ("theme.css".to_owned(), b"body { margin: 0; }".to_vec()),
        (
            LOBBY_FIXTURE_FILE.to_owned(),
            read(repository.join("fixtures").join(LOBBY_FIXTURE_FILE)),
        ),
    ];
    for name in &dice {
        files.push((name.clone(), wasm::minimal_png(2, 2)));
    }
    let srd_directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/srd-5.2.1");
    let mut srd = Vec::new();
    for entry in std::fs::read_dir(&srd_directory).expect("the SRD content") {
        let name = entry
            .expect("an entry")
            .file_name()
            .into_string()
            .expect("a name");
        let published = if name == "manifest.json" {
            "srd-manifest.json".to_owned()
        } else {
            name.clone()
        };
        let mut bytes = read(srd_directory.join(&name));
        if let (Some(revision), "manifest.json") = (revision, name.as_str()) {
            let mut manifest: serde_json::Value =
                serde_json::from_slice(&bytes).expect("the SRD manifest is JSON");
            manifest["revision"] = revision.into();
            bytes = serde_json::to_vec(&manifest).expect("JSON writes");
        }
        files.push((published.clone(), bytes));
        srd.push(published);
    }
    let mut entries = std::collections::HashMap::new();
    for (name, bytes) in &files {
        std::fs::write(package.join(name), bytes).expect("a package file");
        entries.insert(name.clone(), entry_of(name, bytes));
    }
    let list = |names: &[&str]| {
        names
            .iter()
            .map(|name| entries[*name].clone())
            .collect::<Vec<_>>()
            .join(",")
    };
    let dice_names: Vec<&str> = dice.iter().map(String::as_str).collect();
    let srd_names: Vec<&str> = srd.iter().map(String::as_str).collect();
    std::fs::write(
        package.join("manifest.json"),
        format!(
            r#"{{"profile":"release","roles":{ROLES},"files":[{}],"#,
            list(&["df_playground.js", "df_playground_bg.wasm", "boot.js"]),
        ) + &format!(
            r#""pages":[{}],"dice":[{}],"fixtures":[{}],"srd":[{}]}}"#,
            list(&["index.html", "theme.css"]),
            list(&dice_names),
            list(&[LOBBY_FIXTURE_FILE]),
            list(&srd_names),
        ),
    )
    .expect("a manifest");
    std::fs::write(container.join("current"), VERSION).expect("the pointer");
    container
}
