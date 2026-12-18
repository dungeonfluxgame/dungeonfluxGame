//! The level's Gaussian splats, drawn by the vendored CounterSplat renderer. Its types stay in
//! this module: the rest of the page sees a [`SplatLevel`] that loads a catalog level, streams its
//! chunks from the battle host and draws them for a camera.
//!
//! Chunks are fetched and decoded in Rust on the page thread (no worker scripts): a single-SOG
//! level is one chunk, a streamed level asks for the chunks its view needs, a few at a time.
//!
//! Every level has a sky behind its splats, so no gap in a scan shows black: CounterSplat's
//! procedural sky at once, then the HDRI panorama the environments manifest gives the level (or
//! its default) once it is fetched and decoded. A panorama that cannot be had leaves the
//! procedural sky; it never holds up the level's load.
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};

use countersplat_assets::environment::decode_hdr;
use countersplat_assets::lod::LodMeta;
use countersplat_assets::sog::{self, Bundle};
use countersplat_render::camera::{self, Mat4};
use countersplat_render::env::{self, Cubemap, Sky, SkyLook};
use countersplat_render::scene::{self, GsplatScene, Pipelines, View};
use countersplat_render::sort::{self, Cutout};
use countersplat_render::stream::{DrawRegion, LevelStream, StreamSettings};
use countersplat_render::worker_decode::StagedChunk;

use crate::camera::CameraFrame;
use crate::fetch;
use crate::view_cut::{self, ViewCut};
use crate::wire::{
    ENVIRONMENT_MANIFEST_FILE, GridView, LevelEntry, LevelFormat, environment_file_address,
    level_file_address,
};

/// Chunks fetched and decoded at once.
const MAXIMUM_CHUNKS_IN_FLIGHT: usize = 4;
/// The smallest and largest splat pool of a streamed level; it is sized to 70% of the finest
/// detail between them (CounterSplat's gameplay scene bounds).
const STREAMED_POOL_MINIMUM: u32 = 3_000_000;
const STREAMED_POOL_MAXIMUM: u32 = 6_000_000;
/// How solid a splat must be to hide what is behind it in the depth pass.
const DEPTH_ALPHA_CLIP: f32 = 0.5;
/// The chunk folder a single-SOG level is given in its one-leaf tree.
const SINGLE_FOLDER: &str = "single";
/// The sky's cubemap face size in texels for a fetched panorama, and the procedural sky's
/// panorama and face sizes: small, so the page thread converts them quickly.
const SKY_FACE_TEXELS: usize = 256;
const PROCEDURAL_SKY_TEXELS: (usize, usize, usize) = (256, 128, 128);
/// The procedural sky's sun direction (world space, toward the sun) and its exposure.
const PROCEDURAL_SUN: [f32; 3] = [0.35, 0.72, 0.55];
const PROCEDURAL_EXPOSURE: f32 = 1.0;
/// The earth shown below the horizon (linear radiance before exposure) where a skybox names none:
/// a warm, dim ground bounce, so a gap in a scan's ground never reads as blue water or a pit.
const DEFAULT_GROUND_RGB: [f32; 3] = [0.16, 0.13, 0.10];

/// The battle's HDRI skybox library (`assets/battle/environments/manifest.json`): each skybox by
/// id, the one each level uses by its id, and the default for any other.
#[derive(Debug, serde::Deserialize)]
struct EnvironmentManifest {
    default: String,
    skyboxes: BTreeMap<String, Skybox>,
    #[serde(default)]
    levels: BTreeMap<String, String>,
}

/// One skybox: its panorama file in the environments folder, how far it is turned about the
/// vertical, its exposure and the ground shown below its horizon (`DEFAULT_GROUND_RGB` unless
/// named).
#[derive(Debug, Clone, serde::Deserialize)]
struct Skybox {
    file: String,
    #[serde(default)]
    rotation_deg: f32,
    exposure: f32,
    #[serde(default = "default_ground_rgb")]
    ground_rgb: [f32; 3],
}

