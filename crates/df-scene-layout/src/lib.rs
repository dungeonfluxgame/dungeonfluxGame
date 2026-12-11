//! Who is where in a scene picture: the shared record of a segmentation scan, the character anchor
//! API, the cast, and the cues a chat system sends about a character.
//!
//! This crate is the one contract between the parts that touch a scene's characters:
//!
//! - the host's `locate` feature **produces** a [`SceneLayout`] from a SAM segmentation (through
//!   the imagery API) and names its regions (by hand or by the text service's identification);
//! - the playground **draws** it (the SAM layer, anchored bubbles, markers, the camera);
//! - a chat or dialogue system **reads** the [`cast`] (who is in the shot and where) and **sends**
//!   [`CharacterCue`]s by character name (thinking, speaking a line, quiet), which the display
//!   resolves onto the character's region.
//!
//! It is pure data and arithmetic with no I/O, so it builds for the native host and for the
//! browser alike. All positions are thousandths (permille) of the picture's width and height,
//! which are the shared screen's, since the backdrop fills the stage.
//!
//! A layout is bound to its picture by name and SHA-256 digest: a reader must not use a layout
//! whose binding does not match the picture it shows ([`SceneLayout::is_for`]). Regions carry a
//! stable id derived from their mask, a position number (left to right) and an optional name.
//!
//! A layout and its regions are built and read only through their checks, so every one that exists
//! is valid: a reader refuses another schema version, a region id that is not `r` and 8 hex digits,
//! a region box outside the picture or turned inside out, a head point outside its box and a score
//! over the whole ([`SceneRegion::new`]).

use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

/// The layout record's version. A reader refuses any other.
pub const SCHEMA_VERSION: u32 = 1;
/// The whole picture, in thousandths.
pub const FULL_PERMILLE: u16 = 1000;
/// How far above the head point an anchored tail stops, so it does not touch the hair.
pub const HEAD_GAP_PERMILLE: u16 = 15;
/// The camera's widest zoom, in percent (the playground's limit): the whole picture.
pub const MINIMUM_ZOOM_PERCENT: u16 = 100;
/// The camera's closest zoom, in percent (the playground's limit).
pub const MAXIMUM_ZOOM_PERCENT: u16 = 10_000;
/// The prefix of a camera target that names a character rather than a stage element:
/// `region:<name>` or `region:<name>:<shot>`.
pub const REGION_TARGET_PREFIX: &str = "region:";
/// The longest character name, in characters.
pub const MAXIMUM_NAME_CHARS: usize = 256;
/// The required prefix for a region mask PNG data URL.
const MASK_DATA_URI_PREFIX: &str = "data:image/png;base64,";
/// Maximum byte length of a region mask PNG data URL (2 MiB).
pub const MAX_MASK_DATA_URI_BYTES: usize = 2 * 1024 * 1024;

/// Whether `mask` is a safe, bounded base64 PNG data URL (`data:image/png;base64,<base64>`).
///
/// Rejects non-PNG media types (such as SVG), external URIs, whitespace, quotes, parentheses,
/// semicolons, control characters, invalid base64 length/padding, and payloads over
/// [`MAX_MASK_DATA_URI_BYTES`].
pub fn valid_mask_data_uri(mask: &str) -> bool {
    if mask.len() > MAX_MASK_DATA_URI_BYTES {
        return false;
    }
    let Some(payload) = mask.strip_prefix(MASK_DATA_URI_PREFIX) else {
        return false;
    };
    if payload.is_empty() || !payload.len().is_multiple_of(4) {
        return false;
    }
    let trimmed = payload.trim_end_matches('=');
    let padding = payload.len() - trimmed.len();
    if padding > 2 || trimmed.is_empty() {
        return false;
    }
    trimmed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
}

/// The picture a layout was made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PictureBinding {
    /// The picture's file name in the media library.
    pub name: String,
    /// The SHA-256 of the picture's bytes, as lowercase hex.
    pub sha256: String,
    /// The picture's width, in pixels.
    pub width_px: u32,
    /// The picture's height, in pixels.
    pub height_px: u32,
}

