//! The release package, verified and held in memory when a production host starts.
//!
//! `development/playground.sh build --release` writes one self-contained directory: the client
//! the compiler produced, the page and stylesheet, the dice pictures and the fixtures a phone
//! draws, and `manifest.json` listing every one of them with its size and sha256:
//! `{"profile":"release","roles":{..},"files":[..],"pages":[..],"dice":[..],"fixtures":[..],
//! "srd":[..]}`, each entry `{"name","bytes","sha256"}`, and `roles` naming the file that plays
//! each part (`page`, `theme`, `script`, `module`, `boot`, `srd`), so no file name is fixed in
//! code. The package directory (`--package`) is a container: its `current` file names the version
//! directory that holds the manifest and its files, so a release is installed by one atomic rename
//! of that pointer (`development/release-install.sh`). The production host reads the pointer once,
//! then the manifest and every file from that one version directory, checks every entry, and serves
//! those verified bytes for as long as it runs; nothing is read from disk afterwards, and the
//! assets directory is not consulted at all. The SRD ruleset the host plays by is installed from
//! the verified `srd` files, never from a path.
//!
//! Loading is certified, not assumed. The client is exactly what `wasm-bindgen --target web`
//! writes for the page: the `script` role, an ES module with no imports of its own whose default
//! export, run with no argument, fetches the `module` role next to it, instantiates it with the
//! imports it registers and runs the client's start export (`CLIENT_START_EXPORT`, the
//! `#[wasm_bindgen(start)]` function that mounts the page), and that module, which must pass
//! WebAssembly validation and be the one the script was generated for: it exports that start
//! function, every function it imports is defined by the code the default export runs, and every
//! export the script calls is one the module has. The `page` has exactly one script, a module
//! loaded from `/playground/boot.js` (no inline script, so a strict content security policy
//! admits it), and the `boot` role must import the script and call its default export with no
//! argument; each role has the media
//! type of its part (page `.html`, theme `.css`, script `.js`,
//! module `.wasm`), every dice picture the roll card draws must be listed and be a PNG with a
//! readable header and size, every fixture must parse as one and be on the release allow-list
//! (`assets/playground/production_fixtures.json`, compiled in), the lobby's among them, and the
//! SRD files must make a valid ruleset. A missing, unreadable, oversized or
//! malformed manifest, a package of another profile, and a file that is missing, does not match
//! or cannot load are each their own `PackageError`: none of them is an empty allow-list.

use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use df_playground::fixture::Fixture;
use df_playground::kit::roll_card::DieArt;
use df_playground::media::is_plain_file_name;

use super::encoding::{ContentEncoding, is_compressible_extension, open_precompressed_file};
use crate::limits::{
    MAXIMUM_PACKAGE_MANIFEST_BYTES, MAXIMUM_RELEASE_PACKAGE_BYTES,
    MAXIMUM_RELEASE_PACKAGE_FILE_BYTES,
};

mod script;

/// The manifest's file name in the package directory.
pub const MANIFEST_FILE: &str = "manifest.json";
/// The file of a package container that names the version directory to serve.
pub const POINTER_FILE: &str = "current";
/// The most bytes the pointer file may have.
const MAXIMUM_POINTER_BYTES: u64 = 128;
/// The fixtures a release may carry: the release build copies exactly these, and the host serves no
/// other, whatever a manifest says.
const RELEASE_FIXTURES: &str =
    include_str!("../../../../assets/playground/production_fixtures.json");
/// The most bytes a picture may decode to.
const MAXIMUM_PICTURE_DECODED_BYTES: usize = 64 * 1024 * 1024;
/// The most a picture's width or height may be.
const MAXIMUM_PICTURE_SIDE: u32 = 16_384;
/// The profile a package must declare for the production host to serve it.
const RELEASE_PROFILE: &str = "release";
/// Where the page loads its boot module from (`df_playground::path::BOOT`).
const BOOT_PATH: &str = df_playground::path::BOOT;
/// The export `wasm-bindgen` gives the client's `#[wasm_bindgen(start)]` function, which mounts
/// the page: a module without it, or a loader that never calls it, shows a blank page.
const CLIENT_START_EXPORT: &str = "__wbindgen_start";

