//! The N-layer pose mixer: any number of layers, each a clip or a driven pose, stacked in order
//! with a per-bone [`BoneMask`], a fade envelope, a blend mode and an optional sync group, so
//! posture, locomotion, guards, strikes, head tracking and flinches all play at once.
//!
//! Composition runs bottom to top over the mixer's base pose: an [`LayerBlendMode::Override`]
//! layer slerps each bone toward its own by `weight x envelope x mask` (shortest arc); an
//! [`LayerBlendMode::Additive`] layer turns each bone further by its delta from the layer's
//! reference pose (`delta = layer x reference^-1`, applied as `delta x base`); an
//! [`LayerBlendMode::Inertialized`] layer overrides like the first, but enters, leaves and swaps
//! instantly while a quintic inertializer carries the previous output's offset and velocity to
//! zero over its blend time (longer for a bone far from where it is going, so none turns faster
//! than 25 degrees a frame at 30 frames a second), so no change pops even when it interrupts
//! another transition.
//! Layers that share a sync group play at the same normalized phase, led by the heaviest.
use std::sync::Arc;

use df_rig::{BONE_COUNT, StandardBone, StandardClip, StandardPose, Vec3};

use crate::error::AnimError;
use crate::mask::BoneMask;
use crate::retime::RetimeSpec;
use crate::rotation::{from_rotation_vector, rotation_vector, smoothstep};

/// How a layer combines with the layers below it (see the module).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LayerBlendMode {
    Override,
    Additive,
    /// Overrides, with every entry, exit and swap hidden by an inertialized transition of
    /// `blend_s` seconds.
    Inertialized {
        blend_s: f32,
    },
}

/// A layer's fade in and fade out times, in seconds (smoothstep ramps).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerEnvelope {
    pub fade_in_s: f32,
    pub fade_out_s: f32,
}

impl Default for LayerEnvelope {
    fn default() -> Self {
        Self {
            fade_in_s: 0.2,
            fade_out_s: 0.2,
        }
    }
}

/// A clip a layer plays: looped or held, at `rate` times real speed, optionally retimed.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipPlayback {
    /// Shared, so a layer holds a clip without copying its frames.
    pub clip: Arc<StandardClip>,
    pub looping: bool,
    pub rate: f32,
    pub retime: Option<RetimeSpec>,
}

impl ClipPlayback {
    /// `clip` looped at real speed.
    pub fn looping(clip: impl Into<Arc<StandardClip>>) -> Self {
        Self {
            clip: clip.into(),
            looping: true,
            rate: 1.0,
            retime: None,
        }
    }

    /// `clip` played once at real speed and held on its last frame.
    pub fn once(clip: impl Into<Arc<StandardClip>>) -> Self {
        Self {
            looping: false,
            ..Self::looping(clip)
        }
    }

    fn duration_s(&self) -> f32 {
        self.retime
            .as_ref()
            .map_or(self.clip.duration_s(), RetimeSpec::target_duration_s)
    }

    fn sample(&self, time_s: f32) -> StandardPose {
        let duration_s = self.duration_s();
        let playback_s = if self.looping && duration_s > 0.0 {
            time_s.rem_euclid(duration_s)
        } else {
            time_s.clamp(0.0, duration_s.max(0.0))
        };
        let source_s = self
            .retime
            .as_ref()
            .map_or(playback_s, |retime| retime.source_time_s(playback_s));
        self.clip.sample(source_s, false)
    }
}

/// What a layer plays.
#[derive(Debug, Clone, PartialEq)]
pub enum LayerSource {
    /// A pose the caller drives (set it each frame with [`AnimMixer::set_pose`]).
    Pose(Box<StandardPose>),
    Clip(ClipPlayback),
}

/// One layer of the mixer (see the module); build it, then [`AnimMixer::push`] it.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimLayer {
    name: String,
    source: LayerSource,
    mode: LayerBlendMode,
    mask: BoneMask,
    weight: f32,
    envelope: LayerEnvelope,
    sync_group: Option<u32>,
    reference: StandardPose,
    time_s: f32,
    envelope_share: f32,
    fading_out: bool,
    /// The driven poses one and two before the current one (a [`LayerSource::Pose`] layer's).
    earlier: [Option<Box<StandardPose>>; 2],
}