/// The regions a scan found in one picture. It is always in [`SCHEMA_VERSION`] and reads only in
/// it; each of its regions is valid ([`SceneRegion::new`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SceneLayoutRecord")]
pub struct SceneLayout {
    /// Always [`SCHEMA_VERSION`]; written so a reader can refuse another.
    schema: u32,
    /// The picture the regions were found in; see [`SceneLayout::is_for`].
    picture: PictureBinding,
    /// The model that made the layout, such as `sam-3.1`.
    model: String,
    /// The noun prompt the scan was asked with, such as `person`.
    prompt: String,
    /// The instances, left to right; their position in this list is their number.
    regions: Vec<SceneRegion>,
}

/// One instance of a scan: its id, its name if it has one, its box, its head point, its score and
/// its mask. Its box, head point and score are always valid ([`SceneRegion::new`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SceneRegionRecord")]
pub struct SceneRegion {
    /// Stable for the same mask ([`region_id`]).
    id: RegionId,
    /// The character this region is, such as `innkeeper`.
    label: Option<String>,
    /// The name the story gives that character, such as `Lena`, as a page shows it; it belongs to
    /// the label and goes when the label changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    /// The box's left edge, in thousandths of the picture's width.
    left_permille: u16,
    /// The box's top edge, in thousandths of the picture's height.
    top_permille: u16,
    /// The box's right edge, in thousandths of the picture's width.
    right_permille: u16,
    /// The box's bottom edge, in thousandths of the picture's height.
    bottom_permille: u16,
    /// The middle of the mask's topmost rows: where the top of the head is, across.
    head_x_permille: u16,
    /// Where the top of the head is, down.
    head_y_permille: u16,
    /// How sure the scan is of this instance, in thousandths.
    score_permille: u16,
    /// The mask as a PNG data URL the size of the picture, opaque where the instance is.
    mask: Option<String>,
}

/// A region's box and head point as a scan measures them, in thousandths of the picture; checked
/// when a region is made of it ([`SceneRegion::new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionGeometry {
    /// The box's left edge, in thousandths of the picture's width.
    pub left_permille: u16,
    /// The box's top edge, in thousandths of the picture's height.
    pub top_permille: u16,
    /// The box's right edge, in thousandths of the picture's width.
    pub right_permille: u16,
    /// The box's bottom edge, in thousandths of the picture's height.
    pub bottom_permille: u16,
    /// Where the top of the head is, across.
    pub head_x_permille: u16,
    /// Where the top of the head is, down.
    pub head_y_permille: u16,
}

/// A region's id: `r` and 8 lowercase or uppercase hex digits, stable for the same mask
/// ([`region_id`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct RegionId(String);

impl RegionId {
    /// The id `text`, when it is `r` and 8 hex digits.
    pub fn new(text: &str) -> Result<Self, RegionIdError> {
        if is_region_id(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(RegionIdError::InvalidText {
                text: text.to_owned(),
            })
        }
    }

    /// The id as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RegionId {
    type Error = RegionIdError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if is_region_id(&text) {
            Ok(Self(text))
        } else {
            Err(RegionIdError::InvalidText { text })
        }
    }
}

impl Display for RegionId {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Why a region id does not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegionIdError {
    /// The text is not `r` and 8 hex digits.
    InvalidText { text: String },
}

impl Display for RegionIdError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidText { text } => {
                write!(formatter, "region id {text:?} is not r and 8 hex digits")
            }
        }
    }
}

impl std::error::Error for RegionIdError {}

