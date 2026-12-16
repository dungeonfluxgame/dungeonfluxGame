//! Plate delivery, scanning, inserts, reveals, and declared-action plate rendering pipelines.

use std::time::{Duration, Instant};

use df_playground::fixture::PlateKind;

use super::request::{
    Painting, PlateFailure, PlateStep, at, fit_pictures, insert_request, picture_prompt,
    plate_request,
};
use super::scene::{
    caption_change, change, current_caption, drop_stale_bubbles, keeps_own_cast, layout_of,
    put_backdrop, put_title_back, start_spinner,
};
use super::screen::{
    Captioned, RevealTicket, RoomTurn, SharedScreen, Shown, claim, claim_reveal, claim_screen,
    not_shown,
};
use super::sheets::{backend_size, generate, image_limits, reference_sheets};
use crate::dev_client::{post_json, reply_value};
use crate::imagegen::{Priority, SheetPick};
use crate::locate::cli::show as show_layout;
use crate::locate::request::{
    CharacterRequest, IdentifiedLayout, IdentifyRequest, LocateReply, LocateRequest, LocatedLayout,
};
use crate::locate::routes::path as locate_path;
use crate::movement::brief::BriefStyle;
use crate::persona::converse::{Table, Turn};
use crate::persona::people_check::{ATTEMPTS, Verified, verified};

/// Makes the plate `name` from the talk and puts it behind the scene: the prompt is the talk's
/// (see `picture_prompt`) and the characters are the table's.
pub(in crate::persona) async fn make_plate(
    port: u16,
    name: &str,
    table: &Table,
    history: &[Turn],
) -> Result<String, PlateFailure> {
    let characters = table
        .speakers()
        .iter()
        .map(|speaker| CharacterRequest {
            name: speaker.id.clone(),
            display_name: Some(speaker.display_name.clone()),
            description: Some(speaker.job.clone()),
            portrait: None,
        })
        .collect();
    let painting = Painting {
        prompt: &picture_prompt(table, history),
        avoid: &BriefStyle::default().avoid,
        sheets: &[],
    };
    deliver_plate(port, name, &painting, characters, None).await
}

/// Makes the plate `name` from `painting` (an edit of `base`, a picture of the media library, when
/// given) and puts it behind the scene, with `characters` located and named in it. The spinner
/// title is shown from the start and the title that was there is put back at the end, also when a
/// step failed; the failure is that of the step, and a title that could not be put back is not
/// hidden by it.
pub(crate) async fn deliver_plate(
    port: u16,
    name: &str,
    painting: &Painting<'_>,
    characters: Vec<CharacterRequest>,
    base: Option<&str>,
) -> Result<String, PlateFailure> {
    let before = start_spinner(port).await.map_err(at(PlateStep::Title))?;
    let alone = RoomTurn {
        number: 1,
        screen: SharedScreen::default(),
        cast_from: None,
        cued: false,
        emergency: None,
    };
    let made = make_frame(port, name, painting, characters, base, alone)
        .await
        .map(|shown| shown.summary);
    let restored = put_title_back(port, before).await;
    match (made, restored) {
        (Ok(summary), Ok(())) => Ok(summary),
        (Err(failure), _) => Err(failure),
        (Ok(_), Err(error)) => Err(at(PlateStep::Title)(error)),
    }
}

/// Makes the plate `name` and puts it behind the scene, as `deliver_plate` does but without the
/// spinner (its caller shows one), and only at its `turn`: a frame made alongside an earlier one
/// waits for that one to be shown, so an older picture never replaces a newer one, and waits
/// while an insert holds the screen. Bubbles of characters not in the new picture are taken away.
pub(in crate::persona) async fn make_frame(
    port: u16,
    name: &str,
    painting: &Painting<'_>,
    characters: Vec<CharacterRequest>,
    base: Option<&str>,
    turn: RoomTurn,
) -> Result<Shown, PlateFailure> {
    let present: Vec<String> = characters
        .iter()
        .map(|character| character.name.clone())
        .collect();
    let shown = build(port, name, painting, characters, base, &turn).await?;
    drop_stale_bubbles(port, &present)
        .await
        .map_err(at(PlateStep::Backdrop))?;
    Ok(shown)
}