impl AnimLayer {
    /// A full-body override layer named `name` playing `source`, at full weight with the default
    /// envelope.
    pub fn new(name: &str, source: LayerSource) -> Self {
        Self {
            name: name.to_owned(),
            source,
            mode: LayerBlendMode::Override,
            mask: BoneMask::FULL_BODY,
            weight: 1.0,
            envelope: LayerEnvelope::default(),
            sync_group: None,
            reference: StandardPose::REST,
            time_s: 0.0,
            envelope_share: 0.0,
            fading_out: false,
            earlier: [None, None],
        }
    }

    #[must_use]
    pub fn with_mode(mut self, mode: LayerBlendMode) -> Self {
        self.mode = mode;
        self
    }

    #[must_use]
    pub fn with_mask(mut self, mask: BoneMask) -> Self {
        self.mask = mask;
        self
    }

    /// The layer's weight before its envelope and mask, clamped to `0..=1`.
    #[must_use]
    pub fn with_weight(mut self, weight: f32) -> Self {
        self.weight = unit(weight);
        self
    }

    #[must_use]
    pub fn with_envelope(mut self, envelope: LayerEnvelope) -> Self {
        self.envelope = envelope;
        self
    }

    #[must_use]
    pub fn with_sync_group(mut self, group: u32) -> Self {
        self.sync_group = Some(group);
        self
    }

    /// The pose an additive layer's deltas are measured from (rest by default).
    #[must_use]
    pub fn with_reference(mut self, reference: StandardPose) -> Self {
        self.reference = reference;
        self
    }

    /// Starts the layer `time_s` into its source.
    #[must_use]
    pub fn starting_at(mut self, time_s: f32) -> Self {
        self.time_s = time_s;
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its weight now: weight times envelope.
    pub fn effective_weight(&self) -> f32 {
        self.weight * smoothstep(self.envelope_share)
    }

    fn duration_s(&self) -> f32 {
        match &self.source {
            LayerSource::Pose(_) => 0.0,
            LayerSource::Clip(playback) => playback.duration_s(),
        }
    }

    fn rate(&self) -> f32 {
        match &self.source {
            LayerSource::Pose(_) => 1.0,
            LayerSource::Clip(playback) => playback.rate,
        }
    }

    /// The layer's pose `frames_back` frames of `dt_s` ago (0, 1 or 2): a clip's then, a
    /// driven pose's that many before the current (its caller sets it each frame).
    fn pose(&self, frames_back: usize, dt_s: f32) -> StandardPose {
        match &self.source {
            LayerSource::Pose(pose) => (0..frames_back)
                .rev()
                .find_map(|back| self.earlier[back].as_deref())
                .unwrap_or(pose)
                .clone(),
            LayerSource::Clip(playback) => {
                playback.sample(self.time_s - frames_back as f32 * dt_s * playback.rate)
            }
        }
    }

    fn is_inertialized(&self) -> Option<f32> {
        match self.mode {
            LayerBlendMode::Inertialized { blend_s } => Some(blend_s),
            _ => None,
        }
    }

    fn advance_envelope(&mut self, dt_s: f32) {
        if self.is_inertialized().is_some() {
            self.envelope_share = if self.fading_out { 0.0 } else { 1.0 };
            return;
        }
        let (span_s, sign) = if self.fading_out {
            (self.envelope.fade_out_s, -1.0)
        } else {
            (self.envelope.fade_in_s, 1.0)
        };
        self.envelope_share = if span_s > 1e-6 {
            (self.envelope_share + sign * dt_s / span_s).clamp(0.0, 1.0)
        } else if self.fading_out {
            0.0
        } else {
            1.0
        };
    }
}

/// A layer's handle in its mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerId(u32);

impl LayerId {
    pub fn get(self) -> u32 {
        self.0
    }
}

/// A transition in flight: the offset from the raw mix to the output, decaying to zero.
#[derive(Debug, Clone, PartialEq)]
struct Inertialization {
    rotations: [Quintic; BONE_COUNT],
    directions: [Vec3; BONE_COUNT],
    travel: Quintic,
    travel_direction: Vec3,
    elapsed_s: f32,
}

/// The fastest a transition may carry a bone's offset away, in radians a second: 15 degrees a
/// frame at 30 frames a second, which leaves the motion under it room inside the 40 degrees a
/// frame no bone may turn (the README's "Smooth tweens"): two poses far apart take longer to
/// blend than the blend time asked for, however short that is.
const MOST_OFFSET_RATE_RAD_S: f32 = 15.0 * 30.0 * std::f32::consts::PI / 180.0;
/// A quintic's peak speed from rest, as a multiple of its offset over its time.
const QUINTIC_PEAK_SPEED: f32 = 1.875;

/// Bollo's quintic inertializer for one offset magnitude: from `x0` moving at `v0`, to rest at
/// zero (no velocity or acceleration) after `t1` seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quintic {
    coefficients: [f32; 6],
    t1: f32,
}

