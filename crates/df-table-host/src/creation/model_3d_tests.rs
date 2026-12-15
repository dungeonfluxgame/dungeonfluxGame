use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use df_commerce::margin::{
    DEFAULT_MODEL_3D_MESH_MICRO_USD, DEFAULT_MODEL_3D_RIG_MICRO_USD, ModelKind,
};
use df_playground::look::wire::{
    HeroModelFit, HeroModelStage, LockState, LookDraft, LookLockAsk, LookStudioView, LookVersion,
    PackItem, PackStatus, VersionState,
};
use df_table::canvas::Canvas;
use df_table::kind::KindRegistry;

use super::model_3d::{
    BattleModelCause, BattleModelError, BattleModelPort, FakeBattleModelAdapter,
    FalBattleModelAdapter, FalBattleModelConfig, HeroModelPipeline, HeroModelStatus, MeshRequest,
    TriggerOutcome, battle_model_port_from_settings, hero_glb_path, hero_model_status,
    hero_tpose_paths, normalize_glb_facing, species_height_meters,
};
use super::rig_fit::{
    FakeRigFitAdvisor, RigFitAdvisor, RigFitState, RigFitSummary, hero_model_plays_rigged,
    hero_rig_fit,
};
use crate::event_log::EventLog;
use crate::imagegen::{
    BackendError, BackendRequest, GeneratedImage, ImageBackend, ImageGenerator, SwitchedOff,
};
use crate::look::LookStudio;
use crate::media_library::media_directory;
use crate::observe::{HostEventSink, WallClock};
use crate::playground::PlaygroundFiles;
use crate::seat::book::{Book, Holder, VerifiedAccountId};
use crate::seat::key::KeyHash;
use crate::state::AppState;
use crate::text::TextRuntime;

fn valid_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("writes png header");
        let pixels = vec![180u8; (width * height * 4) as usize];
        writer.write_image_data(&pixels).expect("writes png pixels");
    }
    out
}

fn synthetic_plus_x_glb() -> Vec<u8> {
    let positions: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [1.0, 1.5, 0.0], [0.0, 1.5, 0.0]];
    let normals: [[f32; 3]; 3] = [[1.0, 0.0, 0.0]; 3];
    let mut bin = Vec::new();
    for vertex in &positions {
        for scalar in vertex {
            bin.extend_from_slice(&scalar.to_le_bytes());
        }
    }
    let normal_offset = bin.len();
    for normal in &normals {
        for scalar in normal {
            bin.extend_from_slice(&scalar.to_le_bytes());
        }
    }
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": "HeroMesh", "mesh": 0 }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0, "NORMAL": 1 }
            }]
        }],
        "accessors": [
            {
                "bufferView": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [1.0, 1.5, 0.0]
            },
            {
                "bufferView": 1,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3"
            }
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": normal_offset },
            { "buffer": 0, "byteOffset": normal_offset, "byteLength": bin.len() - normal_offset }
        ],
        "buffers": [{ "byteLength": bin.len() }]
    });
    let mut json_bytes = json.to_string().into_bytes();
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

fn first_position_of_glb(bytes: &[u8]) -> [f32; 3] {
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let bin_start = 20 + json_len + 8;
    [
        f32::from_le_bytes(bytes[bin_start..bin_start + 4].try_into().unwrap()),
        f32::from_le_bytes(bytes[bin_start + 4..bin_start + 8].try_into().unwrap()),
        f32::from_le_bytes(bytes[bin_start + 8..bin_start + 12].try_into().unwrap()),
    ]
}

struct StubImageBackend {
    calls: AtomicUsize,
    fail_on_call: Option<usize>,
    delay: Duration,
}

impl StubImageBackend {
    fn ok() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fail_on_call: None,
            delay: Duration::ZERO,
        }
    }

    fn failing_second() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fail_on_call: Some(2),
            delay: Duration::ZERO,
        }
    }

    fn delayed(delay: Duration) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fail_on_call: None,
            delay,
        }
    }
}

impl ImageBackend for StubImageBackend {
    fn name(&self) -> &'static str {
        "stub-image"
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
        let fail = self.fail_on_call == Some(ordinal);
        let delay = self.delay;
        let width_px = (request.width_px / 16).max(16);
        let height_px = (request.height_px / 16).max(16);
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            if fail {
                return Err(BackendError::Refused {
                    detail: "simulated back t-pose failure".to_owned(),
                });
            }
            let bytes = valid_png_bytes(width_px, height_px);
            Ok(GeneratedImage {
                bytes,
                mime: "image/png".to_owned(),
                width_px,
                height_px,
                sha256_hex: format!("stub-{ordinal:04}"),
                duration: Duration::from_millis(5),
                input_tokens: None,
                output_tokens: None,
                cleanup: None,
            })
        })
    }
}