/// What an insert is made from and shown with (see [`make_insert`]).
pub(in crate::persona) struct InsertRequest<'a> {
    /// The insert's name in the media library.
    pub name: &'a str,
    pub prompt: &'a str,
    /// What the picture must not show.
    pub avoid: &'a [String],
    /// The close-up the item's reference sheet keeps: shown again, none made.
    pub drawn: Option<&'a str>,
    /// The picture it cuts away from, whose cast the scene keeps.
    pub room: &'a str,
    /// A found clue's words, for the caption bar.
    pub caption: Option<&'a str>,
    /// The item's name that titles the caption (its reference sheet's).
    pub caption_title: Option<&'a str>,
    /// How long the insert holds the screen.
    pub hold: Duration,
}

/// Makes the insert `request.name` (a cut to an item filling the screen) and puts it behind the
/// scene as soon as it is made and the last picture has been up the screen's least time: it waits
/// for no room frame, and holds the screen for `hold`, so a room frame that finishes meanwhile
/// waits. It is painted anew from the item's look, never an edit of the room (`insert_request`).
/// Nobody's face is in it, so it is not scanned: it is shown with the layout of `room`, the
/// picture it cuts away from, so the scene keeps its cast (who may speak, and where their bubbles
/// sit) while the camera is on the item. With a `caption` (a found clue's words, titled by
/// `caption_title`), the scene's caption bar shows it from the moment the insert is up; the
/// caption it replaced is answered, to be put back with the room. With `drawn` (the close-up an
/// item's reference sheet keeps), that picture is shown again and none is made, so the item looks
/// the same each time. The picture shown is answered too, for the sheet to keep.
pub(in crate::persona) async fn make_insert(
    port: u16,
    screen: &SharedScreen,
    request: InsertRequest<'_>,
) -> Result<(String, String, Option<Captioned>), PlateFailure> {
    let InsertRequest {
        name,
        prompt,
        avoid,
        drawn,
        room,
        caption,
        caption_title,
        hold,
    } = request;
    let picture = match drawn {
        Some(drawn) => drawn.to_owned(),
        None => {
            let painting = Painting {
                prompt,
                avoid,
                sheets: &[],
            };
            let size = backend_size(port).await.map_err(at(PlateStep::Generate))?;
            generate(port, insert_request(name, &painting, size)).await?
        }
    };
    let layout = layout_of(port, room).await?;
    // A clue's close-up waits out the one before it, so each is up its whole hold and its words
    // can be read (dungeon run 5: two went up 8 s apart).
    claim_screen(screen, true, Some(hold)).await;
    // The caption to put back is read once the screen is this insert's: read before the wait, it
    // was the last clue's own words, which then came back over the room (dungeon run 6).
    let before = match caption {
        Some(_) => Some(
            current_caption(port)
                .await
                .map_err(at(PlateStep::Caption))?,
        ),
        None => None,
    };
    put_backdrop(port, &picture, Some(layout), PlateKind::CloseUp).await?;
    let captioned = match (caption, before) {
        (Some(text), Some(before)) => {
            change(port, &caption_change(text, caption_title))
                .await
                .map_err(at(PlateStep::Caption))?;
            Some(Captioned { before })
        }
        _ => None,
    };
    Ok((
        format!(
            "insert {name}: {picture} is behind the scene, with the cast of {room}{}{}",
            if drawn.is_some() {
                ", its sheet's picture"
            } else {
                ""
            },
            if captioned.is_some() {
                ", captioned"
            } else {
                ""
            }
        ),
        picture,
        captioned,
    ))
}

