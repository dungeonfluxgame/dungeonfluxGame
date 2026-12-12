use sha2::{Digest, Sha256};

use df_playground::kit::roll_card::DieArt;

#[path = "../../../tests/support/wasm.rs"]
mod wasm;

use super::{FaultKind, PackageError, VerifiedPackage, load_package};

const SCRIPT: &str = "df_playground.js";
const MODULE: &str = "df_playground_bg.wasm";
const INDEX: &str = "index.html";
const THEME: &str = "theme.css";
const BOOT: &str = "boot.js";
const LOBBY: &str = "painters_day.json";

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The roles object of a manifest whose page and stylesheet are `page` and `theme`.
fn roles(page: &str, theme: &str) -> String {
    format!(
        concat!(
            r#"{{"page":"{}","theme":"{}","script":"{}","module":"{}","boot":"{}","#,
            r#""srd":"srd-manifest.json","lobby":"{}"}}"#
        ),
        page, theme, SCRIPT, MODULE, BOOT, LOBBY
    )
}

/// The SRD files of the repository by the name the package gives them.
fn srd_files() -> Vec<(String, Vec<u8>)> {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../content/srd-5.2.1");
    std::fs::read_dir(directory.clone())
        .expect("the SRD content")
        .map(|entry| {
            let name = entry
                .expect("an entry")
                .file_name()
                .into_string()
                .expect("a name");
            let bytes = std::fs::read(directory.join(&name)).expect("an SRD file");
            let published = if name == "manifest.json" {
                "srd-manifest.json".to_owned()
            } else {
                name
            };
            (published, bytes)
        })
        .collect()
}

fn lobby_fixture() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/playground/fixtures")
            .join(LOBBY),
    )
    .expect("the lobby fixture of the repository")
}

/// The page: one external module script and no inline script.
const PAGE: &str = r#"<script type="module" src="/playground/boot.js"></script>"#;

/// The boot module that imports the loader `script` and runs it.
fn boot_running(script: &str) -> String {
    format!(
        concat!(
            r#"const {{ default: init }} = await import("/playground/pkg/{}"); "#,
            r#"await init();"#
        ),
        script
    )
}

/// A package directory holding a working release package, and the means to spoil it.
struct Package {
    /// The container: its `current` file names `VERSION`.
    directory: tempfile::TempDir,
}

/// The version directory the container's pointer names.
const VERSION: &str = "v1";

impl Package {
    fn new() -> Self {
        let package = Self {
            directory: tempfile::TempDir::new().expect("a directory"),
        };
        std::fs::create_dir(package.directory.path().join(VERSION)).expect("a version");
        std::fs::write(package.directory.path().join("current"), VERSION).expect("the pointer");
        package.write(SCRIPT, wasm::minimal_loader().as_bytes());
        package.write(MODULE, &wasm::minimal_module(0));
        for (name, bytes) in srd_files() {
            package.write(&name, &bytes);
        }
        package.write(INDEX, PAGE.as_bytes());
        package.write(BOOT, boot_running(SCRIPT).as_bytes());
        package.write(THEME, b"body {}");
        for name in package.dice() {
            package.write(&name, &wasm::minimal_png(2, 2));
        }
        package.write(LOBBY, &lobby_fixture());
        package.manifest("release");
        package
    }

    /// The die pictures the roll card draws.
    fn dice(&self) -> Vec<String> {
        DieArt::ALL
            .iter()
            .map(|art| format!("{}.png", art.key()))
            .collect()
    }

