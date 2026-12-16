//! Host dev-API RPC helpers for frame judging, timing markers, reference caps, reveals,
//! story/place reference sheets, inventory sheets, and keeper detail backfill.

use std::time::Duration;

use df_content::persona::backfill::Gap;
use df_content::persona::{PersonaEdit, PersonaField};
use df_content::world_bible::Thing;
use df_types::saturating_millis;

use crate::dev::DevError;
use crate::dev_client::{get_json, post_json, reply_value};
use crate::persona::converse::Speaker;
use crate::persona::frame::{
    DeclaredTiming, DroppedWhy, FrameJudgement, FrameMoment, FrameReason, FrameReply, FrameRequest,
    FrameTimingReply, FrameTimingRequest, PERSONA_FRAME, PERSONA_FRAME_TIMING, RevealRefusal,
    RevealedTiming, ShowSettings,
};
use crate::persona::plate::{image_limits, inventory_sheets, items_that_fit, library_holds};
use crate::persona::request::{
    BackfillRequest, Backfilled, CoverageRequest, Covered, PersonaReply,
};
use crate::persona::routes::path as persona_path;
use crate::persona::story::{PERSONA_STORY, StoryItem, StoryReply};
use crate::persona::story_items::{
    ItemPicture, PERSONA_STORY_ITEM_PICTURE, PictureReply, thing_of,
};
use crate::world::request::{PlaceSet, ThingPicture, WorldReply};
use crate::world::routes::path as world_path;
use crate::world::{InventoryItem, PlaceItem};

/// The frame judge's answer to `request`, or its typed refusal.
pub(in crate::persona) async fn ask_judge(
    port: u16,
    request: &FrameRequest,
) -> Result<FrameJudgement, DevError> {
    let reply: FrameReply = post_json(port, PERSONA_FRAME, request).await?;
    reply_value(reply)
}

async fn post_timing(port: u16, request: &FrameTimingRequest) -> Result<(), DevError> {
    let reply: FrameTimingReply = post_json(port, PERSONA_FRAME_TIMING, request).await?;
    reply_value(reply).map(|_| ())
}

/// Records a moment of the frame `frame` on the host (`POST /dev/persona/frame/timing`); the
/// `shown` moment of a declared plate also says who declared and how its time went.
pub(super) async fn mark(
    port: u16,
    frame: &str,
    (moment, reason): (FrameMoment, FrameReason),
    took: Duration,
    declared: Option<DeclaredTiming>,
) -> Result<(), DevError> {
    post_timing(
        port,
        &FrameTimingRequest {
            frame: frame.to_owned(),
            moment,
            reason,
            took_ms: saturating_millis(took),
            declared,
            revealed: None,
            dropped: None,
        },
    )
    .await
}

/// Records a moment of a revealed picture `frame` (see [`mark`]), with the picture and its hold.
pub(super) async fn mark_revealed(
    port: u16,
    frame: &str,
    (moment, took): (FrameMoment, Duration),
    revealed: RevealedTiming,
) -> Result<(), DevError> {
    post_timing(
        port,
        &FrameTimingRequest {
            frame: frame.to_owned(),
            moment,
            reason: FrameReason::Reveal,
            took_ms: saturating_millis(took),
            declared: None,
            revealed: Some(revealed),
            dropped: None,
        },
    )
    .await
}

/// Records that the frame `frame`, started, finished without going up and without failing (the
/// `dropped` moment): every frame that starts ends with exactly one of `shown`, `failed` and
/// `dropped`, so the page's timer never counts a frame that is over.
pub(super) async fn mark_dropped(
    port: u16,
    frame: &str,
    reason: FrameReason,
    took: Duration,
    why: DroppedWhy,
) -> Result<(), DevError> {
    post_timing(
        port,
        &FrameTimingRequest {
            frame: frame.to_owned(),
            moment: FrameMoment::Dropped,
            reason,
            took_ms: saturating_millis(took),
            declared: None,
            revealed: None,
            dropped: Some(why),
        },
    )
    .await
}

