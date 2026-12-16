//! Plate step errors, prompt construction, reference fitting, and image generation request builders.

use df_content::world_bible::Thing;

use crate::dev::DevError;
use crate::imagegen::model::PictureSize;
use crate::imagegen::request::GenerateRequest;
use crate::imagegen::{Aspect, BackendLimits, Priority, Purpose, ThingReference};
use crate::movement::brief::BriefStyle;
use crate::persona::converse::{Table, Turn};

/// How many of the latest lines the picture is told.
const PICTURE_LINES: usize = 4;
/// The most characters of one line the picture is told.
const PICTURE_LINE_CHARS: usize = 300;

/// The step of the plate that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlateStep {
    /// Asking the media library which characters have a reference sheet.
    References,
    Generate,
    Locate,
    Identify,
    Backdrop,
    /// Reading or setting the scene's caption bar.
    Caption,
    /// Reading the scene's title, showing the spinner over it or putting it back.
    Title,
}

impl PlateStep {
    pub fn key(self) -> &'static str {
        match self {
            Self::References => "references",
            Self::Generate => "generate",
            Self::Locate => "locate",
            Self::Identify => "identify",
            Self::Backdrop => "backdrop",
            Self::Caption => "caption",
            Self::Title => "title",
        }
    }
}

/// The step that failed and why.
pub(crate) type PlateFailure = (PlateStep, Box<DevError>);

pub(super) fn at(step: PlateStep) -> impl FnOnce(DevError) -> PlateFailure {
    move |error| (step, Box::new(error))
}

/// The text the image service is asked to paint: the room, who sits in it (each by what they are
/// and look like, never by name: the image model paints any word it is given, and a name came out
/// on a signboard), and what they have just been talking about. It forbids readable writing,
/// because the page draws the words.
pub(super) fn picture_prompt(table: &Table, history: &[Turn]) -> String {
    let people: Vec<String> = table
        .speakers()
        .iter()
        .map(|speaker| format!("a person ({})", speaker.job))
        .collect();
    let style = BriefStyle::default();
    let mut text = format!(
        concat!(
            "{} the place where they are, everyone together and facing the viewer. Left to ",
            "right: {}. "
        ),
        style.direction,
        people.join("; ")
    );
    let skip = history.len().saturating_sub(PICTURE_LINES);
    if skip < history.len() {
        text.push_str("They have just been talking, and the scene shows what it was about:");
        for turn in &history[skip..] {
            let line: String = turn.line.chars().take(PICTURE_LINE_CHARS).collect();
            text.push_str(&format!(" \"{line}\""));
        }
        text.push(' ');
    }
    text.push_str("Show what they talk about as objects and mood in the room. ");
    text.push_str(&style.writing);
    text
}

/// What a plate is painted from: its prompt, what it must not show (`BriefStyle::avoid`) and the
/// reference sheets of the things it shows (the story's things in sight, what the characters
/// carry, in the order they matter), each attached as its picture when it has one and room is left
/// after the people's sheets, otherwise described in the prompt.
pub(crate) struct Painting<'a> {
    pub prompt: &'a str,
    pub avoid: &'a [String],
    pub sheets: &'a [Thing],
}

/// `prompt` with how each of `sheets` looks, so a frame painted anew draws them as before.
pub(in crate::persona) fn with_sheets(prompt: String, sheets: &[Thing]) -> String {
    if sheets.is_empty() {
        return prompt;
    }
    let looks: Vec<String> = sheets
        .iter()
        .map(|sheet| format!("{}: {}", sheet.name, sheet.look))
        .collect();
    format!(
        "{prompt} The things in sight, the same in every picture: {}",
        looks.join(" ")
    )
}

/// The pictures a plate is drawn after, within its room, and the sheets it describes in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::persona) struct FittedPictures {
    /// The people's reference sheets, in the cast's order.
    pub people: Vec<String>,
    /// The things' close-ups, each with what it shows.
    pub things: Vec<ThingReference>,
    /// The sheets described in words: those with no close-up yet, and those whose close-up found
    /// no room.
    pub described: Vec<Thing>,
    /// The pictures left out for want of room.
    pub dropped: Vec<String>,
}

/// Fills `room` pictures with the people's reference sheets first, then the close-ups of the
/// `sheets` that have one, in order; what does not fit is dropped (a thing whose close-up is
/// dropped is described in words instead).
pub(in crate::persona) fn fit_pictures(
    room: usize,
    mut people: Vec<String>,
    sheets: &[Thing],
) -> FittedPictures {
    let mut dropped = people.split_off(room.min(people.len()));
    let mut things = Vec::new();
    let mut described = Vec::new();
    for sheet in sheets {
        match &sheet.picture {
            Some(picture) if people.len() + things.len() < room => things.push(ThingReference {
                picture: picture.clone(),
                shows: sheet.name.clone(),
            }),
            Some(picture) => {
                dropped.push(picture.clone());
                described.push(sheet.clone());
            }
            None => described.push(sheet.clone()),
        }
    }
    FittedPictures {
        people,
        things,
        described,
        dropped,
    }
}

/// The request the plate `name` is generated with: `painting`, an edit of `base` when given, drawn
/// after the `fitted` pictures, with the sheets they leave in words described in its prompt.
pub(in crate::persona) fn plate_request(
    name: &str,
    painting: &Painting<'_>,
    base: Option<&str>,
    fitted: FittedPictures,
) -> GenerateRequest {
    GenerateRequest {
        prompt: with_sheets(painting.prompt.to_owned(), &fitted.described),
        name: name.to_owned(),
        purpose: Some(Purpose::Plate),
        aspect: None,
        wait: true,
        base: base.map(str::to_owned),
        references: fitted.people,
        things: fitted.things,
        avoid: painting.avoid.to_vec(),
        left_out: fitted.dropped,
        priority: Priority::Normal,
        sheet: None,
    }
}

/// The request the insert `name` is generated with: painted anew from `painting` (never an edit of
/// the room, whose people it would keep, and no reference sheet: nobody's face is in an insert), in
/// the shape of the picture the backend makes when it was switched to a `size`, so the shape asked
/// for is the shape that comes back and nothing is padded to fit.
pub(in crate::persona) fn insert_request(
    name: &str,
    painting: &Painting<'_>,
    size: Option<PictureSize>,
) -> GenerateRequest {
    let mut request = plate_request(name, painting, None, fit_pictures(0, Vec::new(), &[]));
    request.aspect = size.and_then(Aspect::of_size);
    request
}

/// The first of `items` (most noticeable first, the order the picture shows them) that the
/// backend's room for pictures takes once `taken` of them are spoken for (the people's sheets
/// first, then the place's things) and the picture to edit, if any, has its place. What does not
/// fit is left out, never described: a picture that shows few things draws them well.
pub(crate) fn items_that_fit<T>(
    limits: &BackendLimits,
    taken: usize,
    edits_a_picture: bool,
    items: Vec<T>,
) -> Vec<T> {
    let room = limits
        .maximum_pictures
        .saturating_sub(usize::from(edits_a_picture))
        .saturating_sub(taken);
    items.into_iter().take(room).collect()
}