    /// The version directory.
    fn path(&self) -> std::path::PathBuf {
        self.directory.path().join(VERSION)
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.path().join(name), bytes).expect("a file");
    }

    fn entry(&self, name: &str) -> String {
        let bytes = std::fs::read(self.path().join(name)).expect("a listed file");
        format!(
            r#"{{"name":"{name}","bytes":{},"sha256":"{}"}}"#,
            bytes.len(),
            digest(&bytes)
        )
    }

    fn list(&self, names: &[&str]) -> String {
        let entries: Vec<String> = names.iter().map(|name| self.entry(name)).collect();
        format!("[{}]", entries.join(","))
    }

    /// The manifest of the files the package names for each part.
    fn manifest_of(&self, profile: &str, files: &[&str], pages: &[&str], fixtures: &[&str]) {
        let dice = self.dice();
        let dice: Vec<&str> = dice.iter().map(String::as_str).collect();
        let srd: Vec<String> = srd_files().into_iter().map(|(name, _)| name).collect();
        let srd: Vec<&str> = srd.iter().map(String::as_str).collect();
        let text = format!(
            concat!(
                r#"{{"profile":"{}","roles":{},"files":{},"pages":{},"#,
                r#""dice":{},"fixtures":{},"srd":{}}}"#
            ),
            profile,
            roles(pages[0], pages[1]),
            self.list(files),
            self.list(pages),
            self.list(&dice),
            self.list(fixtures),
            self.list(&srd),
        );
        self.write("manifest.json", text.as_bytes());
    }

    /// The manifest list of the SRD files.
    fn srd_list(&self) -> String {
        let names: Vec<String> = srd_files().into_iter().map(|(name, _)| name).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.list(&names)
    }

    fn manifest(&self, profile: &str) {
        self.manifest_of(profile, &[SCRIPT, MODULE, BOOT], &[INDEX, THEME], &[LOBBY]);
    }

    fn load(&self) -> Result<VerifiedPackage, PackageError> {
        load_package(self.directory.path())
    }
}

#[test]
fn a_release_package_is_read_into_memory_with_every_kind_of_file() {
    let package = Package::new().load().expect("loads");
    assert_eq!(&*package.client[MODULE].bytes, &*wasm::minimal_module(0));
    assert_eq!(&*package.pages[THEME].bytes, b"body {}");
    assert_eq!(&*package.dice["d20.png"].bytes, &*wasm::minimal_png(2, 2));
    assert_eq!(&*package.fixtures[LOBBY].bytes, &*lobby_fixture());
    assert_eq!(package.roles.page, INDEX);
    assert_eq!(package.roles.srd, "srd-manifest.json");
    assert!(package.ruleset().is_ok(), "the SRD files make a ruleset");
    assert!(!package.revision.is_empty());
}

#[test]
fn the_page_and_the_stylesheet_are_found_by_the_roles_the_manifest_names() {
    let package = Package::new();
    let page = std::fs::read(package.path().join(INDEX)).expect("the page");
    package.write("start.html", &page);
    package.write("look.css", b"body {}");
    package.manifest_of(
        "release",
        &[SCRIPT, MODULE, BOOT],
        &["start.html", "look.css"],
        &[LOBBY],
    );
    let loaded = package.load().expect("loads");
    assert_eq!(loaded.roles.page, "start.html");
    assert_eq!(loaded.roles.theme, "look.css");
    assert!(loaded.pages.contains_key("start.html"));
}

#[test]
fn a_file_replaced_after_loading_is_not_what_was_loaded() {
    let package = Package::new();
    let loaded = package.load().expect("loads");
    package.write(THEME, b"other");
    assert_eq!(&*loaded.pages[THEME].bytes, b"body {}");
}

#[test]
fn a_missing_manifest_is_a_distinct_error() {
    let package = Package::new();
    std::fs::remove_file(package.path().join("manifest.json")).expect("removed");
    assert!(matches!(package.load(), Err(PackageError::Missing)));
}

#[test]
fn a_malformed_manifest_keeps_what_kind_of_fault_it_has_and_where() {
    let package = Package::new();
    package.write("manifest.json", b"{\"profile\": \"rel");
    assert!(matches!(
        package.load(),
        Err(PackageError::Malformed(fault)) if fault.kind == FaultKind::Truncated && fault.line == 1
    ));
    package.write("manifest.json", b"{\"profile\":\"release\",\"other\":1}");
    assert!(matches!(
        package.load(),
        Err(PackageError::Malformed(fault)) if fault.kind == FaultKind::Data && fault.column > 0
    ));
    package.write("manifest.json", b"not json");
    assert!(matches!(
        package.load(),
        Err(PackageError::Malformed(fault)) if fault.kind == FaultKind::Syntax
    ));
}