struct TestHost {
    _dir: TempDir,
    app: Arc<AppState>,
    hero_id: u64,
}

async fn setup_locked_hero(account_id: Option<&str>) -> TestHost {
    let dir = TempDir::new().expect("tempdir");
    let assets = dir.path().join("assets");
    let pkg = dir.path().join("pkg");
    let media = assets.join("media");
    std::fs::create_dir_all(&media).expect("media dir");
    std::fs::create_dir_all(&pkg).expect("pkg dir");
    let log = Arc::new(EventLog::default());
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(log, Arc::new(WallClock)),
        None,
        dir.path().to_path_buf(),
        PlaygroundFiles::new(assets, pkg),
    ));

    let hero_id = {
        let mut open = app.seats().open().await.expect("opens seats");
        let seat_key = KeyHash::of("test-seat-key-model-3d");
        let seat = if let Some(account) = account_id {
            open.books()
                .seat_with_account(&seat_key, 1, "Tester", account.to_owned(), 1_000)
                .seat
        } else {
            open.books()
                .seat(&seat_key, 1, Holder::Guest, "Tester", 1_000)
                .seat
        };
        let card = open
            .books()
            .add_hero(seat, "Bram Ironheart", "dwarf", "fighter")
            .expect("adds hero");
        open.books()
            .choose_hero(&seat_key, card.id)
            .expect("binds hero to seat");
        let sheet_name = format!("ref-{}.png", card.id);
        let head_name = format!("head-{}.png", card.id);
        let portrait_name = format!("portrait-{}.png", card.id);
        let media_dir = media_directory(app.playground().files());
        std::fs::write(media_dir.join(&sheet_name), valid_png_bytes(48, 32)).expect("writes sheet");
        std::fs::write(media_dir.join(&head_name), valid_png_bytes(32, 32)).expect("writes head");
        std::fs::write(media_dir.join(&portrait_name), valid_png_bytes(32, 48))
            .expect("writes portrait");

        open.books()
            .lock_hero(card.id, Some(portrait_name), None)
            .expect("locks hero");
        open.books()
            .set_pack(
                card.id,
                PackItem::Sheet,
                PackStatus::Ready {
                    picture: sheet_name,
                },
            )
            .expect("sets sheet");
        open.books()
            .set_pack(
                card.id,
                PackItem::Headshot,
                PackStatus::Ready { picture: head_name },
            )
            .expect("sets head");
        if let Some(account) = account_id {
            let verified =
                VerifiedAccountId::resolve(Some(account), "", None, 1_000).expect("verified acct");
            open.books()
                .link_seat_hero_account(&seat_key, card.id, &verified)
                .expect("links account to hero");
        }
        open.save(Book::Seats).await.expect("saves seats");
        open.save(Book::Heroes).await.expect("saves heroes");
        card.id
    };

    TestHost {
        _dir: dir,
        app,
        hero_id,
    }
}

#[tokio::test]
async fn full_two_stage_pipeline_generates_tposes_orients_glb_rigs_meters_and_persists_status() {
    let host = setup_locked_hero(Some("acct_hero_42")).await;
    host.app.spend().set_enforced(false);

    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let fake_port = Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()));
    let pipeline = Arc::new(HeroModelPipeline::new(
        generator,
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));

    let record = pipeline
        .run_hero_model_now(&host.app, Some(1), host.hero_id)
        .await;

    let HeroModelStatus::Ready {
        glb_file,
        tpose_front,
        tpose_back,
        height_m,
        rigged,
        ..
    } = &record.status
    else {
        panic!("expected Ready status, got {record:?}");
    };
    assert_eq!(glb_file, &format!("hero-{}.glb", host.hero_id));
    assert_eq!(tpose_front, &format!("tpose-front-{}.png", host.hero_id));
    assert_eq!(
        tpose_back.as_deref(),
        Some(format!("tpose-back-{}.png", host.hero_id).as_str())
    );
    assert_eq!(*height_m, Some(species_height_meters("dwarf")));
    assert!(*rigged);

    // Stage 1 T-poses exist on disk and are discoverable via public helpers.
    let media_dir = media_directory(host.app.playground().files());
    let (front_path, back_path) = hero_tpose_paths(&media_dir, host.hero_id);
    assert!(front_path.is_some());
    assert!(back_path.is_some());

    // Stage 2 received multiview front+back inputs and rotated +X -> +Z before rigging.
    let mesh_calls = fake_port.mesh_calls();
    assert_eq!(mesh_calls.len(), 1);
    assert!(mesh_calls[0].back_image_bytes.is_some());

    let rig_calls = fake_port.rig_calls();
    assert_eq!(rig_calls.len(), 1);
    assert!((rig_calls[0].height_meters - 1.30).abs() < 1e-4);
    let turned_first = first_position_of_glb(&rig_calls[0].turned_glb_bytes);
    assert!((turned_first[0] - 0.0).abs() < 1e-5);
    assert!((turned_first[2] - 1.0).abs() < 1e-5);

    // Persisted GLB, status sidecar, and account hero mirror all exist atomically.
    let glb_path = hero_glb_path(host.app.players_dir(), host.hero_id);
    assert!(glb_path.is_file());
    let persisted_status = hero_model_status(host.app.players_dir(), host.hero_id).unwrap();
    assert_eq!(persisted_status, record);

    let mirror_path = host
        .app
        .playground()
        .files()
        .assets()
        .join("accounts")
        .join("acct_hero_42")
        .join("models")
        .join(format!("hero-{}.glb", host.hero_id));
    assert!(mirror_path.is_file());

    // Verify 100% metering: 2 Image entries + 2 Model3d entries (mesh + rig).
    let spend = host.app.spend().snapshot();
    let image_entries: Vec<_> = spend
        .entries
        .iter()
        .filter(|entry| entry.kind == ModelKind::Image)
        .collect();
    let model_entries: Vec<_> = spend
        .entries
        .iter()
        .filter(|entry| entry.kind == ModelKind::Model3d)
        .collect();
    assert_eq!(image_entries.len(), 2);
    assert_eq!(model_entries.len(), 2);
    assert_eq!(
        model_entries[0].supplier_micro_usd,
        DEFAULT_MODEL_3D_MESH_MICRO_USD
    );
    assert_eq!(
        model_entries[1].supplier_micro_usd,
        DEFAULT_MODEL_3D_RIG_MICRO_USD
    );

    // Re-triggering with the same portrait revision deduplicates immediately with zero extra calls.
    let outcome = pipeline
        .trigger_for_hero(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(outcome, TriggerOutcome::AlreadyReady);
    assert_eq!(fake_port.mesh_calls().len(), 1);
}

