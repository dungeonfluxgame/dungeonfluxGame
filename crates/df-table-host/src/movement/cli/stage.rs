//! Stage helpers shared by `move` walks and `move approach`: briefing a design, resolving plate
//! inputs and item sheets, arriving at a place, generating resident personas, reading painted
//! looks, and formatting stage reports.

use df_content::world_bible::{Place, Thing};

use crate::dev::DevError;
use crate::dev_client::{self, get_json, post_json};
use crate::locate::request::CharacterRequest;
use crate::movement::brief::{BriefCharacter, LookSheets, build_brief, scene_words};
use crate::movement::types::{MoveIntent, PlateBrief, Resident, SceneDesign};
use crate::persona::request::{GenerateRequest, Generation, PersonaReply, PersonaSummary};
use crate::persona::routes::path as persona_path;
use crate::persona::{image_limits, inventory_sheets, items_that_fit};
use crate::world::inventory::request::{InventoryReply, InventoryView};
use crate::world::inventory::routes::path as inventory_path;
use crate::world::names::{NameGiven, NamesGiven};
use crate::world::request::{ArriveRequest, PlaceSet, WorldReply};
use crate::world::routes::path as world_path;
use crate::world::{InventoryItem, ShopStock};

/// What a design is painted from: everyone in its picture as the brief knows them, the items the
/// picture shows with their owners, the brief, and what the plate shows in the prompt's words
/// without the style (a frame watch's `scene=`).
pub(in crate::movement) struct Briefed {
    pub(in crate::movement) characters: Vec<BriefCharacter>,
    pub(in crate::movement) shown: Vec<(String, InventoryItem)>,
    pub(in crate::movement) brief: PlateBrief,
    pub(in crate::movement) picture: Option<String>,
}

/// The brief of `design` with `present` the party in it: what each mover carries that the picture
/// shows, read from what they hold now, and each seated hero drawn as their look studio's design
/// shows them, never by their job alone. A failure is its key and words.
pub(in crate::movement) async fn brief_design(
    port: u16,
    design: &SceneDesign,
    present: &[PersonaSummary],
) -> Result<Briefed, (String, String)> {
    let shown = shown_items(port, design)
        .await
        .map_err(|error| ("inventory_unreadable".to_owned(), error.to_string()))?;
    let characters: Vec<BriefCharacter> = present
        .iter()
        .map(|summary| brief_character(summary, &shown))
        .chain(design.residents.iter().map(resident_character))
        .collect();
    let ids = characters
        .iter()
        .map(|character| character.id.clone())
        .collect();
    let looks = crate::persona::hero_looks_from(port, ids)
        .await
        .map_err(|error| ("looks_unreadable".to_owned(), error.to_string()))?;
    let looks = LookSheets::from_looks(looks)
        .map_err(|error| (error.key().to_owned(), error.to_string()))?;
    let brief = build_brief(design, &characters, &looks)
        .map_err(|error| (error.key().to_owned(), error.to_string()))?;
    let picture = scene_words(design, &characters, &looks).ok();
    Ok(Briefed {
        characters,
        shown,
        brief,
        picture,
    })
}

/// Who the plate of `design` names (each placement, as the scan is asked to name them) and the
/// sheets of the `shown` items its room for pictures takes after the people's, in the design's
/// order, with the report's lines of what was left out or asked for. A failure is its key and
/// words.
pub(in crate::movement) async fn plate_inputs(
    port: u16,
    design: &SceneDesign,
    characters: &[BriefCharacter],
    shown: Vec<(String, InventoryItem)>,
) -> Result<(Vec<CharacterRequest>, Vec<Thing>, Vec<String>), (String, String)> {
    let placed: Vec<CharacterRequest> = design
        .placements
        .iter()
        .map(|placement| {
            let character = characters
                .iter()
                .find(|character| character.id == placement.character);
            CharacterRequest {
                name: placement.character.clone(),
                display_name: character.map(|character| character.display_name.clone()),
                description: character.map(|character| character.job.clone()),
                portrait: None,
            }
        })
        .collect();
    let mut lines = Vec::new();
    let limits = image_limits(port)
        .await
        .map_err(|error| ("image_limits".to_owned(), error.to_string()))?;
    let listed = shown.len();
    let shown = items_that_fit(&limits, placed.len(), false, shown);
    if shown.len() < listed {
        lines.push(format!(
            "items left out for want of room: {} of {listed} fit beside {} people",
            shown.len(),
            placed.len()
        ));
    }
    let made = inventory_sheets(port, &shown)
        .await
        .map_err(|(step, error)| (step.key().to_owned(), error.to_string()))?;
    for name in &made.requested {
        lines.push(format!(
            "sheet {name}: none yet, asked for (told in words this time)"
        ));
    }
    for refused in &made.not_requested {
        lines.push(format!("sheet {refused}: not asked for"));
    }
    Ok((placed, made.sheets, lines))
}