#[test]
fn a_debug_package_is_refused() {
    let package = Package::new();
    package.manifest("debug");
    assert!(matches!(
        package.load(),
        Err(PackageError::NotRelease { profile }) if profile == "debug"
    ));
}

#[test]
fn an_oversized_manifest_is_refused() {
    let package = Package::new();
    package.write(
        "manifest.json",
        format!("{{}}{}", " ".repeat(70_000)).as_bytes(),
    );
    assert!(matches!(package.load(), Err(PackageError::TooLarge)));
}

#[test]
fn a_listed_file_that_is_gone_or_replaced_is_a_distinct_error() {
    let package = Package::new();
    package.write(MODULE, b"\0asm\x01\0\0\0 changed");
    assert!(matches!(
        package.load(),
        Err(PackageError::FileChanged { name }) if name == MODULE
    ));
    std::fs::remove_file(package.path().join(MODULE)).expect("removed");
    assert!(matches!(
        package.load(),
        Err(PackageError::FileMissing { name }) if name == MODULE
    ));
}

#[test]
fn a_fixture_replaced_after_the_build_is_a_distinct_error() {
    let package = Package::new();
    package.write(LOBBY, b"{ }");
    assert!(matches!(
        package.load(),
        Err(PackageError::FileChanged { name }) if name == LOBBY
    ));
}

#[test]
fn a_name_with_a_directory_or_the_wrong_kind_is_refused() {
    for name in ["../x.js", "sub/x.js", "x.txt"] {
        let package = Package::new();
        let text = format!(
            r#"{{"profile":"release","roles":{},"files":[{{"name":"{name}","bytes":0,"#,
            roles("a", "b")
        ) + r#""sha256":""}],"pages":[],"dice":[],"fixtures":[],"srd":[]}"#;
        package.write("manifest.json", text.as_bytes());
        assert!(
            matches!(package.load(), Err(PackageError::BadName { .. })),
            "{name}"
        );
    }
}

#[test]
fn a_package_that_cannot_load_the_page_is_refused() {
    let broken: [(&str, &[u8]); 4] = [
        (SCRIPT, b"export default () => 1;"),
        (
            SCRIPT,
            b"import x from './other.js'; new URL('df_playground_bg.wasm', import.meta.url)",
        ),
        (
            SCRIPT,
            b"export * from \"./other.js\"; new URL('df_playground_bg.wasm', import.meta.url)",
        ),
        (INDEX, b"<script></script>"),
    ];
    for (name, bytes) in broken {
        let package = Package::new();
        package.write(name, bytes);
        package.manifest("release");
        assert!(
            matches!(package.load(), Err(PackageError::Unloadable { .. })),
            "{name}: {bytes:?}"
        );
    }
}

#[test]
fn a_module_that_is_not_valid_webassembly_is_refused_with_where_it_breaks() {
    let truncated_section: &[u8] = &[0, b'a', b's', b'm', 1, 0, 0, 0, 7];
    for bytes in [
        b"not a module".as_slice(),
        truncated_section,
        &[0, b'a', b's', b'm', 2, 0, 0, 0],
    ] {
        let package = Package::new();
        package.write(MODULE, bytes);
        package.manifest("release");
        assert!(
            matches!(
                package.load(),
                Err(PackageError::InvalidModule { name, reason, .. })
                    if name == MODULE && !reason.is_empty()
            ),
            "{bytes:?}"
        );
    }
}