/// Whether `text` is `r` and 8 hex digits.
fn is_region_id(text: &str) -> bool {
    text.len() == 9
        && text.starts_with('r')
        && text[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A layout as it is written, before its version is checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneLayoutRecord {
    schema: u32,
    picture: PictureBinding,
    model: String,
    prompt: String,
    regions: Vec<SceneRegion>,
}

impl TryFrom<SceneLayoutRecord> for SceneLayout {
    type Error = SceneLayoutError;

    fn try_from(record: SceneLayoutRecord) -> Result<Self, Self::Error> {
        if record.schema != SCHEMA_VERSION {
            return Err(SceneLayoutError::InvalidSchema {
                schema: record.schema,
            });
        }
        Ok(Self {
            schema: record.schema,
            picture: record.picture,
            model: record.model,
            prompt: record.prompt,
            regions: record.regions,
        })
    }
}

/// Why a layout does not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneLayoutError {
    /// The layout is written in a schema version this reader does not understand.
    InvalidSchema { schema: u32 },
}

impl Display for SceneLayoutError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSchema { schema } => write!(
                formatter,
                "scene layout schema {schema} is not the supported schema {SCHEMA_VERSION}"
            ),
        }
    }
}

impl std::error::Error for SceneLayoutError {}

/// A region as it is written, before its box, head point and score are checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneRegionRecord {
    id: RegionId,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    left_permille: u16,
    top_permille: u16,
    right_permille: u16,
    bottom_permille: u16,
    head_x_permille: u16,
    head_y_permille: u16,
    score_permille: u16,
    #[serde(default)]
    mask: Option<String>,
}

impl TryFrom<SceneRegionRecord> for SceneRegion {
    type Error = SceneRegionError;

    fn try_from(record: SceneRegionRecord) -> Result<Self, Self::Error> {
        let geometry = RegionGeometry {
            left_permille: record.left_permille,
            top_permille: record.top_permille,
            right_permille: record.right_permille,
            bottom_permille: record.bottom_permille,
            head_x_permille: record.head_x_permille,
            head_y_permille: record.head_y_permille,
        };
        Self::new(record.id, geometry, record.score_permille)?
            .with_label(record.label)
            .with_display_name(record.display_name)
            .try_with_mask(record.mask)
    }
}

impl SceneRegion {
    /// An unnamed, maskless region, when it can be drawn and pointed at: its box lies inside the
    /// picture with `left < right <= 1000` and `top < bottom <= 1000`, its head point lies within
    /// the box's edges, and its score is at most the whole.
    pub fn new(
        id: RegionId,
        geometry: RegionGeometry,
        score_permille: u16,
    ) -> Result<Self, SceneRegionError> {
        let RegionGeometry {
            left_permille,
            top_permille,
            right_permille,
            bottom_permille,
            head_x_permille,
            head_y_permille,
        } = geometry;
        let across = left_permille < right_permille && right_permille <= FULL_PERMILLE;
        let down = top_permille < bottom_permille && bottom_permille <= FULL_PERMILLE;
        if !(across && down) {
            return Err(SceneRegionError::InvalidBox {
                left_permille,
                top_permille,
                right_permille,
                bottom_permille,
            });
        }
        let head_inside = (left_permille..=right_permille).contains(&head_x_permille)
            && (top_permille..=bottom_permille).contains(&head_y_permille);
        if !head_inside {
            return Err(SceneRegionError::InvalidHead {
                head_x_permille,
                head_y_permille,
            });
        }
        if score_permille > FULL_PERMILLE {
            return Err(SceneRegionError::InvalidScore { score_permille });
        }
        Ok(Self {
            id,
            label: None,
            display_name: None,
            left_permille,
            top_permille,
            right_permille,
            bottom_permille,
            head_x_permille,
            head_y_permille,
            score_permille,
            mask: None,
        })
    }

    /// This region named `label`, or unnamed.
    pub fn with_label(mut self, label: Option<String>) -> Self {
        self.label = label;
        self
    }

    /// This region with the shown name `display_name`, or none.
    pub fn with_display_name(mut self, display_name: Option<String>) -> Self {
        self.display_name = display_name;
        self
    }

