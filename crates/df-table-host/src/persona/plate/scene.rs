//! Scene title spinner, caption bar, stale bubble removal, stored layout lookup, and backdrop swaps.

use df_playground::fixture::PlateKind;
use df_playground::lobby::change::{RoleplayEdit, ScreenEdit};
use df_playground::lobby::model::SceneTitle;
use df_playground::overlay::Glyph;
use df_playground::scene::{ImageSlot, SceneChange};
use df_scene_layout::SceneLayout;

use super::request::{PlateFailure, PlateStep, at};
use crate::dev::DevError;
use crate::dev_client::{get_json, post_json, reply_value};
use crate::locate::cli::show as show_layout;
use crate::playground::ChangeReply;
use crate::wire::{ControlsReply, route};

/// The title of the scene while the picture is made.
const UPDATING_TITLE: &str = "Updating the scene...";

/// A scene change sent to the host on `port`.
pub(super) async fn change(port: u16, change: &SceneChange) -> Result<(), DevError> {
    let reply: ChangeReply = post_json(port, route::DEV_PLAYGROUND_SCENE, change).await?;
    reply_value(reply).map(|_| ())
}

fn title_change(title: &str, glyph: Glyph) -> SceneChange {
    SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title: Some(title.to_owned()),
                icon: Some(glyph),
                ..RoleplayEdit::default()
            },
        },
    }
}

/// Takes the title bar away, for a scene that had none before the spinner.
fn title_removed() -> SceneChange {
    SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                title_remove: true,
                ..RoleplayEdit::default()
            },
        },
    }
}

/// Sets the scene's caption bar to `text` titled `title` (a close-up's item name), or takes it
/// away when `text` is empty. Any caption change replaces the title: none given clears it.
pub(super) fn caption_change(text: &str, title: Option<&str>) -> SceneChange {
    SceneChange::Screen {
        edit: ScreenEdit::RoleplaySet {
            roleplay: RoleplayEdit {
                caption: Some(text.to_owned()),
                caption_title: title.map(str::to_owned),
                ..RoleplayEdit::default()
            },
        },
    }
}

/// The caption bar the scene shows now through a live change, if one is.
pub(super) async fn current_caption(port: u16) -> Result<Option<String>, DevError> {
    let controls: ControlsReply = get_json(port, route::PLAYGROUND_CONTROLS).await?;
    Ok(controls
        .scene
        .roleplay
        .set_value()
        .and_then(|card| card.caption.clone()))
}

/// Puts `before` back as the scene's caption bar, or takes the bar away when there was none.
pub(in crate::persona) async fn put_caption_back(
    port: u16,
    before: Option<String>,
) -> Result<(), DevError> {
    change(
        port,
        &caption_change(before.as_deref().unwrap_or_default(), None),
    )
    .await
}

/// The title bar the scene shows now through a live change, if one is.
async fn current_title(port: u16) -> Result<Option<SceneTitle>, DevError> {
    let controls: ControlsReply = get_json(port, route::PLAYGROUND_CONTROLS).await?;
    Ok(controls
        .scene
        .roleplay
        .set_value()
        .and_then(|card| card.title.clone()))
}

/// Shows the spinner title on the scene and answers the title it replaced.
pub(in crate::persona) async fn start_spinner(port: u16) -> Result<Option<SceneTitle>, DevError> {
    let before = current_title(port).await?;
    change(port, &title_change(UPDATING_TITLE, Glyph::Spinner)).await?;
    Ok(before)
}

/// Puts `before` back as the scene's title, or takes the title away when there was none. Only
/// the spinner is replaced: a title changed while the picture was made is the newer word and
/// stays (live run 6: the story closed and took the turn cue down under the spinner, and the
/// cue was put back after the ending).
pub(in crate::persona) async fn put_title_back(
    port: u16,
    before: Option<SceneTitle>,
) -> Result<(), DevError> {
    let spinning = current_title(port)
        .await?
        .is_some_and(|title| title.text == UPDATING_TITLE);
    if !spinning {
        return Ok(());
    }
    let put_back = before.map_or_else(title_removed, |title| {
        title_change(&title.text, title.glyph)
    });
    change(port, &put_back).await
}