impl Quintic {
    fn new(x0: f32, v0: f32, blend_s: f32) -> Self {
        let mut t1 = blend_s.max(1e-3);
        if v0 < -1e-6 && x0 > 0.0 {
            t1 = t1.min(-5.0 * x0 / v0).max(1e-3);
        }
        let a0 = ((-8.0 * v0 * t1 - 20.0 * x0) / (t1 * t1)).max(0.0);
        let (t2, t3) = (t1 * t1, t1 * t1 * t1);
        let a = -(a0 * t2 + 6.0 * v0 * t1 + 12.0 * x0) / (2.0 * t3 * t2);
        let b = (3.0 * a0 * t2 + 16.0 * v0 * t1 + 30.0 * x0) / (2.0 * t2 * t2);
        let c = -(3.0 * a0 * t2 + 12.0 * v0 * t1 + 20.0 * x0) / (2.0 * t3);
        Self {
            coefficients: [a, b, c, a0 * 0.5, v0, x0],
            t1,
        }
    }

    fn at(&self, time_s: f32) -> f32 {
        if time_s >= self.t1 {
            return 0.0;
        }
        let [a, b, c, d, e, f] = self.coefficients;
        ((((a * time_s + b) * time_s + c) * time_s + d) * time_s + e) * time_s + f
    }
}

/// The mixer (see the module).
#[derive(Debug, Clone, PartialEq)]
pub struct AnimMixer {
    layers: Vec<(LayerId, AnimLayer)>,
    next_id: u32,
    base: StandardPose,
    pending_blend_s: Option<f32>,
    inertialization: Option<Inertialization>,
    outputs: [Option<StandardPose>; 2],
    last_dt_s: f32,
}

impl Default for AnimMixer {
    fn default() -> Self {
        Self::new(StandardPose::REST)
    }
}

impl AnimMixer {
    /// An empty mixer over `base`, the pose under every layer.
    pub fn new(base: StandardPose) -> Self {
        Self {
            layers: Vec::new(),
            next_id: 0,
            base,
            pending_blend_s: None,
            inertialization: None,
            outputs: [None, None],
            last_dt_s: 1.0 / 30.0,
        }
    }

    /// Adds `layer` on top of the stack; it fades in by its envelope.
    pub fn push(&mut self, layer: AnimLayer) -> LayerId {
        let id = LayerId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        if let Some(blend_s) = layer.is_inertialized() {
            self.request_inertialization(blend_s);
        }
        self.layers.push((id, layer));
        id
    }

    /// Fades layer `id` out by its envelope; it leaves the stack once silent.
    pub fn fade_out(&mut self, id: LayerId) -> Result<(), AnimError> {
        let layer = self.layer_mut(id)?;
        layer.fading_out = true;
        if let Some(blend_s) = layer.is_inertialized() {
            self.request_inertialization(blend_s);
        }
        Ok(())
    }

    /// Plays `source` on layer `id` from its start; an inertialized layer hides the change.
    pub fn swap_source(&mut self, id: LayerId, source: LayerSource) -> Result<(), AnimError> {
        let layer = self.layer_mut(id)?;
        layer.source = source;
        layer.time_s = 0.0;
        if let Some(blend_s) = layer.is_inertialized() {
            self.request_inertialization(blend_s);
        }
        Ok(())
    }

