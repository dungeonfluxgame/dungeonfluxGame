//! Battle floor landing placement, standalone preview tray camera, and screen projection.

use countersplat_render::camera::{Mat4, look_at, mul, perspective};
use df_battle_dice::playback::pose_at;
use df_battle_dice::wire::{TRAY_HALF_LENGTH_MM, TRAY_HALF_WIDTH_MM};

use crate::dice_floor::{FloorView, Framing};
use crate::dice_mesh::{RIM_HEIGHT_M, RIM_THICKNESS_M, kept_on_screen};
use crate::dice_moment::{DicePace, Playing};
use crate::dice_surround::{
    TRAY_HEIGHT_SHARE, TRAY_LEFT_SHARE, TRAY_TOP_SHARE, TRAY_WIDTH_SHARE,
};

use super::pack::MOST_DICE;
use super::{BattleThrow, RollFrame, TrayTarget, moment_key};

/// The camera: its vertical field of view, how high it looks down and from how far; the tray is
/// then fitted into its share of the page.
const FIELD_OF_VIEW: f32 = 0.45;
const ELEVATION: f32 = 0.86;
const CAMERA_DISTANCE_M: f32 = 11.0;
/// The held breath pushes the camera in on the kept dice by this share, held through the reveal
/// and let go over this long as the tray leaves.
const BREATH_PULL: f32 = 0.4;
const LEAVE_PULL_MS: f32 = 250.0;
/// The tray rises from this far below its place (in shares of the page's height) as it arrives
/// and sinks there as it leaves.
const SLIDE_SHARE: f32 = 0.9;

pub(super) struct TrayCamera {
    pub(super) view_projection: Mat4,
    pub(super) eye: [f32; 3],
}

/// Latch the landing on the release frame. Earlier, the establishing camera may still
/// be moving. After release, even a pan out of view cannot move a die on the floor.
pub(super) fn place(
    playing: &Playing,
    target: &TrayTarget<'_>,
    shot: Option<&BattleThrow<'_>>,
    now_ms: f64,
    field: &mut Option<RollFrame>,
    out: &mut Vec<Option<[f32; 2]>>,
) -> TrayCamera {
    let camera = if let Some(shot) = shot {
        let frame = shot.camera;
        let key = moment_key(playing);
        if playing.elapsed_ms(now_ms) < playing.times.throw_ms {
            out.clear();
            *field = None;
            return TrayCamera {
                view_projection: frame.view_projection(),
                eye: frame.eye,
            };
        }
        if field.as_ref().is_none_or(|state| state.key != key) {
            // The reply pushes from a wide to a waist shot before
            // the d20 settles. Choose the ground once against that lens.
            let (framing, predict) = Framing::for_roll(shot.take, playing.roll.kind);
            let contact = if predict {
                (shot.contact_view)(playing.roll.kind)
            } else {
                None
            };
            let frame = contact.as_ref().unwrap_or(frame);
            let feet = (shot.feet)();
            let nearest = feet.iter().min_by(|a, b| {
                let distance = |p: &&crate::follow::Figure| {
                    (p.feet[0] - frame.target[0]).hypot(p.feet[2] - frame.target[2])
                };
                distance(a).total_cmp(&distance(b))
            });
            let view = FloorView {
                eye: frame.eye,
                view: frame.view,
                lens: [frame.projection[0], frame.projection[5]],
                grid: shot.grid,
                feet: &feet,
                framing,
                floor_m: nearest.map_or_else(
                    || shot.grid.map_or(frame.target[1] - 0.9, |g| g.origin_m[1]),
                    |p| p.feet[1],
                ),
            };
            // A landing clear in the close lens can sit on the defender's
            // feet at release. Probe both cameras before committing the track.
            let roll = playing.roll.throw.as_ref();
            let landing = if view.framing == Framing::FollowUp && contact.is_some() {
                let release = shot.camera;
                let opening = FloorView {
                    eye: release.eye,
                    view: release.view,
                    lens: [release.projection[0], release.projection[5]],
                    ..view
                };
                view.place_across_cut(roll, Some(&opening))
            } else {
                view.place(roll)
            };
            *field = Some(RollFrame {
                key,
                landing,
                previous: [[0.; 16]; MOST_DICE],
                contact_frame: 0,
                last_contact_ms: f64::NEG_INFINITY,
                at_ms: f64::NEG_INFINITY,
            });
        }
        TrayCamera {
            view_projection: frame.view_projection(),
            eye: frame.eye,
        }
    } else {
        tray_camera(playing, target.size, now_ms)
    };
    out.clear();
    let track_ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
    let css = target.css;
    out.extend(playing.roll.dice.iter().map(|die| {
        let track = playing
            .roll
            .throw
            .as_ref()?
            .dice
            .get(*die.tracks.first()?)?;
        let pose = pose_at(track, track_ms)?;
        let point = field.as_ref().map_or(pose.position_m, |f| {
            f.landing.world(pose.position_m, shot.and_then(|s| s.grid))
        });
        let [x, y] = project(&camera.view_projection, point)?;
        Some([(x + 1.0) * 0.5 * css[0], (1.0 - y) * 0.5 * css[1]])
    }));
    camera
}

