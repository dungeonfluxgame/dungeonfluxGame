//! The SRD 5.2.1 content a hero is built from, read from source-pinned, id-keyed files named by a
//! manifest, and the one ruleset the process builds heroes with.
//!
//! Owns the manifest (`Manifest`: which file holds each kind of content), the texts handed in by
//! the caller (`SrdTexts`), the typed refusals (`SrdContentError`), the ruleset built from them
//! (`Ruleset`: spells, class rows, kits, backgrounds and species rows) and its installation
//! (`install`, `ruleset`). Never does: read a file (the host reads the files the manifest names
//! and hands the texts over, so this crate stays pure), derive a hero, or hold a rule's algorithm.
//! Swapping content is replacing a file or the manifest's entry for it; a file that does not
//! validate stops the host at startup with the reason (`planning/coding-style.md`, "Swappable
//! boundaries").
use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::hero::{HeroContent, HeroContentError};
use crate::listed::listed_enum;
use crate::spells::{SpellContentError, SpellFacts, read_spell_content};

listed_enum! {
    keyed
    /// A kind of content file the manifest names.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum ContentKind {
        Spells,
        Classes,
        Kits,
        Backgrounds,
        Species,
    }
}

impl ContentKind {
    /// The manifest's key for this kind of file.
    pub fn key(self) -> &'static str {
        match self {
            Self::Spells => "spells",
            Self::Classes => "classes",
            Self::Kits => "kits",
            Self::Backgrounds => "backgrounds",
            Self::Species => "species",
        }
    }
}

/// Why the ruleset's content is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SrdContentError {
    /// The manifest is not the manifest's JSON shape.
    ManifestUnreadable { detail: String },
    /// The manifest names no file for a kind.
    ManifestMissing { kind: ContentKind },
    /// The manifest names a kind this ruleset does not have.
    ManifestUnknownKind { key: String },
    /// The manifest names a file by a path rather than a plain file name.
    ManifestNotAFileName { kind: ContentKind, name: String },
    /// The files read, but together offer too little for a complete build (too few spells for a
    /// slot count, for example): what is short, in words.
    Incomplete { what: String },
    /// The five files read, but their digest is not the one the manifest pins.
    DigestMismatch { pinned: String, found: String },
    /// The manifest names an edition this rules code does not implement (`SUPPORTED_EDITION`).
    UnsupportedEdition { found: String },
    /// A content file names another source than the manifest's: the manifest would claim one
    /// edition while the file identifies another.
    SourceMismatch {
        kind: ContentKind,
        file: String,
        manifest: String,
    },
    /// The spell file is refused.
    Spells(SpellContentError),
    /// A class, kit, background or species file is refused.
    Hero(HeroContentError),
}

impl std::fmt::Display for SrdContentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ManifestUnreadable { detail } => {
                write!(formatter, "the SRD manifest is not readable: {detail}")
            }
            Self::ManifestMissing { kind } => {
                write!(formatter, "the SRD manifest names no {} file", kind.key())
            }
            Self::ManifestUnknownKind { key } => {
                write!(
                    formatter,
                    "the SRD manifest names the unknown kind \"{key}\""
                )
            }
            Self::ManifestNotAFileName { kind, name } => write!(
                formatter,
                "the SRD manifest names the {} file \"{name}\", which is not a plain file name",
                kind.key()
            ),
            Self::Incomplete { what } => {
                write!(
                    formatter,
                    "the SRD content cannot make a complete build: {what}"
                )
            }
            Self::DigestMismatch { pinned, found } => write!(
                formatter,
                "the content files digest to {found}, not the {pinned} the manifest pins"
            ),
            Self::UnsupportedEdition { found } => write!(
                formatter,
                "the manifest names the edition \"{found}\", \
                        but these rules implement {SUPPORTED_EDITION}"
            ),
            Self::SourceMismatch {
                kind,
                file,
                manifest,
            } => write!(
                formatter,
                "the {} file names the source \"{file}\", not the manifest's \"{manifest}\"",
                kind.key()
            ),
            Self::Spells(error) => error.fmt(formatter),
            Self::Hero(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SrdContentError {}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestFile {
    content: String,
    source: String,
    revision: u32,
    /// The pinned digest of the five content files (`files_digest`), 16 hex digits.
    content_digest: String,
    files: BTreeMap<String, String>,
}

/// Which content a manifest vouches for: what it is, the source it is taken from and its revision.
/// A catalog whose identity differs from the one a saved build was derived under has changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// What the manifest holds (`srd-manifest`).
    pub content: String,
    /// The pinned source the content is taken from (the SRD edition and its file).
    pub source: String,
    /// The manifest's revision, raised when the content changes.
    pub revision: u32,
    /// The pinned digest of the five content files, verified at load: a changed file is another
    /// catalog until its manifest is re-pinned.
    pub content_digest: String,
}