#[test]
fn a_package_without_every_die_picture_is_refused() {
    let package = Package::new();
    let dice = package.dice();
    let kept: Vec<&str> = dice.iter().skip(1).map(String::as_str).collect();
    let text = format!(
        concat!(
            r#"{{"profile":"release","roles":{},"files":{},"pages":{},"#,
            r#""dice":{},"fixtures":{},"srd":{}}}"#
        ),
        roles(INDEX, THEME),
        package.list(&[SCRIPT, MODULE, BOOT]),
        package.list(&[INDEX, THEME]),
        package.list(&kept),
        package.list(&[LOBBY]),
        package.srd_list(),
    );
    package.write("manifest.json", text.as_bytes());
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains(&dice[0])
    ));
}

#[test]
fn a_package_without_the_lobby_fixture_or_with_a_fixture_that_does_not_parse_is_refused() {
    let package = Package::new();
    package.manifest_of("release", &[SCRIPT, MODULE, BOOT], &[INDEX, THEME], &[]);
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains(LOBBY)
    ));
    package.write(LOBBY, b"[1, 2");
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::InvalidFixture { name, line, .. }) if name == LOBBY && line > 0
    ));
}

#[test]
fn a_client_with_a_file_the_page_does_not_load_is_refused() {
    let package = Package::new();
    package.write("extra.js", b"export {}");
    package.manifest_of(
        "release",
        &[SCRIPT, MODULE, BOOT, "extra.js"],
        &[INDEX, THEME],
        &[LOBBY],
    );
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains("extra.js")
    ));
}

#[test]
fn a_package_over_the_total_budget_is_refused() {
    let package = Package::new();
    let big = vec![0_u8; 40 * 1024 * 1024];
    let mut dice = package
        .dice()
        .into_iter()
        .map(|name| package.entry(&name))
        .collect::<Vec<_>>();
    for name in ["a.png", "b.png", "c.png", "d.png"] {
        package.write(name, &big);
        dice.push(package.entry(name));
    }
    let text = format!(
        concat!(
            r#"{{"profile":"release","roles":{},"files":{},"pages":{},"#,
            r#""dice":[{}],"fixtures":{},"srd":{}}}"#
        ),
        roles(INDEX, THEME),
        package.list(&[SCRIPT, MODULE, BOOT]),
        package.list(&[INDEX, THEME]),
        dice.join(","),
        package.list(&[LOBBY]),
        package.srd_list(),
    );
    package.write("manifest.json", text.as_bytes());
    assert!(matches!(package.load(), Err(PackageError::TooBig)));
}

#[test]
fn the_container_is_read_through_the_version_its_pointer_names() {
    let package = Package::new();
    // A second, broken version the pointer does not name is never read.
    std::fs::create_dir(package.directory.path().join("v2")).expect("another version");
    std::fs::write(
        package.directory.path().join("v2/manifest.json"),
        "not json",
    )
    .expect("a file");
    assert!(package.load().is_ok());
    std::fs::write(package.directory.path().join("current"), "v2").expect("the pointer");
    assert!(matches!(package.load(), Err(PackageError::Malformed(_))));
    std::fs::write(package.directory.path().join("current"), "gone").expect("the pointer");
    assert!(matches!(
        package.load(),
        Err(PackageError::FileMissing { name }) if name == "gone"
    ));
    std::fs::write(package.directory.path().join("current"), "../v1").expect("the pointer");
    assert!(matches!(package.load(), Err(PackageError::BadName { .. })));
    std::fs::remove_file(package.directory.path().join("current")).expect("removed");
    assert!(matches!(package.load(), Err(PackageError::Missing)));
}

