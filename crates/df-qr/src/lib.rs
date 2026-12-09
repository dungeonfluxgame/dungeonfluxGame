//! The one QR encoder of the workspace: the table host (television lobby, phone link page) and
//! the portal (the session page's phone QR) make every QR code here, so one library, one
//! version and one error mapping serve them all. The `qrcode` types stay inside this crate;
//! callers see `QrModules` and `QrError` only (`planning/coding-style.md`, "Swappable
//! boundaries").
#![forbid(unsafe_code)]

use qrcode::{Color, QrCode, types::QrError as EncodeError};

use df_campaign_wire::QrModules;

/// Why a QR code could not be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrError {
    /// The text does not fit the widest QR code.
    TooLong,
    /// The encoder refused the text for any other reason.
    Encode,
}

impl std::fmt::Display for QrError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::TooLong => "the text is too long for a QR code",
            Self::Encode => "the text could not be made into a QR code",
        })
    }
}

impl std::error::Error for QrError {}

/// The modules of a QR code of `text`, row by row: `width` by `width`, `1` for a dark module and
/// `0` for a light one, without the light border a camera needs (the renderer adds it).
pub fn qr_modules(text: &str) -> Result<QrModules, QrError> {
    let code = QrCode::new(text.as_bytes()).map_err(|error| match error {
        EncodeError::DataTooLong => QrError::TooLong,
        _ => QrError::Encode,
    })?;
    let width = u16::try_from(code.width()).map_err(|_| QrError::TooLong)?;
    let dark = code
        .to_colors()
        .into_iter()
        .map(|color| if color == Color::Dark { '1' } else { '0' })
        .collect();
    Ok(QrModules { width, dark })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_qr_code_of_a_join_link_is_a_valid_square_of_modules() {
        let modules = qr_modules("http://192.168.1.5:7880/play?code=ABC234").expect("fits");
        assert!(modules.is_valid(), "{modules:?}");
        assert!(modules.width >= 21);
        assert!(modules.dark_cells().count() > 0);
    }

    #[test]
    fn text_longer_than_the_widest_code_is_too_long() {
        assert_eq!(qr_modules(&"x".repeat(8_000)), Err(QrError::TooLong));
    }

    #[test]
    fn the_same_text_makes_the_same_modules() {
        assert_eq!(
            qr_modules("https://a.example/play"),
            qr_modules("https://a.example/play")
        );
    }
}
