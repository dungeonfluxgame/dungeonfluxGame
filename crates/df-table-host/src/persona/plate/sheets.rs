//! Image backend limits/generation, media library checks, and character/inventory reference sheets.

use axum::http::StatusCode;

use df_content::world_bible::Thing;

use super::request::{PlateFailure, PlateStep, at};
use crate::dev::DevError;
use crate::dev_client::{get_json, post_json, reply_value};
use crate::imagegen::model::PictureSize;
use crate::imagegen::request::{BackendView, GenerateReply, GenerateRequest, JobState};
use crate::imagegen::{BackendLimits, Priority, Purpose, routes::path as image_path};
use crate::locate::request::CharacterRequest;
use crate::services::request::{ServicesReply, ServicesReport};
use crate::services::routes::path as services_path;

/// The size the host's image backend makes every picture at, when it was switched to one.
pub(super) async fn backend_size(port: u16) -> Result<Option<PictureSize>, DevError> {
    let view: GenerateReply<BackendView> = get_json(port, image_path::BACKEND).await?;
    Ok(reply_value(view)?.size)
}

/// What the host's image backend takes, from the services report.
pub(crate) async fn image_limits(port: u16) -> Result<BackendLimits, DevError> {
    let reply: ServicesReply<ServicesReport> = get_json(port, services_path::SERVICES).await?;
    Ok(reply_value(reply)?.imagegen.limits)
}

/// The reference sheets of `characters`, in their order, through the one lookup every scene
/// picture uses (`look::routes::path::REFERENCE`): a seated player's hero's sheet from its pack,
/// else `ref-<persona id>.png` when the media library holds it. A character without one is left
/// out. A request that fails, or a refusal, is the failure of the step.
pub(in crate::persona) async fn reference_sheets(
    port: u16,
    characters: &[CharacterRequest],
) -> Result<Vec<String>, PlateFailure> {
    let mut sheets = Vec::new();
    for character in characters {
        let address = format!(
            "{}?character={}",
            crate::look::routes::path::REFERENCE,
            crate::locate::cli::query_value(&character.name)
        );
        let reply: crate::look::request::LookReply<crate::look::request::CharacterSheet> =
            get_json(port, &address)
                .await
                .map_err(at(PlateStep::References))?;
        let found = reply_value(reply).map_err(at(PlateStep::References))?;
        sheets.extend(found.sheet);
    }
    Ok(sheets)
}

/// Whether the media library holds the picture `name` (it answers 404 when not); any other answer
/// is an error.
pub(in crate::persona) async fn library_holds(port: u16, name: &str) -> Result<bool, DevError> {
    let answer = crate::client::head(port, &df_playground::path::media_file(name))
        .await
        .map_err(DevError::Client)?;
    match answer.status {
        StatusCode::OK => Ok(true),
        StatusCode::NOT_FOUND => Ok(false),
        status => Err(DevError::UnexpectedAnswer {
            status,
            body: String::new(),
            reason: Some(format!("the media library's answer for {name}")),
        }),
    }
}

/// What came of the reference sheets of inventory items a picture shows: each item as a sheet (its
/// picture when the library holds one), and the sheets asked for because the library has none
/// yet, or why one could not be asked for.
pub(crate) struct InventorySheets {
    pub sheets: Vec<Thing>,
    pub requested: Vec<String>,
    pub not_requested: Vec<String>,
}

/// The reference sheets of `shown`, items by their owner, in their order (the order the picture's
/// room takes them in). An item whose sheet (`world::inventory::sheet_name`) the
/// library does not hold yet is described in words this time, and its sheet is asked of the image
/// service in the background, so a later picture has it; one already being made is not asked
/// again. A picture never waits for a sheet.
pub(crate) async fn inventory_sheets(
    port: u16,
    shown: &[(String, crate::world::InventoryItem)],
) -> Result<InventorySheets, PlateFailure> {
    let mut made = InventorySheets {
        sheets: Vec::new(),
        requested: Vec::new(),
        not_requested: Vec::new(),
    };
    for (owner, item) in shown {
        let name = crate::world::sheet_name(owner, &item.id);
        let held = library_holds(port, &name)
            .await
            .map_err(at(PlateStep::References))?;
        if !held {
            match request_sheet(port, &name, item).await {
                Ok(()) => made.requested.push(name.clone()),
                Err(error) => made.not_requested.push(format!("{name} ({error})")),
            }
        }
        made.sheets.push(Thing {
            id: item.id.clone(),
            name: item.name.clone(),
            look: item.look.clone(),
            picture: held.then_some(name),
        });
    }
    Ok(made)
}