    /// This region with the mask `mask` (a validated base64 PNG data URL), or none.
    ///
    /// Returns [`SceneRegionError::InvalidMask`] when `mask` fails [`valid_mask_data_uri`].
    pub fn try_with_mask(mut self, mask: Option<String>) -> Result<Self, SceneRegionError> {
        if let Some(ref value) = mask
            && !valid_mask_data_uri(value)
        {
            return Err(SceneRegionError::InvalidMask);
        }
        self.mask = mask;
        Ok(self)
    }

    /// This region with the mask `mask` (a validated base64 PNG data URL), or none.
    ///
    /// Invalid mask values are stripped to `None`; use [`Self::try_with_mask`] to observe errors.
    pub fn with_mask(mut self, mask: Option<String>) -> Self {
        self.mask = mask.filter(|value| valid_mask_data_uri(value));
        self
    }

    /// Names this region `label`, or clears its name. A shown name belongs to the old label, so a
    /// changed label drops it.
    pub fn set_label(&mut self, label: Option<String>) {
        if self.label != label {
            self.display_name = None;
        }
        self.label = label;
    }

    /// Sets or clears the name a page shows for this region's character.
    pub fn set_display_name(&mut self, display_name: Option<String>) {
        self.display_name = display_name;
    }

    /// The region's id, stable for the same mask.
    pub fn id(&self) -> &RegionId {
        &self.id
    }

    /// The character this region is, such as `innkeeper`, if it is named.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// The name the story gives this region's character, such as `Lena`, when one is set.
    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    /// The box's left edge, in thousandths of the picture's width.
    pub fn left_permille(&self) -> u16 {
        self.left_permille
    }

    /// The box's top edge, in thousandths of the picture's height.
    pub fn top_permille(&self) -> u16 {
        self.top_permille
    }

    /// The box's right edge, in thousandths of the picture's width; always past the left edge.
    pub fn right_permille(&self) -> u16 {
        self.right_permille
    }

    /// The box's bottom edge, in thousandths of the picture's height; always below the top edge.
    pub fn bottom_permille(&self) -> u16 {
        self.bottom_permille
    }

    /// Where the top of the head is, across, in thousandths of the picture's width.
    pub fn head_x_permille(&self) -> u16 {
        self.head_x_permille
    }

    /// Where the top of the head is, down, in thousandths of the picture's height.
    pub fn head_y_permille(&self) -> u16 {
        self.head_y_permille
    }

    /// How sure the scan is of this instance, in thousandths.
    pub fn score_permille(&self) -> u16 {
        self.score_permille
    }

    /// The mask as a PNG data URL the size of the picture, if the region has one.
    pub fn mask(&self) -> Option<&str> {
        self.mask.as_deref()
    }
}

/// Why a region cannot be made or read ([`SceneRegion::new`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneRegionError {
    /// The box is not inside the picture, or its left edge is not before its right edge or its
    /// top edge not above its bottom edge.
    InvalidBox {
        left_permille: u16,
        top_permille: u16,
        right_permille: u16,
        bottom_permille: u16,
    },
    /// The head point is outside the box.
    InvalidHead {
        head_x_permille: u16,
        head_y_permille: u16,
    },
    /// The score is more than the whole.
    InvalidScore { score_permille: u16 },
    /// The mask is not a valid bounded base64 PNG data URL.
    InvalidMask,
}

impl Display for SceneRegionError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBox {
                left_permille,
                top_permille,
                right_permille,
                bottom_permille,
            } => write!(
                formatter,
                "scene region box left {left_permille} top {top_permille} right {right_permille} \
                 bottom {bottom_permille} is not a box inside the picture, in thousandths"
            ),
            Self::InvalidHead {
                head_x_permille,
                head_y_permille,
            } => write!(
                formatter,
                "scene region head point {head_x_permille}, {head_y_permille} is outside its box"
            ),
            Self::InvalidScore { score_permille } => write!(
                formatter,
                "scene region score {score_permille} is more than {FULL_PERMILLE} thousandths"
            ),
            Self::InvalidMask => {
                formatter.write_str("scene region mask is not a valid base64 PNG data URL")
            }
        }
    }
}