/// Each item `design` shows, with its owner, in the design's order, read from what they hold now.
/// An item its owner does not hold any more is left out.
async fn shown_items(
    port: u16,
    design: &SceneDesign,
) -> Result<Vec<(String, InventoryItem)>, DevError> {
    let mut inventories: Vec<InventoryView> = Vec::new();
    let mut shown = Vec::new();
    for item in &design.shown_items {
        if !inventories
            .iter()
            .any(|view| view.inventory.owner == item.owner)
        {
            let address = format!("{}?owner={}", inventory_path::INVENTORY_OWNER, item.owner);
            let view: InventoryView = dev_client::reply_value(
                get_json::<InventoryReply<InventoryView>>(port, &address).await?,
            )?;
            inventories.push(view);
        }
        let found = inventories
            .iter()
            .filter(|view| view.inventory.owner == item.owner)
            .flat_map(|view| view.inventory.held())
            .find(|held| held.id == item.item);
        if let Some(found) = found {
            shown.push((item.owner.clone(), found.clone()));
        }
    }
    Ok(shown)
}

/// Makes the place `design` describes, painted as the plate `plate`, the world's active place, and
/// the line that says so. A place that could not be kept is reported, not fatal: the plate is up.
pub(in crate::movement) async fn arrive(port: u16, plate: &str, design: &SceneDesign) -> String {
    let request = ArriveRequest {
        place: Place {
            id: plate.to_ascii_lowercase(),
            name: design.place.clone(),
            description: format!(
                "Mood: {}. In sight: {}.",
                design.mood,
                design.elements.join("; ")
            ),
            stalls: Vec::new(),
            things: design.things.clone(),
        },
        feature: Some(design.feature.clone()),
        shops: design
            .residents
            .iter()
            .filter(|resident| !resident.wares.is_empty() || resident.coin.is_some())
            .map(|resident| ShopStock {
                owner: resident.id.clone(),
                wares: resident.wares.clone(),
                coin: resident.coin.clone(),
            })
            .collect(),
    };
    let set: Result<PlaceSet, DevError> = match post_json::<_, WorldReply<PlaceSet>>(
        port,
        world_path::WORLD_ARRIVE,
        &request,
    )
    .await
    {
        Ok(reply) => dev_client::reply_value(reply),
        Err(error) => Err(error),
    };
    match set {
        Ok(_) => format!(
            "place {}: the active place, {} thing(s) worth a close look",
            request.place.id,
            request.place.things.len()
        ),
        Err(error) => format!(
            "place {}: not made the active place ({error}); nothing there can be looked at \
             closely",
            request.place.id
        ),
    }
}