/// Sets the soft cap on the pictures a plate request the host builds itself carries.
pub(super) async fn set_reference_cap(port: u16, maximum: usize) -> Result<(), DevError> {
    use crate::imagegen::request::{GenerateReply, ReferenceCap};
    let Some(maximum) = std::num::NonZeroUsize::new(maximum) else {
        return Ok(());
    };
    let reply: GenerateReply<crate::imagegen::request::BackendView> = post_json(
        port,
        crate::imagegen::routes::path::REFERENCES,
        &ReferenceCap { maximum },
    )
    .await?;
    reply_value(reply).map(|_| ())
}

/// Why `picture` cannot be shown as it is: it is no picture file name, or the media library holds
/// none of that name. `None`: it can be shown.
pub(super) async fn reveal_refusal(
    port: u16,
    picture: &str,
) -> Result<Option<RevealRefusal>, DevError> {
    if crate::locate::check_picture_name(picture).is_err() {
        return Ok(Some(RevealRefusal::InvalidName));
    }
    let held = library_holds(port, picture).await?;
    Ok((!held).then_some(RevealRefusal::UnknownPicture))
}

/// What the keeper of an item's stall knows of how it looks up close, before an insert of it.
pub(super) enum KeeperDetails {
    /// Their persona already holds it (the coverage judge said so); the frame judge, which reads
    /// their account, has it already.
    Known,
    /// The backfill engine added it: the text it wrote.
    Added(Vec<String>),
}

/// How `keeper` knows `offered`, an item of their stall, up close: the coverage judge is asked
/// first, and
/// only when their persona does not hold it does the backfill engine add it, to their public
/// backstory, the memory of their own work (expertise stays authored and is never backfilled, as
/// `planning/persona-voice-and-world-bible.md` has it), so later lines and inserts agree and a
/// second look at the same item adds nothing.
pub(super) async fn keeper_details(
    port: u16,
    keeper: &str,
    offered: &PlaceItem,
    show: &ShowSettings,
) -> Result<KeeperDetails, DevError> {
    // What is asked is data (`frames.json` `show.detail_topic`); the item is named after it.
    let look = format!("{} The item: {}.", show.detail_topic, offered.name);
    let coverage = CoverageRequest {
        character: keeper.to_owned(),
        question: look.clone(),
        guidance: None,
        model: None,
    };
    let covered: PersonaReply<Covered> =
        post_json(port, persona_path::PERSONA_COVERAGE, &coverage).await?;
    if reply_value(covered)?.enough {
        return Ok(KeeperDetails::Known);
    }
    let request = BackfillRequest {
        character: keeper.to_owned(),
        gaps: vec![Gap {
            field: PersonaField::Backstory,
            topic: look,
            filled: None,
        }],
        guidance: None,
        model: None,
    };
    let reply: PersonaReply<Backfilled> =
        post_json(port, persona_path::PERSONA_BACKFILL, &request).await?;
    Ok(KeeperDetails::Added(
        reply_value(reply)?
            .edits
            .into_iter()
            // A backfill only adds: its edits are added entries or appended text.
            .filter_map(|edit| match edit {
                PersonaEdit::AddEntry { text, .. } | PersonaEdit::AppendText { text, .. } => {
                    Some(text)
                }
                _ => None,
            })
            .collect(),
    ))
}

/// Where the reference sheet of a thing shown up close keeps its first close-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SheetHome {
    /// The stored story (a found clue's thing).
    Story,
    /// The active place, designed in play (a thing in sight there).
    Place,
}

async fn fetch_story_items(port: u16) -> Result<Vec<StoryItem>, DevError> {
    let reply: StoryReply = get_json(port, PERSONA_STORY).await?;
    Ok(reply_value(reply)?.items)
}

