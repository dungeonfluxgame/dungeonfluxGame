//! The plate of `persona converse plate=NAME`: a new tv backdrop made from what the characters
//! just said, put behind them while a spinner shows on the scene.
//!
//! A dev tool over routes that already exist, like the rest of `converse`: the image service
//! makes the picture (`media generate`), the imagery API finds the people in it (`media locate`),
//! the text service says which region is which character (`media locate identify`), and a scene
//! change puts the picture behind the figures. The prompt is built here from the table and the
//! latest lines, with no model call, so it is the same for the same talk. The title chip of the
//! scene is the spinner while the picture is made, and is put back whether the plate worked or not.

// TODO(DEV-12): tests for the prompt, the title put back after a failed step and the `plate=`
// option, and a live plate run once a dedicated signed-in Codex home exists (the image service
// refuses the user's own home: it has a config.toml).

mod render;
mod request;
mod scene;
mod screen;
mod sheets;

pub use self::request::PlateStep;

pub(crate) use self::render::deliver_plate;
pub(crate) use self::request::{Painting, PlateFailure, items_that_fit};
pub(crate) use self::sheets::{
    image_limits, inventory_sheets, reference_sheet_name, sheets_for_gains,
};

pub(super) use self::render::{
    Attempt, InsertRequest, Reveal, ScannedPlate, make_declared, make_frame, make_insert,
    make_plate, make_reveal, scan_plate, scan_plate_with, show_scanned,
};
pub(super) use self::request::{fit_pictures, plate_request};
pub(super) use self::scene::{
    drop_stale_bubbles, figures_in, put_caption_back, put_title_back, show_with_cast, start_spinner,
};
pub(super) use self::screen::{
    Captioned, RoomTurn, SharedScreen, Shown, begin_declaration, claim_after_insert,
    claim_after_reveal, queue_reveal,
};
pub(super) use self::sheets::library_holds;

#[cfg(test)]
pub(super) use self::request::{insert_request, with_sheets};
#[cfg(test)]
pub(super) use self::scene::keeps_own_cast;
#[cfg(test)]
pub(super) use self::screen::{
    claim_declared, claim_reveal, claim_room, claim_screen, not_shown, superseded_by,
};
#[cfg(test)]
pub(super) use self::sheets::reference_sheets;