/// The names this campaign has taken (`world::names`: those it gave and those of the characters
/// it has state for), each once; what cannot be read adds none. The assets library's other
/// characters are not this campaign's, so their names are not asked for.
async fn used_names(port: u16) -> Vec<String> {
    let given: Result<WorldReply<NamesGiven>, DevError> =
        get_json(port, world_path::WORLD_NAMES).await;
    let given = given
        .ok()
        .and_then(|reply| dev_client::reply_value(reply).ok())
        .map(|given| given.names)
        .unwrap_or_default();
    let mut names: Vec<String> = given
        .into_iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Adds `name` to the names the campaign keeps; the line that says what came of it.
async fn keep_name_given(port: u16, name: &str) -> String {
    let request = NameGiven {
        name: name.to_owned(),
    };
    let kept: Result<NameGiven, DevError> = match post_json::<_, WorldReply<NameGiven>>(
        port,
        world_path::WORLD_NAMES,
        &request,
    )
    .await
    {
        Ok(reply) => dev_client::reply_value(reply),
        Err(error) => Err(error),
    };
    match kept {
        Ok(kept) => format!("PERSONA name_given chars={}", kept.name.chars().count()),
        Err(error) => format!(
            "PERSONA name_unkept chars={}: {error}",
            name.chars().count()
        ),
    }
}

/// The things of the active place as the world keeps them (ids, looks with their states, close-up
/// pictures); none when it cannot be read or no place is active.
pub(in crate::movement) async fn things_here(port: u16) -> Option<Vec<Thing>> {
    let shown: Result<WorldReply<crate::world::request::WorldView>, DevError> =
        get_json(port, world_path::WORLD).await;
    let view = dev_client::reply_value(shown.ok()?).ok()?;
    serde_json::from_value(view.facts.get("in_sight")?.clone()).ok()
}

/// The persona of `resident`, made through the persona generate route as `persona generate <id>`
/// does (a stored persona is kept), and the line that says so. A persona that could not be made is
/// reported, not fatal.
pub(in crate::movement) async fn resident_persona(
    port: u16,
    resident: &Resident,
    place: &str,
    painted: &[(String, String)],
) -> String {
    // The person as the plate shows them wins over the design's words: their name, voice and
    // manner are made to fit the figure painted (host 46: a woman at the counter was "Aldric").
    let as_painted = painted
        .iter()
        .find(|(id, _)| *id == resident.id)
        .map(|(_, look)| look.as_str());
    let hint = match as_painted {
        Some(look) => format!(
            "{}, met at {place}. As painted: {look}. Their name, voice and manner fit the person \
             as painted; where these words do not fit the picture, the picture wins: {}, {}.",
            resident.job, resident.display_name, resident.look
        ),
        None => format!(
            "{}, {}, met at {place}. Look: {}.",
            resident.display_name, resident.job, resident.look
        ),
    };
    // Every seller was "Mara" (host 56): the names the stored people already have are never
    // given again.
    let used = used_names(port).await;
    let hint = if used.is_empty() {
        hint
    } else {
        format!(
            "{hint} Their name is one of their own, never one of these already used: {}.",
            used.join(", ")
        )
    };
    let matched = format!(
        "PERSONA matched_look id={} from={} names_taken={}",
        resident.id,
        if as_painted.is_some() {
            "plate"
        } else {
            "design"
        },
        used.len()
    );
    let request = GenerateRequest {
        character: resident.id.clone(),
        hint: Some(hint),
        guidance: None,
        model: None,
        overwrite: false,
        unplaced: false,
        names_taken: used,
        as_painted: as_painted.map(str::to_owned),
    };
    let made: Result<Generation, DevError> = match post_json::<_, PersonaReply<Generation>>(
        port,
        persona_path::PERSONA_GENERATE,
        &request,
    )
    .await
    {
        Ok(reply) => dev_client::reply_value(reply),
        Err(error) => Err(error),
    };
    let made_line = match made {
        Ok(Generation::Generated { persona, .. }) => {
            let made = format!(
                concat!(
                    "resident {}: persona made; `persona ask {0} \"...\"` and `persona converse` ",
                    "work with them now"
                ),
                resident.id
            );
            let kept = keep_name_given(port, &persona.display_name).await;
            format!("{made}\n{kept}")
        }
        Ok(Generation::KeptExisting { .. }) => format!(
            concat!(
                "resident {}: kept the stored persona; `persona ask {0} \"...\"` and ",
                "`persona converse` work with them"
            ),
            resident.id
        ),
        Err(error) => format!(
            concat!(
                "resident {}: no persona could be made ({}); run `persona generate {0}` ",
                "once the scene names them"
            ),
            resident.id, error
        ),
    };
    format!("{matched}\n{made_line}")
}

/// How each person the plate `plate` names looks as painted, by their id: what `viewer`'s own eyes
/// find on it (one vision read, `persona perceive mode=study`), each person's sight matched to the
/// region the scan named for them. Empty when either cannot be had; `report` gets one `PERSONA
/// painted plate= people=` line, or `unread=` and why.
pub(in crate::movement) async fn painted_looks(
    port: u16,
    viewer: &str,
    plate: &str,
    report: &mut Vec<String>,
) -> Vec<(String, String)> {
    use crate::locate::request::{LocateReply, StoredLayout};
    use crate::persona::perceive::request::{Mode, PerceiveRequest, Perceived, Subject};
    let picture = format!("{plate}.png");
    let request = PerceiveRequest {
        who: viewer.to_owned(),
        mode: Mode::Study,
        picture: Some(picture.clone()),
        focus: None,
        recent: Vec::new(),
        scene: None,
        vision: true,
        model: None,
    };
    let perceived: Result<PersonaReply<Perceived>, DevError> = post_json(
        port,
        crate::persona::perceive::routes::path::PERSONA_PERCEIVE,
        &request,
    )
    .await;
    let perceived = match perceived.map(dev_client::reply_value) {
        Ok(Ok(perceived)) => perceived,
        Ok(Err(error)) | Err(error) => {
            report.push(format!(
                "PERSONA painted plate={plate} unread=perceive: {error}"
            ));
            return Vec::new();
        }
    };
    let shown: Result<LocateReply<StoredLayout>, DevError> = get_json(
        port,
        &format!(
            "{}?picture={picture}",
            crate::locate::routes::path::LOCATE_SHOW
        ),
    )
    .await;
    let shown = match shown.map(dev_client::reply_value) {
        Ok(Ok(shown)) => shown,
        Ok(Err(error)) | Err(error) => {
            report.push(format!(
                "PERSONA painted plate={plate} unread=layout: {error}"
            ));
            return Vec::new();
        }
    };
    let looks: Vec<(String, String)> = perceived
        .sees
        .iter()
        .filter(|seen| seen.subject == Subject::Person)
        .filter_map(|seen| {
            let region = seen.region.as_deref()?;
            let label = shown
                .layout
                .regions()
                .iter()
                .find(|named| named.id().as_str() == region)?
                .label()?;
            Some((label.to_owned(), seen.what.clone()))
        })
        .collect();
    report.push(format!(
        "PERSONA painted plate={plate} people={}",
        looks
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
            .join(",")
    ));
    looks
}

/// A party member as the brief knows a character, with the names of the `shown` items they hold.
fn brief_character(summary: &PersonaSummary, shown: &[(String, InventoryItem)]) -> BriefCharacter {
    BriefCharacter {
        id: summary.id.clone(),
        display_name: summary.display_name.clone(),
        job: summary.job.clone(),
        portrait: None,
        carrying: shown
            .iter()
            .filter(|(owner, _)| *owner == summary.id)
            .map(|(_, item)| item.name.clone())
            .collect(),
    }
}

/// A resident as the brief knows a character: the job text carries the job and the visible look.
fn resident_character(resident: &Resident) -> BriefCharacter {
    BriefCharacter {
        id: resident.id.clone(),
        display_name: resident.display_name.clone(),
        job: format!("{}, {}", resident.job, resident.look),
        portrait: None,
        carrying: Vec::new(),
    }
}

pub(super) fn reading_text(intent: &MoveIntent) -> String {
    format!(
        "reading: move kind={} who={} to={}",
        intent.kind.key(),
        intent.who.join(", "),
        intent.to
    )
}

pub(in crate::movement) fn design_text(design: &SceneDesign) -> String {
    let mut lines = vec![
        format!("design: place={} mood={}", design.place, design.mood),
        format!("elements: {}", design.elements.join(", ")),
    ];
    if let Some(look) = &design.town_look {
        lines.push(format!("town: {look}"));
    }
    for (index, stage) in design.stages.iter().enumerate() {
        lines.push(format!(
            "stage {}/{} {} ({}): {}",
            index + 1,
            design.stages.len(),
            stage.id,
            stage.pose.key(),
            stage.sight
        ));
    }
    for thing in &design.things {
        lines.push(format!(
            "thing {} ({}): {}",
            thing.id, thing.name, thing.look
        ));
    }
    if !design.shown_items.is_empty() {
        let shown: Vec<String> = design
            .shown_items
            .iter()
            .map(|shown| format!("{}:{}", shown.owner, shown.item))
            .collect();
        lines.push(format!("items in sight: {}", shown.join(", ")));
    }
    for resident in &design.residents {
        lines.push(format!(
            "resident {} ({}): {}, {}",
            resident.id, resident.display_name, resident.job, resident.look
        ));
    }
    for given in &design.distances {
        lines.push(format!("distance {} {}", given.id, given.distance.key()));
    }
    for placement in &design.placements {
        lines.push(format!(
            "  {}: {} {}, {}",
            placement.character,
            placement.depth.key(),
            placement.side.key(),
            placement.doing
        ));
    }
    let left = if design.left_behind.is_empty() {
        "none".to_owned()
    } else {
        design.left_behind.join(", ")
    };
    lines.push(format!("left behind: {left}"));
    lines.join("\n")
}

pub(super) fn brief_text(brief: &PlateBrief) -> String {
    let mut lines = vec![format!("prompt: {}", brief.prompt)];
    for card in &brief.references {
        let portrait = card.portrait.as_deref().unwrap_or("none");
        lines.push(format!(
            "reference {}: {} (portrait: {portrait})",
            card.character, card.look
        ));
    }
    lines.join("\n")
}