fn default_ground_rgb() -> [f32; 3] {
    DEFAULT_GROUND_RGB
}

/// The sky drawn behind the splats, and how (its exposure, turn and ground), plus the CPU
/// cubemap retained for PBR Image-Based Lighting.
struct Backdrop {
    sky: Sky,
    look: SkyLook,
    cubemap: Cubemap,
    generation: u64,
}

/// Why a level could not be loaded.
#[derive(Debug)]
pub enum SplatError {
    Fetch(fetch::FetchError),
    /// The level's manifest or a chunk's metadata is invalid.
    InvalidManifest,
    /// The renderer refused the level or the GPU.
    Renderer(String),
}

impl fmt::Display for SplatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fetch(error) => write!(formatter, "{error}"),
            Self::InvalidManifest => formatter.write_str("the level manifest is invalid"),
            Self::Renderer(error) => write!(formatter, "the renderer refused the level: {error}"),
        }
    }
}

/// How wide the cutaway's edge dissolves, as a multiple of its radius.
const CUTAWAY_SOFT_EDGE: f32 = 1.15;
/// How far a splat reaches past its centre, in metres, for the cutaway near the camera.
const CUTAWAY_SPLAT_REACH_M: f32 = 0.3;

/// A roof cutaway over the battle area: the splats higher than `ceiling_y_m` (world metres) that
/// stand between the camera and the area within `radius_m` of `centre_m`, up to `depth_m` beyond
/// it, are left out of the frame and out of the depth the grid and tokens are tested against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cutaway {
    pub centre_m: [f32; 3],
    pub radius_m: f32,
    pub ceiling_y_m: f32,
    pub depth_m: f32,
}

impl Cutaway {
    /// The cutaway over `grid`'s footprint and `margin_m` round it, cutting what is higher than
    /// `height_m` above its floor.
    pub fn over_grid(grid: &GridView, height_m: f32, margin_m: f32) -> Self {
        let half = [
            f32::from(grid.cols) * grid.square_m * 0.5,
            f32::from(grid.rows) * grid.square_m * 0.5,
        ];
        let reach_m = half[0].hypot(half[1]) + margin_m;
        Self {
            centre_m: [
                grid.origin_m[0] + half[0],
                grid.origin_m[1],
                grid.origin_m[2] + half[1],
            ],
            radius_m: reach_m,
            ceiling_y_m: grid.origin_m[1] + height_m,
            depth_m: reach_m,
        }
    }

    fn cutout(&self) -> Cutout {
        Cutout {
            target: self.centre_m,
            radius: self.radius_m,
            floor_y: self.ceiling_y_m,
            depth_margin: -self.depth_m,
            soft: CUTAWAY_SOFT_EDGE,
            splat_reach: CUTAWAY_SPLAT_REACH_M,
        }
    }
}

/// `cut` as the renderer takes it, for an eye at `eye` (its floor test needs the eye's height).
fn renderer_view_cut(cut: &ViewCut, frame: &CameraFrame) -> sort::ViewCut {
    let eye = frame.eye;
    let mut holes = [sort::CutHole::default(); sort::MAX_HOLES];
    for (slot, hole) in holes.iter_mut().zip(cut.holes()) {
        *slot = sort::CutHole {
            centre: hole.centre,
            radius: hole.radius_m,
            floor_y: hole.floor_y_m,
            strength: hole.strength,
        };
    }
    sort::ViewCut {
        holes,
        hole_count: u32::try_from(cut.count.min(sort::MAX_HOLES)).unwrap_or(0),
        eye_y: eye[1],
        lens_guard: cut.lens_guard(),
        floor_guard: cut.floor_guard_in_view(eye[1], frame.view[6], frame.projection[5].recip()),
        guard_band: cut.guard_band(),
        depth_margin: view_cut::DEPTH_MARGIN_M,
        depth_fade: view_cut::DEPTH_FADE_M,
        near_cone_radius: view_cut::NEAR_CONE_RADIUS_M,
        edge: view_cut::EDGE_M,
        splat_reach: view_cut::SPLAT_REACH_M,
        big_splat: view_cut::BIG_SPLAT_M,
        low_rise: view_cut::LOW_RISE_KEPT_M,
        ground_up: view_cut::GROUND_UP_SHARE,
        ground_flat: view_cut::GROUND_FLAT_SHARE,
    }
}