/// What the release package says it holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageManifest {
    /// The build profile of the client: `release` for the production host.
    pub profile: String,
    /// Which file plays each part of the page.
    pub roles: PackageRoles,
    /// The client: exactly the `script`, the `module` and the `boot` role.
    pub files: Vec<PackageFile>,
    /// The page and the stylesheet: exactly the `page` and the `theme` role.
    pub pages: Vec<PackageFile>,
    /// The dice pictures (`.png`).
    pub dice: Vec<PackageFile>,
    /// The fixtures (`.json`) a phone draws.
    pub fixtures: Vec<PackageFile>,
    /// The SRD content files (`.json`): the manifest the `srd` role names and the files it lists.
    pub srd: Vec<PackageFile>,
}

/// The file that plays each part of the page, as the build named them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageRoles {
    /// The page the phone loads at `/play`.
    pub page: String,
    /// The stylesheet the page reads at `/playground/theme.css`.
    pub theme: String,
    /// The loader `wasm-bindgen` writes, which the page imports from `/playground/pkg/`.
    pub script: String,
    /// The WebAssembly module the script fetches from its own directory.
    pub module: String,
    /// The boot module the page loads from `/playground/boot.js` (the one script of the page):
    /// it imports the loader and runs it.
    pub boot: String,
    /// The SRD manifest, which names the other SRD files by plain file name beside it.
    pub srd: String,
    /// The fixture the TV shows behind the lobby; it must be one of `fixtures`.
    pub lobby: String,
}

/// A file of the package, as the build recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageFile {
    /// The plain file name in the package directory.
    pub name: String,
    /// Its size in bytes.
    pub bytes: u64,
    /// Its SHA-256 digest, in lowercase hexadecimal.
    pub sha256: String,
}

/// A listed file whose bytes were read and checked against the manifest.
#[derive(Debug, Clone)]
pub struct VerifiedFile {
    /// The bytes that were checked: what is served. Cloning shares them.
    pub bytes: Arc<[u8]>,
    /// Their digest, which is also their entity tag.
    pub sha256: String,
    /// Optional pre-compressed Brotli sibling (`<name>.br`) from the same version directory.
    pub brotli: Option<Arc<[u8]>>,
    /// Optional pre-compressed Gzip sibling (`<name>.gz`) from the same version directory.
    pub gzip: Option<Arc<[u8]>>,
}

/// The package as the host serves it: only verified bytes, held in memory.
#[derive(Debug, Clone, Default)]
pub struct VerifiedPackage {
    /// The file that plays each part of the page.
    pub roles: PackageRoles,
    /// The client files by name.
    pub client: HashMap<String, VerifiedFile>,
    /// The page and the stylesheet by name.
    pub pages: HashMap<String, VerifiedFile>,
    /// The dice pictures by name.
    pub dice: HashMap<String, VerifiedFile>,
    /// The fixtures by name.
    pub fixtures: HashMap<String, VerifiedFile>,
    /// The SRD files by name.
    pub srd: HashMap<String, VerifiedFile>,
    /// A text that changes only when a served file does.
    pub revision: String,
}

