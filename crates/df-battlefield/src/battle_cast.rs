//! Built-in battle cast. Explicitly authored portraits, standees and model URLs bypass this table.
#[cfg(test)]
use crate::figures::Pose;
use crate::figures::{Figure, Vertex, height_m};

/// Lyra and Vex both have a mantle welded to the hanging sleeves.
/// Separate the rear panel in its bind pose, before the anatomical pass
/// removes seams between the waist and arms. The upper collar stays skinned
/// to the shoulders. The cut is measured on each bundled mesh.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn release_mantle(model: &mut df_rig::RiggedModel, address: &str) -> usize {
    let path = address.split('?').next().unwrap_or_default();
    let (scale, vex) = match (model.mesh.positions.len(), model.mesh.indices.len()) {
        (40435, 178350) if path.ends_with("lyra/lyra-rigged.glb") => (1., false),
        (39823, 172428) if path.ends_with("vex/vex-rigged.glb") => (1.7 / 1.2, true),
        _ => return 0,
    };
    let mesh = &mut model.mesh;
    let mut corrected = 0;
    // On both rigs, slots 0..3 are the pelvis and three spine joints.
    for (i, &[x, y, z]) in mesh.positions.iter().enumerate() {
        let [x, y, z] = [x, y, z].map(|a| a * scale);
        let edge = if vex {
            -0.004 - 0.31 * (y - 0.93).clamp(0., 0.19)
        } else {
            0.014 - 0.36 * (y - 0.91).clamp(0., 0.205)
        };
        if !(0.39..=1.25).contains(&y) || x.abs() < 0.105 || z >= edge {
            continue;
        }
        let arm = mesh.joints[i]
            .iter()
            .zip(mesh.weights[i])
            .any(|(&j, w)| (8..=17).contains(&j) && w > 0.001);
        if !arm {
            continue;
        }
        // Blend into the collar at the top. Below the elbow the mantle
        // belongs completely to the spine, including at a UV seam.
        let spine = ((y - 0.970) / 0.113).clamp(0., 2.);
        let slot = (spine as u16).min(1);
        let share = spine - f32::from(slot);
        let shoulder = ((y - 1.14) / 0.11).clamp(0., 1.);
        let side = if x > 0. { 9 } else { 14 };
        mesh.joints[i] = [slot, slot + 1, side, 0];
        mesh.weights[i] = [
            (1. - share) * (1. - shoulder),
            share * (1. - shoulder),
            shoulder,
            0.,
        ];
        corrected += 1;
    }
    corrected
}

pub(crate) use crate::models::battle_art as art;

pub fn wolf(kind: &str) -> bool {
    matches!(kind, "wolf" | "dire_wolf" | "winter_wolf" | "worg")
}

/// Explicit stage render resolution requested by `?res=720p|1080p` or Playground Studio (`df:res:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderResolution {
    Hd720,
    Hd1080,
}

impl RenderResolution {
    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "720p" | "720" | "hd720" => Some(Self::Hd720),
            "1080p" | "1080" | "hd1080" => Some(Self::Hd1080),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Hd720 => "720p",
            Self::Hd1080 => "1080p",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Hd720 => (1280, 720),
            Self::Hd1080 => (1920, 1080),
        }
    }
}

/// Battle-only render budget in physical pixels. Preserve the CSS rectangle,
/// including portrait layouts, and never enlarge a smaller framebuffer.
pub fn render_size(
    width: u32,
    height: u32,
    count: usize,
    lock: crate::pacing::FrameLock,
    native: bool,
    wide_shot: bool,
) -> (u32, u32) {
    if native || lock != crate::pacing::FrameLock::Fps30 {
        return (width, height);
    }
    let _ = (count, wide_shot);
    let area = 1920. * 1080.;
    let ratio = (area / (width as f64 * height as f64)).sqrt().min(1.);
    let scaled = |n: u32| ((n as f64 * ratio).round() as u32).max(1);
    (scaled(width), scaled(height))
}