/// Cuts to `picture`, a picture the library already holds (a finished painting), as it is: nothing
/// is made and no model is asked. It is shown full frame with the layout of `room`, the picture it
/// cuts away from, so the scene keeps its cast, and the scene's caption bar shows `caption` (the
/// caption it replaced is answered, to be put back with the room). It is shown at once
/// (`claim_reveal`) and holds the screen for `hold`.
pub(in crate::persona) async fn make_reveal(
    port: u16,
    screen: &SharedScreen,
    reveal: Reveal<'_>,
    mut ticket: RevealTicket,
) -> Result<(String, Option<Captioned>), PlateFailure> {
    let Reveal {
        name,
        picture,
        room,
        caption,
        hold,
    } = reveal;
    let layout = layout_of(port, room).await?;
    claim_reveal(screen, &mut ticket, hold).await;
    let before = match caption {
        Some(_) => Some(
            current_caption(port)
                .await
                .map_err(at(PlateStep::Caption))?,
        ),
        None => None,
    };
    put_backdrop(port, picture, Some(layout), PlateKind::CloseUp).await?;
    let captioned = match (caption, before) {
        (Some(text), Some(before)) => {
            change(port, &caption_change(text, None))
                .await
                .map_err(at(PlateStep::Caption))?;
            Some(Captioned { before })
        }
        _ => None,
    };
    Ok((
        format!(
            "reveal {name}: {picture} is behind the scene, with the cast of {room}{}",
            if captioned.is_some() {
                ", captioned"
            } else {
                ""
            }
        ),
        captioned,
    ))
}

/// What a revealed picture is shown with (see [`make_reveal`]).
pub(in crate::persona) struct Reveal<'a> {
    /// The reveal's name, for the transcript.
    pub name: &'a str,
    /// The picture of the media library to show.
    pub picture: &'a str,
    /// The picture it cuts away from, whose cast the scene keeps.
    pub room: &'a str,
    /// The words for the caption bar.
    pub caption: Option<&'a str>,
    /// How long it holds the screen.
    pub hold: Duration,
}

/// A plate in the media library with its scan, not put on screen by its making: kept from before,
/// or painted, scanned and named now.
pub(in crate::persona) struct ScannedPlate {
    /// Its media library name.
    pub picture: String,
    /// How it was made; none when it was kept, not rendered again.
    pub made: Option<PlateMade>,
}

/// What painting, scanning and naming a plate found.
pub(in crate::persona) struct PlateMade {
    /// How many regions the scan found.
    pub regions: usize,
    /// How many of the characters asked for were named in it, of `asked`.
    pub named: usize,
    pub asked: usize,
    /// Which pictures it was drawn after, and which found no room.
    pub sheets_note: String,
    /// When its making began.
    pub since: Instant,
}

/// Makes the plate `name` from `painting` (an edit of `base` when given) with `characters`
/// located and named in it, and shows it nowhere. A plate already in the library with its scan is
/// kept, not rendered again: the name is its identity (a generated plate is stored as
/// `<name>.png`). Use a new name to render a new one.
pub(in crate::persona) async fn scan_plate(
    port: u16,
    name: &str,
    painting: &Painting<'_>,
    characters: Vec<CharacterRequest>,
    base: Option<&str>,
) -> Result<ScannedPlate, PlateFailure> {
    scan_plate_with(
        port,
        name,
        painting,
        characters,
        base,
        (Priority::Normal, None),
    )
    .await
}