/// Why a package cannot be served by the production host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    /// The package directory has no manifest: it was not built with
    /// `playground.sh build --release`.
    Missing,
    /// The manifest, or a listed file, could not be read.
    Unreadable(ErrorKind),
    /// The manifest is larger than `MAXIMUM_PACKAGE_MANIFEST_BYTES`.
    TooLarge,
    /// The files together are larger than `MAXIMUM_RELEASE_PACKAGE_BYTES`.
    TooBig,
    /// The manifest is not the JSON this module reads.
    Malformed(ManifestFault),
    /// The package is a build of another profile (a debug build has the demo galleries).
    NotRelease { profile: String },
    /// A listed name is not a plain file name of the kind its list takes.
    BadName { name: String },
    /// A listed file is not in the package directory.
    FileMissing { name: String },
    /// A listed file is larger than `MAXIMUM_RELEASE_PACKAGE_FILE_BYTES`, or is not the size or
    /// digest the manifest records.
    FileChanged { name: String },
    /// The page cannot load from the package: `file` names what is missing, extra or not what
    /// the page needs (see the module).
    Unloadable { file: String },
    /// The WebAssembly module `name` does not pass validation: `reason` at byte `offset`.
    InvalidModule {
        name: String,
        offset: usize,
        reason: String,
    },
    /// The picture `name` is not a PNG the page can draw: `reason`.
    InvalidPicture { name: String, reason: String },
    /// The file `name` carries development content (`marker`): a release has none.
    DevelopmentContent { name: String, marker: String },
    /// The package lists the fixture `name`, which is not on the release allow-list.
    FixtureNotAllowed { name: String },
    /// The SRD files do not make a ruleset: `reason`.
    InvalidSrd { reason: String },
    /// The fixture `name` does not read as a fixture: `reason` at `line`, `column`.
    InvalidFixture {
        name: String,
        line: usize,
        column: usize,
        reason: String,
    },
}

/// What kind of fault the manifest's JSON has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultKind {
    /// The text is not JSON.
    Syntax,
    /// The text is JSON that is not the manifest (a missing or unknown field, a wrong type).
    Data,
    /// The text ends early.
    Truncated,
    /// The text could not be read.
    Unreadable,
}

/// Why the manifest's JSON is refused, with where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFault {
    /// The kind of fault.
    pub kind: FaultKind,
    /// The line of the fault, from 1 (0 when it has none).
    pub line: usize,
    /// The column of the fault, from 1 (0 when it has none).
    pub column: usize,
    /// The reader's own words.
    pub reason: String,
}

/// The fault of a manifest `serde_json` refused.
fn manifest_fault(error: &serde_json::Error) -> ManifestFault {
    {
        let kind = match error.classify() {
            serde_json::error::Category::Io => FaultKind::Unreadable,
            serde_json::error::Category::Syntax => FaultKind::Syntax,
            serde_json::error::Category::Data => FaultKind::Data,
            serde_json::error::Category::Eof => FaultKind::Truncated,
        };
        ManifestFault {
            kind,
            line: error.line(),
            column: error.column(),
            reason: error.to_string(),
        }
    }
}

impl fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(
                formatter,
                "the client package has no {MANIFEST_FILE}: build it with \
                 `playground.sh build --release`"
            ),
            Self::Unreadable(kind) => write!(formatter, "the package cannot be read: {kind}"),
            Self::TooLarge => write!(
                formatter,
                "the package manifest is larger than {MAXIMUM_PACKAGE_MANIFEST_BYTES} bytes"
            ),
            Self::TooBig => write!(
                formatter,
                "the package is larger than {MAXIMUM_RELEASE_PACKAGE_BYTES} bytes"
            ),
            Self::Malformed(fault) => write!(
                formatter,
                "the package manifest is malformed ({:?}, line {}, column {}): {}",
                fault.kind, fault.line, fault.column, fault.reason
            ),
            Self::NotRelease { profile } => write!(
                formatter,
                "the client package is a {profile} build; this host serves only a \
                 {RELEASE_PROFILE} build"
            ),
            Self::BadName { name } => write!(formatter, "the package lists a bad name: {name}"),
            Self::FileMissing { name } => write!(formatter, "the package file {name} is missing"),
            Self::FileChanged { name } => write!(
                formatter,
                "the package file {name} is not the one the manifest records"
            ),
            Self::Unloadable { file } => {
                write!(formatter, "the page cannot load from this package: {file}")
            }
            Self::InvalidModule {
                name,
                offset,
                reason,
            } => write!(
                formatter,
                "the WebAssembly module {name} is not valid (byte {offset}): {reason}"
            ),
            Self::DevelopmentContent { name, marker } => write!(
                formatter,
                "the package file {name} carries development content ({marker})"
            ),
            Self::InvalidPicture { name, reason } => {
                write!(formatter, "the picture {name} is not a PNG: {reason}")
            }
            Self::FixtureNotAllowed { name } => write!(
                formatter,
                "the package lists the fixture {name}, which a release does not carry"
            ),
            Self::InvalidSrd { reason } => {
                write!(formatter, "the SRD files are not a ruleset: {reason}")
            }
            Self::InvalidFixture {
                name,
                line,
                column,
                reason,
            } => write!(
                formatter,
                "the fixture {name} is not a fixture (line {line}, column {column}): {reason}"
            ),
        }
    }
}