#[tokio::test]
async fn insufficient_session_pool_skips_stage_two_gracefully_and_never_calls_provider() {
    let host = setup_locked_hero(None).await;
    // Fund pool with 15 cents ($0.15): enough for two $0.048 Stage 1 T-poses ($0.096), NOT
    // enough for the $0.66 billed Stage 2 mesh call.
    host.app.spend().set_account_balance("payer-1", 500_000);
    host.app.spend().contribute("payer-1", 15).unwrap();
    host.app.spend().set_enforced(true);

    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let fake_port = Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()));
    let pipeline = Arc::new(HeroModelPipeline::new(
        generator,
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));

    let record = pipeline
        .run_hero_model_now(&host.app, Some(1), host.hero_id)
        .await;

    assert_eq!(
        record.status,
        HeroModelStatus::Failed {
            reason: "insufficient_pool".to_owned(),
        }
    );
    assert!(
        fake_port.mesh_calls().is_empty(),
        "must never dispatch unmetered 3D call when session pool cannot cover it"
    );
    assert!(!hero_glb_path(host.app.players_dir(), host.hero_id).exists());
}

#[tokio::test]
async fn back_tpose_failure_falls_back_cleanly_to_single_view_mesh_generation() {
    let host = setup_locked_hero(None).await;
    host.app.spend().set_enforced(false);

    let generator = Arc::new(ImageGenerator::new(Arc::new(
        StubImageBackend::failing_second(),
    )));
    let fake_port =
        Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()).with_rig_enabled(false));
    let pipeline = Arc::new(HeroModelPipeline::new(
        generator,
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));

    let record = pipeline
        .run_hero_model_now(&host.app, Some(1), host.hero_id)
        .await;

    let HeroModelStatus::Ready {
        tpose_back, rigged, ..
    } = record.status
    else {
        panic!("expected Ready status on single-view fallback, got {record:?}");
    };
    assert!(tpose_back.is_none());
    assert!(!rigged);
    assert_eq!(fake_port.mesh_calls().len(), 1);
    assert!(fake_port.mesh_calls()[0].back_image_bytes.is_none());
    assert!(fake_port.rig_calls().is_empty());
}

#[tokio::test]
async fn trigger_for_hero_is_non_blocking_and_deduplicates_concurrent_requests() {
    let host = setup_locked_hero(None).await;
    host.app.spend().set_enforced(false);

    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::delayed(
        Duration::from_millis(80),
    ))));
    let fake_port = Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()));
    let pipeline = Arc::new(HeroModelPipeline::new(
        generator,
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));

    let first = pipeline
        .trigger_for_hero(&host.app, Some(1), host.hero_id)
        .await;
    let second = pipeline
        .trigger_for_hero(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(first, TriggerOutcome::Spawned);
    assert_eq!(second, TriggerOutcome::AlreadyInFlight);
    assert!(pipeline.is_running(host.hero_id));

    pipeline.cancel_hero(host.hero_id);
}

