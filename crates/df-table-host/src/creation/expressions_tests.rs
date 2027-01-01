use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use tempfile::TempDir;

use df_content::persona::emotion::DEFAULT_EMOTIONS;
use df_imagery::expression_strip::ExpressionStripOptions;
use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use super::expressions::{
    EXPRESSION_MANIFEST_SCHEMA_VERSION, EXPRESSION_TALKING_KEY, ExpressionManifest,
    ExpressionSetEntry, ExpressionSetStatus, ExpressionTriggerOutcome, HeroExpressionPipeline,
    TIER_1_KEYS, TIER_2_KEYS, actor_expressions_dir, actor_expressions_manifest_path,
    expression_frame_file_name, expression_frame_relative_path, fallback_mood_key,
    is_valid_actor_key, load_expression_manifest, save_expression_manifest, variation_cues_for,
};
use crate::event_log::EventLog;
use crate::imagegen::{BackendError, BackendRequest, GeneratedImage, ImageBackend, ImageGenerator};
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::state::AppState;

/// Encodes a synthetic 3-panel horizontal RGBA PNG on a `#E8E8E8` studio backdrop with a distinct
/// opaque figure rectangle in each panel so `slice_expression_strip` slices all 3 poses cleanly.
fn synthetic_three_panel_strip_png(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for chunk in pixels.chunks_exact_mut(4) {
        chunk[0] = 0xE8;
        chunk[1] = 0xE8;
        chunk[2] = 0xE8;
        chunk[3] = 255;
    }

    let panel_w = width / 3;
    let colors: [[u8; 4]; 3] = [[190, 48, 48, 255], [48, 170, 64, 255], [48, 82, 200, 255]];
    for (panel_idx, color) in colors.into_iter().enumerate() {
        let ox = (panel_idx as u32) * panel_w;
        let x0 = ox + panel_w / 4;
        let x1 = ox + (panel_w * 3) / 4;
        let y0 = height / 8;
        let y1 = (height * 7) / 8;
        for y in y0..y1 {
            for x in x0..x1 {
                let offset = ((y * width + x) * 4) as usize;
                pixels[offset..offset + 4].copy_from_slice(&color);
            }
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("writes strip png header");
        writer
            .write_image_data(&pixels)
            .expect("writes strip png pixels");
    }
    out
}

struct StubStripImageBackend {
    calls: AtomicUsize,
    delay: Duration,
    last_prompt: std::sync::Mutex<Option<String>>,
}

impl StubStripImageBackend {
    fn ok() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            delay: Duration::ZERO,
            last_prompt: std::sync::Mutex::new(None),
        }
    }

    fn delayed(delay: Duration) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            delay,
            last_prompt: std::sync::Mutex::new(None),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn last_prompt(&self) -> Option<String> {
        self.last_prompt.lock().expect("lock").clone()
    }
}

impl ImageBackend for StubStripImageBackend {
    fn name(&self) -> &'static str {
        "stub-strip-image"
    }

    fn check(&self) -> Result<(), BackendError> {
        Ok(())
    }

    fn generate<'a>(
        &'a self,
        request: &'a BackendRequest,
        _deadline: Duration,
    ) -> BoxFuture<'a, Result<GeneratedImage, BackendError>> {
        let ordinal = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        *self.last_prompt.lock().expect("lock") = Some(request.text.clone());
        let delay = self.delay;
        // Exact 16:9 ratio matching `Aspect::WIDE` within `shape_kept` tolerance.
        let width_px = 320_u32;
        let height_px = 180_u32;
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let bytes = synthetic_three_panel_strip_png(width_px, height_px);
            Ok(GeneratedImage {
                bytes,
                mime: "image/png".to_owned(),
                width_px,
                height_px,
                sha256_hex: format!("strip-{ordinal:04}"),
                duration: Duration::from_millis(2),
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}

fn test_app() -> (TempDir, Arc<AppState>) {
    let dir = TempDir::new().expect("tempdir");
    let assets = dir.path().join("assets");
    let pkg = dir.path().join("pkg");
    std::fs::create_dir_all(assets.join("media")).expect("media dir");
    std::fs::create_dir_all(&pkg).expect("pkg dir");
    let log = Arc::new(EventLog::default());
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(log, Arc::new(WallClock)),
        None,
        dir.path().to_path_buf(),
        PlaygroundFiles::new(assets, pkg),
    ));
    (dir, app)
}