#[test]
fn a_module_that_exports_nothing_or_a_loader_of_another_build_is_refused() {
    let package = Package::new();
    // The empty module: valid, and no client.
    package.write(MODULE, &[0, b'a', b's', b'm', 1, 0, 0, 0]);
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::InvalidModule { reason, .. }) if reason.contains("exports nothing")
    ));
    // A loader that does not define what the module imports.
    let package = Package::new();
    package.write(
        SCRIPT,
        b"export default () => new URL('df_playground_bg.wasm', import.meta.url); wasm.start;",
    );
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains("no default export function")
    ));
    // A loader that calls an export the module lacks.
    let package = Package::new();
    let loader =
        wasm::minimal_loader().replace("return wasm.memory;", "wasm.render(); return wasm.memory;");
    package.write(SCRIPT, loader.as_bytes());
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains("render")
    ));
}

#[test]
fn a_die_picture_that_is_not_a_png_is_refused_with_why() {
    let cut = &wasm::minimal_png(2, 2)[..20];
    let flat = wasm::png_of(0, 4, 2, 2);
    let huge = wasm::png_of(1 << 20, 4, 2, 2);
    let mut unfinished = wasm::minimal_png(2, 2);
    unfinished.truncate(unfinished.len() - 12);
    for bytes in [b"png".as_slice(), cut, &flat, &huge, &unfinished] {
        let package = Package::new();
        package.write("d20.png", bytes);
        package.manifest("release");
        assert!(
            matches!(
                package.load(),
                Err(PackageError::InvalidPicture { name, .. }) if name == "d20.png"
            ),
            "{bytes:?}"
        );
    }
}

#[test]
fn a_page_and_a_stylesheet_that_swap_media_types_are_refused() {
    let package = Package::new();
    let page = std::fs::read(package.path().join(INDEX)).expect("the page");
    package.write("start.css", &page);
    package.write("look.html", b"body {}");
    package.manifest_of(
        "release",
        &[SCRIPT, MODULE, BOOT],
        &["start.css", "look.html"],
        &[LOBBY],
    );
    assert!(matches!(package.load(), Err(PackageError::BadName { .. })));
}

#[test]
fn a_fixture_that_is_not_on_the_release_list_is_refused_though_it_parses() {
    let package = Package::new();
    package.write("tavern_talk.json", &lobby_fixture());
    package.manifest_of(
        "release",
        &[SCRIPT, MODULE, BOOT],
        &[INDEX, THEME],
        &[LOBBY, "tavern_talk.json"],
    );
    assert!(matches!(
        package.load(),
        Err(PackageError::FixtureNotAllowed { name }) if name == "tavern_talk.json"
    ));
}

#[test]
fn srd_files_that_do_not_make_a_ruleset_are_refused() {
    let package = Package::new();
    package.write("spells.json", b"[]");
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::InvalidSrd { .. })
    ));
}

