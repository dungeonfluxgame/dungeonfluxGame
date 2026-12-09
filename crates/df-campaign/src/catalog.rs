//! The adventure catalog: the adventures the hosted service offers, one validated entry for each
//! adventure `df-table-host` can run (`planning/pre-combat-play.md`, `planning/in-host-runner.md`
//! section 2.8). The file is found through configuration (`DF_ADVENTURE_CATALOG`) and parsed once
//! at startup; a file that does not validate is a typed [`CatalogError`], never a per-request
//! refusal.
//! An entry names its picture and its pack by id, and the file's own `pictures` and `packs`
//! manifests say where each id is, so adding or swapping an adventure changes the file, not code.
//! Drafts, settings and Play now are checked against it, so a campaign never names an adventure the
//! table host cannot run.

use serde_json::{Map, Value};

use crate::{errors::Refusal, records::ContentRating};

/// The schema name the catalog file must carry.
pub const SCHEMA: &str = "dungeonflux.adventures/1";

/// Where the account app bundle publishes the adventure pictures, relative to the bundle root. The
/// bundle build, the startup check and the picture URLs all derive from this one value.
pub const PUBLISHED_PICTURE_DIRECTORY: &str = "assets/adventures";

/// The largest picture file the portal serves (`df-portal` static files refuse larger ones); a
/// catalog whose published picture is larger is refused at startup.
pub const MAXIMUM_PICTURE_BYTES: u64 = 8 * 1024 * 1024;

/// Whether `path` is a regular WebP file the browser can show: at most [`MAXIMUM_PICTURE_BYTES`]
/// and decodable as a whole image (not just a plausible header) of non-zero size. The decoder is
/// private to this function; no image type leaves it.
fn is_servable_webp(path: &std::path::Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MAXIMUM_PICTURE_BYTES {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)
        .is_ok_and(|picture| picture.width() > 0 && picture.height() > 0)
}

/// A 1 by 1 lossless WebP that decodes, the smallest picture the startup check accepts; fixtures
/// that stand in for card pictures write it.
pub const PLACEHOLDER_WEBP: [u8; 34] = [
    82, 73, 70, 70, 26, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 76, 14, 0, 0, 0, 47, 0, 0, 0, 0, 7,
    16, 17, 253, 15, 68, 68, 255, 3,
];

/// The inclusive number of seats an adventure plays with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatRange {
    /// The fewest seats the adventure plays with (at least 1).
    pub minimum: u32,
    /// The most seats the adventure plays with (at most 64).
    pub maximum: u32,
}

impl SeatRange {
    /// Whether `seats` is within the range.
    pub fn contains(self, seats: u32) -> bool {
        (self.minimum..=self.maximum).contains(&seats)
    }
}

/// The pack the table host loads to run an adventure: the pack's id and the location the catalog's
/// `packs` manifest gives it (today its beats file; `planning/in-host-runner.md` 2.8 moves a pack
/// to `{beats, assets}`, and then only the manifest entry changes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRef {
    /// The pack's id in the catalog's `packs` manifest.
    pub id: String,
    /// The location the manifest gives the pack (a repository-relative path to its beats file).
    pub beats: String,
}

/// One adventure a host can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adventure {
    /// Lowercase letters, digits and hyphens; what a campaign stores as its adventure.
    pub id: String,
    /// The adventure's name on its card and in the lobby.
    pub title: String,
    /// One or two sentences for the card.
    pub pitch: String,
    /// The picture's id in the catalog's `pictures` manifest.
    pub picture: String,
    /// Where the manifest keeps the picture file; the account app build copies it to
    /// [`Adventure::picture_file`].
    pub picture_source: String,
    /// The seat range the adventure plays with.
    pub seats: SeatRange,
    /// The content ratings the adventure allows; always includes Mature.
    pub ratings: Vec<ContentRating>,
    /// The pack the table host loads to run it.
    pub pack: PackRef,
}

impl Adventure {
    /// The name the account app bundle publishes the picture under, inside
    /// [`PUBLISHED_PICTURE_DIRECTORY`]: its id and the source's extension.
    pub fn picture_file(&self) -> String {
        let extension = self.picture_source.rsplit('.').next().unwrap_or_default();
        format!("{}.{extension}", self.picture)
    }
}