/// Computes the physical WebGPU framebuffer size, honoring an explicit `720p` (`1280×720`) or
/// `1080p` (`1920×1080`) target when set and falling back to [`render_size`] otherwise.
/// On 16:9 stages (within 1.5% aspect tolerance, covering integer-rounded CSS boxes like 846×475
/// or 1260×708), snaps cleanly to the exact target dimensions (`1280×720` or `1920×1080`).
pub fn render_size_for_target(
    width: u32,
    height: u32,
    target: Option<RenderResolution>,
    count: usize,
    lock: crate::pacing::FrameLock,
    native: bool,
    wide_shot: bool,
) -> (u32, u32) {
    let Some(res) = target else {
        return render_size(width, height, count, lock, native, wide_shot);
    };
    let (tw, th) = res.dimensions();
    let w = f64::from(width.max(1));
    let h = f64::from(height.max(1));
    let aspect = w / h;
    let target_aspect = f64::from(tw) / f64::from(th);
    if ((aspect - target_aspect) / target_aspect).abs() <= 0.015 {
        return (tw, th);
    }
    let area = f64::from(tw) * f64::from(th);
    let ratio = (area / (w * h)).sqrt();
    let scaled = |n: f64| ((n * ratio).round() as u32).max(1);
    (scaled(w), scaled(h))
}