#[tokio::test]
async fn disabled_pipeline_never_spawns_background_work() {
    let host = setup_locked_hero(None).await;
    let generator = Arc::new(ImageGenerator::new(Arc::new(SwitchedOff)));
    let pipeline = Arc::new(HeroModelPipeline::disabled(generator));
    assert!(!pipeline.is_enabled());
    let outcome = pipeline
        .trigger_for_hero(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(outcome, TriggerOutcome::Disabled);
}

#[test]
fn env_settings_gate_fal_adapter_and_disable_when_missing_or_toggled_off() {
    assert!(!battle_model_port_from_settings(None, None, None).is_enabled());
    assert!(
        !battle_model_port_from_settings(Some("fal-key-123"), Some("false"), None).is_enabled()
    );
    assert!(!battle_model_port_from_settings(Some("fal-key-123"), Some("0"), None).is_enabled());
    let enabled = battle_model_port_from_settings(Some("fal-key-123"), None, None);
    assert!(enabled.is_enabled());
    assert_eq!(enabled.name(), "fal");
    assert!(enabled.rig_enabled());

    let no_rig = battle_model_port_from_settings(Some("fal-key-123"), Some("true"), Some("false"));
    assert!(no_rig.is_enabled());
    assert!(!no_rig.rig_enabled());
}

#[tokio::test]
async fn fal_adapter_loopback_fixture_submits_polls_and_downloads_oriented_glb() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let raw_glb = synthetic_plus_x_glb();
    let glb_for_server = raw_glb.clone();
    let server = tokio::spawn(async move {
        for step in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let (header_end, content_length) = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "unexpected EOF reading loopback HTTP request");
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buffer[..pos]);
                    let len = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    break (pos + 4, len);
                }
            };
            while buffer.len() < header_end + content_length {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0, "unexpected EOF reading loopback HTTP body");
                buffer.extend_from_slice(&chunk[..n]);
            }
            let req = String::from_utf8_lossy(&buffer);
            let (content_type, body): (&str, Vec<u8>) = match step {
                0 => {
                    assert!(req.starts_with("POST /tripo3d/h3.5/multiview-to-3d "));
                    let (_, raw_body) = req.split_once("\r\n\r\n").unwrap();
                    let payload: serde_json::Value = serde_json::from_str(raw_body).unwrap();
                    assert_eq!(payload["image_urls"].as_array().unwrap().len(), 2);
                    assert_eq!(payload["texture"], true);
                    assert_eq!(payload["pbr"], true);
                    assert_eq!(payload["texture_quality"], "standard");
                    assert_eq!(payload["geometry_quality"], "detailed");
                    assert_eq!(payload["face_limit"], 60_000);
                    assert_eq!(payload["orientation"], "align_image");
                    (
                        "application/json",
                        serde_json::json!({
                            "request_id": "req-1",
                            "status_url": format!("http://{address}/status/req-1"),
                            "response_url": format!("http://{address}/result/req-1"),
                        })
                        .to_string()
                        .into_bytes(),
                    )
                }
                1 => {
                    assert!(req.starts_with("GET /status/req-1 "));
                    (
                        "application/json",
                        serde_json::json!({ "status": "COMPLETED" })
                            .to_string()
                            .into_bytes(),
                    )
                }
                2 => {
                    assert!(req.starts_with("GET /result/req-1 "));
                    (
                        "application/json",
                        serde_json::json!({
                            "model_mesh": { "url": "https://v3.fal.media/files/hero/mesh.glb" }
                        })
                        .to_string()
                        .into_bytes(),
                    )
                }
                _ => {
                    assert!(req.starts_with("GET /files/hero/mesh.glb "));
                    ("model/gltf-binary", glb_for_server.clone())
                }
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        }
    });

    let config = FalBattleModelConfig::loopback_fixture(address, "test-fal-key", false).unwrap();
    let adapter = FalBattleModelAdapter::new(config);
    let output = adapter
        .generate_mesh(
            &MeshRequest {
                hero_id: 7,
                front_image_bytes: valid_png_bytes(16, 24),
                front_mime: "image/png".to_owned(),
                back_image_bytes: Some(valid_png_bytes(16, 24)),
                back_mime: Some("image/png".to_owned()),
            },
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(output.glb_bytes, raw_glb);
    let normalized = normalize_glb_facing(&output.glb_bytes).unwrap();
    let first = first_position_of_glb(&normalized);
    assert!((first[0] - 0.0).abs() < 1e-5);
    assert!((first[2] - 1.0).abs() < 1e-5);
}