#[test]
fn the_boot_module_must_import_the_loader_and_run_it() {
    let loader = format!("/playground/pkg/{SCRIPT}");
    let refused = [
        // The path only in a comment or in a string.
        format!("// {loader}"),
        format!(r#"const where = "{loader}"; await where;"#),
        // Imported and never run.
        format!(r#"const {{ default: init }} = await import("{loader}");"#),
        // Another loader.
        concat!(
            r#"const { default: init } = "#,
            r#"await import("/playground/pkg/other.js"); await init();"#
        )
        .to_owned(),
    ];
    for boot in refused {
        let package = Package::new();
        package.write(BOOT, boot.as_bytes());
        package.manifest("release");
        assert!(
            matches!(package.load(), Err(PackageError::Unloadable { .. })),
            "{boot}"
        );
    }
    // A static import that is run is as good as a dynamic one.
    let package = Package::new();
    package.write(
        BOOT,
        format!(r#"import init from "{loader}"; await init();"#).as_bytes(),
    );
    package.manifest("release");
    assert!(package.load().is_ok());
}

#[test]
fn the_page_must_load_the_boot_module_and_carry_no_script_of_its_own() {
    let refused = [
        // An inline module, even one that runs the loader: a strict policy refuses it.
        format!(
            "<script type=\"module\">const {{ default: init }} = \
             await import(\"/playground/pkg/{SCRIPT}\"); await init();</script>"
        ),
        // The boot module and an inline script beside it.
        format!(r#"{PAGE}<script>1</script>"#),
        format!(r#"{PAGE}<script type="module" src="/playground/boot.js"></script>"#),
        // Not a module, or another file.
        r#"<script src="/playground/boot.js"></script>"#.to_owned(),
        r#"<script type="module" src="/playground/other.js"></script>"#.to_owned(),
        // Never run by a browser: inert, or no script at all.
        format!(r#"<template>{PAGE}</template>"#),
        format!(r#"<!-- {PAGE} -->"#),
        "<p>nothing</p>".to_owned(),
    ];
    for page in refused {
        let package = Package::new();
        package.write(INDEX, page.as_bytes());
        package.manifest("release");
        assert!(
            matches!(package.load(), Err(PackageError::Unloadable { .. })),
            "{page}"
        );
    }
    // Markup around the one script is fine.
    let package = Package::new();
    package.write(
        INDEX,
        format!(r#"<!-- <script>old</script> --><p>x</p>{PAGE}"#).as_bytes(),
    );
    package.manifest("release");
    assert!(package.load().is_ok());
}

#[test]
fn the_loader_is_read_as_statements_not_as_text() {
    // A mention of import, of an unregistered name or of the module in comments and strings
    // changes nothing: only the statements count.
    let package = Package::new();
    let loader = format!(
        "// import x from 'y'; export default 1
const note = \"import z from 'q'\";
{}",
        wasm::minimal_loader()
    );
    package.write(SCRIPT, loader.as_bytes());
    package.manifest("release");
    assert!(package.load().is_ok());
    // A property that is not a function does not register the import.
    let package = Package::new();
    let loader = wasm::minimal_loader().replace(
        &format!("{}: function()", wasm::IMPORT_FIELD),
        &format!("{}: 5, unused: function()", wasm::IMPORT_FIELD),
    );
    package.write(SCRIPT, loader.as_bytes());
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains("does not register")
    ));
    // A real static import is refused; so is a loader with no default export or that fetches
    // another module.
    for loader in [
        format!(
            "import x from './other.js';
{}",
            wasm::minimal_loader()
        ),
        wasm::minimal_loader().replace(
            "export { __wbg_init as default };",
            "export { __wbg_init };",
        ),
        wasm::minimal_loader().replace("df_playground_bg.wasm", "another.wasm"),
    ] {
        let package = Package::new();
        package.write(SCRIPT, loader.as_bytes());
        package.manifest("release");
        assert!(
            matches!(package.load(), Err(PackageError::Unloadable { .. })),
            "{loader}"
        );
    }
}

#[test]
fn a_page_or_loader_with_development_content_is_refused_though_its_digests_match() {
    for (name, marker) in [
        (INDEX, "toolbar"),
        (THEME, "studio-bar"),
        (SCRIPT, "/dev/engine"),
    ] {
        let package = Package::new();
        let mut text = std::fs::read(package.path().join(name)).expect("the file");
        text.extend_from_slice(format!(" /* {marker} */").as_bytes());
        package.write(name, &text);
        package.manifest("release");
        assert!(
            matches!(
                package.load(),
                Err(PackageError::DevelopmentContent { name: found, .. }) if found == name
            ),
            "{name}"
        );
    }
}

#[test]
fn a_picture_with_a_wrong_checksum_or_no_image_data_is_refused() {
    let mut corrupted = wasm::minimal_png(2, 2);
    let last_data = corrupted.len() - 20;
    corrupted[last_data] ^= 0xff;
    let png = wasm::minimal_png(2, 2);
    // The signature, the IHDR chunk (25 bytes) and the IEND chunk (12): no IDAT between.
    let mut without_data = png[..8 + 25].to_vec();
    without_data.extend_from_slice(&png[png.len() - 12..]);
    for bytes in [corrupted, without_data] {
        let package = Package::new();
        package.write("d20.png", &bytes);
        package.manifest("release");
        assert!(matches!(
            package.load(),
            Err(PackageError::InvalidPicture { .. })
        ));
    }
}

#[test]
fn what_a_comment_or_an_unreachable_branch_says_does_not_count() {
    let loader = format!("/playground/pkg/{SCRIPT}");
    let refused = [
        // The call under a condition, or in a function that is never called.
        format!(r#"const {{ default: init }} = await import("{loader}"); if (false) init();"#),
        format!(
            "const {{ default: init }} = await import(\"{loader}\"); \
             function later() {{ init(); }}"
        ),
    ];
    for boot in refused {
        let package = Package::new();
        package.write(BOOT, boot.as_bytes());
        package.manifest("release");
        assert!(
            matches!(package.load(), Err(PackageError::Unloadable { .. })),
            "{boot}"
        );
    }
    // A commented-out line before the real one hides nothing of the real one.
    let package = Package::new();
    package.write(
        BOOT,
        format!(
            "// await old();\nconst {{ default: init }} = await import(\"{loader}\"); await init();"
        )
        .as_bytes(),
    );
    package.manifest("release");
    assert!(package.load().is_ok());
}

#[test]
fn the_loader_registers_imports_under_its_module_name_and_uses_exports_as_what_they_are() {
    // A function of that name in an unrelated object is not the registered import.
    let package = Package::new();
    let loader = wasm::minimal_loader().replace(
        &format!("{}: function()", wasm::IMPORT_FIELD),
        &format!(
            "other: 1 }}, \"elsewhere\": {{ {}: function()",
            wasm::IMPORT_FIELD
        ),
    );
    package.write(SCRIPT, loader.as_bytes());
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains("does not register")
    ));
    // The start is a function export: reading it as a memory is not what the module has.
    let package = Package::new();
    let loader = wasm::minimal_loader().replace(
        "return wasm.memory;",
        &format!("return wasm.{}.buffer;", wasm::START_EXPORT),
    );
    package.write(SCRIPT, loader.as_bytes());
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { file }) if file.contains("start")
    ));
    // Templates nested deeper than the reader follows are refused, not recursed into.
    let nested = format!("{}x{}", "`${".repeat(20), "}`".repeat(20));
    let package = Package::new();
    let loader = format!(
        "const t = {nested};
{}",
        wasm::minimal_loader()
    );
    package.write(SCRIPT, loader.as_bytes());
    package.manifest("release");
    let outcome = package.load();
    assert!(
        matches!(&outcome, Err(PackageError::Unloadable { file })
            if file.contains("not readable JavaScript")),
        "{outcome:?}"
    );
}

#[test]
fn a_picture_whose_image_data_does_not_inflate_is_refused() {
    // A well-formed chunk structure whose zlib stream is garbage: counting IDAT chunks accepts it,
    // decoding does not.
    let mut png = wasm::minimal_png(2, 2);
    let at = png
        .windows(4)
        .position(|w| w == b"IDAT")
        .expect("an IDAT chunk");
    for byte in &mut png[at + 4..at + 10] {
        *byte = 0xff;
    }
    // Put the chunk's CRC right again so only the data is wrong.
    let length = u32::from_be_bytes([png[at - 4], png[at - 3], png[at - 2], png[at - 1]]) as usize;
    let crc = wasm::crc32(&png[at..at + 4 + length]);
    png[at + 4 + length..at + 8 + length].copy_from_slice(&crc.to_be_bytes());
    let package = Package::new();
    package.write("d20.png", &png);
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::InvalidPicture { name, .. }) if name == "d20.png"
    ));
}