/// A decoded chunk, or the chunk file that failed.
type Decoded = Result<(usize, Bundle), usize>;

/// A level's LOD tree, its chunk metadata files and the pool size that holds it.
type LoadedTree = (LodMeta, Vec<Option<Vec<u8>>>, u32);

/// A catalog level on the GPU and its chunk streaming.
pub struct SplatLevel {
    level: String,
    format: LevelFormat,
    pipelines: Pipelines,
    pool: GsplatScene,
    stream: LevelStream,
    model: Mat4,
    chunk_metas: Rc<Vec<Option<Vec<u8>>>>,
    decoded: Rc<RefCell<VecDeque<Decoded>>>,
    in_flight: usize,
    /// Latched true once playable so camera cuts stay at 1 in-flight chunk.
    opened: bool,
    /// The view cutaway the next draws leave out (`set_view_cut`).
    view_cut: Option<ViewCut>,
    /// The sky behind the splats: the procedural one until the level's panorama replaces it.
    backdrop: Rc<RefCell<Option<Backdrop>>>,
}

impl SplatLevel {
    /// Loads `entry`'s manifest and chunk metadata and makes its splat pool for `color_format`.
    pub async fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        entry: &LevelEntry,
    ) -> Result<Self, SplatError> {
        Self::load_scene(device, queue, color_format, entry, false).await
    }

    pub async fn load_scene(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        entry: &LevelEntry,
        outdoors: bool,
    ) -> Result<Self, SplatError> {
        let manifest = fetch::bytes(&level_file_address(&entry.id, entry.format.manifest_file()))
            .await
            .map_err(SplatError::Fetch)?;
        let (tree, chunk_metas, capacity) = match entry.format {
            LevelFormat::SingleSog => single_tree(&manifest)?,
            LevelFormat::StreamedSog => streamed_tree(&entry.id, &manifest).await?,
        };
        let settings = StreamSettings {
            capacity,
            max_distance_m: 90.0,
            draw_region: DrawRegion::Radial,
            fade_s: 0.45,
            keep_s: 60.0,
            near_lod0_m: 8.0,
            center_lod0_m: 20.0,
            lod_error_px: 2.0,
            // Keep the far side of a tactical grid resident at coarse detail
            // so a reverse angle never starts with a blank patch of ground.
            offscreen_keep_m: 50.0,
            allow_fade_cuts: false,
            max_in_flight: MAXIMUM_CHUNKS_IN_FLIGHT,
            cache_chunks: 128,
            ..Default::default()
        };
        let mut stream =
            LevelStream::new(tree, &chunk_metas, settings).map_err(SplatError::Renderer)?;
        let pipelines = Pipelines::new(device, color_format)
            .map_err(|error| SplatError::Renderer(error.to_string()))?;
        let rows = stream.palette_texture_rows(device.limits().max_texture_dimension_2d);
        let pool = scene::pool_for_level(
            device,
            queue,
            &pipelines,
            stream.shared_meta(),
            capacity,
            DEPTH_ALPHA_CLIP,
            rows,
        )
        .map_err(|error| SplatError::Renderer(error.to_string()))?;
        stream.init_pool(&pool, queue);
        let backdrop = Rc::new(RefCell::new(procedural_backdrop(
            device,
            queue,
            color_format,
        )));
        spawn_local(fetch_backdrop(
            device.clone(),
            queue.clone(),
            color_format,
            entry.id.clone(),
            outdoors,
            Rc::clone(&backdrop),
        ));
        let model = if entry.rotate_z_180 {
            [
                -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ]
        } else {
            camera::IDENTITY
        };
        Ok(Self {
            level: entry.id.clone(),
            format: entry.format,
            pipelines,
            pool,
            stream,
            model,
            chunk_metas: Rc::new(chunk_metas),
            decoded: Rc::new(RefCell::new(VecDeque::new())),
            in_flight: 0,
            opened: false,
            view_cut: None,
            backdrop,
        })
    }

    /// Chooses the detail for `frame`'s camera, takes in decoded chunks and asks for new ones.
    pub fn update(&mut self, frame: &CameraFrame, seconds: f32) {
        let Some(inverse) = camera::inverse(&self.model) else {
            return;
        };
        let eye = camera::transform_point(&inverse, frame.eye);
        let target = camera::transform_point(&inverse, frame.target);
        let forward = [0, 1, 2].map(|axis| target[axis] - eye[axis]);
        let clip = camera::mul(&frame.projection, &camera::mul(&frame.view, &self.model));
        // `LevelStream::set_focal_px` expects the 1080p half-height focal length (`proj[5] * 540`)
        // so streamed SOG LOD selection matches the authored error budget instead of overshooting
        // by 2.33x at 1260p.
        self.stream.set_focal_px(frame.projection[5] * 540.0);
        self.stream.select(eye, forward, Some(&clip), seconds);
        // Insert at most one decoded chunk per frame so GPU uploads never spike on camera cuts.
        if let Some(decoded) = self.decoded.borrow_mut().pop_front() {
            self.in_flight = self.in_flight.saturating_sub(1);
            match decoded {
                Ok((file, bundle)) => self.stream.insert(file, bundle),
                Err(file) => self.stream.failed(file),
            }
        }
        // Once the opening scene becomes playable, latch concurrency to 1 chunk in flight across
        // all subsequent camera cuts so streaming never bursts mid-battle.
        if !self.opened && self.playable() {
            self.opened = true;
        }
        let max_flight = if self.opened {
            1
        } else {
            MAXIMUM_CHUNKS_IN_FLIGHT
        };
        let room = max_flight.saturating_sub(self.in_flight);
        for (file, folder) in self.stream.requests_up_to(room) {
            self.in_flight += 1;
            let address = |stream_file: &str| match self.format {
                LevelFormat::SingleSog => level_file_address(&self.level, stream_file),
                LevelFormat::StreamedSog => {
                    level_file_address(&self.level, &format!("{folder}/{stream_file}"))
                }
            };
            let addresses: Vec<String> = sog::streams()
                .iter()
                .map(|(_, stream_file)| address(stream_file))
                .collect();
            let metas = Rc::clone(&self.chunk_metas);
            let decoded = Rc::clone(&self.decoded);
            spawn_local(async move {
                let result = decode_chunk(file, &metas, &addresses).await.ok_or(file);
                decoded.borrow_mut().push_back(result);
            });
        }
    }

    /// Sets the view cutaway the next draws leave out, softly (`view_cut`); `None` for none.
    pub fn set_view_cut(&mut self, cut: Option<ViewCut>) {
        self.view_cut = cut;
    }

    /// Uploads this frame's streaming changes, sorts the splats for `frame` (leaving out the
    /// `cutaway`'s and, softly, the view cutaway's) and draws them into `color`, then writes their
    /// alpha-clipped depth to `depth`.
    pub fn draw(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        frame: &CameraFrame,
        cutaway: Option<&Cutaway>,
    ) {
        self.stream.apply(&self.pool, queue);
        let view = View {
            model: self.model,
            view: frame.view,
            projection: frame.projection,
            width: frame.width,
            height: frame.height,
            near: frame.near,
            far: frame.far,
        };
        let cutout = cutaway.map(Cutaway::cutout);
        let view_cut = self
            .view_cut
            .as_ref()
            .map(|cut| renderer_view_cut(cut, frame));
        self.pool.prepare_with_cuts(
            queue,
            encoder,
            &view,
            &self.model,
            cutout.as_ref(),
            view_cut.as_ref(),
        );
        {
            let mut pass =
                scene::color_pass(encoder, color, depth, true, true, "battlefield splats");
            // The sky first, at the far plane without writing depth: the splats draw over it.
            if let Some(backdrop) = self.backdrop.borrow().as_ref() {
                backdrop.sky.draw_looking(
                    queue,
                    &mut pass,
                    &frame.view,
                    &frame.projection,
                    backdrop.look,
                );
            }
            self.pool.draw_color(&mut pass, &self.pipelines);
        }
        // The colour pass tests depth without writing it; the overlay is tested against this.
        let mut pass = scene::depth_pass(encoder, depth, "battlefield splat depth");
        self.pool.draw_depth(&mut pass, &self.pipelines);
    }

    /// Splats on the GPU now.
    pub fn resident_splats(&self) -> u32 {
        self.stream.stats().resident_splats
    }

    pub fn streaming(&self) -> bool {
        self.in_flight != 0
            || !self.decoded.borrow().is_empty()
            || self.stream.stats().chunks_in_flight > 0
    }

    /// Start a moving demo once the opening terrain has been uploaded.
    /// The finest requested LOD can exceed the pool budget indefinitely.
    /// Reserve the stricter settled check for freezing a still image.
    pub fn playable(&self) -> bool {
        let stats = self.stream.stats();
        stats.resident_splats > 0
            && (stats.leaves_empty == 0
                || u64::from(stats.resident_splats) * 100 >= stats.wanted_splats * 96
                || (self.in_flight == 0
                    && self.decoded.borrow().is_empty()
                    && stats.chunks_in_flight == 0))
    }

    /// After drawing, can a stationary showcase keep this exact image until
    /// the view or sky changes? Never freeze a partial upload or crossfade.
    pub fn settled(&self) -> bool {
        if self.in_flight != 0 || !self.decoded.borrow().is_empty() {
            return false;
        }
        let stats = self.stream.stats();
        stats.fading == 0
            && stats.leaves_pending == 0
            && stats.leaves_empty == 0
            && stats.chunks_in_flight == 0
    }

    /// If the level's skybox cubemap has updated since `last_generation`, invokes `apply` with
    /// `(cubemap, exposure, rotation_degrees)` and returns the new generation number.
    pub fn sync_pbr_environment<F>(&self, last_generation: u64, apply: F) -> u64
    where
        F: FnOnce(&Cubemap, f32, f32),
    {
        let backdrop = self.backdrop.borrow();
        let Some(backdrop) = backdrop.as_ref() else {
            return last_generation;
        };
        if backdrop.generation <= last_generation {
            return last_generation;
        }
        apply(
            &backdrop.cubemap,
            backdrop.look.exposure,
            backdrop.look.rotation_degrees,
        );
        backdrop.generation
    }
}

