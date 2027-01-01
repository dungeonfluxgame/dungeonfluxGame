//! Strip prompt construction, cancellable image job execution, and 3-panel RGBA slicing.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use df_imagery::expression_strip::{
    ExpressionStripOptions, STRIP_VARIATIONS, build_expression_strip_prompt, slice_expression_strip,
};

use super::cues::resolve_variation_cues;
use super::island_filter::filter_detached_edge_islands_png;
use super::manifest::{actor_expressions_dir, expression_frame_file_name};
use crate::atomic_file::write_atomically;
use crate::imagegen::{
    Aspect, ImageGenerator, ImageRequest, JobState, MAXIMUM_NAME_CHARS, Purpose, SheetPick,
};
use crate::state::AppState;

/// Shared context passed across strip rendering helpers for a single actor.
pub(in crate::creation::expressions) struct StripRenderContext<'a> {
    pub(in crate::creation::expressions) app: &'a Arc<AppState>,
    pub(in crate::creation::expressions) players_dir: &'a Path,
    pub(in crate::creation::expressions) media_dir: &'a Path,
    pub(in crate::creation::expressions) actor_key: &'a str,
    pub(in crate::creation::expressions) character_summary: &'a str,
    pub(in crate::creation::expressions) ref_names: &'a [String],
}

/// Drop guard that cancels an in-flight `ImageGenerator` job if the owning expression pipeline
/// task is aborted (for example when a hero is unlocked or abandoned).
struct CancelImageJobOnDrop {
    generator: Arc<ImageGenerator>,
    job_id: Option<u64>,
}

impl Drop for CancelImageJobOnDrop {
    fn drop(&mut self) {
        if let Some(job_id) = self.job_id.take() {
            self.generator.cancel(job_id);
        }
    }
}

/// Starts `request` on `generator`, cancels it automatically if the caller future is dropped, and
/// resolves to the stored media file name or an error key.
pub(in crate::creation::expressions) async fn run_image_request(
    generator: &Arc<ImageGenerator>,
    app: &Arc<AppState>,
    request: ImageRequest,
) -> Result<String, String> {
    let started = generator
        .start(app, request)
        .await
        .map_err(|error| error.key().to_owned())?;
    let mut cancel_guard = CancelImageJobOnDrop {
        generator: Arc::clone(generator),
        job_id: Some(started.view.job),
    };
    let finished = started.finished.await;
    cancel_guard.job_id = None;

    match finished {
        Ok(Ok(view)) => match view.state {
            JobState::Stored { provenance, .. } => Ok(provenance.media_file),
            JobState::Failed { error, .. } => Err(error.key().to_owned()),
            JobState::Running => Err("stopped".to_owned()),
        },
        Ok(Err(error)) => Err(error.key().to_owned()),
        Err(_) => Err("stopped".to_owned()),
    }
}

/// Negative-prompt style terms attached to every hero/NPC cutout and reference-sheet image
/// request so models render grounded 35mm live-action dark-fantasy cinema photography instead of
/// painterly oil illustration or digital-art gloss.
pub(in crate::creation::expressions) const CUTOUT_STYLE_AVOID_TERMS: [&str; 15] = [
    "oil painting",
    "painterly",
    "brushstrokes",
    "brushwork",
    "illustration",
    "storybook illustration",
    "digital painting",
    "digital art",
    "digital-painting gloss",
    "heavy ink outlines",
    "concept art",
    "comic",
    "anime",
    "cartoon",
    "3D CGI render",
];

pub(in crate::creation::expressions) fn cutout_style_avoid_terms() -> Vec<String> {
    CUTOUT_STYLE_AVOID_TERMS
        .iter()
        .map(|term| (*term).to_owned())
        .collect()
}