#[test]
fn a_client_whose_default_export_never_mounts_the_page_is_refused() {
    let start_call = format!("wasm.{}();", wasm::START_EXPORT);
    let refusals = [
        // The loader instantiates and returns without running the start: a blank page.
        (
            wasm::minimal_loader().replace(&start_call, ""),
            "never runs the client's start",
        ),
        // The start runs only from an export the page never calls.
        (
            format!(
                "{}export function start() {{ {start_call} }}\n",
                wasm::minimal_loader().replace(&start_call, "")
            ),
            "never runs the client's start",
        ),
        // The fetch lives in a function the default export never runs.
        (
            format!(
                "{}function unrelated() {{ return fetch('/x'); }}\n",
                wasm::minimal_loader().replace("await fetch(module_or_path)", "module_or_path")
            ),
            "does not fetch and instantiate",
        ),
        // `WebAssembly.instantiateStreaming` is only mentioned, never called.
        (
            wasm::minimal_loader().replace(
                "await WebAssembly.instantiateStreaming(module, imports)",
                "WebAssembly.instantiateStreaming && module",
            ),
            "does not fetch and instantiate",
        ),
        // The import object is built where the default export never runs it.
        (
            wasm::minimal_loader().replace(
                "const imports = __wbg_get_imports();",
                "const imports = {};",
            ),
            "does not register",
        ),
    ];
    for (loader, why) in refusals {
        let package = Package::new();
        package.write(SCRIPT, loader.as_bytes());
        package.manifest("release");
        let outcome = package.load();
        assert!(
            matches!(&outcome, Err(PackageError::Unloadable { file }) if file.contains(why)),
            "{loader}\n{outcome:?}"
        );
    }
    // A module without the start function has nothing to mount the page with.
    let package = Package::new();
    let mut module = wasm::minimal_module(0);
    let at = module
        .windows(wasm::START_EXPORT.len())
        .position(|window| window == wasm::START_EXPORT.as_bytes())
        .expect("the start export's name");
    module[at] = b'x';
    package.write(MODULE, &module);
    package.manifest("release");
    let outcome = package.load();
    let no_start = |file: &str| file.contains("no start function");
    assert!(
        matches!(&outcome, Err(PackageError::Unloadable { file }) if no_start(file)),
        "{outcome:?}"
    );
}