impl std::error::Error for PackageError {}

/// The version directory of the package container `container`: the directory its `current` file
/// names. The manifest and every file are read through this one path, so a release installed
/// meanwhile cannot mix two packages.
fn resolve_version(container: &Path) -> Result<PathBuf, PackageError> {
    let file = std::fs::File::open(container.join(POINTER_FILE)).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            PackageError::Missing
        } else {
            PackageError::Unreadable(error.kind())
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAXIMUM_POINTER_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| PackageError::Unreadable(error.kind()))?;
    let name = String::from_utf8_lossy(&bytes).trim().to_owned();
    if bytes.len() as u64 > MAXIMUM_POINTER_BYTES || !is_plain_file_name(&name) {
        return Err(PackageError::BadName { name });
    }
    let version = container.join(&name);
    if version.is_dir() {
        Ok(version)
    } else {
        Err(PackageError::FileMissing { name })
    }
}

/// Reads and checks the package container `container`: its version directory's manifest, then
/// every file it lists. It blocks, so callers run it off the async workers.
pub fn load_package(container: &Path) -> Result<VerifiedPackage, PackageError> {
    load_version(&resolve_version(container)?)
}

/// Reads and checks one version directory of a package container as the host does at startup:
/// `load_package` after the pointer. The release build runs it on a staged release
/// (`df-table check-package`) so nothing the host would refuse is ever promoted.
pub fn load_version(package: &Path) -> Result<VerifiedPackage, PackageError> {
    let manifest = read_manifest(package)?;
    let mut total = 0_u64;
    let mut read = |listed: &[PackageFile], extensions: &[&str]| {
        let mut files = HashMap::new();
        for entry in listed {
            let fits = extensions
                .iter()
                .any(|extension| entry.name.ends_with(&format!(".{extension}")));
            let file = read_listed(package, entry, fits)?;
            total += entry.bytes;
            if total > MAXIMUM_RELEASE_PACKAGE_BYTES {
                return Err(PackageError::TooBig);
            }
            files.insert(entry.name.clone(), file);
        }
        Ok(files)
    };
    let verified = VerifiedPackage {
        roles: manifest.roles.clone(),
        client: read(&manifest.files, &["js", "wasm"])?,
        pages: read(&manifest.pages, &["html", "css"])?,
        dice: read(&manifest.dice, &["png"])?,
        fixtures: read(&manifest.fixtures, &["json"])?,
        srd: read(&manifest.srd, &["json"])?,
        revision: revision_of(&manifest),
    };
    check_loadable(&verified)?;
    Ok(verified)
}

/// Reads the manifest of `package`.
fn read_manifest(package: &Path) -> Result<PackageManifest, PackageError> {
    let file = std::fs::File::open(package.join(MANIFEST_FILE)).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            PackageError::Missing
        } else {
            PackageError::Unreadable(error.kind())
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAXIMUM_PACKAGE_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| PackageError::Unreadable(error.kind()))?;
    if bytes.len() as u64 > MAXIMUM_PACKAGE_MANIFEST_BYTES {
        return Err(PackageError::TooLarge);
    }
    let manifest: PackageManifest = serde_json::from_slice(&bytes)
        .map_err(|error| PackageError::Malformed(manifest_fault(&error)))?;
    if manifest.profile != RELEASE_PROFILE {
        return Err(PackageError::NotRelease {
            profile: manifest.profile,
        });
    }
    Ok(manifest)
}