/// [`scan_plate`] with the picture's urgency for the image backend and the view of the people's
/// reference sheets it is shown (none: the request's own, see `SheetPick`).
pub(in crate::persona) async fn scan_plate_with(
    port: u16,
    name: &str,
    painting: &Painting<'_>,
    characters: Vec<CharacterRequest>,
    base: Option<&str>,
    (priority, sheet): (Priority, Option<SheetPick>),
) -> Result<ScannedPlate, PlateFailure> {
    let kept = format!("{name}.png");
    if show_layout(port, &kept).await.is_ok() {
        return Ok(ScannedPlate {
            picture: kept,
            made: None,
        });
    }
    let since = Instant::now();
    // The pictures a plate is drawn after are as many as the host's image backend takes: the
    // people's sheets first, then the things' close-ups (owner, 2026-11-09).
    let limits = image_limits(port)
        .await
        .map_err(at(PlateStep::References))?;
    let room = limits
        .maximum_pictures
        .saturating_sub(usize::from(base.is_some()));
    let people = reference_sheets(port, &characters).await?;
    let fitted = fit_pictures(room, people, painting.sheets);
    let mut attached: Vec<&str> = fitted.people.iter().map(String::as_str).collect();
    attached.extend(fitted.things.iter().map(|thing| thing.picture.as_str()));
    let mut sheets_note = if attached.is_empty() {
        "no reference sheets".to_owned()
    } else {
        format!("drawn after {}", attached.join(", "))
    };
    if !fitted.dropped.is_empty() {
        sheets_note.push_str(&format!(
            "; no room for {} (the backend takes {} pictures)",
            fitted.dropped.join(", "),
            limits.maximum_pictures
        ));
    }
    let mut request = plate_request(name, painting, base, fitted);
    request.priority = priority;
    request.sheet = sheet;
    let picture = generate(port, request).await?;
    let located: LocateReply<LocatedLayout> = post_json(
        port,
        locate_path::LOCATE,
        &LocateRequest {
            picture: picture.clone(),
            prompt: None,
            masks: None,
        },
    )
    .await
    .map_err(at(PlateStep::Locate))?;
    let located = reply_value(located).map_err(at(PlateStep::Locate))?;
    let identified: LocateReply<IdentifiedLayout> = post_json(
        port,
        locate_path::LOCATE_IDENTIFY,
        &IdentifyRequest {
            picture: picture.clone(),
            characters,
            min_confidence_permille: None,
        },
    )
    .await
    .map_err(at(PlateStep::Identify))?;
    let identified = reply_value(identified).map_err(at(PlateStep::Identify))?;
    let named = identified
        .rows
        .iter()
        .filter(|row| row.region.is_some() && row.outcome.key() == "named")
        .count();
    Ok(ScannedPlate {
        picture,
        made: Some(PlateMade {
            regions: located.layout.regions().len(),
            named,
            asked: identified.rows.len(),
            sheets_note,
            since,
        }),
    })
}

async fn build(
    port: u16,
    name: &str,
    painting: &Painting<'_>,
    characters: Vec<CharacterRequest>,
    base: Option<&str>,
    turn: &RoomTurn,
) -> Result<Shown, PlateFailure> {
    let scanned = scan_plate_with(
        port,
        name,
        painting,
        characters,
        base,
        (turn.priority(), turn.sheet(base)),
    )
    .await?;
    show_scanned(port, name, scanned, turn).await
}

