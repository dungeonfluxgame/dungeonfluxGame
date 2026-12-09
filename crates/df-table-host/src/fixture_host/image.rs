//! The fixture's picture backend: one small valid PNG of the size of a plate for every request,
//! with no call and no delay.

use std::sync::OnceLock;
use std::time::Duration;

use futures_util::future::BoxFuture;
use sha2::{Digest, Sha256};

use crate::imagegen::backend::{BackendError, ImageBackend};
use crate::imagegen::model::{BackendRequest, GeneratedImage};

/// The size of a plate, in pixels (the size the real backends report).
const WIDTH_PX: u32 = 1_672;
const HEIGHT_PX: u32 = 941;

/// The backend of `DF_IMAGERY_BACKEND=fixture`.
#[derive(Debug, Clone, Copy)]
pub struct FixtureImages;

/// A plate-sized grey as a PNG, made once.
fn plate() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, WIDTH_PX, HEIGHT_PX);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        if let Ok(mut writer) = encoder.write_header() {
            let grey = vec![0x80_u8; WIDTH_PX as usize * HEIGHT_PX as usize];
            // Best-effort fixture PNG encoding; return whatever bytes were written.
            let _ = writer.write_image_data(&grey);
        }
        bytes
    })
}

impl ImageBackend for FixtureImages {
    fn name(&self) -> &'static str {
        "fixture"
    }

    fn check(&self) -> Result<(), BackendError> {
        Ok(())
    }

    fn generate<'a>(
        &'a self,
        _request: &'a BackendRequest,
        _deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        Box::pin(async move {
            let bytes = plate().to_vec();
            let digest = Sha256::digest(&bytes);
            Ok(GeneratedImage {
                sha256_hex: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
                bytes,
                mime: "image/png".to_owned(),
                width_px: WIDTH_PX,
                height_px: HEIGHT_PX,
                duration: Duration::ZERO,
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}