/// Why a catalog file was refused. Entries are named by position in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// The text is not a JSON object, or the file could not be read.
    Unreadable,
    /// The `schema` is missing or not [`SCHEMA`].
    UnknownSchema,
    /// The file has no adventure.
    Empty,
    /// A key of the file (`entry` is `None`) or of an entry that this version does not know.
    UnknownKey { entry: Option<usize> },
    /// A `pictures` or `packs` manifest that is missing, mistyped or has a bad id or path.
    Manifest(&'static str),
    /// A missing, mistyped or out-of-range field of the entry at `entry`; a `picture` or `pack` the
    /// manifest does not list is `picture` or `pack` here.
    Invalid { entry: usize, field: &'static str },
    /// Two entries share an id.
    DuplicateId(String),
    /// Not exactly one entry is the default; the count found.
    DefaultCount(usize),
    /// The adventure needs more seats than the service allows a table, so Play now could never
    /// start it.
    Unplayable(String),
    /// A picture the `pictures` manifest names is not at its path under the asset root.
    MissingAsset(String),
}

impl std::fmt::Display for CatalogError {
    /// Names the problem and where it is (an entry number or a file name from the catalog), never
    /// a host path.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable => formatter.write_str("the catalog file is unreadable"),
            Self::UnknownSchema => formatter.write_str("the catalog schema is not recognised"),
            Self::Empty => formatter.write_str("the catalog lists no adventure"),
            Self::UnknownKey { entry: None } => {
                formatter.write_str("the catalog has an unknown key")
            }
            Self::UnknownKey { entry: Some(entry) } => {
                write!(formatter, "adventure {entry} has an unknown key")
            }
            Self::Manifest(name) => write!(formatter, "the {name} manifest is invalid"),
            Self::Invalid { entry, field } => {
                write!(formatter, "adventure {entry} has an invalid {field}")
            }
            Self::DuplicateId(id) => write!(formatter, "adventure id {id} is listed twice"),
            Self::DefaultCount(count) => {
                write!(formatter, "{count} adventures are the default, not one")
            }
            Self::Unplayable(id) => {
                write!(
                    formatter,
                    "adventure {id} needs more seats than a table allows"
                )
            }
            Self::MissingAsset(file) => {
                write!(formatter, "picture {file} is missing or does not decode")
            }
        }
    }
}

impl std::error::Error for CatalogError {}

/// The validated catalog: at least one adventure, unique ids, exactly one default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdventureCatalog {
    adventures: Vec<Adventure>,
    default: usize,
}

impl AdventureCatalog {
    /// Reads and validates the catalog file at `path` (the configured `DF_ADVENTURE_CATALOG`).
    pub fn load(path: &std::path::Path) -> Result<Self, CatalogError> {
        Self::parse(&std::fs::read_to_string(path).map_err(|_| CatalogError::Unreadable)?)
    }