/// The camera on the tray for `playing` at `now_ms`, placed so the tray fills its share of a
/// page `size` pixels: it pulls in on the held breath, and the tray slides in and out.
fn tray_camera(playing: &Playing, size: [u32; 2], now_ms: f64) -> TrayCamera {
    let elapsed_ms = playing.elapsed_ms(now_ms);
    let times = &playing.times;
    let aspect = size[0] as f32 / size[1].max(1) as f32;
    let target = [0.0, 0.0, 0.0];
    let eye = [
        0.0,
        CAMERA_DISTANCE_M * ELEVATION.sin(),
        CAMERA_DISTANCE_M * ELEVATION.cos(),
    ];
    let seen = mul(
        &perspective(FIELD_OF_VIEW, aspect, 0.1, 60.0),
        &look_at(eye, target, [0.0, 1.0, 0.0]),
    );
    // The rim's outer corners, on the page, fitted into the tray's share of it.
    let (length, width) = (
        TRAY_HALF_LENGTH_MM / 1000.0 + RIM_THICKNESS_M,
        TRAY_HALF_WIDTH_MM / 1000.0 + RIM_THICKNESS_M,
    );
    let mut low = [f32::MAX; 2];
    let mut high = [f32::MIN; 2];
    for x in [-length, length] {
        for y in [0.0, RIM_HEIGHT_M] {
            for z in [-width, width] {
                if let Some(point) = project(&seen, [x, y, z]) {
                    for axis in 0..2 {
                        low[axis] = low[axis].min(point[axis]);
                        high[axis] = high[axis].max(point[axis]);
                    }
                }
            }
        }
    }
    let spread = [
        (high[0] - low[0]).max(f32::EPSILON),
        (high[1] - low[1]).max(f32::EPSILON),
    ];
    let middle = [(high[0] + low[0]) * 0.5, (high[1] + low[1]) * 0.5];
    let fit = (2.0 * TRAY_WIDTH_SHARE / spread[0]).min(2.0 * TRAY_HEIGHT_SHARE / spread[1]);
    // The held breath pushes in on the kept dice, and the reveal holds there until the tray
    // leaves; a compact moment's many dice stay framed whole.
    let held = if elapsed_ms >= times.reveal_ms {
        1.0 - ((elapsed_ms - times.leave_ms) / LEAVE_PULL_MS).clamp(0.0, 1.0)
    } else {
        times.breath_share(elapsed_ms)
    };
    let pull = if playing.pace == DicePace::Compact {
        0.0
    } else {
        BREATH_PULL * held * (2.0 - held)
    };
    let scale = fit;
    let arriving = 1.0 - (elapsed_ms / times.throw_ms.max(1.0)).clamp(0.0, 1.0);
    let leaving =
        ((elapsed_ms - times.leave_ms) / (times.end_ms - times.leave_ms).max(1.0)).clamp(0.0, 1.0);
    let slide = SLIDE_SHARE * 2.0 * (arriving * arriving + leaving * leaving);
    let centre = [
        2.0 * (TRAY_LEFT_SHARE + TRAY_WIDTH_SHARE * 0.5) - 1.0,
        1.0 - 2.0 * (TRAY_TOP_SHARE + TRAY_HEIGHT_SHARE * 0.5) - slide,
    ];
    let placed: Mat4 = [
        scale,
        0.0,
        0.0,
        0.0,
        0.0,
        scale,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        centre[0] - scale * middle[0],
        centre[1] - scale * middle[1],
        0.0,
        1.0,
    ];
    let fitted = mul(&placed, &seen);
    let focus = kept_middle(playing, now_ms)
        .and_then(|point| project(&fitted, point))
        .unwrap_or(centre);
    let zoom = 1.0 + pull;
    // The kept dice drift toward the tray's middle as the camera pushes in on them.
    let drift = if pull > 0.0 { held } else { 0.0 };
    let aim = [
        focus[0] + (centre[0] - focus[0]) * drift,
        focus[1] + (centre[1] - focus[1]) * drift,
    ];
    let mut pushed: Mat4 = [
        zoom,
        0.0,
        0.0,
        0.0,
        0.0,
        zoom,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        aim[0] - focus[0] * zoom,
        aim[1] - focus[1] * zoom,
        0.0,
        1.0,
    ];
    // Pushed in on dice near its rim, the tray would run past the screen's edge: it moves back
    // inside the safe area.
    let shown = mul(&pushed, &fitted);
    let mut low = [f32::MAX; 2];
    let mut high = [f32::MIN; 2];
    for x in [-length, length] {
        for y in [0.0, RIM_HEIGHT_M] {
            for z in [-width, width] {
                if let Some(point) = project(&shown, [x, y, z]) {
                    for axis in 0..2 {
                        low[axis] = low[axis].min(point[axis]);
                        high[axis] = high[axis].max(point[axis]);
                    }
                }
            }
        }
    }
    let shift = kept_on_screen(low, high, slide);
    pushed[12] += shift[0];
    pushed[13] += shift[1];
    TrayCamera {
        view_projection: mul(&pushed, &fitted),
        eye,
    }
}