/// CounterSplat's procedural sky for a colour target of `color_format`; `None` (and a warning)
/// if the GPU refuses it.
fn procedural_backdrop(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    color_format: wgpu::TextureFormat,
) -> Option<Backdrop> {
    let (width, height, face) = PROCEDURAL_SKY_TEXELS;
    let panorama = env::procedural(width, height, PROCEDURAL_SUN);
    let built = env::try_to_cubemap(&panorama, face, 0.0).and_then(|cubemap| {
        let sky = Sky::try_new(device, queue, &cubemap, color_format)?;
        Ok((sky, cubemap))
    });
    match built {
        Ok((sky, cubemap)) => Some(Backdrop {
            sky,
            look: SkyLook {
                exposure: PROCEDURAL_EXPOSURE,
                rotation_degrees: 0.0,
                ground: Some(DEFAULT_GROUND_RGB),
            },
            cubemap,
            generation: 1,
        }),
        Err(error) => {
            web_sys::console::warn_1(&format!("BATTLE sky procedural refused: {error}").into());
            None
        }
    }
}

/// Fetches the environments manifest, then the panorama it gives `level` (or its default), and
/// puts it in `backdrop` for a colour target of `color_format`. On any failure the procedural sky
/// stays, and the reason is logged.
async fn fetch_backdrop(
    device: wgpu::Device,
    queue: wgpu::Queue,
    color_format: wgpu::TextureFormat,
    level: String,
    outdoors: bool,
    backdrop: Rc<RefCell<Option<Backdrop>>>,
) {
    match level_backdrop(&device, &queue, color_format, &level, outdoors).await {
        Ok(fetched) => {
            web_sys::console::info_1(
                &format!(
                    "BATTLE sky level={level} exposure={} rotation_deg={} ground={:?}",
                    fetched.look.exposure, fetched.look.rotation_degrees, fetched.look.ground
                )
                .into(),
            );
            *backdrop.borrow_mut() = Some(fetched);
        }
        Err(error) => web_sys::console::warn_1(
            &format!("BATTLE sky level={level} kept the procedural sky: {error}").into(),
        ),
    }
}