/// The story's reference sheet `item`, from the stored story; `None` when it keeps none.
pub(super) async fn sheet_of(port: u16, item: &str) -> Result<Option<Thing>, DevError> {
    Ok(fetch_story_items(port)
        .await?
        .into_iter()
        .find(|sheet| sheet.id == item)
        .map(thing_of))
}

/// The story's reference sheets of the things at `place`.
pub(super) async fn sheets_at(port: u16, place: &str) -> Result<Vec<Thing>, DevError> {
    Ok(fetch_story_items(port)
        .await?
        .into_iter()
        .filter(|sheet| sheet.place == place)
        .map(thing_of)
        .collect())
}

/// The reference sheet of `offered` when it is a thing in sight (it has a look): a thing a stall
/// sells is drawn from its keeper's account instead.
pub(super) fn place_sheet(offered: &PlaceItem) -> Option<Thing> {
    Some(Thing {
        id: offered.id.clone(),
        name: offered.name.clone(),
        look: offered.look.clone()?,
        picture: offered.picture.clone(),
    })
}

/// Keeps `picture`, a close-up just drawn, on the reference sheet `item` where it is kept.
pub(super) async fn keep_sheet_picture(
    port: u16,
    home: SheetHome,
    item: &str,
    picture: &str,
) -> Result<(), DevError> {
    match home {
        SheetHome::Story => {
            let request = ItemPicture {
                item: item.to_owned(),
                picture: picture.to_owned(),
            };
            let reply: PictureReply = post_json(port, PERSONA_STORY_ITEM_PICTURE, &request).await?;
            reply_value(reply).map(|_| ())
        }
        SheetHome::Place => {
            let request = ThingPicture {
                item: item.to_owned(),
                picture: picture.to_owned(),
            };
            let reply: WorldReply<PlaceSet> =
                post_json(port, world_path::WORLD_PICTURE, &request).await?;
            reply_value(reply).map(|_| ())
        }
    }
}

/// Fits `items` against backend image limits and fetches/requests their inventory reference sheets,
/// logging any limit/sheet notices into `transcript` and extending `sheets`.
pub(super) async fn append_inventory_sheets(
    port: u16,
    reserved_slots: usize,
    has_base: bool,
    items: Vec<(String, InventoryItem)>,
    sheets: &mut Vec<Thing>,
    transcript: &mut Vec<String>,
) {
    let shown = match image_limits(port).await {
        Ok(limits) => items_that_fit(&limits, reserved_slots, has_base, items),
        Err(error) => {
            transcript.push(format!("  picture limits not read: {error}"));
            items
        }
    };
    match inventory_sheets(port, &shown).await {
        Ok(made) => {
            for name in &made.requested {
                transcript.push(format!("  sheet {name}: none yet, asked for"));
            }
            sheets.extend(made.sheets);
        }
        Err((_, error)) => transcript.push(format!("  inventory sheets not read: {error}")),
    }
}

/// The name a change is about: the character's display name, or the room.
pub(super) fn shown_name<'a>(speakers: &'a [Speaker], character: Option<&str>) -> &'a str {
    character
        .and_then(|id| speakers.iter().find(|speaker| speaker.id == id))
        .map_or("the room", |speaker| speaker.display_name.as_str())
}

/// What an insert did: `summary`, and for an item its keeper knows, what their details came to.
pub(super) fn insert_summary(
    summary: String,
    offered: Option<&PlaceItem>,
    details: Option<Result<KeeperDetails, DevError>>,
) -> String {
    let kept = offered.and_then(|offered| Some((offered.keeper.as_deref()?, &offered.name)));
    match (kept, details) {
        (Some((keeper, name)), Some(Ok(KeeperDetails::Known))) => {
            format!("{summary}; {keeper} already knew the {name} up close, nothing backfilled")
        }
        (Some((keeper, name)), Some(Ok(KeeperDetails::Added(details)))) => format!(
            "{summary}; {} detail(s) of the {name} backfilled into {keeper}",
            details.len(),
        ),
        (_, Some(Err(error))) => format!("{summary}; no details backfilled ({error})"),
        _ => summary,
    }
}