/// The middle of the playing roll's kept dice at `now_ms`, in tray metres.
fn kept_middle(playing: &Playing, now_ms: f64) -> Option<[f32; 3]> {
    let throw = playing.roll.throw.as_ref()?;
    let track_ms = playing.times.track_ms(playing.elapsed_ms(now_ms));
    let mut sum = [0.0_f32; 3];
    let mut count = 0_u32;
    for die in playing.roll.dice.iter().filter(|die| die.kept) {
        for &index in &die.tracks {
            if let Some(pose) = throw
                .dice
                .get(index)
                .and_then(|track| pose_at(track, track_ms))
            {
                sum[0] += pose.position_m[0];
                sum[1] += pose.position_m[1];
                sum[2] += pose.position_m[2];
                count += 1;
            }
        }
    }
    let count = count as f32;
    (count > 0.0).then(|| [sum[0] / count, sum[1] / count, sum[2] / count])
}

/// The page point (-1 to 1, y up) of tray point `point`; `None` behind the camera.
fn project(matrix: &Mat4, point: [f32; 3]) -> Option<[f32; 2]> {
    let row = |index: usize| {
        matrix[index] * point[0]
            + matrix[4 + index] * point[1]
            + matrix[8 + index] * point[2]
            + matrix[12 + index]
    };
    let w = row(3);
    (w > f32::EPSILON).then(|| [row(0) / w, row(1) / w])
}