/// `level`'s panorama sky from the environments manifest, or why it could not be had.
async fn level_backdrop(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    color_format: wgpu::TextureFormat,
    level: &str,
    outdoors: bool,
) -> Result<Backdrop, String> {
    let manifest: EnvironmentManifest =
        fetch::json(&environment_file_address(ENVIRONMENT_MANIFEST_FILE))
            .await
            .map_err(|error| format!("manifest: {error}"))?;
    let id = manifest.levels.get(level).unwrap_or(&manifest.default);
    let skybox = manifest
        .skyboxes
        .get(id)
        .or_else(|| manifest.skyboxes.get(&manifest.default))
        .ok_or_else(|| format!("no skybox {id}"))?;
    let bytes = fetch::bytes(&environment_file_address(&skybox.file))
        .await
        .map_err(|error| format!("{}: {error}", skybox.file))?;
    let panorama = decode_hdr(&bytes).map_err(|error| format!("{}: {error}", skybox.file))?;
    let cubemap = env::try_to_cubemap(&panorama, SKY_FACE_TEXELS, 0.0)?;
    // Render the distant landscape behind the scan. Keep the original HDR
    // lighting for PBR, including reflections on faces and polished armour.
    let sky = if outdoors {
        let mut horizon = cubemap.clone();
        for face in [0, 1, 3, 4, 5] {
            let step = 2. / horizon.size as f32;
            for (index, pixel) in horizon.faces[face].iter_mut().enumerate() {
                let v = (index / horizon.size) as f32 * step + step * 0.5 - 1.;
                if face != 3 && v < -0.34 {
                    continue;
                }
                let u = (index % horizon.size) as f32 * step + step * 0.5 - 1.;
                let ray = env::face_direction(face, u, v);
                *pixel = crate::highlands::distant(ray, *pixel, skybox.ground_rgb);
            }
        }
        Sky::try_new(device, queue, &horizon, color_format)?
    } else {
        Sky::try_new(device, queue, &cubemap, color_format)?
    };
    Ok(Backdrop {
        sky,
        look: SkyLook {
            exposure: skybox.exposure,
            rotation_degrees: skybox.rotation_deg,
            // The outdoor cube already includes its own ground. A second
            // flat fill in Sky would erase it below the first few degrees.
            ground: (!outdoors).then_some(skybox.ground_rgb),
        },
        cubemap,
        generation: 2,
    })
}