    /// Drives layer `id`'s pose this frame (a [`LayerSource::Pose`] layer; others become one).
    pub fn set_pose(&mut self, id: LayerId, pose: StandardPose) -> Result<(), AnimError> {
        let layer = self.layer_mut(id)?;
        let source = std::mem::replace(&mut layer.source, LayerSource::Pose(Box::new(pose)));
        layer.earlier = match source {
            LayerSource::Pose(earlier) => [Some(earlier), layer.earlier[0].take()],
            LayerSource::Clip(_) => [None, None],
        };
        Ok(())
    }

    pub fn set_weight(&mut self, id: LayerId, weight: f32) -> Result<(), AnimError> {
        self.layer_mut(id)?.weight = unit(weight);
        Ok(())
    }

    /// How much of layer `id` reaches each bone from now on (no transition: change it
    /// gradually).
    pub fn set_mask(&mut self, id: LayerId, mask: BoneMask) -> Result<(), AnimError> {
        self.layer_mut(id)?.mask = mask;
        Ok(())
    }

    /// Hides whatever changes next frame behind an inertialized transition of `blend_s`.
    pub fn request_inertialization(&mut self, blend_s: f32) {
        let blend_s = blend_s.max(1e-3);
        self.pending_blend_s = Some(self.pending_blend_s.map_or(blend_s, |s| s.max(blend_s)));
    }

    /// Makes `pose` what the mixer last showed, and `before` what it showed a frame earlier
    /// (`None`: the body was at rest), dropping any transition under way: the next
    /// inertialized change then starts from that pose and speed. For a body handed back by
    /// something outside the mixer, such as a ragdoll.
    pub fn resume_from(&mut self, pose: StandardPose, before: Option<StandardPose>) {
        self.inertialization = None;
        self.outputs = [Some(pose), before];
    }

