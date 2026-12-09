//! A QR code's modules and the room code the join link carries: the shared vocabulary of the
//! table host (which makes both), the portal (which checks a link's code and renders nothing)
//! and the phone and television clients (which draw them).

use serde::{Deserialize, Serialize};

/// How many characters a room code has.
pub const ROOM_CODE_CHARACTERS: usize = 6;
/// The characters a room code is made of: capitals and digits that cannot be read as another (no
/// `0`/`O`, `1`/`I`/`L`).
pub const ROOM_CODE_ALPHABET: &str = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
/// The widest QR code (version 40), in modules.
pub const QR_MOST_MODULES: u16 = 177;

/// A QR code's modules, made by the host from the join link: `width` by `width`, row by row,
/// `1` for a dark module and `0` for a light one, without the light border around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QrModules {
    pub width: u16,
    pub dark: String,
}

impl QrModules {
    /// Whether the modules are a square of `width` from 1 to `QR_MOST_MODULES`, each `0` or `1`.
    pub fn is_valid(&self) -> bool {
        let width = usize::from(self.width);
        (1..=QR_MOST_MODULES).contains(&self.width)
            && self.dark.len() == width * width
            && self
                .dark
                .bytes()
                .all(|module| module == b'0' || module == b'1')
    }

    /// The dark modules, as (column, row) from the top left.
    pub fn dark_cells(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let width = usize::from(self.width).max(1);
        self.dark
            .bytes()
            .enumerate()
            .filter(|(_, module)| *module == b'1')
            .map(move |(index, _)| (index % width, index / width))
    }
}

/// The room code `typed` names, written as the table writes it (capitals, without the spaces or
/// dashes a player may type between), or `None` when it is not one.
pub fn room_code(typed: &str) -> Option<String> {
    let mut code = [0_u8; ROOM_CODE_CHARACTERS];
    let mut count = 0;
    for character in typed
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
    {
        if count == ROOM_CODE_CHARACTERS {
            return None;
        }
        let byte = u8::try_from(character.to_ascii_uppercase()).ok()?;
        if !ROOM_CODE_ALPHABET.as_bytes().contains(&byte) {
            return None;
        }
        code[count] = byte;
        count += 1;
    }
    if count != ROOM_CODE_CHARACTERS {
        return None;
    }
    let mut out = String::with_capacity(ROOM_CODE_CHARACTERS);
    for byte in code {
        out.push(char::from(byte));
    }
    Some(out)
}

/// Whether `text` is exactly a room code as the table writes it: `ROOM_CODE_CHARACTERS` characters
/// of `ROOM_CODE_ALPHABET`, capitals only, nothing to normalize.
pub fn is_room_code(text: &str) -> bool {
    text.len() == ROOM_CODE_CHARACTERS
        && text
            .as_bytes()
            .iter()
            .all(|byte| ROOM_CODE_ALPHABET.as_bytes().contains(byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_modules_are_a_square_of_zeros_and_ones_and_list_their_dark_cells() {
        let modules = QrModules {
            width: 2,
            dark: "1001".to_owned(),
        };
        assert!(modules.is_valid());
        assert_eq!(
            modules.dark_cells().collect::<Vec<_>>(),
            vec![(0, 0), (1, 1)]
        );
        for (width, dark) in [(0, ""), (2, "100"), (2, "10x1"), (178, "")] {
            let wrong = QrModules {
                width,
                dark: dark.to_owned(),
            };
            assert!(!wrong.is_valid(), "{width} {dark}");
        }
    }

    #[test]
    fn a_room_code_is_exactly_six_unambiguous_capitals_or_digits() {
        assert!(is_room_code("ABC234"));
        for refused in [
            "abc234", "ABC23", "ABC2345", "ABC0O1", "ABCI23", "AB C23", "ABC-23", "",
        ] {
            assert!(!is_room_code(refused), "{refused}");
        }
        assert_eq!(room_code("abc-234").as_deref(), Some("ABC234"));
        assert_eq!(room_code("ABC 0O1"), None);
    }
}