/// Reads the file `listed` names from `package`, at most `MAXIMUM_RELEASE_PACKAGE_FILE_BYTES`,
/// and checks its size and digest.
fn read_listed(
    package: &Path,
    listed: &PackageFile,
    kind_fits: bool,
) -> Result<VerifiedFile, PackageError> {
    let name = || listed.name.clone();
    if !is_plain_file_name(&listed.name) || !kind_fits || listed.name == MANIFEST_FILE {
        return Err(PackageError::BadName { name: name() });
    }
    let file = std::fs::File::open(package.join(&listed.name)).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            PackageError::FileMissing { name: name() }
        } else {
            PackageError::Unreadable(error.kind())
        }
    })?;
    let mut bytes = Vec::new();
    file.take(MAXIMUM_RELEASE_PACKAGE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| PackageError::Unreadable(error.kind()))?;
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let too_large = bytes.len() as u64 > MAXIMUM_RELEASE_PACKAGE_FILE_BYTES;
    if too_large || bytes.len() as u64 != listed.bytes || sha256 != listed.sha256 {
        return Err(PackageError::FileChanged { name: name() });
    }
    let (brotli, gzip) = if is_compressible_extension(&listed.name) {
        let candidate = package.join(&listed.name);
        (
            read_precompressed_sibling(package, &candidate, ContentEncoding::Brotli),
            read_precompressed_sibling(package, &candidate, ContentEncoding::Gzip),
        )
    } else {
        (None, None)
    };
    Ok(VerifiedFile {
        bytes: Arc::from(bytes),
        sha256,
        brotli,
        gzip,
    })
}

