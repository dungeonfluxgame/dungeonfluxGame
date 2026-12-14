//! The names of the phone's bar and control drawings. A drawing the shared `overlay::Glyph` set
//! has (the dice, the book, the pencil) is that one; the rest are line drawings of this crate.
//! Every one is built by `dom::line_svg` in the current text colour.

use serde::{Deserialize, Serialize};

use crate::overlay::Glyph;

/// A drawing for a tab or a control of the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneGlyph {
    Story,
    Act,
    Talk,
    Roll,
    Bag,
    Clues,
    Map,
    Hero,
    Notebook,
    More,
    Close,
    Warning,
    Wifi,
    Inbox,
    SoundOn,
    SoundOff,
    Compute,
    Pause,
    Leave,
    Credits,
    Look,
    ChevronRight,
    Mic,
    Send,
    Check,
    Trash,
    Expand,
    Overflow,
}

impl PhoneGlyph {
    /// The inside of the glyph's 24 by 24 `svg`, drawn with strokes.
    pub fn markup(self) -> &'static str {
        match self {
            Self::Story => Glyph::Book.markup(),
            Self::Act => r#"<path d="M13 2L4.5 13.5h6L9 22l9-12h-6z"/>"#,
            Self::Talk => r#"<path d="M4 5h16v11H11l-4.5 4v-4H4z"/><path d="M8 9.5h8M8 12.5h5"/>"#,
            Self::Roll => Glyph::Dice.markup(),
            Self::Bag => {
                concat!(
                    r#"<path d="M7 8V6a5 5 0 0 1 10 0v2"/>"#,
                    r#"<path d="M5 8h14l1 12H4z"/>"#,
                    r#"<path d="M9 13h6"/>"#,
                )
            }
            Self::Clues => {
                concat!(
                    r#"<circle cx="10.5" cy="10.5" r="6.5"/>"#,
                    r#"<path d="M15.5 15.5L21 21"/>"#,
                    r#"<path d="M8 10.5h5"/>"#,
                )
            }
            Self::Map => {
                concat!(
                    r#"<path d="M3 6l6-2.5 6 2.5 6-2.5v14.5l-6 2.5-6-2.5-6 2.5z"/>"#,
                    r#"<path d="M9 3.5v14.5M15 6v14.5"/>"#,
                )
            }
            Self::Hero => {
                concat!(
                    r#"<circle cx="12" cy="8" r="4.2"/>"#,
                    r#"<path d="M4 21c0-4.8 3.4-7.5 8-7.5s8 2.7 8 7.5z"/>"#,
                )
            }
            Self::Notebook => Glyph::Pencil.markup(),
            Self::More => {
                concat!(
                    r#"<circle cx="5.5" cy="12" r="1.4"/>"#,
                    r#"<circle cx="12" cy="12" r="1.4"/>"#,
                    r#"<circle cx="18.5" cy="12" r="1.4"/>"#,
                )
            }
            Self::Close => r#"<path d="M5.5 5.5l13 13M18.5 5.5l-13 13"/>"#,
            Self::Warning => r#"<path d="M12 3l10 18H2z"/><path d="M12 10v5M12 18v.5"/>"#,
            Self::Wifi => {
                concat!(
                    r#"<path d="M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0"/>"#,
                    r#"<path d="M8.8 16a5 5 0 0 1 6.4 0"/>"#,
                    r#"<circle cx="12" cy="19.5" r="1"/>"#,
                )
            }
            Self::Inbox => {
                r#"<path d="M3 13l3-8h12l3 8v6H3z"/><path d="M3 13h5l1.5 2.5h5L16 13h5"/>"#
            }
            Self::SoundOn => {
                concat!(
                    r#"<path d="M11 5L6 9H3v6h3l5 4z"/>"#,
                    r#"<path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/>"#,
                )
            }
            Self::SoundOff => {
                concat!(
                    r#"<path d="M11 5L6 9H3v6h3l5 4z"/>"#,
                    r#"<path d="M16 9l5 6M21 9l-5 6"/>"#,
                )
            }
            Self::Compute => {
                concat!(
                    r#"<circle cx="12" cy="12" r="8.5"/>"#,
                    r#"<path d="M12 7v10M9.5 9.8c0-1 1.1-1.8 2.5-1.8s2.5.7 2.5 1.8"#,
                    r#"c0 2.2-5 1.7-5 4.2 0 1.1 1.1 2 2.5 2s2.5-.8 2.5-2"/>"#,
                )
            }
            Self::Pause => {
                concat!(
                    r#"<rect x="6" y="4.5" width="4" height="15" rx="1"/>"#,
                    r#"<rect x="14" y="4.5" width="4" height="15" rx="1"/>"#,
                )
            }
            Self::Leave => {
                concat!(
                    r#"<path d="M10 4H5a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h5"/>"#,
                    r#"<path d="M15 8l4 4-4 4M9 12h10"/>"#,
                )
            }
            Self::Credits => {
                concat!(
                    r#"<path d="M6 3h9l4 4v14H6z"/>"#,
                    r#"<path d="M14 3v5h5M9 12h6M9 16h4"/>"#,
                )
            }
            Self::Look => {
                concat!(
                    r#"<path d="M2 12s3.8-6.5 10-6.5S22 12 22 12s-3.8 6.5-10 6.5S2 12 2 12z"/>"#,
                    r#"<circle cx="12" cy="12" r="2.8"/>"#,
                )
            }
            Self::ChevronRight => r#"<path d="M9 6l6 6-6 6"/>"#,
            Self::Mic => {
                concat!(
                    r#"<rect x="9" y="3" width="6" height="11" rx="3"/>"#,
                    r#"<path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3.5M9 21.5h6"/>"#,
                )
            }
            Self::Send => r#"<path d="M21 3L10 14M21 3l-7 18-4-7-7-4z"/>"#,
            Self::Check => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#,
            Self::Trash => {
                concat!(
                    r#"<path d="M4 7h16M9.5 7V4.5h5V7"/>"#,
                    r#"<path d="M6.5 7l1 13h9l1-13M10 11v6M14 11v6"/>"#,
                )
            }
            Self::Expand => {
                concat!(
                    r#"<path d="M15 4h5v5M9 20H4v-5"/>"#,
                    r#"<path d="M20 4l-6 6M4 20l6-6"/>"#,
                )
            }
            Self::Overflow => {
                concat!(
                    r#"<circle cx="12" cy="5.5" r="1.4"/>"#,
                    r#"<circle cx="12" cy="12" r="1.4"/>"#,
                    r#"<circle cx="12" cy="18.5" r="1.4"/>"#,
                )
            }
        }
    }
}