impl std::error::Error for SceneRegionError {}

/// The 64-bit FNV-1a offset basis.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// The 64-bit FNV-1a prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// The stable id of a region whose mask is described by `bytes` (for example its run lengths):
/// `r` and the first 8 hex digits of an FNV-1a hash, so the same mask gets the same id on every
/// machine and every scan.
pub fn region_id(bytes: &[u8]) -> RegionId {
    let mut hash = FNV_OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    // `r` and the 8 hex digits of a 32-bit value: always a region id.
    RegionId(format!("r{:08x}", hash >> 32))
}

/// A reference to one region: its number (from 0, left to right), its id or its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionRef<'a> {
    /// The region's position, from 0, left to right.
    Number(usize),
    /// The region's id ([`region_id`]).
    Id(&'a str),
    /// The region's label.
    Name(&'a str),
}

impl<'a> RegionRef<'a> {
    /// Reads a reference as a person types it: digits are a number, `r` and 8 hex digits an id,
    /// anything else a name.
    pub fn parse(text: &'a str) -> Self {
        if let Ok(number) = text.parse::<usize>() {
            return Self::Number(number);
        }
        if is_region_id(text) {
            Self::Id(text)
        } else {
            Self::Name(text)
        }
    }
}

impl SceneLayout {
    /// A layout in [`SCHEMA_VERSION`] of `regions` (left to right), found in `picture` by `model`
    /// asked with `prompt`. Each region is already valid, so a layout always can be made.
    pub fn new(
        picture: PictureBinding,
        model: &str,
        prompt: &str,
        regions: Vec<SceneRegion>,
    ) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            picture,
            model: model.to_owned(),
            prompt: prompt.to_owned(),
            regions,
        }
    }

    /// Whether this layout belongs to the picture `name` with the digest `sha256`. Its version is
    /// always this reader's: a layout in another one does not read.
    pub fn is_for(&self, name: &str, sha256: &str) -> bool {
        self.picture.name == name && self.picture.sha256.eq_ignore_ascii_case(sha256)
    }

    /// The picture the regions were found in.
    pub fn picture(&self) -> &PictureBinding {
        &self.picture
    }

    /// The model that made the layout, such as `sam-3.1`.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// The noun prompt the scan was asked with, such as `person`.
    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    /// The regions, left to right; a region's position here is its number.
    pub fn regions(&self) -> &[SceneRegion] {
        &self.regions
    }

    /// The regions, to name or reorder; each stays valid, since a region's checked values cannot
    /// be changed.
    pub fn regions_mut(&mut self) -> &mut [SceneRegion] {
        &mut self.regions
    }

    /// The region named `label`, if any.
    pub fn region(&self, label: &str) -> Option<&SceneRegion> {
        let position = self.find(RegionRef::Name(label))?;
        self.regions.get(position)
    }

    /// The position of the region `reference` points at, if any.
    pub fn find(&self, reference: RegionRef<'_>) -> Option<usize> {
        match reference {
            RegionRef::Number(number) => (number < self.regions.len()).then_some(number),
            RegionRef::Id(id) => self
                .regions
                .iter()
                .position(|region| region.id.as_str() == id),
            RegionRef::Name(name) => self
                .regions
                .iter()
                .position(|region| region.label.as_deref() == Some(name)),
        }
    }

    /// The names given in this layout, left to right.
    pub fn names(&self) -> Vec<&str> {
        self.regions
            .iter()
            .filter_map(|region| region.label.as_deref())
            .collect()
    }
}