/// The manifest: the file that holds each kind of SRD content, by plain file name beside the
/// manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    files: BTreeMap<ContentKind, String>,
    identity: Identity,
}

impl Manifest {
    /// Reads a manifest, refusing a missing or unknown kind and any name that is a path.
    pub fn parse(json: &str) -> Result<Self, SrdContentError> {
        let file: ManifestFile =
            serde_json::from_str(json).map_err(|error| SrdContentError::ManifestUnreadable {
                detail: error.to_string(),
            })?;
        let mut files = BTreeMap::new();
        for (key, name) in file.files {
            let kind =
                ContentKind::from_key(&key).ok_or(SrdContentError::ManifestUnknownKind { key })?;
            if name.is_empty() || name.contains(['/', '\\']) || name == ".." || name == "." {
                return Err(SrdContentError::ManifestNotAFileName { kind, name });
            }
            files.insert(kind, name);
        }
        for kind in ContentKind::ALL {
            if !files.contains_key(kind) {
                return Err(SrdContentError::ManifestMissing { kind: *kind });
            }
        }
        if file.source.trim().is_empty() || file.content.trim().is_empty() {
            return Err(SrdContentError::ManifestUnreadable {
                detail: "the manifest names no content or source".to_owned(),
            });
        }
        Ok(Self {
            files,
            identity: Identity {
                content: file.content,
                source: file.source,
                revision: file.revision,
                content_digest: file.content_digest,
            },
        })
    }

    /// The content, source and revision the manifest gives.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The file name the manifest gives `kind`.
    pub fn file(&self, kind: ContentKind) -> &str {
        self.files.get(&kind).map_or("", String::as_str)
    }
}

/// The text of each content file, as the caller read them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrdTexts {
    /// The text of the spell file (`spells`).
    pub spells: String,
    /// The text of the class rows file (`classes`).
    pub classes: String,
    /// The text of the starting equipment file (`kits`).
    pub kits: String,
    /// The text of the background rows file (`backgrounds`).
    pub backgrounds: String,
    /// The text of the species rows file (`species`).
    pub species: String,
}

/// The revision of the rules code that reads the catalog (what a pick means, how a sheet is
/// derived). Raised when a change of code would derive an old build differently; it is part of the
/// catalog identity, so a saved build is derived again, not trusted, under another revision.
pub const MECHANICS_REVISION: u32 = 1;

/// The edition of the rules the code implements: a catalog of another edition is refused even when
/// every file agrees with its manifest.
pub const SUPPORTED_EDITION: &str = "SRD 5.2.1";

/// The spells the rules grant by id (an Invocation's, a lineage's, a class's always prepared): the
/// catalog must hold them, or a grant would silently vanish.
const GRANTED_SPELLS: [&str; 4] = [
    "mage-armor",
    "find-familiar",
    "speak-with-animals",
    "hunters-mark",
];

/// The identity of the catalog a ruleset was read from: the manifest's, and a digest of every
/// file's text, so a file edited without a revision bump still reads as changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIdentity {
    pub manifest: Identity,
    /// FNV-1a over the manifest's content, source and revision and the five files' texts, in the
    /// manifest's kind order.
    pub digest: u64,
}

impl std::fmt::Display for CatalogIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} r{} ({}) m{MECHANICS_REVISION} #{:016x}",
            self.manifest.content, self.manifest.revision, self.manifest.source, self.digest
        )
    }
}