#[path = "wolf_fall.rs"]
mod wolf_fall;
pub(crate) use wolf_fall::Fall as WolfFall;
type Point = [f32; 3];
struct CoatVertex {
    p: Point,
    normal: Point,
    tint: [f32; 3],
    strand: f32,
    leg: f32,
    head: f32,
    tail: f32,
    jaw: f32,
    diagonal: usize,
}
struct WolfSkin {
    vertices: Vec<CoatVertex>,
    indices: Vec<u16>,
}
fn ease(t: f32) -> f32 {
    let u = t.clamp(0., 1.);
    u * u * (3. - 2. * u)
}
/// Baked by development/build-battle-wolf.py. Model-space coat coordinates are
/// fixed at bind time so that the fibre pattern follows breathing and gait.
fn wolf_skin() -> &'static WolfSkin {
    static SKIN: std::sync::OnceLock<WolfSkin> = std::sync::OnceLock::new();
    SKIN.get_or_init(|| {
        let bytes = include_bytes!("../../../assets/battle/models/timber-wolf.mesh");
        let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let (body, indices) = bytes[4..].split_at(size * 10);
        let vertices = body
            .as_chunks::<10>()
            .0
            .iter()
            .map(|v| {
                let p: Point = std::array::from_fn(|i| {
                    f32::from(i16::from_le_bytes([v[i * 2], v[i * 2 + 1]])) * 0.0001
                });
                let [x, y, z] = p;
                let normal = std::array::from_fn(|i| f32::from(v[6 + i] as i8) / 126.);
                let a = f32::from(v[9]) / 255.;
                let tint = match v[9] {
                    244 => [0.004, 0.003, 0.003],
                    245 => [1.10, 0.43, 0.039],
                    246 => [1.7, 1.58, 1.25],
                    _ => [a * 1.025, a * 0.966, a * 0.895],
                };
                let tail = ease((-z - 0.49) * 5.2);
                let head = ease((z - 0.25) * 2.85) * ease((y - 0.48) * 4.4);
                let leg = ease((0.56 - y) * 3.65)
                    * (1. - ease((-z - 0.46) * 18.))
                    * ease((z.abs() - 0.07) * 8.);
                let jaw = ease((z - 0.61) * 7.) * ease((0.766 - y) * 82.);
                let uv = [(x + 0.25) * 508., (y + 0.05) * 204., (z + 1.02) * 122.];
                let bits = (uv[0] as u32 & 255)
                    | ((uv[1] as u32 & 255) << 8)
                    | ((uv[2] as u32 & 255) << 16);
                let strand = if v[9] >= 244 || v[9] < 6 {
                    1.
                } else {
                    2. + bits as f32
                };
                CoatVertex {
                    p,
                    normal,
                    tint,
                    strand,
                    leg,
                    head,
                    tail,
                    jaw,
                    diagonal: usize::from((x > 0.) ^ (z > 0.)),
                }
            })
            .collect();
        let indices = indices
            .as_chunks::<2>()
            .0
            .iter()
            .map(|a| u16::from_le_bytes([a[0], a[1]]))
            .collect();
        WolfSkin { vertices, indices }
    })
}
/// Skin the original timber wolf and its ruff once per vertex. The previous
/// shutter sample uses exactly the same topology, even in a fall.
#[allow(clippy::too_many_arguments, reason = "combines gait and fall")]
pub fn draw_wolf(
    out: &mut Vec<Vertex>,
    f: &Figure,
    ms: f64,
    moving: bool,
    reach: f32,
    kind: &str,
    sun: Point,
    skin_pose: Option<wolf_fall::Skin>,
) {
    thread_local! {
        static SKINNED: std::cell::RefCell<Vec<Vertex>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    let skin = wolf_skin();
    let (s, c) = f.heading.sin_cos();
    let scale = height_m(f.size) / 1.75;
    let fall = skin_pose.map_or(0., |s| s.weight);
    let t = (ms * 0.001) as f32;
    let bounce = if moving { 1. - fall } else { 0. };
    let (stride, lift) = (t * 12.).sin_cos();
    let breath = 0.009 * (t * 2.47).sin() + bounce * 0.016 * (t * 24.).sin();
    let lunge = (1. - fall) * (reach * 3.2).min(1.);
    let jaws = 0.046 * lunge + 0.005 * (t * 4.).sin().abs();
    let listen = (t * 2.25).sin() * (1. - fall) * (1. - bounce) * (1. - lunge);
    let alert = 0.046 * (t * 1.7).sin() + 0.21 * listen;
    let wag = 0.082 * (t * 2.36).sin();
    let step = [bounce * stride * 0.149, -bounce * stride * 0.149];
    let swing = [
        bounce * lift.max(0.) * 0.086,
        bounce * (-lift).max(0.) * 0.086,
    ];
    let tone = match kind {
        "winter_wolf" => 1.9,
        "worg" => 0.51,
        _ => 1.0,
    };
    let rotate = |[x, y, z]: Point| [c * x + s * z, y, c * z - s * x];
    let base = [
        f.base[0],
        f.base[1] + crate::sprites::FEET_LIFT_M,
        f.base[2],
    ];
    SKINNED.with(|cache| {
        let mut mapped = cache.borrow_mut();
        mapped.clear();
        mapped.extend(skin.vertices.iter().map(|v| {
            let [x, y, z] = v.p;
            let paw = ease((0.31 - y) * 4.4);
            let mut p = [
                x + v.tail * wag + v.head * (z - 0.33) * alert,
                y + breath * (1. - v.leg) + swing[v.diagonal] * v.leg + v.head * 0.046 * listen
                    - (v.jaw * jaws + v.head * lunge * 0.14),
                z + v.head * (lunge * 0.106 - alert * x)
                    + step[v.diagonal] * v.leg * (0.48 + paw * 0.52),
            ];
            if let Some(skin) = skin_pose {
                p = skin.deform(std::array::from_fn(|i| p[i] + fall * (v.p[i] - p[i])), v);
            }
            let r = rotate(p);
            let [nx, ny, nz] = rotate(skin_pose.map_or(v.normal, |s| s.direction(v.normal)));
            let direct = (nx * sun[0] + ny * sun[1] + nz * sun[2]).max(0.);
            let light = (0.34 + 0.13 * ny + direct * 0.95) * tone * (1. - 0.34 * fall);
            let [red, green, blue] = v.tint.map(|ch| ch * light);
            [
                base[0] + r[0] * scale,
                base[1] + r[1] * scale,
                base[2] + r[2] * scale,
                red,
                green,
                blue,
                v.strand,
            ]
        }));
        out.reserve(skin.indices.len());
        out.extend(skin.indices.iter().map(|&i| mapped[usize::from(i)]));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_budget_only_scales_large_locked_battles() {
        use crate::pacing::FrameLock::{Fps30, Unlocked};
        assert_eq!(
            render_size(1920, 1080, 5, Fps30, false, false),
            (1920, 1080)
        );
        assert_eq!(
            render_size(1080, 1920, 8, Fps30, false, false),
            (1080, 1920)
        );
        assert_eq!(
            render_size(2240, 1260, 8, Fps30, false, false),
            (1920, 1080)
        );
        assert_eq!(render_size(2240, 1260, 8, Fps30, false, true), (1920, 1080));
        assert_eq!(render_size(2560, 1440, 8, Fps30, true, true), (2560, 1440));
        assert_eq!(
            render_size(2560, 1440, 8, Unlocked, false, true),
            (2560, 1440)
        );
    }
    #[test]
    fn explicit_720p_and_1080p_targets_set_exact_framebuffer_sizes() {
        use crate::pacing::FrameLock::{Fps30, Fps60, Unlocked};
        assert_eq!(
            RenderResolution::from_key("720p"),
            Some(RenderResolution::Hd720)
        );
        assert_eq!(
            RenderResolution::from_key("1080p"),
            Some(RenderResolution::Hd1080)
        );
        assert_eq!(RenderResolution::from_key("auto"), None);
        // Embedded 16:9 Playground frames (846x475, 1260x708) snap to exact 720p / 1080p.
        assert_eq!(
            render_size_for_target(
                846,
                475,
                Some(RenderResolution::Hd720),
                20,
                Fps30,
                false,
                false
            ),
            (1280, 720)
        );
        assert_eq!(
            render_size_for_target(
                846,
                475,
                Some(RenderResolution::Hd1080),
                20,
                Fps60,
                false,
                false
            ),
            (1920, 1080)
        );
        // Large HiDPI displays downscale to 720p / 1080p even when FPS is Unlocked or native=true.
        assert_eq!(
            render_size_for_target(
                2560,
                1440,
                Some(RenderResolution::Hd720),
                20,
                Unlocked,
                true,
                false
            ),
            (1280, 720)
        );
        assert_eq!(
            render_size_for_target(
                2560,
                1440,
                Some(RenderResolution::Hd1080),
                20,
                Unlocked,
                true,
                false
            ),
            (1920, 1080)
        );
        // None target preserves legacy render_size behavior.
        assert_eq!(
            render_size_for_target(2560, 1440, None, 8, Unlocked, false, true),
            (2560, 1440)
        );
        assert_eq!(RenderResolution::Hd720.key(), "720p");
        assert_eq!(RenderResolution::Hd1080.key(), "1080p");
    }
    #[test]
    fn battle_replaces_only_known_roles() {
        assert_eq!(
            art("hero_archer", "fighter_longbow", Some("hero-3")),
            Some("lyra")
        );
        assert_eq!(art("hero_fighter", "fighter_melee", None), Some("kaelen"));
        assert_eq!(
            art("hero_fighter", "paladin", Some("hero-1")),
            Some("kaelen")
        );
        assert_eq!(
            art("hero_fighter", "fighter_melee", Some("hero-1")),
            Some("wren")
        );
        assert_eq!(
            art("hero_fighter", "fighter_melee", Some("bram")),
            Some("bram")
        );
        assert_eq!(art("goblin_2", "goblin", None), Some("goblin"));
        assert_eq!(
            art("npc", "bandit_captain", Some("bandit")),
            Some("bandit_captain")
        );
        assert_eq!(art("vex", "goblin", Some("vex")), Some("vex"));
        let models: crate::models::ModelManifest =
            serde_json::from_str(include_str!("../../../assets/battle/models/manifest.json"))
                .expect("battle manifest");
        for kind in ["goblin", "bandit", "skeleton", "zombie", "ogre", "cultist"] {
            assert_eq!(art("npc", kind, None), Some(kind));
            assert_eq!(models.character_for_art(kind), Some(kind));
            assert!(models.characters.contains_key(kind));
        }
        assert_eq!(art("hero-6", "fighter_melee", Some("maren")), Some("maren"));
        assert_eq!(
            art("bear", "bear", Some("silhouette-beast")),
            Some("silhouette-beast")
        );
        assert!(wolf("wolf") && !wolf("bear"));
    }
    #[test]
    fn gait_and_lunge_keep_velocity_correspondence() {
        let mut f = Figure {
            base: [0.; 3],
            heading: 0.,
            size: crate::wire::CreatureSize::Medium,
            side: crate::wire::Side::Enemies,
            pose: Pose::Standing,
            body: false,
        };
        let mut a = vec![];
        let mut b = vec![];
        let sun = [0.06, 0.42, 0.9];
        draw_wolf(&mut a, &f, 0., false, 0., "wolf", sun, None);
        draw_wolf(&mut b, &f, 360., true, 0.27, "wolf", sun, None);
        assert!(a.len() > 1000 && a.len() == b.len() && a != b);
        f.pose = Pose::Dead;
        b.clear();
        draw_wolf(
            &mut b,
            &f,
            400.,
            false,
            0.,
            "wolf",
            sun,
            WolfFall::default().sample(400., true, 1., |_| 0.),
        );
        assert_eq!(a.len(), b.len());
        assert!(b.iter().flatten().all(|x| x.is_finite()));
        assert!(
            b.iter().all(|p| p[1] > -0.02 && p[1] < 0.52),
            "highest point {:?}",
            b.iter().max_by(|a, b| a[1].total_cmp(&b[1]))
        );
    }
}