/// Asks for the reference sheet of each item `applied` brought in from none (a gain from a count
/// of zero), so a new item has its sheet before a picture shows it; a sheet the library holds is
/// not asked for again. Answers the lines for a transcript, one for each sheet asked for and one
/// when the inventory or the image service cannot be reached.
pub(crate) async fn sheets_for_gains(
    port: u16,
    owner: &str,
    applied: &[crate::world::InventoryApplied],
) -> Vec<String> {
    use crate::world::inventory::ChangeKind;
    let gained: Vec<&str> = applied
        .iter()
        .filter(|taken| taken.kind == ChangeKind::Add && taken.before == 0)
        .map(|taken| taken.item.as_str())
        .collect();
    if gained.is_empty() {
        return Vec::new();
    }
    let address = format!(
        "{}?owner={owner}",
        crate::world::inventory::routes::path::INVENTORY_OWNER
    );
    let view: Result<crate::world::inventory::request::InventoryView, DevError> =
        match get_json::<crate::world::inventory::request::InventoryReply<_>>(port, &address).await
        {
            Ok(reply) => reply_value(reply),
            Err(error) => Err(error),
        };
    let shown: Vec<(String, crate::world::InventoryItem)> = match view {
        Ok(view) => view
            .inventory
            .items
            .into_iter()
            .filter(|item| gained.contains(&item.id.as_str()))
            .map(|item| (owner.to_owned(), item))
            .collect(),
        Err(error) => return vec![format!("sheets of the new items not read: {error}")],
    };
    match inventory_sheets(port, &shown).await {
        Ok(made) => made
            .requested
            .iter()
            .map(|name| format!("sheet {name}: none yet, asked for"))
            .chain(
                made.not_requested
                    .iter()
                    .map(|refused| format!("sheet {refused}: not asked for")),
            )
            .collect(),
        Err((_, error)) => vec![format!("sheets of the new items not asked for: {error}")],
    }
}

/// Asks the image service for the reference sheet `name` of `item`, without waiting: the thing
/// alone from two sides on a plain ground, in the house look.
async fn request_sheet(
    port: u16,
    name: &str,
    item: &crate::world::InventoryItem,
) -> Result<(), DevError> {
    let (prompt, avoid) = crate::imagegen::cli::with_look(
        format!(
            "a reference sheet of one thing, {}: {}. The thing alone, whole and sharp, seen from \
             the front and at three-quarters, side by side on a plain mid-grey ground.",
            item.name, item.look
        ),
        None,
    )
    .map_err(DevError::Command)?;
    let request = GenerateRequest {
        prompt,
        name: name.trim_end_matches(".png").to_owned(),
        purpose: Some(Purpose::Portrait),
        aspect: None,
        wait: false,
        base: None,
        references: Vec::new(),
        things: Vec::new(),
        avoid,
        left_out: Vec::new(),
        priority: Priority::Normal,
        sheet: None,
    };
    let reply: GenerateReply<crate::imagegen::request::JobView> =
        post_json(port, image_path::GENERATE, &request).await?;
    reply_value(reply).map(|_| ())
}

/// The media library's name of the reference sheet of the persona `id`.
pub(crate) fn reference_sheet_name(id: &str) -> String {
    format!("ref-{id}.png")
}

/// Generates the plate `request` asks for, waiting for it, and gives the stored picture's file
/// name.
pub(super) async fn generate(port: u16, request: GenerateRequest) -> Result<String, PlateFailure> {
    let generated: GenerateReply<crate::imagegen::request::JobView> =
        post_json(port, image_path::GENERATE, &request)
            .await
            .map_err(at(PlateStep::Generate))?;
    let job = reply_value(generated).map_err(at(PlateStep::Generate))?;
    let JobState::Stored { provenance, .. } = job.state else {
        return Err(at(PlateStep::Generate)(DevError::PlateNotStored {
            name: job.name,
        }));
    };
    Ok(provenance.media_file)
}