/// Whether `name` can name a character: 1 to [`MAXIMUM_NAME_CHARS`] letters, digits, `-` or `_`.
pub fn is_character_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAXIMUM_NAME_CHARS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// A named point of a character, taken from its region's box and head point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterPoint {
    /// The top of the head.
    #[default]
    Head,
    /// Where the face is: a little below the top of the head.
    Face,
    /// The middle of the box.
    Centre,
    /// The bottom of the box, under the head.
    Feet,
    /// The left edge of the box, at chest height.
    Left,
    /// The right edge of the box, at chest height.
    Right,
}

impl CharacterPoint {
    /// Every point, head first.
    pub const ALL: [Self; 6] = [
        Self::Head,
        Self::Face,
        Self::Centre,
        Self::Feet,
        Self::Left,
        Self::Right,
    ];

    /// The point's wire and command name, the same as its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Face => "face",
            Self::Centre => "centre",
            Self::Feet => "feet",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// The point named `key`, if any.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|point| point.key() == key)
    }
}

/// How much of a character the camera frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shot {
    /// The head and face.
    Face,
    /// Head to waist.
    Upper,
    /// The whole figure.
    Full,
    /// A gentle push-in on whoever is speaking: the upper body at a small fixed zoom, so the set
    /// dressing stays readable round them.
    Speaker,
}

impl Shot {
    /// Every shot: the three that fill the screen with the figure, closest first, then the gentle
    /// speaker push-in.
    pub const ALL: [Self; 4] = [Self::Face, Self::Upper, Self::Full, Self::Speaker];

    /// The shot's wire and command name, the same as its serde name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Face => "face",
            Self::Upper => "upper",
            Self::Full => "full",
            Self::Speaker => "speaker",
        }
    }

    /// The shot named `key`, if any.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shot| shot.key() == key)
    }

    /// The share of the character's height the shot shows, in thousandths.
    fn span_permille(self) -> u16 {
        match self {
            Self::Face => 300,
            Self::Upper | Self::Speaker => 550,
            Self::Full => 1050,
        }
    }
}

/// The share of the screen's height a shot fills, in thousandths.
const SHOT_FILL_PERMILLE: u16 = 900;
/// The zoom of the speaker shot, in percent: a small push-in, whatever the figure's size.
const SPEAKER_ZOOM_PERCENT: u16 = 112;
/// Where the face is below the top of the head, in thousandths of the character's height.
const FACE_DROP_PERMILLE: u16 = 110;
/// Where the chest is below the top of the head, in thousandths of the character's height.
const CHEST_DROP_PERMILLE: u16 = 300;

/// The character's height from the top of the head to the bottom of the box, at least 1, in
/// thousandths of the screen's height.
fn figure_height_permille(region: &SceneRegion) -> u16 {
    region
        .bottom_permille
        .saturating_sub(region.head_y_permille)
        .max(1)
}

/// The height `share_permille` of the character's height below the top of the head, held to the
/// picture.
fn y_below_head_permille(region: &SceneRegion, share_permille: u16) -> u16 {
    let drop_permille =
        u32::from(figure_height_permille(region)) * u32::from(share_permille) / 1000;
    let y_permille = u32::from(region.head_y_permille) + drop_permille;
    // Saturates: a point past the bottom edge is drawn on it.
    u16::try_from(y_permille)
        .unwrap_or(FULL_PERMILLE)
        .min(FULL_PERMILLE)
}

/// The point halfway between `low_permille` and `high_permille`, without overflowing.
fn midpoint_permille(low_permille: u16, high_permille: u16) -> u16 {
    let middle_permille = (u32::from(low_permille) + u32::from(high_permille)) / 2;
    // The mean of two u16 values always fits a u16.
    u16::try_from(middle_permille).unwrap_or(u16::MAX)
}