/// Puts the scanned plate `name` behind the scene at its `turn`, or says it was not shown.
pub(in crate::persona) async fn show_scanned(
    port: u16,
    name: &str,
    scanned: ScannedPlate,
    turn: &RoomTurn,
) -> Result<Shown, PlateFailure> {
    let ScannedPlate { picture, made } = scanned;
    let Some(made) = made else {
        if !claim(turn).await {
            return Ok(not_shown(turn, name, true, None));
        }
        put_backdrop(port, &picture, None, PlateKind::Room).await?;
        return Ok(Shown {
            summary: format!(
                concat!(
                    "plate {}: kept {} and its scan, not rendered again; the characters in it ",
                    "are as named before"
                ),
                name, picture
            ),
            own_cast: true,
            captioned: None,
            on_screen: true,
            dropped: None,
            making: None,
        });
    };
    // A tighter shot that leaves someone out does not take them out of the scene: the frame is
    // shown with the cast of the picture it replaces, so they can go on speaking (run 61: an
    // extreme close-up named only the keeper, and three lines were refused). A frame asked to draw
    // only some of the room is short of the room too (town to tomb run 6: a close-up of one hero
    // named all it was asked for, and the other hero and the baker left the scene).
    let room = match &turn.cast_from {
        Some(room) => Some((room.clone(), layout_of(port, room).await?)),
        None => None,
    };
    let frame_names = match &room {
        Some(_) => layout_of(port, &picture)
            .await
            .map(|layout| layout.names().into_iter().map(str::to_owned).collect())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let room_names: Option<Vec<&str>> = room.as_ref().map(|(_, layout)| layout.names());
    let own_cast = keeps_own_cast(
        (made.named, made.asked),
        room_names.as_deref(),
        &frame_names.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let kept_cast = if own_cast { None } else { room };
    let making = Some(made.since.elapsed());
    if !claim(turn).await {
        return Ok(not_shown(turn, name, own_cast, making));
    }
    let cast_note = kept_cast.as_ref().map_or_else(String::new, |(room, _)| {
        format!(", with the cast of {room}")
    });
    let kept_cast_shown = kept_cast.is_some();
    match kept_cast {
        Some((_, layout)) => {
            put_backdrop(port, &picture, Some(layout), PlateKind::RoomKeptCast).await?;
        }
        None => put_backdrop(port, &picture, None, PlateKind::Room).await?,
    }
    Ok(Shown {
        summary: format!(
            "plate {name}: {picture} is behind the scene ({} regions found, {} of {} characters \
             named; {}){cast_note} cast={}",
            made.regions,
            made.named,
            made.asked,
            made.sheets_note,
            if kept_cast_shown { "room" } else { "own" }
        ),
        own_cast,
        captioned: None,
        on_screen: true,
        dropped: None,
        making,
    })
}

/// One way of painting a declared plate: its name in the library, what it is painted from and the
/// picture it edits, when it edits one.
pub(in crate::persona) struct Attempt<'a> {
    pub name: String,
    pub painting: Painting<'a>,
    pub base: Option<&'a str>,
}

/// What making a declared plate came to.
pub(in crate::persona) struct DeclaredMade {
    /// What was done: shown, superseded, or refused for showing more people than the cast.
    pub shown: Shown,
    /// The accepted attempt's picture in the library, which keeps its own scan as its layout.
    pub picture: Option<String>,
    /// Which attempt (from 1) is the picture, or the last one made when it was refused.
    pub attempt: u8,
    /// How long each attempt made took.
    pub makings: Vec<Duration>,
    /// How many people the last attempt showed, when every attempt showed more than the cast.
    pub rejected: Option<usize>,
}

/// Makes a declared plate by `attempts` (the first as the caller chose, the second a fresh paint),
/// checking each against the cast (`people_check`): the first that shows no more people than the
/// `characters` is shown at its `turn`; when every attempt shows more, nothing is shown and the
/// scene stays as it is. Every attempt is made first in the backend's own line.
pub(in crate::persona) async fn make_declared(
    port: u16,
    attempts: [Attempt<'_>; 2],
    characters: Vec<CharacterRequest>,
    turn: RoomTurn,
) -> Result<DeclaredMade, PlateFailure> {
    let present: Vec<String> = characters
        .iter()
        .map(|character| character.name.clone())
        .collect();
    let made = verified(characters.len(), |attempt| {
        let way = &attempts[usize::from(attempt) - 1];
        let characters = characters.clone();
        let urgency = (turn.priority(), turn.sheet(way.base));
        async move {
            let scanned = scan_plate_with(
                port,
                &way.name,
                &way.painting,
                characters,
                way.base,
                urgency,
            )
            .await?;
            let (people, making) = scanned
                .made
                .as_ref()
                .map_or((None, Duration::ZERO), |made| {
                    (Some(made.regions), made.since.elapsed())
                });
            Ok((scanned, people, making))
        }
    })
    .await?;
    let makings = made.makings;
    match made.verdict {
        Verified::Accepted { plate, attempt } => {
            let name = &attempts[usize::from(attempt) - 1].name;
            let picture = plate.picture.clone();
            let shown = show_scanned(port, name, plate, &turn).await?;
            drop_stale_bubbles(port, &present)
                .await
                .map_err(at(PlateStep::Backdrop))?;
            Ok(DeclaredMade {
                shown,
                picture: Some(picture),
                attempt,
                makings,
                rejected: None,
            })
        }
        Verified::Rejected { found } => Ok(DeclaredMade {
            shown: Shown {
                summary: format!(
                    "plate {}: made twice with {found} people for a cast of {}, not shown",
                    attempts[0].name,
                    present.len()
                ),
                own_cast: false,
                captioned: None,
                on_screen: false,
                dropped: None,
                making: None,
            },
            picture: None,
            attempt: ATTEMPTS,
            makings,
            rejected: Some(found),
        }),
    }
}