#[tokio::test]
async fn fal_adapter_single_view_requests_pbr_and_prefers_pbr_model_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let raw_glb = synthetic_plus_x_glb();
    let glb_for_server = raw_glb.clone();

    let server = tokio::spawn(async move {
        for step in 0..4usize {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
                if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&buffer[..end]);
                    let content_len = headers
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if buffer.len() >= end + 4 + content_len {
                        break;
                    }
                }
            }
            let req = String::from_utf8_lossy(&buffer);
            let (content_type, body): (&str, Vec<u8>) = match step {
                0 => {
                    assert!(req.starts_with("POST /tripo3d/h3.5/image-to-3d "));
                    let (_, raw_body) = req.split_once("\r\n\r\n").unwrap();
                    let payload: serde_json::Value = serde_json::from_str(raw_body).unwrap();
                    assert_eq!(payload["texture"], true);
                    assert_eq!(payload["pbr"], true);
                    (
                        "application/json",
                        serde_json::json!({
                            "request_id": "req-pbr",
                            "status_url": format!("http://{address}/status/req-pbr"),
                            "response_url": format!("http://{address}/result/req-pbr"),
                        })
                        .to_string()
                        .into_bytes(),
                    )
                }
                1 => {
                    assert!(req.starts_with("GET /status/req-pbr "));
                    (
                        "application/json",
                        serde_json::json!({ "status": "COMPLETED" })
                            .to_string()
                            .into_bytes(),
                    )
                }
                2 => {
                    assert!(req.starts_with("GET /result/req-pbr "));
                    (
                        "application/json",
                        serde_json::json!({
                            "model_mesh": { "url": "https://v3.fal.media/files/hero/plain.glb" },
                            "pbr_model": { "url": "https://v3.fal.media/files/hero/pbr.glb" }
                        })
                        .to_string()
                        .into_bytes(),
                    )
                }
                _ => {
                    assert!(req.starts_with("GET /files/hero/pbr.glb "));
                    ("model/gltf-binary", glb_for_server.clone())
                }
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        }
    });

    let config = FalBattleModelConfig::loopback_fixture(address, "test-fal-key", false).unwrap();
    let adapter = FalBattleModelAdapter::new(config);
    let output = adapter
        .generate_mesh(
            &MeshRequest {
                hero_id: 9,
                front_image_bytes: valid_png_bytes(16, 24),
                front_mime: "image/png".to_owned(),
                back_image_bytes: None,
                back_mime: None,
            },
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(output.glb_bytes, raw_glb);
}