#[test]
fn a_boot_module_that_points_the_loader_elsewhere_is_refused() {
    let loader = format!("/playground/pkg/{SCRIPT}");
    // An argument makes the loader fetch something other than the package's module.
    let boot = format!(
        r#"const {{ default: init }} = await import("{loader}"); await init("/elsewhere.wasm");"#
    );
    let package = Package::new();
    package.write(BOOT, boot.as_bytes());
    package.manifest("release");
    assert!(matches!(
        package.load(),
        Err(PackageError::Unloadable { .. })
    ));
}

#[test]
fn a_change_of_the_file_that_plays_a_part_changes_the_revision() {
    let package = Package::new();
    let text = std::fs::read(package.path().join("manifest.json")).expect("the manifest");
    let manifest: super::PackageManifest = serde_json::from_slice(&text).expect("a manifest");
    let mut moved = manifest.clone();
    moved.roles.lobby = "another_fixture.json".to_owned();
    assert_ne!(super::revision_of(&manifest), super::revision_of(&moved));
    let mut moved = manifest.clone();
    moved.roles.module = "another.wasm".to_owned();
    assert_ne!(super::revision_of(&manifest), super::revision_of(&moved));
}

#[test]
fn release_package_loads_optional_precompressed_siblings_and_skips_empty_ones() {
    let package = Package::new();
    package.write(&format!("{MODULE}.br"), b"br-bytes");
    package.write(&format!("{MODULE}.gz"), b"gz-bytes");
    package.write(&format!("{SCRIPT}.br"), b"");

    let verified = package.load().expect("valid package with siblings");
    let module = verified.client.get(MODULE).expect("module listed");
    assert_eq!(module.brotli.as_deref(), Some(&b"br-bytes"[..]));
    assert_eq!(module.gzip.as_deref(), Some(&b"gz-bytes"[..]));

    let script = verified.client.get(SCRIPT).expect("script listed");
    assert!(script.brotli.is_none(), "empty .br sibling must be ignored");
    assert!(script.gzip.is_none());
}