/// Where `point` of the character in `region` is, in thousandths of the screen (x, y).
pub fn point_of(region: &SceneRegion, point: CharacterPoint) -> (u16, u16) {
    match point {
        CharacterPoint::Head => (region.head_x_permille, region.head_y_permille),
        CharacterPoint::Face => (
            region.head_x_permille,
            y_below_head_permille(region, FACE_DROP_PERMILLE),
        ),
        CharacterPoint::Centre => (
            midpoint_permille(region.left_permille, region.right_permille),
            midpoint_permille(region.top_permille, region.bottom_permille),
        ),
        CharacterPoint::Feet => (region.head_x_permille, region.bottom_permille),
        CharacterPoint::Left => (
            region.left_permille,
            y_below_head_permille(region, CHEST_DROP_PERMILLE),
        ),
        CharacterPoint::Right => (
            region.right_permille,
            y_below_head_permille(region, CHEST_DROP_PERMILLE),
        ),
    }
}

/// Where a character's face is, in thousandths of the picture: a box from the top of the head
/// down past the chin and jaw (three times the drop from the head to the face point), as wide as
/// a head that tall in this picture's proportions, kept inside the region's box. The
/// extra half face under the chin is what a seated, leaning figure's chin really reaches in a
/// scanned picture (measured on the elf of `innkeeper-table-plate-clean`), so a bubble hung under
/// the box clears the whole face. A bubble may never cover it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaceBox {
    pub left_permille: u16,
    pub top_permille: u16,
    pub right_permille: u16,
    pub bottom_permille: u16,
}

/// The face box is this wide for its height (top of the head to below the chin), in thousandths.
/// It is generous on purpose: a head turned in profile, with hair and a beard, is wider than a
/// face seen straight on (measured on the innkeeper of `innkeeper-table-plate-clean`, whose
/// profile reaches well past a narrow box).
const FACE_WIDTH_PER_HEIGHT_PERMILLE: u32 = 1200;
/// How many head-to-face drops the face box reaches below the top of the head: the chin and jaw.
const CHIN_AND_JAW_DROPS: u16 = 3;

/// The face box of `region` in a picture `width_px` by `height_px`.
pub fn face_box(region: &SceneRegion, width_px: u32, height_px: u32) -> FaceBox {
    let (_, face_y) = point_of(region, CharacterPoint::Face);
    let top = region.head_y_permille;
    let drop = face_y.saturating_sub(top);
    let bottom = top
        .saturating_add(drop.saturating_mul(CHIN_AND_JAW_DROPS))
        .min(region.bottom_permille)
        .max(top.saturating_add(1));
    let height_px_of_face = u64::from(bottom - top) * u64::from(height_px) / 1000;
    let width_px_of_face = height_px_of_face * u64::from(FACE_WIDTH_PER_HEIGHT_PERMILLE) / 1000;
    let half_permille = u16::try_from(width_px_of_face * 1000 / u64::from(width_px.max(1)) / 2)
        .unwrap_or(FULL_PERMILLE)
        .min(FULL_PERMILLE);
    let left = region
        .head_x_permille
        .saturating_sub(half_permille)
        .max(region.left_permille);
    let right = region
        .head_x_permille
        .saturating_add(half_permille)
        .min(region.right_permille)
        .max(left.saturating_add(1));
    FaceBox {
        left_permille: left,
        top_permille: top,
        right_permille: right,
        bottom_permille: bottom,
    }
}

/// Where the camera looks for `shot` of the character in `region`, in thousandths of the screen.
pub fn shot_focus(region: &SceneRegion, shot: Shot) -> (u16, u16) {
    (
        region.head_x_permille,
        y_below_head_permille(region, shot.span_permille() / 2),
    )
}

/// The zoom, in percent, at which `shot` of the character in `region` fills most of the screen's
/// height, within the camera's range (the speaker shot is a fixed small push-in). The page still
/// holds it to what the picture's pixels bear.
pub fn shot_zoom_percent(region: &SceneRegion, shot: Shot) -> u16 {
    if shot == Shot::Speaker {
        return SPEAKER_ZOOM_PERCENT;
    }
    let span_permille =
        (u32::from(figure_height_permille(region)) * u32::from(shot.span_permille()) / 1000).max(1);
    u16::try_from(100 * u32::from(SHOT_FILL_PERMILLE) / span_permille)
        .unwrap_or(MAXIMUM_ZOOM_PERCENT)
        .clamp(MINIMUM_ZOOM_PERCENT, MAXIMUM_ZOOM_PERCENT)
}