/// Reads a bounded, non-empty pre-compressed sibling (`<name>.br` or `<name>.gz`) inside `package`.
fn read_precompressed_sibling(
    package: &Path,
    candidate: &Path,
    encoding: ContentEncoding,
) -> Option<Arc<[u8]>> {
    let (file, _) = open_precompressed_file(
        package,
        candidate,
        encoding,
        MAXIMUM_RELEASE_PACKAGE_FILE_BYTES,
    )?;
    let mut bytes = Vec::new();
    file.take(MAXIMUM_RELEASE_PACKAGE_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAXIMUM_RELEASE_PACKAGE_FILE_BYTES {
        return None;
    }
    Some(Arc::from(bytes))
}

/// Checks that the page loads from the package (see the module).
fn check_loadable(package: &VerifiedPackage) -> Result<(), PackageError> {
    let unloadable = |what: &str| PackageError::Unloadable {
        file: what.to_owned(),
    };
    let roles = &package.roles;
    for (role, extension) in [
        (&roles.page, ".html"),
        (&roles.theme, ".css"),
        (&roles.script, ".js"),
        (&roles.module, ".wasm"),
        (&roles.boot, ".js"),
        (&roles.srd, ".json"),
        (&roles.lobby, ".json"),
    ] {
        if !role.ends_with(extension) {
            return Err(PackageError::BadName { name: role.clone() });
        }
    }
    for (needed, listed) in [
        (&roles.srd, &package.srd),
        (&roles.script, &package.client),
        (&roles.module, &package.client),
        (&roles.boot, &package.client),
        (&roles.page, &package.pages),
        (&roles.theme, &package.pages),
    ] {
        if !listed.contains_key(needed) {
            return Err(unloadable(&format!("{needed} is not listed")));
        }
    }
    if let Some(extra) = package
        .client
        .keys()
        .find(|name| ![&roles.script, &roles.module, &roles.boot].contains(name))
    {
        return Err(unloadable(&format!("{extra} is not a file the page loads")));
    }
    if package.pages.len() != 2 || roles.page == roles.theme {
        return Err(unloadable(
            "the page files are not exactly the page and the theme",
        ));
    }
    check_release_content(package)?;
    let script_text = String::from_utf8_lossy(&package.client[&roles.script].bytes);
    let script = script::tokenize(&script_text).map_err(|reason| {
        unloadable(&format!(
            "{} is not readable JavaScript: {reason}",
            roles.script
        ))
    })?;
    if let Some((specifier, _)) = script::specifiers(&script).first() {
        return Err(unloadable(&format!(
            "{} imports another module ({specifier:?})",
            roles.script
        )));
    }
    // What runs when the page runs the default export.
    let code = script::default_export_code(&script);
    if code.is_empty() {
        return Err(unloadable(&format!(
            "{} has no default export function for the page to run",
            roles.script
        )));
    }
    if !script::fetches(&code, &roles.module) || !script::instantiates(&code) {
        return Err(unloadable(&format!(
            "{} does not fetch and instantiate {} when the page runs it",
            roles.script, roles.module
        )));
    }
    if !script::calls_export(&code, CLIENT_START_EXPORT) {
        return Err(unloadable(&format!(
            "{} never runs the client's start ({CLIENT_START_EXPORT}) when the page runs it",
            roles.script
        )));
    }
    check_module(
        &roles.module,
        &package.client[&roles.module].bytes,
        &roles.script,
        &script,
        &code,
    )?;
    // The page runs one external module script and no inline script, so it loads under a
    // `script-src 'self'` policy; that module imports the loader and runs it.
    let page = String::from_utf8_lossy(&package.pages[&roles.page].bytes);
    if !script::page_boots(&page, BOOT_PATH) {
        return Err(unloadable(&format!(
            "{} is not exactly one module script loading {BOOT_PATH} and no inline script",
            roles.page
        )));
    }
    let boot = String::from_utf8_lossy(&package.client[&roles.boot].bytes);
    if !script::module_runs(&boot, &format!("/playground/pkg/{}", roles.script)) {
        return Err(unloadable(&format!(
            "{} does not import {} and run its default export",
            roles.boot, roles.script
        )));
    }
    for art in DieArt::ALL {
        let picture = format!("{}.png", art.key());
        if !package.dice.contains_key(&picture) {
            return Err(unloadable(&format!(
                "the die picture {picture} is not listed"
            )));
        }
    }
    for (name, file) in &package.dice {
        check_picture(name, &file.bytes)?;
    }
    check_fixtures(package)?;
    package.ruleset().map(|_| ())
}

impl VerifiedPackage {
    /// The SRD ruleset the package's `srd` files make: the manifest the `srd` role names, then each
    /// file it lists by plain file name, read from the verified bytes.
    pub fn ruleset(&self) -> Result<df_rules::srd::Ruleset, PackageError> {
        use df_rules::srd::{ContentKind, Manifest, Ruleset, SrdTexts};
        let invalid = |reason: String| PackageError::InvalidSrd { reason };
        let text = |name: &str| -> Result<String, PackageError> {
            let file = self.srd.get(name).ok_or_else(|| PackageError::Unloadable {
                file: format!("the SRD file {name} is not listed"),
            })?;
            String::from_utf8(file.bytes.to_vec())
                .map_err(|_| invalid(format!("{name} is not UTF-8")))
        };
        let manifest =
            Manifest::parse(&text(&self.roles.srd)?).map_err(|error| invalid(error.to_string()))?;
        let texts = SrdTexts {
            spells: text(manifest.file(ContentKind::Spells))?,
            classes: text(manifest.file(ContentKind::Classes))?,
            kits: text(manifest.file(ContentKind::Kits))?,
            backgrounds: text(manifest.file(ContentKind::Backgrounds))?,
            species: text(manifest.file(ContentKind::Species))?,
        };
        Ruleset::from_texts(&manifest, &texts).map_err(|error| invalid(error.to_string()))
    }
}

/// Checks that `bytes` is a PNG the page can draw by decoding it whole: every chunk's checksum,
/// the zlib stream of the image data inflated to the full image, and a width and height from 1 to
/// `MAXIMUM_PICTURE_SIDE` that the decoded image has. The decoder is the `png` crate, used here
/// only.
fn check_picture(name: &str, bytes: &[u8]) -> Result<(), PackageError> {
    let bad = |reason: String| PackageError::InvalidPicture {
        name: name.to_owned(),
        reason,
    };
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAXIMUM_PICTURE_DECODED_BYTES,
    });
    let mut reader = decoder
        .read_info()
        .map_err(|error| bad(error.to_string()))?;
    let (width, height) = {
        let header = reader.info();
        (header.width, header.height)
    };
    if !(1..=MAXIMUM_PICTURE_SIDE).contains(&width) || !(1..=MAXIMUM_PICTURE_SIDE).contains(&height)
    {
        return Err(bad("the width or the height is out of range".to_owned()));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| bad("the decoded image does not fit memory".to_owned()))?;
    let mut image = vec![0; size];
    let frame = reader
        .next_frame(&mut image)
        .map_err(|error| bad(error.to_string()))?;
    if (frame.width, frame.height) != (width, height) {
        return Err(bad("the decoded size is not the header's".to_owned()));
    }
    // The rest of the stream (the closing chunk and its checksum) is read too.
    reader.finish().map_err(|error| bad(error.to_string()))
}