pub(in crate::creation::expressions) async fn generate_and_slice_strip(
    generator: &Arc<ImageGenerator>,
    ctx: &StripRenderContext<'_>,
    mood_key: &str,
    strip_options: ExpressionStripOptions,
) -> Result<Vec<String>, String> {
    let cues = resolve_variation_cues(ctx.app.as_ref(), mood_key);
    let cue_refs = [cues[0].as_str(), cues[1].as_str(), cues[2].as_str()];
    let mut prompt = build_expression_strip_prompt(ctx.character_summary, mood_key, cue_refs);
    prompt.push_str(
        " Art direction: grounded photorealistic live-action dark-fantasy cinema photography shot \
         on a 35mm cinema lens with natural film grain, realistic skin pores, authentic weathered \
         leather, coarse wool, rough linen, and practical film wardrobe matching live-action \
         dark-fantasy film stills; naturalistic even studio lighting that composites seamlessly \
         onto moody 35mm location backdrops; natural, grounded real-human anatomical proportions \
         with realistic head-to-body ratios (never chibi, caricature, or bobblehead head \
         exaggeration, even for gnomes, halflings, or small folk); keep all limbs and hands \
         strictly inside each panel's own 1/3 vertical column with generous green-screen margin \
         between panels so neighboring poses never bleed across boundaries. Strictly NOT an oil \
         painting, visible brushstrokes, heavy ink outlines, comic, anime, cartoon, \
         digital-painting gloss, or 3D CGI render. Strictly PG-13 with no explicit content.",
    );
    let strip_name = strip_media_name(ctx.actor_key, mood_key);
    let avoid = cutout_style_avoid_terms();

    let mut request = ImageRequest::new(
        &prompt,
        &strip_name,
        Some(Purpose::Figure),
        Some(Aspect::WIDE),
    )
    .map_err(|error| error.key().to_owned())?
    .avoiding(&avoid);

    if !ctx.ref_names.is_empty() {
        request = request
            .following(ctx.ref_names)
            .map_err(|error| error.key().to_owned())?
            .showing_sheets(Some(SheetPick::Whole));
    }

    let media_file = run_image_request(generator, ctx.app, request).await?;

    let strip_path = ctx.media_dir.join(&media_file);
    let media_dir = ctx.media_dir.to_path_buf();
    let players_dir = ctx.players_dir.to_path_buf();
    let actor_key = ctx.actor_key.to_owned();
    let mood = mood_key.to_owned();

    tokio::task::spawn_blocking(move || {
        let strip_bytes = std::fs::read(&strip_path).map_err(|_| "strip_unreadable".to_owned())?;
        let sliced = slice_expression_strip(&strip_bytes, &strip_options)
            .map_err(|_| "strip_slice_failed".to_owned())?;
        let out_dir = actor_expressions_dir(&players_dir, &actor_key);
        let mut frame_paths = Vec::with_capacity(STRIP_VARIATIONS);
        for (idx, frame) in sliced.into_iter().enumerate() {
            let number = idx + 1;
            let cleaned_png =
                filter_detached_edge_islands_png(&frame.png_bytes).unwrap_or(frame.png_bytes);
            let file_name = expression_frame_file_name(&mood, number);
            write_atomically(&out_dir, &file_name, &cleaned_png)
                .map_err(|_| "frame_write_failed".to_owned())?;
            let flat_media_name = format!("expr-{actor_key}-{mood}-{number}.png");
            write_atomically(&media_dir, &flat_media_name, &cleaned_png)
                .map_err(|_| "media_frame_write_failed".to_owned())?;
            frame_paths.push(flat_media_name);
        }
        Ok(frame_paths)
    })
    .await
    .map_err(|_| "slice_task_stopped".to_owned())?
}

fn strip_media_name(actor_key: &str, mood_key: &str) -> String {
    let raw = format!("expr-{actor_key}-{mood_key}");
    if raw.len() <= MAXIMUM_NAME_CHARS {
        return raw;
    }
    let digest = Sha256::digest(raw.as_bytes());
    let short_hash = hex_lower(&digest[..6]);
    let suffix = format!("-{short_hash}");
    let prefix_len = MAXIMUM_NAME_CHARS.saturating_sub(suffix.len());
    format!("{}{suffix}", &raw[..prefix_len])
}

pub(in crate::creation::expressions) fn resolve_media_references(
    media_dir: &Path,
    reference_paths: &[PathBuf],
    generator: &ImageGenerator,
) -> Vec<String> {
    let max_refs = generator.backend_limits().maximum_pictures.min(3);
    if max_refs == 0 {
        return Vec::new();
    }
    let mut names = Vec::with_capacity(max_refs);
    for path in reference_paths {
        if names.len() >= max_refs {
            break;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if crate::locate::check_picture_name(file_name).is_err() {
            continue;
        }
        if !media_dir.join(file_name).is_file() {
            continue;
        }
        if !names.iter().any(|existing| existing == file_name) {
            names.push(file_name.to_owned());
        }
    }
    names
}

pub(in crate::creation::expressions) fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}