/// FNV-1a over the five content files' bytes (each followed by a zero), in the manifest's kind
/// order: the digest a manifest pins. It detects an edited file; it is not a cryptographic seal.
pub fn files_digest(texts: &SrdTexts) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for text in [
        &texts.spells,
        &texts.classes,
        &texts.kits,
        &texts.backgrounds,
        &texts.species,
    ] {
        for byte in text.bytes().chain(std::iter::once(0)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn digest_of(manifest: &Manifest, texts: &SrdTexts) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let identity = manifest.identity();
    let revision = format!("{}/{MECHANICS_REVISION}", identity.revision);
    for text in [
        &identity.content,
        &identity.source,
        &revision,
        &texts.spells,
        &texts.classes,
        &texts.kits,
        &texts.backgrounds,
        &texts.species,
    ] {
        for byte in text.bytes().chain(std::iter::once(0)) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// The SRD content the rules read: spells and the hero rows, checked together.
#[derive(Debug)]
pub struct Ruleset {
    identity: CatalogIdentity,
    spells: Vec<SpellFacts>,
    hero: HeroContent,
}

impl Ruleset {
    /// Reads every file's text and checks the files against one another (a class's always
    /// prepared spell and a lineage's cantrip must be spells the catalog holds), refusing the
    /// whole ruleset at the first malformed row.
    pub fn from_texts(manifest: &Manifest, texts: &SrdTexts) -> Result<Self, SrdContentError> {
        check_sources(manifest, texts)?;
        let spells = read_spell_content(&texts.spells).map_err(SrdContentError::Spells)?;
        let hero = HeroContent::read(texts, &spells).map_err(SrdContentError::Hero)?;
        check_complete(&spells, &hero)?;
        let found = format!("{:016x}", files_digest(texts));
        if found != manifest.identity().content_digest {
            return Err(SrdContentError::DigestMismatch {
                pinned: manifest.identity().content_digest.clone(),
                found,
            });
        }
        Ok(Self {
            identity: CatalogIdentity {
                manifest: manifest.identity().clone(),
                digest: digest_of(manifest, texts),
            },
            spells,
            hero,
        })
    }

    /// Which catalog this ruleset was read from.
    pub fn identity(&self) -> &CatalogIdentity {
        &self.identity
    }

    pub(crate) fn spells(&self) -> &[SpellFacts] {
        &self.spells
    }

    pub(crate) fn hero(&self) -> &HeroContent {
        &self.hero
    }
}

/// Checks that the catalog supplies what a complete build asks for: for every caster enough
/// cantrips and level 1 spells of its list to fill its slots, three cantrips and two level 1
/// Rituals for a Pact of the Tome, and two cantrips and a level 1 spell on each Magic Initiate
/// list.
fn check_complete(spells: &[SpellFacts], hero: &HeroContent) -> Result<(), SrdContentError> {
    use crate::hero::{HeroClass, SPELLBOOK_SPELLS};
    let short = |what: String| Err(SrdContentError::Incomplete { what });
    for id in GRANTED_SPELLS {
        if !spells.iter().any(|spell| spell.id == id) {
            return short(format!("the spell {id}, which the rules grant, is missing"));
        }
    }
    // The classes that cast at level 1 (SRD pp. 28-82): a file that drops the casting row of one
    // would leave it a non-caster.
    let casters = [
        HeroClass::Bard,
        HeroClass::Cleric,
        HeroClass::Druid,
        HeroClass::Paladin,
        HeroClass::Ranger,
        HeroClass::Sorcerer,
        HeroClass::Warlock,
        HeroClass::Wizard,
    ];
    for class in HeroClass::ALL {
        if casters.contains(class) != hero.class(*class).casting.is_some() {
            return short(format!("{} must (not) have a casting row", class.key()));
        }
    }
    // Only spells creation can offer count: a spell the class always has prepared is not a pick.
    let count = |class: HeroClass, level: u8| {
        let always = hero
            .class(class)
            .casting
            .map_or(&[][..], |casting| casting.always_prepared);
        spells
            .iter()
            .filter(|spell| {
                spell.level == level
                    && spell.classes.contains(&class)
                    && !always.contains(&spell.id)
            })
            .count()
    };
    for class in HeroClass::ALL {
        let Some(casting) = hero.class(*class).casting else {
            continue;
        };
        let order = usize::from(matches!(class, HeroClass::Cleric | HeroClass::Druid));
        let cantrips = usize::from(casting.cantrips) + order;
        if count(*class, 0) < cantrips {
            return short(format!("{} needs {cantrips} cantrips", class.key()));
        }
        let level_one = if casting.spellbook {
            SPELLBOOK_SPELLS
        } else {
            usize::from(casting.prepared)
        };
        if count(*class, 1) < level_one {
            return short(format!("{} needs {level_one} level 1 spells", class.key()));
        }
    }
    // A Warlock's Book of Shadows takes three cantrips and two Rituals the Warlock does not have,
    // so its own list must hold its picks and still leave a Tome choice from the list possible.
    if let Some(casting) = hero.class(HeroClass::Warlock).casting {
        if count(HeroClass::Warlock, 0) < usize::from(casting.cantrips) + 3 {
            return short("warlock needs three cantrips beyond its own for a Book".to_owned());
        }
        if count(HeroClass::Warlock, 1) < usize::from(casting.prepared) + 2 {
            return short("warlock needs two level 1 spells beyond its own for a Book".to_owned());
        }
    }
    let cantrips = spells.iter().filter(|spell| spell.level == 0).count();
    let rituals = spells
        .iter()
        .filter(|spell| spell.level == 1 && spell.ritual)
        .count();
    // The Book of Shadows holds spells the Warlock does not already have (SRD p. 73): beyond the
    // most a Warlock has of its own (its picks, two Magic Initiates' spells, a lineage's).
    let own_cantrips = 2 + 4 + 1;
    let own_rituals = 2 + 2 + 1;
    if cantrips < 3 + own_cantrips || rituals < 2 + own_rituals {
        return short(format!(
            "a Book of Shadows needs three cantrips beyond {own_cantrips} \
                        and two level 1                 Rituals beyond {own_rituals} \
                        the Warlock may already have"
        ));
    }
    for class in [HeroClass::Cleric, HeroClass::Druid, HeroClass::Wizard] {
        if count(class, 0) < 2 || count(class, 1) < 1 {
            return short(format!(
                "Magic Initiate ({}) needs two cantrips and a level 1 spell",
                class.key()
            ));
        }
    }
    Ok(())
}

/// Checks that every content file names the edition the manifest names: the text of its `source`
/// begins with the manifest's source up to its first parenthesis (`SRD 5.2.1`).
fn check_sources(manifest: &Manifest, texts: &SrdTexts) -> Result<(), SrdContentError> {
    let edition = manifest
        .identity()
        .source
        .split(" (")
        .next()
        .unwrap_or_default()
        .to_owned();
    if edition != SUPPORTED_EDITION {
        return Err(SrdContentError::UnsupportedEdition { found: edition });
    }
    for (kind, text) in [
        (ContentKind::Spells, &texts.spells),
        (ContentKind::Classes, &texts.classes),
        (ContentKind::Kits, &texts.kits),
        (ContentKind::Backgrounds, &texts.backgrounds),
        (ContentKind::Species, &texts.species),
    ] {
        // An unreadable file is the file's own refusal, made when it is read.
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            continue;
        };
        let Some(file) = value.get("source").and_then(serde_json::Value::as_str) else {
            continue;
        };
        // The same edition, not one that only begins with its label (`SRD 5.2.10`).
        let same = file == edition || file.starts_with(&format!("{edition} "));
        if !same {
            return Err(SrdContentError::SourceMismatch {
                kind,
                file: file.to_owned(),
                manifest: edition,
            });
        }
    }
    Ok(())
}

static RULESET: OnceLock<Ruleset> = OnceLock::new();

/// The ruleset was already installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyInstalled;

impl std::fmt::Display for AlreadyInstalled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the SRD ruleset is already installed in this process")
    }
}