#[tokio::test]
async fn mesh_provider_failure_releases_reservation_and_persists_failed_reason() {
    let host = setup_locked_hero(None).await;
    host.app.spend().set_account_balance("payer-1", 5_000_000);
    host.app.spend().contribute("payer-1", 200).unwrap();
    host.app.spend().set_enforced(true);

    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let fake_port = Arc::new(
        FakeBattleModelAdapter::new(synthetic_plus_x_glb()).failing_mesh(BattleModelError::new(
            BattleModelCause::ProviderFailed,
            "simulated tripo failure",
        )),
    );
    let pipeline = Arc::new(HeroModelPipeline::new(
        generator,
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));

    let record = pipeline
        .run_hero_model_now(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(
        record.status,
        HeroModelStatus::Failed {
            reason: "provider_failed".to_owned(),
        }
    );
    assert_eq!(host.app.spend().reserved_micro_usd(), 0);
    let model_entries: Vec<_> = host
        .app
        .spend()
        .snapshot()
        .entries
        .into_iter()
        .filter(|entry| entry.kind == ModelKind::Model3d)
        .collect();
    assert!(model_entries.is_empty());
}

#[test]
fn hero_glb_path_and_tpose_helpers_follow_canonical_layout() {
    let base = PathBuf::from("players");
    assert_eq!(
        hero_glb_path(&base, 12),
        PathBuf::from("players").join("models").join("hero-12.glb")
    );
    assert_eq!(species_height_meters("halfling"), 1.05);
    assert_eq!(species_height_meters("dwarf"), 1.30);
    assert_eq!(species_height_meters("human"), 1.70);
    assert_eq!(species_height_meters("goliath"), 1.95);
}

#[tokio::test]
async fn look_studio_lock_in_triggers_async_3d_model_pipeline_end_to_end() {
    let dir = TempDir::new().expect("tempdir");
    let assets = dir.path().join("assets");
    let pkg = dir.path().join("pkg");
    let media = assets.join("media");
    std::fs::create_dir_all(&media).expect("media dir");
    std::fs::create_dir_all(&pkg).expect("pkg dir");
    let log = Arc::new(EventLog::default());
    let app = Arc::new(AppState::new(
        Canvas::new(KindRegistry::default()),
        HostEventSink::new(log, Arc::new(WallClock)),
        None,
        dir.path().to_path_buf(),
        PlaygroundFiles::new(assets, pkg),
    ));
    app.spend().set_enforced(false);

    let hero_id = {
        let mut open = app.seats().open().await.expect("opens seats");
        let seat_key = KeyHash::of("test-seat-key-look-lock");
        let seat = open
            .books()
            .seat(&seat_key, 1, Holder::Guest, "AriaPlayer", 1_000)
            .seat;
        let card = open
            .books()
            .add_hero(seat, "Aria Moonwhisper", "elf", "wizard")
            .expect("adds hero");
        open.books()
            .choose_hero(&seat_key, card.id)
            .expect("binds hero");
        open.save(Book::Seats).await.expect("saves seats");
        open.save(Book::Heroes).await.expect("saves heroes");
        card.id
    };

    // Seed a kept version portrait so LookStudio::lock skips initial Jev moderation and runs
    // Sheet + parallel pack + non-blocking 3D model trigger directly.
    let kept_picture = "look-1-v1.png".to_owned();
    std::fs::write(media.join(&kept_picture), valid_png_bytes(64, 96)).expect("writes kept img");
    let looks_dir = app.players_dir().join("looks");
    std::fs::create_dir_all(&looks_dir).expect("looks dir");
    let studio_record = serde_json::json!({
        "next_version": 2,
        "hero": hero_id,
        "view": LookStudioView {
            versions: vec![LookVersion {
                id: 1,
                parent: None,
                draft: LookDraft::default(),
                changes: Vec::new(),
                picture: Some(kept_picture),
                state: VersionState::Ready,
                asked_ms: 1_000,
                took_ms: Some(10),
            }],
            kept: Some(1),
            lock: None,
            has_hero: true,
            no_picture: None,
            model: None,
        },
        "read_details": [],
    });
    std::fs::write(
        looks_dir.join("seat-1.json"),
        serde_json::to_vec(&studio_record).unwrap(),
    )
    .expect("writes look record");

    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let fake_port = Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()));
    let pipeline = Arc::new(HeroModelPipeline::new(
        Arc::clone(&generator),
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));
    let text = Arc::new(TextRuntime::from_environment(Arc::new(|_| {})));
    let studio = Arc::new(LookStudio::new(generator, text).with_model_3d(Arc::clone(&pipeline)));

    let locked = studio
        .lock(
            &app,
            1,
            LookLockAsk {
                draft: LookDraft::default(),
            },
            true,
        )
        .await
        .expect("locks hero");
    assert!(matches!(
        locked.lock.map(|lock| lock.state),
        Some(LockState::Locked { .. })
    ));

    // Poll boundedly for the spawned background 3D model task to finish.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let final_record = loop {
        if let Some(status) = studio.model_3d_status(&app, hero_id).await.unwrap()
            && matches!(status.status, HeroModelStatus::Ready { .. })
        {
            break status;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for Look Studio 3D pipeline to finish"
        );
        tokio::task::yield_now().await;
    };
    assert!(matches!(
        final_record.status,
        HeroModelStatus::Ready { rigged: true, .. }
    ));
    assert!(hero_glb_path(app.players_dir(), hero_id).is_file());
    assert_eq!(fake_port.mesh_calls().len(), 1);
    assert_eq!(fake_port.rig_calls().len(), 1);

    // The phone's view of the studio says where the model stands: here one whose skeleton did
    // not fit (these assets hold no convention table), so the hero is a standee in battle.
    let view = studio.view(&app, 1).await.expect("the studio reads");
    assert_eq!(
        view.model,
        Some(HeroModelStage::Ready {
            fit: Some(HeroModelFit::FellBack)
        })
    );
}

#[test]
fn every_model_status_is_told_to_the_phone_as_one_stage() {
    let ready = |rigged: bool, state: Option<RigFitState>| HeroModelStatus::Ready {
        glb_file: "hero-1.glb".to_owned(),
        tpose_front: "front.png".to_owned(),
        tpose_back: None,
        height_m: None,
        hip_height_m: None,
        rigged,
        rig_fit: state.map(|state| {
            Box::new(RigFitSummary {
                state,
                source: None,
                warnings: Vec::new(),
                failed: Vec::new(),
                fit_file: None,
                advisor: "off".to_owned(),
                advisor_rounds: 0,
                fell_back_because: None,
                ms: 0,
            })
        }),
    };
    let told = |fit| HeroModelStage::Ready { fit };
    let failed = HeroModelStatus::Failed {
        reason: "mesh_failed".to_owned(),
    };
    for (status, stage) in [
        (HeroModelStatus::Pending, HeroModelStage::Generating),
        (HeroModelStatus::GeneratingTpose, HeroModelStage::Generating),
        (HeroModelStatus::GeneratingMesh, HeroModelStage::Generating),
        (HeroModelStatus::Rigging, HeroModelStage::Rigging),
        (HeroModelStatus::FittingRig, HeroModelStage::FittingRig),
        (
            HeroModelStatus::AdvisingRigFit,
            HeroModelStage::AdvisingRigFit,
        ),
        (failed, HeroModelStage::Failed),
        // Made before rigs were fitted, and made with no skeleton at all.
        (ready(true, None), told(None)),
        (ready(false, None), told(Some(HeroModelFit::FellBack))),
    ] {
        assert_eq!(status.stage(), stage, "{status:?}");
    }
    for state in RigFitState::ALL {
        let fit = HeroModelFit::from_key(state.key()).expect("the phone has the state");
        assert_eq!(ready(true, Some(state)).stage(), told(Some(fit)));
    }
}