/// A single SOG as a one-leaf, one-detail tree (as CounterSplat's browser host does), its one
/// metadata file and the pool size that holds it.
fn single_tree(manifest: &[u8]) -> Result<LoadedTree, SplatError> {
    let meta = sog::parse_meta_json(manifest).map_err(|_| SplatError::InvalidManifest)?;
    let tree = serde_json::json!({
        "counts": [meta.count],
        "lodLevels": 1,
        "filenames": [format!("{SINGLE_FOLDER}/meta.json")],
        "tree": {
            "bound": {
                "min": meta.means_mins.map(sog::unlog),
                "max": meta.means_maxs.map(sog::unlog),
            },
            "lods": {"0": {"file": 0, "offset": 0, "count": meta.count}},
        },
    });
    let tree =
        LodMeta::parse(tree.to_string().as_bytes()).map_err(|_| SplatError::InvalidManifest)?;
    let capacity = meta
        .count
        .saturating_mul(100)
        .div_ceil(85)
        .saturating_add(1);
    Ok((tree, vec![Some(manifest.to_vec())], capacity))
}

/// A streamed level's tree, every chunk's metadata (`None` for one that could not be read) and its
/// pool size.
async fn streamed_tree(level: &str, manifest: &[u8]) -> Result<LoadedTree, SplatError> {
    let tree = LodMeta::parse(manifest).map_err(|_| SplatError::InvalidManifest)?;
    let mut chunk_metas = Vec::with_capacity(tree.filenames.len());
    for file in &tree.filenames {
        chunk_metas.push(fetch::bytes(&level_file_address(level, file)).await.ok());
    }
    let finest = tree.counts.first().copied().unwrap_or(0);
    // At most STREAMED_POOL_MAXIMUM after the clamp, so it fits a u32.
    let capacity = (finest.saturating_mul(7) / 10).clamp(
        u64::from(STREAMED_POOL_MINIMUM),
        u64::from(STREAMED_POOL_MAXIMUM),
    ) as u32;
    Ok((tree, chunk_metas, capacity))
}