impl std::error::Error for AlreadyInstalled {}

/// Installs the ruleset the process builds heroes with. The host does this once at startup, with
/// content it has read and validated.
pub fn install(ruleset: Ruleset) -> Result<(), AlreadyInstalled> {
    RULESET.set(ruleset).map_err(|_| AlreadyInstalled)
}

/// The installed ruleset. Under test (and with the `fixtures` feature) the bundled fixture is
/// installed when nothing was; otherwise reaching it before `install` is a startup-order defect
/// and stops the process with the reason.
pub fn ruleset() -> &'static Ruleset {
    #[cfg(any(test, feature = "fixtures"))]
    return RULESET.get_or_init(|| {
        match Ruleset::from_texts(&fixture::manifest(), &fixture::texts()) {
            Ok(ruleset) => ruleset,
            Err(error) => panic!("the bundled SRD fixture is invalid: {error}"),
        }
    });
    #[cfg(not(any(test, feature = "fixtures")))]
    RULESET
        .get()
        .expect("the SRD ruleset must be installed at startup")
}

/// The repository's SRD content files, built in for tests and fakes: the same files the host
/// reads at startup.
#[cfg(any(test, feature = "fixtures"))]
pub mod fixture {
    use super::{Manifest, SrdTexts};

    /// The bundled manifest's text.
    pub const MANIFEST: &str = include_str!("../../../content/srd-5.2.1/manifest.json");
    /// The bundled spell file's text.
    pub const SPELLS: &str = include_str!("../../../content/srd-5.2.1/spells.json");
    /// The bundled class file's text.
    pub const CLASSES: &str = include_str!("../../../content/srd-5.2.1/classes.json");
    /// The bundled kit file's text.
    pub const KITS: &str = include_str!("../../../content/srd-5.2.1/kits.json");
    /// The bundled background file's text.
    pub const BACKGROUNDS: &str = include_str!("../../../content/srd-5.2.1/backgrounds.json");
    /// The bundled species file's text.
    pub const SPECIES: &str = include_str!("../../../content/srd-5.2.1/species.json");

    /// The bundled texts, as the manifest would have them read.
    pub fn texts() -> SrdTexts {
        SrdTexts {
            spells: SPELLS.to_owned(),
            classes: CLASSES.to_owned(),
            kits: KITS.to_owned(),
            backgrounds: BACKGROUNDS.to_owned(),
            species: SPECIES.to_owned(),
        }
    }

    /// The bundled manifest.
    pub fn manifest() -> Manifest {
        match Manifest::parse(MANIFEST) {
            Ok(manifest) => manifest,
            Err(error) => panic!("the bundled SRD manifest is invalid: {error}"),
        }
    }
}