    pub fn layer(&self, id: LayerId) -> Option<&AnimLayer> {
        self.layers
            .iter()
            .find_map(|(layer_id, layer)| (*layer_id == id).then_some(layer))
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    fn layer_mut(&mut self, id: LayerId) -> Result<&mut AnimLayer, AnimError> {
        self.layers
            .iter_mut()
            .find_map(|(layer_id, layer)| (*layer_id == id).then_some(layer))
            .ok_or(AnimError::UnknownLayer { layer: id.0 })
    }

    /// Moves every layer `dt_s` seconds on and returns the mixed pose.
    pub fn advance(&mut self, dt_s: f32) -> StandardPose {
        let dt_s = if dt_s.is_finite() { dt_s.max(0.0) } else { 0.0 };
        for (_, layer) in &mut self.layers {
            layer.advance_envelope(dt_s);
            layer.time_s += dt_s * layer.rate();
        }
        self.layers
            .retain(|(_, layer)| !(layer.fading_out && layer.envelope_share <= 0.0));
        self.sync_groups();
        let raw = self.compose(0, 0.0);
        if dt_s > 0.0 {
            self.last_dt_s = dt_s;
        }
        if let Some(blend_s) = self.pending_blend_s.take() {
            self.start_inertialization(blend_s);
        }
        let out = self.apply_inertialization(raw, dt_s);
        self.outputs = [Some(out.clone()), self.outputs[0].take()];
        out
    }

    /// Lines every sync group's followers up with its heaviest layer's normalized phase.
    fn sync_groups(&mut self) {
        let mut groups: Vec<(u32, f32, f32)> = Vec::new();
        for (_, layer) in &self.layers {
            let (Some(group), duration_s) = (layer.sync_group, layer.duration_s()) else {
                continue;
            };
            if duration_s <= 0.0 {
                continue;
            }
            let phase = (layer.time_s / duration_s).rem_euclid(1.0);
            let weight = layer.effective_weight();
            match groups.iter_mut().find(|(id, _, _)| *id == group) {
                Some(entry) if weight > entry.2 => *entry = (group, phase, weight),
                Some(_) => {}
                None => groups.push((group, phase, weight)),
            }
        }
        for (_, layer) in &mut self.layers {
            let Some(group) = layer.sync_group else {
                continue;
            };
            if let Some((_, phase, _)) = groups.iter().find(|(id, _, _)| *id == group) {
                layer.time_s = phase * layer.duration_s();
            }
        }
    }

    /// The layers' mix as they stand now, each playing what it played `frames_back` frames of
    /// `dt_s` ago.
    fn compose(&self, frames_back: usize, dt_s: f32) -> StandardPose {
        let mut out = self.base.clone();
        for (_, layer) in &self.layers {
            let weight = layer.effective_weight();
            if weight <= 0.0 {
                continue;
            }
            let pose = layer.pose(frames_back, dt_s);
            let additive = matches!(layer.mode, LayerBlendMode::Additive);
            for bone in StandardBone::ALL {
                let share = weight * layer.mask.weight(bone);
                if share <= 0.0 {
                    continue;
                }
                let below = out.rotation(bone);
                let rotation = if additive {
                    let delta = pose.rotation(bone) * layer.reference.rotation(bone).inverse();
                    df_rig::Quat::IDENTITY.slerp(delta, share) * below
                } else {
                    below.slerp(pose.rotation(bone), share)
                };
                out.set_rotation(bone, rotation.normalized());
            }
            let share = weight * layer.mask.weight(StandardBone::Hips);
            let travel = if additive {
                out.hips_travel() + (pose.hips_travel() - layer.reference.hips_travel()) * share
            } else {
                out.hips_travel().lerp(pose.hips_travel(), share)
            };
            out.set_hips_travel(travel);
        }
        out
    }

    /// Starts a transition to the layers as they now stand. The offset it carries is the last
    /// output's from what these layers would have shown a frame ago, and its speed how that
    /// offset changed over the frame before: a bone the change does not touch has neither, and
    /// plays on untouched.
    fn start_inertialization(&mut self, blend_s: f32) {
        let Some(previous) = self.outputs[0].as_ref() else {
            return;
        };
        let before = self.outputs[1].as_ref().unwrap_or(previous);
        let dt_s = self.last_dt_s.max(1e-4);
        let (target, target_before) = (self.compose(1, dt_s), self.compose(2, dt_s));
        let mut directions = [Vec3::ZERO; BONE_COUNT];
        let rotations = StandardBone::ALL.map(|bone| {
            let offset = rotation_vector(previous.rotation(bone) * target.rotation(bone).inverse());
            let earlier =
                rotation_vector(before.rotation(bone) * target_before.rotation(bone).inverse());
            let (direction, magnitude) = split(offset);
            directions[bone.index()] = direction;
            let speed = (offset - earlier).dot(direction) / dt_s;
            // A bone far from where it is going takes longer, so it never whips there.
            let unhurried_s = QUINTIC_PEAK_SPEED * magnitude / MOST_OFFSET_RATE_RAD_S;
            Quintic::new(magnitude, speed, blend_s.max(unhurried_s))
        });
        let offset = previous.hips_travel() - target.hips_travel();
        let earlier = before.hips_travel() - target_before.hips_travel();
        let (travel_direction, magnitude) = split(offset);
        let speed = (offset - earlier).dot(travel_direction) / dt_s;
        self.inertialization = Some(Inertialization {
            rotations,
            directions,
            travel: Quintic::new(magnitude, speed, blend_s),
            travel_direction,
            // The offset was measured a frame ago.
            elapsed_s: dt_s,
        });
    }

    fn apply_inertialization(&mut self, raw: StandardPose, dt_s: f32) -> StandardPose {
        let Some(state) = self.inertialization.as_mut() else {
            return raw;
        };
        let elapsed_s = state.elapsed_s;
        state.elapsed_s += dt_s;
        let mut out = raw;
        let mut live = false;
        for bone in StandardBone::ALL {
            let magnitude = state.rotations[bone.index()].at(elapsed_s);
            live |= elapsed_s < state.rotations[bone.index()].t1;
            let offset = from_rotation_vector(state.directions[bone.index()] * magnitude);
            out.set_rotation(bone, (offset * out.rotation(bone)).normalized());
        }
        let travel = state.travel.at(elapsed_s);
        out.set_hips_travel(out.hips_travel() + state.travel_direction * travel);
        if !live && elapsed_s >= state.travel.t1 {
            self.inertialization = None;
        }
        out
    }
}

/// `vector`'s unit direction and length (x for a zero vector, length zero).
fn split(vector: Vec3) -> (Vec3, f32) {
    match vector.normalized() {
        Some(direction) => (direction, vector.length()),
        None => (Vec3::new(1.0, 0.0, 0.0), 0.0),
    }
}

fn unit(weight: f32) -> f32 {
    if weight.is_finite() {
        weight.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