    /// Parses and validates the JSON text of a catalog file.
    pub fn parse(text: &str) -> Result<Self, CatalogError> {
        let Ok(Value::Object(file)) = serde_json::from_str::<Value>(text) else {
            return Err(CatalogError::Unreadable);
        };
        if file
            .keys()
            .any(|key| !["schema", "pictures", "packs", "adventures"].contains(&key.as_str()))
        {
            return Err(CatalogError::UnknownKey { entry: None });
        }
        if file.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
            return Err(CatalogError::UnknownSchema);
        }
        let pictures = manifest(&file, "pictures", ".webp")?;
        let packs = manifest(&file, "packs", ".beats")?;
        let entries = file
            .get("adventures")
            .and_then(Value::as_array)
            .filter(|entries| !entries.is_empty())
            .ok_or(CatalogError::Empty)?;
        let mut adventures: Vec<Adventure> = Vec::with_capacity(entries.len());
        let mut defaults = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let (adventure, is_default) = entry_of(index, entry, &pictures, &packs)?;
            if adventures.iter().any(|seen| seen.id == adventure.id) {
                return Err(CatalogError::DuplicateId(adventure.id));
            }
            if is_default {
                defaults.push(index);
            }
            adventures.push(adventure);
        }
        match defaults.as_slice() {
            [default] => Ok(Self {
                adventures,
                default: *default,
            }),
            other => Err(CatalogError::DefaultCount(other.len())),
        }
    }

    /// Refuses a catalog the service could not play: every adventure's whole seat range must fit
    /// within `maximum_seats`, so no card advertises a table the service would refuse to create.
    pub fn ensure_playable(&self, maximum_seats: u32) -> Result<(), CatalogError> {
        match self
            .adventures
            .iter()
            .find(|adventure| adventure.seats.maximum > maximum_seats)
        {
            Some(adventure) => Err(CatalogError::Unplayable(adventure.id.clone())),
            None => Ok(()),
        }
    }

    /// Refuses a catalog whose pictures are not published in the bundle the portal serves: each
    /// must be a file at `<bundle>/<PUBLISHED_PICTURE_DIRECTORY>/<picture file>`.
    pub fn check_published(&self, bundle: &std::path::Path) -> Result<(), CatalogError> {
        let directory = bundle.join(PUBLISHED_PICTURE_DIRECTORY);
        match self
            .adventures
            .iter()
            .find(|adventure| !is_servable_webp(&directory.join(adventure.picture_file())))
        {
            Some(adventure) => Err(CatalogError::MissingAsset(adventure.picture_file())),
            None => Ok(()),
        }
    }

    /// Refuses a catalog whose pictures are not files under `root` (the paths the manifest gives
    /// are relative to it). The first missing path is named.
    pub fn check_pictures(&self, root: &std::path::Path) -> Result<(), CatalogError> {
        match self
            .adventures
            .iter()
            .find(|adventure| !is_servable_webp(&root.join(&adventure.picture_source)))
        {
            Some(adventure) => Err(CatalogError::MissingAsset(adventure.picture_source.clone())),
            None => Ok(()),
        }
    }

    /// Every adventure, in file order.
    pub fn adventures(&self) -> &[Adventure] {
        &self.adventures
    }

    /// The adventure with `id`, if the catalog has it.
    pub fn get(&self, id: &str) -> Option<&Adventure> {
        self.adventures.iter().find(|adventure| adventure.id == id)
    }

    /// The adventure Play now starts when the host chose none.
    pub fn default_adventure(&self) -> &Adventure {
        &self.adventures[self.default]
    }

    /// The adventure a campaign may be created or saved with: it is in the catalog, the rating is
    /// Mature (hosted play stays Mature, the owner's decision in `planning/pre-combat-play.md`) and
    /// it plays with that many seats. Anything else is `InvalidInput`.
    pub fn admit(
        &self,
        id: &str,
        rating: ContentRating,
        seats: u32,
    ) -> Result<&Adventure, Refusal> {
        self.get(id)
            .filter(|adventure| {
                rating == ContentRating::Mature
                    && adventure.ratings.contains(&rating)
                    && adventure.seats.contains(seats)
            })
            .ok_or(Refusal::InvalidInput)
    }
}

/// A manifest: ids (slugs) to repository-relative paths ending in `suffix`.
fn manifest(
    file: &Map<String, Value>,
    name: &'static str,
    suffix: &str,
) -> Result<std::collections::BTreeMap<String, String>, CatalogError> {
    let Some(Value::Object(entries)) = file.get(name) else {
        return Err(CatalogError::Manifest(name));
    };
    entries
        .iter()
        .map(|(id, path)| match path.as_str() {
            Some(path) if is_slug(id) && is_repository_path(path, suffix) => {
                Ok((id.clone(), path.to_owned()))
            }
            _ => Err(CatalogError::Manifest(name)),
        })
        .collect()
}

fn entry_of(
    index: usize,
    entry: &Value,
    pictures: &std::collections::BTreeMap<String, String>,
    packs: &std::collections::BTreeMap<String, String>,
) -> Result<(Adventure, bool), CatalogError> {
    let invalid = |field| CatalogError::Invalid {
        entry: index,
        field,
    };
    let Value::Object(entry) = entry else {
        return Err(invalid("entry"));
    };
    const KEYS: [&str; 8] = [
        "id", "title", "pitch", "picture", "seats", "ratings", "default", "pack",
    ];
    if entry.keys().any(|key| !KEYS.contains(&key.as_str())) {
        return Err(CatalogError::UnknownKey { entry: Some(index) });
    }
    let text = |field: &'static str, limit: usize| {
        entry
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty() && text.chars().count() <= limit)
            .map(str::to_owned)
            .ok_or(invalid(field))
    };
    let id = text("id", 40)?;
    if !is_slug(&id) {
        return Err(invalid("id"));
    }
    let picture = text("picture", 40)?;
    let picture_source = pictures.get(&picture).ok_or(invalid("picture"))?.clone();
    let seats = entry
        .get("seats")
        .and_then(Value::as_object)
        .and_then(seat_range)
        .ok_or(invalid("seats"))?;
    let ratings = entry
        .get("ratings")
        .and_then(Value::as_array)
        .and_then(|values| values.iter().map(rating_of).collect::<Option<Vec<_>>>())
        .filter(|ratings| ratings.contains(&ContentRating::Mature))
        .ok_or(invalid("ratings"))?;
    let pack_id = text("pack", 40)?;
    let pack = PackRef {
        beats: packs.get(&pack_id).ok_or(invalid("pack"))?.clone(),
        id: pack_id,
    };
    let is_default = entry
        .get("default")
        .and_then(Value::as_bool)
        .ok_or(invalid("default"))?;
    Ok((
        Adventure {
            id,
            title: text("title", 80)?,
            pitch: text("pitch", 300)?,
            picture,
            picture_source,
            seats,
            ratings,
            pack,
        },
        is_default,
    ))
}