/// Puts the battle's convention table where the host's assets hold it, as a real host has it.
fn install_conventions(host: &TestHost) {
    let models = host
        .app
        .playground()
        .files()
        .assets()
        .join("battle")
        .join("models");
    std::fs::create_dir_all(&models).expect("models dir");
    std::fs::write(
        models.join("skeletons.json"),
        super::rig_fit_tests::skeletons_json(),
    )
    .expect("writes the table");
}

/// Runs the pipeline for `host`'s hero with a rigging provider that returns `rig_glb`.
async fn run_with_rig(
    host: &TestHost,
    rig_glb: Vec<u8>,
    advisor: Option<Arc<FakeRigFitAdvisor>>,
) -> RigFitSummary {
    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let port = Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()).with_rig_glb(rig_glb));
    let mut pipeline = HeroModelPipeline::new(generator, port as Arc<dyn BattleModelPort>);
    if let Some(advisor) = advisor {
        pipeline = pipeline.with_rig_advisor(advisor as Arc<dyn RigFitAdvisor>);
    }
    let record = Arc::new(pipeline)
        .run_hero_model_now(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(
        hero_model_status(host.app.players_dir(), host.hero_id).as_ref(),
        Some(&record)
    );
    let HeroModelStatus::Ready {
        rigged: true,
        rig_fit: Some(summary),
        ..
    } = record.status
    else {
        panic!("expected a rigged Ready status with its rig fit, got {record:?}");
    };
    *summary
}

#[tokio::test]
async fn a_rigged_model_is_fitted_and_its_status_and_stored_fit_say_how() {
    let host = setup_locked_hero(None).await;
    install_conventions(&host);
    let rig_glb = super::rig_fit_tests::fitting_glb();
    let summary = run_with_rig(&host, rig_glb.clone(), None).await;
    let players_dir = host.app.players_dir();

    assert_eq!(summary.state, RigFitState::Fitted);
    assert_eq!(
        summary.source,
        Some(df_rig::FitSource::Convention {
            name: "mixamo".to_owned()
        })
    );
    assert!(summary.warnings.is_empty() && summary.failed.is_empty());
    assert_eq!(
        (summary.advisor.as_str(), summary.advisor_rounds),
        ("off", 0)
    );
    assert_eq!(
        summary.fit_file,
        Some(format!("hero-{}.rigfit.json", host.hero_id))
    );
    let stored = hero_rig_fit(players_dir, host.hero_id).expect("the fit is stored");
    assert!(stored.passes());
    let height_m = stored.measures.expect("measured").body.height_m;
    assert!((height_m - species_height_meters("dwarf")).abs() < 1e-6);
    assert!(hero_model_plays_rigged(players_dir, host.hero_id));
    let glb = std::fs::read(hero_glb_path(players_dir, host.hero_id)).expect("the model is stored");
    assert_eq!(glb, rig_glb);
}

#[tokio::test]
async fn a_rig_that_does_not_fit_is_advised_and_stored_as_the_battle_reads_it() {
    let host = setup_locked_hero(None).await;
    install_conventions(&host);
    let rig_glb = super::rig_fit_tests::unfitting_glb();
    let advisor = Arc::new(FakeRigFitAdvisor::new([Ok(
        super::rig_fit_tests::right_proposal(),
    )]));
    let summary = run_with_rig(&host, rig_glb.clone(), Some(Arc::clone(&advisor))).await;
    let players_dir = host.app.players_dir();

    assert_eq!(summary.state, RigFitState::Advised);
    assert_eq!(summary.source, Some(df_rig::FitSource::Advised));
    assert_eq!(
        (summary.advisor.as_str(), summary.advisor_rounds),
        ("fake", 1)
    );
    assert!(summary.failed.is_empty());
    let asked = advisor.asked();
    assert_eq!(asked.len(), 1);
    assert!((asked[0].height_m - species_height_meters("dwarf")).abs() < 1e-6);

    // The stored model was conformed: the battle's convention now names its bones.
    let glb = std::fs::read(hero_glb_path(players_dir, host.hero_id)).expect("the model is stored");
    assert_ne!(glb, rig_glb);
    let record = hero_model_status(players_dir, host.hero_id).expect("status");
    assert!(matches!(
        record.status,
        HeroModelStatus::Ready {
            hip_height_m: Some(_),
            ..
        }
    ));
    assert!(hero_rig_fit(players_dir, host.hero_id).is_some_and(|fit| fit.passes()));
    assert!(hero_model_plays_rigged(players_dir, host.hero_id));
}