/// Decodes a SOG WebP stream off the main thread via WebCodecs `ImageDecoder` with
/// `premultiplyAlpha: "none"` and `colorSpaceConversion: "none"` for bit-exact RGBA8 channels.
/// Falls back to synchronous `sog::decode_stream` if `ImageDecoder` is unavailable.
async fn decode_webp_stream(name: &str, bytes: &[u8]) -> Option<sog::Texture> {
    if bytes.is_empty() && sog::is_sh_stream(name) {
        return Some(sog::Texture {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        });
    }
    if let Some(mut tex) = decode_webp_webcodecs(bytes).await {
        if name == "sh_labels" {
            tex.rgba.chunks_exact_mut(4).for_each(|t| t[2] = 0);
        }
        return Some(tex);
    }
    web_sys::console::warn_1(
        &format!(
            "BATTLE splat webcodecs fallback stream={name} bytes={}",
            bytes.len()
        )
        .into(),
    );
    sog::decode_stream(name, bytes).ok()
}

async fn decode_webp_webcodecs(bytes: &[u8]) -> Option<sog::Texture> {
    let ctor: js_sys::Function = js_sys::Reflect::get(&js_sys::global(), &"ImageDecoder".into())
        .ok()?
        .dyn_into()
        .ok()?;
    let opts = js_sys::Object::new();
    let data = js_sys::Uint8Array::from(bytes);
    js_sys::Reflect::set(&opts, &"data".into(), &data).ok()?;
    js_sys::Reflect::set(&opts, &"type".into(), &"image/webp".into()).ok()?;
    js_sys::Reflect::set(&opts, &"premultiplyAlpha".into(), &"none".into()).ok()?;
    js_sys::Reflect::set(&opts, &"colorSpaceConversion".into(), &"none".into()).ok()?;
    let decoder = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&opts)).ok()?;
    let decode_fn: js_sys::Function = js_sys::Reflect::get(&decoder, &"decode".into())
        .ok()?
        .dyn_into()
        .ok()?;
    let decode_promise: js_sys::Promise = decode_fn.call0(&decoder).ok()?.dyn_into().ok()?;
    let decoded = JsFuture::from(decode_promise).await;
    let close_decoder = || {
        if let Ok(f) = js_sys::Reflect::get(&decoder, &"close".into())
            && let Ok(func) = f.dyn_into::<js_sys::Function>()
        {
            let _ = func.call0(&decoder);
        }
    };
    let Ok(result) = decoded else {
        close_decoder();
        return None;
    };
    let image = match js_sys::Reflect::get(&result, &"image".into()) {
        Ok(img) => img,
        Err(_) => {
            close_decoder();
            return None;
        }
    };
    let close_image = || {
        if let Ok(f) = js_sys::Reflect::get(&image, &"close".into())
            && let Ok(func) = f.dyn_into::<js_sys::Function>()
        {
            let _ = func.call0(&image);
        }
    };
    let width = js_sys::Reflect::get(&image, &"codedWidth".into())
        .ok()
        .and_then(|v| v.as_f64())
        .map(|v| v as u32)
        .unwrap_or(0);
    let height = js_sys::Reflect::get(&image, &"codedHeight".into())
        .ok()
        .and_then(|v| v.as_f64())
        .map(|v| v as u32)
        .unwrap_or(0);
    if width == 0 || height == 0 {
        close_image();
        close_decoder();
        return None;
    }
    let byte_len = width.checked_mul(height)?.checked_mul(4)?;
    let dest = js_sys::Uint8Array::new_with_length(byte_len);
    let copy_opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&copy_opts, &"format".into(), &"RGBA".into());
    let copy_fn: js_sys::Function = match js_sys::Reflect::get(&image, &"copyTo".into())
        .ok()
        .and_then(|v| v.dyn_into().ok())
    {
        Some(f) => f,
        None => {
            close_image();
            close_decoder();
            return None;
        }
    };
    let copy_promise: js_sys::Promise = match copy_fn
        .call2(&image, &dest, &copy_opts)
        .ok()
        .and_then(|v| v.dyn_into().ok())
    {
        Some(p) => p,
        None => {
            close_image();
            close_decoder();
            return None;
        }
    };
    let copied = JsFuture::from(copy_promise).await;
    close_image();
    close_decoder();
    copied.ok()?;
    let mut rgba = vec![0u8; byte_len as usize];
    dest.copy_to(&mut rgba);
    Some(sog::Texture {
        width,
        height,
        rgba,
    })
}