fn seat_range(seats: &Map<String, Value>) -> Option<SeatRange> {
    if seats.len() != 2 {
        return None;
    }
    let read = |key: &str| seats.get(key)?.as_u64().and_then(|n| u32::try_from(n).ok());
    let (minimum, maximum) = (read("min")?, read("max")?);
    (1 <= minimum && minimum <= maximum && maximum <= 64).then_some(SeatRange { minimum, maximum })
}

fn rating_of(value: &Value) -> Option<ContentRating> {
    match value.as_str()? {
        "gentle" => Some(ContentRating::Gentle),
        "standard" => Some(ContentRating::Standard),
        "mature" => Some(ContentRating::Mature),
        _ => None,
    }
}

fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !text.starts_with('-')
        && !text.ends_with('-')
}

/// A relative, forward-slash path with no empty, `.` or `..` segment.
fn is_repository_path(path: &str, suffix: &str) -> bool {
    path.ends_with(suffix)
        && !path.contains('\\')
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, default: bool) -> String {
        format!(
            concat!(
                r#"{{"id":"{id}","title":"T","pitch":"P","picture":"pic","#,
                r#""seats":{{"min":1,"max":2}},"ratings":["mature","standard"],"#,
                r#""default":{default},"pack":"pk"}}"#
            ),
            id = id,
            default = default
        )
    }

    fn file(entries: &[String]) -> String {
        format!(
            concat!(
                r#"{{"schema":"{}","pictures":{{"pic":"assets/a.webp"}},"#,
                r#""packs":{{"pk":"x/p.beats"}},"adventures":[{}]}}"#
            ),
            SCHEMA,
            entries.join(",")
        )
    }

    #[test]
    fn the_product_catalog_validates_and_lists_the_four_launch_adventures() {
        let catalog = crate::fakes::product_catalog();
        let ids: Vec<_> = catalog
            .adventures()
            .iter()
            .map(|adventure| adventure.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["explore", "story-quests", "town-to-tomb", "painters-day"]
        );
        assert_eq!(catalog.default_adventure().id, "explore");
    }

    #[test]
    fn every_product_picture_and_pack_file_exists_in_the_repository() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for adventure in crate::fakes::product_catalog().adventures() {
            assert!(is_servable_webp(&root.join(&adventure.picture_source)));
            assert!(root.join(&adventure.pack.beats).is_file());
        }
    }

    #[test]
    fn a_picture_is_published_under_its_id_and_the_sources_extension() {
        let catalog = AdventureCatalog::parse(&file(&[entry("a", true)])).unwrap();
        let adventure = catalog.get("a").unwrap();
        assert_eq!(adventure.picture_file(), "pic.webp");
        assert_eq!(adventure.pack.beats, "x/p.beats");
    }

    #[test]
    fn only_a_picture_that_decodes_is_servable() {
        let directory = std::env::temp_dir().join(format!("df-webp-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let check = |name: &str, bytes: &[u8]| {
            let path = directory.join(name);
            std::fs::write(&path, bytes).unwrap();
            is_servable_webp(&path)
        };
        assert!(check("placeholder.webp", &PLACEHOLDER_WEBP));
        // A header with no image data is refused: a VP8X canvas alone, and a VP8L header whose
        // compressed data is missing.
        let canvas = b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x7f\x02\0\xdf\x01\0";
        assert!(!check("canvas.webp", canvas));
        let mut hollow = PLACEHOLDER_WEBP[..26].to_vec();
        hollow[4] = 18;
        hollow[16] = 5;
        assert!(!check("hollow.webp", &hollow));
        // Truncated, and not a WebP at all.
        assert!(!check("truncated.webp", &PLACEHOLDER_WEBP[..30]));
        assert!(!check("text.webp", b"RIFF"));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_catalog_whose_seat_range_exceeds_the_service_is_refused() {
        let catalog = AdventureCatalog::parse(&file(&[entry("a", true)])).unwrap();
        assert_eq!(catalog.ensure_playable(2), Ok(()));
        assert_eq!(
            catalog.ensure_playable(1),
            Err(CatalogError::Unplayable("a".to_owned()))
        );
    }

    #[test]
    fn a_bundle_missing_a_published_picture_is_refused_at_startup() {
        let catalog = crate::fakes::product_catalog();
        let bundle = std::env::temp_dir().join(format!("df-catalog-bundle-{}", std::process::id()));
        let directory = bundle.join(PUBLISHED_PICTURE_DIRECTORY);
        std::fs::create_dir_all(&directory).unwrap();
        assert!(matches!(
            catalog.check_published(&bundle),
            Err(CatalogError::MissingAsset(_))
        ));
        for adventure in catalog.adventures() {
            std::fs::write(directory.join(adventure.picture_file()), b"x").unwrap();
        }
        // A file that is not a WebP picture is refused too, and so is a bare header or a truncated
        // picture.
        assert!(matches!(
            catalog.check_published(&bundle),
            Err(CatalogError::MissingAsset(_))
        ));
        for adventure in catalog.adventures() {
            std::fs::write(directory.join(adventure.picture_file()), PLACEHOLDER_WEBP).unwrap();
        }
        assert_eq!(catalog.check_published(&bundle), Ok(()));
        std::fs::remove_dir_all(&bundle).unwrap();
    }

    #[test]
    fn admit_checks_the_catalog_the_rating_and_the_seats() {
        let catalog = AdventureCatalog::parse(&file(&[entry("a", true)])).unwrap();
        assert!(catalog.admit("a", ContentRating::Mature, 2).is_ok());
        for refused in [
            catalog.admit("b", ContentRating::Mature, 1),
            // Hosted play stays Mature: Standard is refused even where the file lists it.
            catalog.admit("a", ContentRating::Standard, 1),
            catalog.admit("a", ContentRating::Mature, 3),
            catalog.admit("a", ContentRating::Mature, 0),
        ] {
            assert_eq!(refused, Err(Refusal::InvalidInput));
        }
    }

    #[test]
    fn a_bad_file_is_a_typed_error() {
        let parse = |text: &str| AdventureCatalog::parse(text).unwrap_err();
        let invalid = |field| CatalogError::Invalid { entry: 0, field };
        assert_eq!(parse("nope"), CatalogError::Unreadable);
        assert_eq!(
            parse(r#"{"schema":"x","adventures":[]}"#),
            CatalogError::UnknownSchema
        );
        assert_eq!(parse(&file(&[])), CatalogError::Empty);
        assert_eq!(
            parse(&file(&[entry("a", true), entry("a", false)])),
            CatalogError::DuplicateId("a".to_owned())
        );
        assert_eq!(
            parse(&file(&[entry("a", false), entry("b", false)])),
            CatalogError::DefaultCount(0)
        );
        assert_eq!(
            parse(&file(&[entry("a", true), entry("b", true)])),
            CatalogError::DefaultCount(2)
        );
        assert_eq!(parse(&file(&[entry("A b", true)])), invalid("id"));
        let unlisted_picture = entry("a", true).replace(r#""pic""#, r#""other""#);
        assert_eq!(parse(&file(&[unlisted_picture])), invalid("picture"));
        let unlisted_pack = entry("a", true).replace(r#""pk""#, r#""other""#);
        assert_eq!(parse(&file(&[unlisted_pack])), invalid("pack"));
        let backwards = entry("a", true).replace(r#""min":1,"max":2"#, r#""min":3,"max":2"#);
        assert_eq!(parse(&file(&[backwards])), invalid("seats"));
        let extra = entry("a", true).replace(r#""default""#, r#""hidden":1,"default""#);
        assert_eq!(
            parse(&file(&[extra])),
            CatalogError::UnknownKey { entry: Some(0) }
        );
        let escaping = file(&[entry("a", true)]).replace("assets/a.webp", "assets/../a.webp");
        assert_eq!(parse(&escaping), CatalogError::Manifest("pictures"));
        let standard_only = entry("a", true).replace(r#""mature","standard""#, r#""standard""#);
        assert_eq!(parse(&file(&[standard_only])), invalid("ratings"));
        let no_packs = file(&[entry("a", true)]).replace(r#""packs""#, r#""other""#);
        assert_eq!(parse(&no_packs), CatalogError::UnknownKey { entry: None });
    }
}