/// Takes away the bubbles anchored to a character who is not in the new picture: their region is
/// gone from the layout, so they would fall back to a fixed spot over someone else.
pub(in crate::persona) async fn drop_stale_bubbles(
    port: u16,
    present: &[String],
) -> Result<(), DevError> {
    let controls: ControlsReply = get_json(port, route::PLAYGROUND_CONTROLS).await?;
    let Some(card) = controls.scene.roleplay.set_value() else {
        return Ok(());
    };
    let stale: Vec<usize> = card
        .bubbles
        .iter()
        .enumerate()
        .filter(|(_, bubble)| {
            bubble
                .anchor
                .as_ref()
                .is_some_and(|anchor| !present.contains(&anchor.region))
        })
        .map(|(index, _)| index + 1)
        .collect();
    for number in stale.into_iter().rev() {
        let removal = SceneChange::Screen {
            edit: ScreenEdit::RoleplaySet {
                roleplay: RoleplayEdit {
                    bubble_remove: Some(number),
                    ..RoleplayEdit::default()
                },
            },
        };
        change(port, &removal).await?;
    }
    Ok(())
}

/// The stored scan of `picture`: who is in it and where.
pub(super) async fn layout_of(port: u16, picture: &str) -> Result<SceneLayout, PlateFailure> {
    show_layout(port, picture)
        .await
        .map(|stored| stored.layout)
        .map_err(at(PlateStep::Locate))
}

/// How many figures the stored scan of `picture` found, or none when it has no scan to read.
pub(in crate::persona) async fn figures_in(port: u16, picture: &str) -> Option<usize> {
    show_layout(port, picture)
        .await
        .ok()
        .map(|stored| stored.layout.regions().len())
}

/// Whether a frame goes up with its own cast: it named every character it was asked to draw
/// (`named` of `asked`), and, when it replaces a room (`room`, the names of that room's layout),
/// every character the room names is named in the frame too (`frame`). Otherwise it is shown with
/// the room's cast (`PlateKind::RoomKeptCast`), so a frame never shrinks the cast: whoever is in
/// the room can go on speaking while a close-up of one is up.
pub(in crate::persona) fn keeps_own_cast(
    (named, asked): (usize, usize),
    room: Option<&[&str]>,
    frame: &[&str],
) -> bool {
    named == asked && room.is_none_or(|room| room.iter().all(|name| frame.contains(name)))
}

/// Puts the room `picture` behind the scene with the cast of `cast` (its own scan when it is
/// `cast`, otherwise as a room that kept the cast before it).
pub(in crate::persona) async fn show_with_cast(
    port: u16,
    picture: &str,
    cast: &str,
) -> Result<(), PlateFailure> {
    if picture == cast {
        put_backdrop(port, picture, None, PlateKind::Room).await
    } else {
        let layout = layout_of(port, cast).await?;
        put_backdrop(port, picture, Some(layout), PlateKind::RoomKeptCast).await
    }
}

/// Puts `picture` behind the scene as a plate of kind `plate`, with `layout` when given
/// (otherwise the host attaches the picture's own scan, when it has one).
pub(super) async fn put_backdrop(
    port: u16,
    picture: &str,
    layout: Option<SceneLayout>,
    plate: PlateKind,
) -> Result<(), PlateFailure> {
    change(
        port,
        &SceneChange::Image {
            slot: ImageSlot::TvBackdrop,
            media: picture.to_owned(),
            caption: None,
            rotation_degrees: 0,
            slide: None,
            layout,
            plate,
        },
    )
    .await
    .map_err(at(PlateStep::Backdrop))
}