#[tokio::test]
async fn a_rig_nothing_fits_still_completes_and_the_hero_plays_as_its_standee() {
    let host = setup_locked_hero(None).await;
    install_conventions(&host);
    let rig_glb = super::rig_fit_tests::unfitting_glb();
    let summary = run_with_rig(&host, rig_glb.clone(), None).await;
    let players_dir = host.app.players_dir();

    assert_eq!(summary.state, RigFitState::FellBack);
    assert_eq!(summary.source, None);
    assert_eq!(summary.failed, [df_rig::FitCheckId::BonesMapped]);
    assert_eq!(summary.fell_back_because.as_deref(), Some("checks_failed"));
    let glb = std::fs::read(hero_glb_path(players_dir, host.hero_id)).expect("the model is stored");
    assert_eq!(glb, rig_glb);
    assert!(hero_rig_fit(players_dir, host.hero_id).is_some_and(|fit| !fit.passes()));
    assert!(!hero_model_plays_rigged(players_dir, host.hero_id));

    // A file no fit can read (no skin at all) falls back the same way, with no fit to store.
    let other = setup_locked_hero(None).await;
    install_conventions(&other);
    let summary = run_with_rig(&other, synthetic_plus_x_glb(), None).await;
    assert_eq!(summary.state, RigFitState::FellBack);
    assert_eq!(summary.fit_file, None);
    assert!(hero_glb_path(other.app.players_dir(), other.hero_id).is_file());
    assert!(!hero_model_plays_rigged(
        other.app.players_dir(),
        other.hero_id
    ));
}

#[tokio::test]
async fn retry_for_hero_retriggers_after_failed_status_and_produces_glb() {
    let host = setup_locked_hero(None).await;
    host.app.spend().set_enforced(false);

    // Seed a persisted Failed status sidecar from an earlier failed mesh run.
    let failing_generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let failing_port = Arc::new(
        FakeBattleModelAdapter::new(synthetic_plus_x_glb()).failing_mesh(BattleModelError::new(
            BattleModelCause::ProviderFailed,
            "simulated initial failure",
        )),
    );
    let failing_pipeline = Arc::new(HeroModelPipeline::new(
        failing_generator,
        failing_port as Arc<dyn BattleModelPort>,
    ));
    let failed_record = failing_pipeline
        .run_hero_model_now(&host.app, Some(1), host.hero_id)
        .await;
    assert!(matches!(
        failed_record.status,
        HeroModelStatus::Failed { .. }
    ));
    assert!(!hero_glb_path(host.app.players_dir(), host.hero_id).exists());

    // Retry with a healthy adapter: stale Failed status is cleared and a valid GLB is produced.
    let generator = Arc::new(ImageGenerator::new(Arc::new(StubImageBackend::ok())));
    let fake_port = Arc::new(FakeBattleModelAdapter::new(synthetic_plus_x_glb()));
    let pipeline = Arc::new(HeroModelPipeline::new(
        generator,
        Arc::clone(&fake_port) as Arc<dyn BattleModelPort>,
    ));

    let outcome = pipeline
        .retry_for_hero(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(outcome, TriggerOutcome::Spawned);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let final_record = loop {
        if let Some(record) = hero_model_status(host.app.players_dir(), host.hero_id)
            && matches!(record.status, HeroModelStatus::Ready { .. })
        {
            break record;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for retried 3D model pipeline to finish"
        );
        tokio::task::yield_now().await;
    };
    assert!(matches!(
        final_record.status,
        HeroModelStatus::Ready { rigged: true, .. }
    ));
    let glb_path = hero_glb_path(host.app.players_dir(), host.hero_id);
    assert!(glb_path.is_file());
    let glb_bytes = std::fs::read(&glb_path).expect("reads retried hero glb");
    assert!(glb_bytes.starts_with(b"glTF"));
    assert_eq!(fake_port.mesh_calls().len(), 1);
    assert_eq!(fake_port.rig_calls().len(), 1);
}

#[tokio::test]
async fn retry_for_hero_is_safe_noop_when_disabled() {
    let host = setup_locked_hero(None).await;
    let generator = Arc::new(ImageGenerator::new(Arc::new(SwitchedOff)));
    let pipeline = Arc::new(HeroModelPipeline::disabled(generator));
    let outcome = pipeline
        .retry_for_hero(&host.app, Some(1), host.hero_id)
        .await;
    assert_eq!(outcome, TriggerOutcome::Disabled);
    assert!(!pipeline.is_running(host.hero_id));
    assert!(!hero_glb_path(host.app.players_dir(), host.hero_id).exists());
}