/// The camera target of the character `name`, with or without a shot: `region:innkeeper:face`.
pub fn region_target(name: &str, shot: Option<Shot>) -> String {
    match shot {
        Some(shot) => {
            let key = shot.key();
            let mut target =
                String::with_capacity(REGION_TARGET_PREFIX.len() + name.len() + 1 + key.len());
            target.push_str(REGION_TARGET_PREFIX);
            target.push_str(name);
            target.push(':');
            target.push_str(key);
            target
        }
        None => {
            let mut target = String::with_capacity(REGION_TARGET_PREFIX.len() + name.len());
            target.push_str(REGION_TARGET_PREFIX);
            target.push_str(name);
            target
        }
    }
}

/// Every camera target the named regions of `layout` offer, with the point each looks at:
/// `region:<name>` (the upper shot's focus) and one per shot.
pub fn region_targets(layout: &SceneLayout) -> Vec<(String, (u16, u16))> {
    let named_count = layout
        .regions
        .iter()
        .filter(|region| region.label.is_some())
        .count();
    let mut targets = Vec::with_capacity(named_count * (1 + Shot::ALL.len()));
    for region in &layout.regions {
        let Some(name) = region.label.as_deref() else {
            continue;
        };
        targets.push((region_target(name, None), shot_focus(region, Shot::Upper)));
        for shot in Shot::ALL {
            targets.push((region_target(name, Some(shot)), shot_focus(region, shot)));
        }
    }
    targets
}

/// Thousandths as a CSS percent with one decimal, such as `84.5`.
pub fn percent_text(permille: u16) -> String {
    format!("{}.{}", permille / 10, permille % 10)
}

/// A named character of the shot and where it is, for a chat or dialogue system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastMember {
    /// The region's label.
    pub name: String,
    /// The region's id ([`region_id`]).
    pub region_id: RegionId,
    /// The region's position number (from 0, left to right).
    pub number: usize,
    /// The top of the head, in thousandths of the screen (x, y).
    pub head: (u16, u16),
    /// The face, in thousandths of the screen (x, y).
    pub face: (u16, u16),
    /// The middle of the box, in thousandths of the screen (x, y).
    pub centre: (u16, u16),
    /// How sure the scan is of the region, in thousandths.
    pub score_permille: u16,
}

/// The named characters of `layout`, left to right.
pub fn cast(layout: &SceneLayout) -> Vec<CastMember> {
    layout
        .regions
        .iter()
        .enumerate()
        .filter_map(|(number, region)| {
            Some(CastMember {
                name: region.label.clone()?,
                region_id: region.id.clone(),
                number,
                head: point_of(region, CharacterPoint::Head),
                face: point_of(region, CharacterPoint::Face),
                centre: point_of(region, CharacterPoint::Centre),
                score_permille: region.score_permille,
            })
        })
        .collect()
}

/// What a character is doing in the conversation, as a chat system says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CueKind {
    /// Thinking: a wordless indicator over the character.
    Thinking,
    /// Saying a line: a bubble over the character with the line.
    Speaking {
        /// The words the character says.
        line: String,
    },
    /// Nothing over the character.
    Quiet,
}

/// One cue about one character, by name. The display resolves the name against the shot's
/// layout; when a cue also carries `display_name`, bubbles and off-screen speaker cards show that
/// human-readable name instead of leaking the raw region label if the layout omits the character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterCue {
    /// The character's name, as the layout labels it.
    pub character: String,
    /// Optional human-readable speaker name shown when the layout cannot resolve `character`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// What the character is doing.
    #[serde(flatten)]
    pub kind: CueKind,
}

#[cfg(test)]
mod lib_tests;