/// Checks that `bytes` is a WebAssembly module a browser can compile and that `script` (the loader
/// `script_name`, tokenized; `code` is what its default export runs) is the one generated for it:
/// the module passes validation (structure, types, every function body, as the `wasmparser`
/// validator reads them), exports `CLIENT_START_EXPORT` as a function, every function it imports
/// is registered as a function under its module's name by the code the default export runs, and
/// every `wasm.<name>` the loader reads is an export of the module.
fn check_module(
    name: &str,
    bytes: &[u8],
    script_name: &str,
    script: &[script::Token],
    code: &[&[script::Token]],
) -> Result<(), PackageError> {
    let invalid = |offset: usize, reason: String| PackageError::InvalidModule {
        name: name.to_owned(),
        offset,
        reason,
    };
    wasmparser::Validator::new()
        .validate_all(bytes)
        .map_err(|error| invalid(error.offset(), error.message().to_owned()))?;
    let mut imports: Vec<(String, String)> = Vec::new();
    let mut exports: Vec<(String, wasmparser::ExternalKind)> = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        match payload.map_err(|error| invalid(error.offset(), error.message().to_owned()))? {
            wasmparser::Payload::ImportSection(reader) => {
                for import in reader.into_imports() {
                    let import = import
                        .map_err(|error| invalid(error.offset(), error.message().to_owned()))?;
                    if !matches!(import.ty, wasmparser::TypeRef::Func(_)) {
                        return Err(PackageError::Unloadable {
                            file: format!(
                                "{name} imports {} {}, which is not a function",
                                import.module, import.name
                            ),
                        });
                    }
                    imports.push((import.module.to_owned(), import.name.to_owned()));
                }
            }
            wasmparser::Payload::ExportSection(reader) => {
                for export in reader {
                    let export = export
                        .map_err(|error| invalid(error.offset(), error.message().to_owned()))?;
                    exports.push((export.name.to_owned(), export.kind));
                }
            }
            _ => {}
        }
    }
    if exports.is_empty() {
        return Err(invalid(0, "the module exports nothing".to_owned()));
    }
    if !exports.contains(&(
        CLIENT_START_EXPORT.to_owned(),
        wasmparser::ExternalKind::Func,
    )) {
        return Err(PackageError::Unloadable {
            file: format!("{name} has no start function ({CLIENT_START_EXPORT}) to mount the page"),
        });
    }
    for (module, field) in &imports {
        if !script::defined_imports(code, module).contains(field) {
            return Err(PackageError::Unloadable {
                file: format!(
                    concat!(
                        "{} does not register the function {} {}, ",
                        "which {} imports"
                    ),
                    script_name, module, field, name
                ),
            });
        }
    }
    for (used, how) in script::used_exports(script) {
        let kind = exports
            .iter()
            .find(|(exported, _)| *exported == used)
            .map(|(_, kind)| *kind);
        let fits = match (kind, how) {
            (None, _) => false,
            (Some(wasmparser::ExternalKind::Func), script::Use::Called) => true,
            (Some(wasmparser::ExternalKind::Memory), script::Use::Memory) => true,
            (Some(_), script::Use::Read) => true,
            (Some(_), _) => false,
        };
        if !fits {
            return Err(PackageError::Unloadable {
                file: format!(
                    "{script_name} uses {used} ({how:?}), which {name} does not export as that"
                ),
            });
        }
    }
    Ok(())
}