#[test]
fn all_default_emotions_and_talking_are_covered_with_no_duplicates() {
    assert_eq!(TIER_1_KEYS.len(), 6);
    assert_eq!(TIER_2_KEYS.len(), 8);

    let mut seen = BTreeSet::new();
    for key in TIER_1_KEYS.iter().chain(TIER_2_KEYS.iter()) {
        assert!(seen.insert(*key), "duplicate schedule key detected: {key}");
        let cues = variation_cues_for(key);
        assert!(
            cues.iter().all(|cue| !cue.trim().is_empty()),
            "every cue for {key} must be non-empty"
        );
        assert_ne!(cues[0], cues[1], "cues for {key} must be distinct");
        assert_ne!(cues[1], cues[2], "cues for {key} must be distinct");
        assert_ne!(cues[0], cues[2], "cues for {key} must be distinct");
    }

    assert_eq!(seen.len(), 14);
    assert!(
        TIER_1_KEYS.contains(&EXPRESSION_TALKING_KEY),
        "talking must be in Tier 1"
    );
    for emotion in DEFAULT_EMOTIONS {
        assert!(
            seen.contains(emotion),
            "DEFAULT_EMOTIONS entry '{emotion}' missing from Tier 1 + Tier 2 schedule"
        );
    }
}

#[test]
fn fallback_mood_key_maps_tier_2_and_unknown_deterministically() {
    for key in ["amusement", "affection", "trust", "pride", "attraction"] {
        assert_eq!(fallback_mood_key(key), "joy", "key={key}");
    }
    for key in ["disgust", "jealousy"] {
        assert_eq!(fallback_mood_key(key), "irritation", "key={key}");
    }
    assert_eq!(fallback_mood_key("embarrassment"), "fear");
    assert_eq!(fallback_mood_key("unknown-mood"), "joy");
    assert_eq!(fallback_mood_key(""), "joy");
}

#[test]
fn resolve_pose_prefers_talking_then_exact_then_fallback_then_none() {
    let mut manifest = ExpressionManifest::pending("hero-7", "rev-abc");
    assert_eq!(manifest.resolve_pose("joy", false, 0), None);
    assert_eq!(manifest.resolve_pose("joy", true, 0), None);

    let mark_ready = |manifest: &mut ExpressionManifest, key: &str, tier: u8| {
        manifest.sets.insert(
            key.to_owned(),
            ExpressionSetEntry {
                key: key.to_owned(),
                tier,
                status: ExpressionSetStatus::Ready,
                frames: (1..=3)
                    .map(|idx| expression_frame_relative_path("hero-7", key, idx))
                    .collect(),
            },
        );
    };

    mark_ready(&mut manifest, "talking", 1);
    mark_ready(&mut manifest, "joy", 1);
    mark_ready(&mut manifest, "irritation", 1);
    mark_ready(&mut manifest, "fear", 1);

    // Speaking picks talking frames cycling by beat_index.
    assert_eq!(
        manifest.resolve_pose("irritation", true, 0),
        Some("expressions/hero-7/talking-1.png")
    );
    assert_eq!(
        manifest.resolve_pose("irritation", true, 1),
        Some("expressions/hero-7/talking-2.png")
    );
    assert_eq!(
        manifest.resolve_pose("irritation", true, 5),
        Some("expressions/hero-7/talking-3.png")
    );

    // Non-speaking picks exact ready emotion.
    assert_eq!(
        manifest.resolve_pose("joy", false, 2),
        Some("expressions/hero-7/joy-3.png")
    );

    // Tier-2 pending emotions fall back deterministically to ready Tier-1 sets.
    assert_eq!(
        manifest.resolve_pose("amusement", false, 0),
        Some("expressions/hero-7/joy-1.png")
    );
    assert_eq!(
        manifest.resolve_pose("disgust", false, 1),
        Some("expressions/hero-7/irritation-2.png")
    );
    assert_eq!(
        manifest.resolve_pose("embarrassment", false, 2),
        Some("expressions/hero-7/fear-3.png")
    );

    // Once Tier-2 amusement is ready, exact emotion takes precedence over fallback.
    mark_ready(&mut manifest, "amusement", 2);
    assert_eq!(
        manifest.resolve_pose("amusement", false, 1),
        Some("expressions/hero-7/amusement-2.png")
    );
}