/// Fetches and decodes chunk `file`'s streams (`addresses`, in `sog::streams()` order).
async fn decode_chunk(
    file: usize,
    metas: &[Option<Vec<u8>>],
    addresses: &[String],
) -> Option<(usize, Bundle)> {
    let meta = sog::parse_meta_json(metas.get(file)?.as_ref()?).ok()?;
    let mut staged = StagedChunk::new(file, meta.clone());
    let window = web_sys::window();
    for (index, ((name, _), address)) in sog::streams().iter().zip(addresses).enumerate() {
        if sog::is_sh_stream(name) && meta.sh_n_count == 0 {
            staged.push(index, 0, 0, Vec::new()).ok()?;
            continue;
        }
        let bytes = fetch::bytes(address).await.ok()?;
        let texture = decode_webp_stream(name, &bytes).await?;
        staged
            .push(index, texture.width, texture.height, texture.rgba)
            .ok()?;
        if let Some(win) = &window {
            crate::app::sleep_ms(win, 0).await;
        }
    }
    staged.finish().ok()
}

/// A depth target the splats can be drawn with, `width` by `height` pixels, which the motion
/// blur also reads.
pub fn depth_target(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("battlefield depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: countersplat_render::DEPTH_FORMAT,
            // Motion blur reads this. The creator restores static scene depth
            // here before the animated foreground writes its own depth.
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
        .create_view(&Default::default())
}