/// The text a release must not carry (`assets/playground/release_markers.json`, compiled in, and
/// read by the release build from the same file): `everywhere` in every file the host serves,
/// `page_and_theme` in the page and the stylesheet.
const RELEASE_MARKERS: &str = include_str!("../../../../assets/playground/release_markers.json");

#[derive(Deserialize)]
struct ReleaseMarkers {
    everywhere: Vec<String>,
    page_and_theme: Vec<String>,
}

/// Checks that no file of the package carries development content, whatever its digest says.
fn check_release_content(package: &VerifiedPackage) -> Result<(), PackageError> {
    let markers: ReleaseMarkers = serde_json::from_str(RELEASE_MARKERS)
        .map_err(|error| PackageError::Malformed(manifest_fault(&error)))?;
    let roles = &package.roles;
    let mut files: Vec<(&String, &VerifiedFile, bool)> = Vec::new();
    for (name, file) in &package.pages {
        files.push((name, file, *name == roles.page || *name == roles.theme));
    }
    for (name, file) in package
        .client
        .iter()
        .chain(&package.dice)
        .chain(&package.fixtures)
        .chain(&package.srd)
    {
        files.push((name, file, false));
    }
    for (name, file, page_like) in files {
        let text = String::from_utf8_lossy(&file.bytes).to_ascii_lowercase();
        let page_markers = if page_like {
            &markers.page_and_theme[..]
        } else {
            &[]
        };
        if let Some(marker) = markers
            .everywhere
            .iter()
            .chain(page_markers)
            .find(|marker| text.contains(&marker.to_ascii_lowercase()))
        {
            return Err(PackageError::DevelopmentContent {
                name: name.clone(),
                marker: marker.clone(),
            });
        }
    }
    Ok(())
}

/// Checks that every fixture reads as one and that the lobby's is listed.
fn check_fixtures(package: &VerifiedPackage) -> Result<(), PackageError> {
    let allowed: Vec<String> = serde_json::from_str(RELEASE_FIXTURES)
        .map_err(|error| PackageError::Malformed(manifest_fault(&error)))?;
    for (name, file) in &package.fixtures {
        if !allowed.contains(name) {
            return Err(PackageError::FixtureNotAllowed { name: name.clone() });
        }
        let text =
            std::str::from_utf8(&file.bytes).map_err(|error| PackageError::InvalidFixture {
                name: name.clone(),
                line: 0,
                column: error.valid_up_to(),
                reason: "the file is not UTF-8".to_owned(),
            })?;
        Fixture::parse(text).map_err(|error| PackageError::InvalidFixture {
            name: name.clone(),
            line: error.line,
            column: error.column,
            reason: error.message,
        })?;
    }
    let lobby = &package.roles.lobby;
    if package.fixtures.contains_key(lobby) {
        Ok(())
    } else {
        Err(PackageError::Unloadable {
            file: format!("the lobby fixture {lobby} is not listed"),
        })
    }
}

/// A text that changes when a listed file does, or the file that plays a part of the page.
fn revision_of(manifest: &PackageManifest) -> String {
    let digests = |roles: &[&String], lists: &[&[PackageFile]]| {
        let mut hasher = DefaultHasher::new();
        roles.hash(&mut hasher);
        for file in lists.iter().flat_map(|list| list.iter()) {
            file.name.hash(&mut hasher);
            file.sha256.hash(&mut hasher);
        }
        hasher.finish()
    };
    let roles = &manifest.roles;
    format!(
        "{:016x}.{:016x}",
        digests(
            &[&roles.page, &roles.theme, &roles.srd, &roles.lobby],
            &[
                &manifest.pages,
                &manifest.dice,
                &manifest.fixtures,
                &manifest.srd
            ]
        ),
        digests(
            &[&roles.script, &roles.module, &roles.boot],
            &[&manifest.files]
        )
    )
}

#[cfg(test)]
mod package_tests;