#[test]
fn manifest_atomic_round_trip_and_invalid_key_rejection() {
    let dir = TempDir::new().expect("tempdir");
    let mut manifest = ExpressionManifest::pending("npc-garrick", "rev-001");
    manifest.sets.insert(
        "joy".to_owned(),
        ExpressionSetEntry {
            key: "joy".to_owned(),
            tier: 1,
            status: ExpressionSetStatus::Ready,
            frames: vec![
                "expressions/npc-garrick/joy-1.png".to_owned(),
                "expressions/npc-garrick/joy-2.png".to_owned(),
                "expressions/npc-garrick/joy-3.png".to_owned(),
            ],
        },
    );
    manifest.recompute_completion();

    save_expression_manifest(dir.path(), &manifest).expect("saves manifest atomically");
    assert!(actor_expressions_manifest_path(dir.path(), "npc-garrick").is_file());

    let loaded = load_expression_manifest(dir.path(), "npc-garrick").expect("loads saved manifest");
    assert_eq!(loaded, manifest);
    assert_eq!(loaded.schema_version, EXPRESSION_MANIFEST_SCHEMA_VERSION);

    // Invalid / traversal actor keys are rejected without panicking.
    for bad in ["", "../escape", "hero/1", "hero\\1", "bad key"] {
        assert!(!is_valid_actor_key(bad), "key={bad:?}");
        assert_eq!(load_expression_manifest(dir.path(), bad), None);
        let bad_manifest = ExpressionManifest::pending(bad, "rev");
        assert!(save_expression_manifest(dir.path(), &bad_manifest).is_err());
    }
}

#[tokio::test]
async fn pipeline_tier1_only_generates_slices_persists_and_deduplicates() {
    let (_dir, app) = test_app();
    let backend = Arc::new(StubStripImageBackend::ok());
    let generator = Arc::new(ImageGenerator::new(
        Arc::clone(&backend) as Arc<dyn ImageBackend>
    ));
    let pipeline = Arc::new(
        HeroExpressionPipeline::new(generator)
            .with_concurrency(2)
            .with_strip_options(ExpressionStripOptions {
                target_width: 64,
                target_height: 96,
                ..ExpressionStripOptions::default()
            }),
    );

    let manifest = pipeline
        .run_actor_now(
            &app,
            "hero-42".to_owned(),
            "dwarf fighter adventurer".to_owned(),
            Vec::new(),
            "rev-42".to_owned(),
            true,
        )
        .await;

    assert!(manifest.tier1_complete);
    assert!(!manifest.tier2_complete);
    assert_eq!(backend.call_count(), TIER_1_KEYS.len());
    let prompt = backend.last_prompt().expect("captured strip prompt");
    assert!(
        prompt.contains("photorealistic live-action dark-fantasy cinema")
            && prompt.contains("35mm cinema lens")
            && prompt.contains("Strictly NOT an oil painting")
            && prompt.contains("Never show:")
            && prompt.contains("oil painting")
            && !prompt.contains("cohesive painterly"),
        "expression strip prompt must enforce photorealistic live-action style: {prompt}"
    );

    let out_dir = actor_expressions_dir(app.players_dir(), "hero-42");
    for key in TIER_1_KEYS {
        let entry = manifest.sets.get(key).expect("tier1 entry present");
        assert_eq!(entry.status, ExpressionSetStatus::Ready);
        assert_eq!(entry.frames.len(), 3);
        for idx in 1..=3 {
            let file = out_dir.join(expression_frame_file_name(key, idx));
            assert!(file.is_file(), "expected sliced PNG at {}", file.display());
        }
    }
    for key in TIER_2_KEYS {
        let entry = manifest.sets.get(key).expect("tier2 entry present");
        assert_eq!(entry.status, ExpressionSetStatus::Pending);
        assert!(entry.frames.is_empty());
    }

    // Re-triggering with the same portrait_revision and tier1_only=true is idempotent.
    let outcome = pipeline
        .trigger_for_actor(
            &app,
            "hero-42".to_owned(),
            "dwarf fighter adventurer".to_owned(),
            Vec::new(),
            "rev-42".to_owned(),
            true,
        )
        .await;
    assert_eq!(outcome, ExpressionTriggerOutcome::AlreadyReady);
    assert_eq!(backend.call_count(), TIER_1_KEYS.len());
}

#[tokio::test]
async fn pipeline_cancel_actor_aborts_in_flight_job() {
    let (_dir, app) = test_app();
    let backend = Arc::new(StubStripImageBackend::delayed(Duration::from_secs(10)));
    let generator = Arc::new(ImageGenerator::new(backend));
    let pipeline = Arc::new(HeroExpressionPipeline::new(generator).with_concurrency(1));

    let outcome = pipeline
        .trigger_for_actor(
            &app,
            "hero-99".to_owned(),
            "elf wizard adventurer".to_owned(),
            Vec::new(),
            "rev-99".to_owned(),
            true,
        )
        .await;
    assert_eq!(outcome, ExpressionTriggerOutcome::Spawned);
    assert!(pipeline.is_running("hero-99"));

    pipeline.cancel_actor("hero-99");
    assert!(!pipeline.is_running("hero-99"));
}
