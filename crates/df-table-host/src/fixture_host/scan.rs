//! The fixture's scan supplier: every picture holds as many people as the baseline says (one when
//! it says nothing), standing rectangles side by side, so a layout has regions to name and no
//! supplier is called.

use df_imagery::oneshot_segment::{
    AnalysisMask, AnalysisMaskRun, AnalysisMaskSet, AnalysisUnit, SegmentPhases,
    SegmentationPrompt, Segmented,
};
use df_imagery::source_header;

use crate::locate::request::LocateError;

/// How wide and tall each person is, and how far apart they stand, in thousandths of the picture.
const WIDTH_PERMILLE: u32 = 80;
const GAP_PERMILLE: u32 = 40;
const HEIGHT_PERMILLE: u32 = 500;

/// The masks of the picture `source`: `people` people, left to right.
pub(crate) fn masks_of(
    source: &[u8],
    prompt: SegmentationPrompt,
    people: u32,
) -> Result<Segmented, LocateError> {
    let header = source_header(source).map_err(|_| LocateError::Stopped)?;
    let (width, height) = (header.dimensions.width_px(), header.dimensions.height_px());
    let (wide, tall) = (
        width * WIDTH_PERMILLE / 1_000,
        height * HEIGHT_PERMILLE / 1_000,
    );
    let (gap, top) = (width * GAP_PERMILLE / 1_000, height / 4);
    let score = AnalysisUnit::new(0.9).map_err(|_| LocateError::Stopped)?;
    let instances = (0..people)
        .map(|index| {
            let left = gap + index * (wide + gap);
            AnalysisMask {
                index,
                score,
                runs: (top..top + tall)
                    .map(|row| AnalysisMaskRun {
                        start: row * width + left,
                        length: wide,
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(Segmented {
        masks: AnalysisMaskSet {
            prompt,
            width_px: width,
            height_px: height,
            instances,
        },
        phases: SegmentPhases {
            prepare_ms: 0,
            submit_ms: 0,
            resume_ms: 0,
        },
    })
}
