//! Parametric blend spaces: clips placed along one parameter (such as speed) or over two (such
//! as turn and speed), sampled together at one normalized phase and averaged by weights from
//! the query point, so a figure's motion changes continuously with its parameters.
use df_rig::{StandardClip, StandardPose};

use crate::error::AnimError;
use crate::rotation::blend_weighted;

/// Clips along one parameter; a query between two blends those two linearly.
#[derive(Debug, Clone, PartialEq)]
pub struct BlendSpace1D {
    samples: Vec<(f32, StandardClip)>,
}

impl BlendSpace1D {
    /// The space of `samples` (parameter, clip), in any order.
    pub fn new(mut samples: Vec<(f32, StandardClip)>) -> Result<Self, AnimError> {
        samples.retain(|(parameter, _)| parameter.is_finite());
        if samples.is_empty() {
            return Err(AnimError::EmptyBlendSpace);
        }
        samples.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self { samples })
    }

    /// Each sample's weight at `parameter` (clamped to the space), in sample order.
    pub fn weights(&self, parameter: f32) -> Vec<f32> {
        let mut weights = vec![0.0; self.samples.len()];
        let last = self.samples.len() - 1;
        let parameter = parameter.clamp(self.samples[0].0, self.samples[last].0);
        let after = self
            .samples
            .iter()
            .position(|(at, _)| *at >= parameter)
            .unwrap_or(last);
        if after == 0 {
            weights[0] = 1.0;
            return weights;
        }
        let (low, high) = (self.samples[after - 1].0, self.samples[after].0);
        let share = if high - low > 1e-6 {
            (parameter - low) / (high - low)
        } else {
            1.0
        };
        weights[after - 1] = 1.0 - share;
        weights[after] = share;
        weights
    }

    /// The blended pose at `parameter`, every clip sampled at normalized `phase` (0 to 1).
    pub fn sample(&self, parameter: f32, phase: f32) -> StandardPose {
        let weights = self.weights(parameter);
        sample_weighted(self.samples.iter().map(|(_, clip)| clip), &weights, phase)
    }
}

/// Clips over two parameters, weighted by inverse squared distance (exact on a sample).
#[derive(Debug, Clone, PartialEq)]
pub struct BlendSpace2D {
    samples: Vec<([f32; 2], StandardClip)>,
    scale: [f32; 2],
}

impl BlendSpace2D {
    /// The space of `samples` (point, clip). Distances are measured in each axis's span.
    pub fn new(mut samples: Vec<([f32; 2], StandardClip)>) -> Result<Self, AnimError> {
        samples.retain(|(point, _)| point.iter().all(|value| value.is_finite()));
        if samples.is_empty() {
            return Err(AnimError::EmptyBlendSpace);
        }
        let span = |axis: usize| {
            let (low, high) = samples.iter().fold((f32::MAX, f32::MIN), |(low, high), s| {
                (low.min(s.0[axis]), high.max(s.0[axis]))
            });
            (high - low).max(1e-3)
        };
        let scale = [1.0 / span(0), 1.0 / span(1)];
        Ok(Self { samples, scale })
    }

    /// Each sample's normalized weight at `point`, in sample order.
    pub fn weights(&self, point: [f32; 2]) -> Vec<f32> {
        let distances: Vec<f32> = self
            .samples
            .iter()
            .map(|(at, _)| {
                let dx = (point[0] - at[0]) * self.scale[0];
                let dy = (point[1] - at[1]) * self.scale[1];
                dx * dx + dy * dy
            })
            .collect();
        if let Some(exact) = distances.iter().position(|distance| *distance < 1e-10) {
            let mut weights = vec![0.0; distances.len()];
            weights[exact] = 1.0;
            return weights;
        }
        let raw: Vec<f32> = distances.iter().map(|distance| 1.0 / distance).collect();
        let total: f32 = raw.iter().sum();
        raw.iter().map(|weight| weight / total).collect()
    }

    /// The blended pose at `point`, every clip sampled at normalized `phase` (0 to 1).
    pub fn sample(&self, point: [f32; 2], phase: f32) -> StandardPose {
        let weights = self.weights(point);
        sample_weighted(self.samples.iter().map(|(_, clip)| clip), &weights, phase)
    }
}

fn sample_weighted<'a>(
    clips: impl Iterator<Item = &'a StandardClip>,
    weights: &[f32],
    phase: f32,
) -> StandardPose {
    let phase = phase.rem_euclid(1.0);
    let poses: Vec<(StandardPose, f32)> = clips
        .zip(weights)
        .filter(|(_, weight)| **weight > 0.0)
        .map(|(clip, weight)| (clip.sample(phase * clip.duration_s(), true), *weight))
        .collect();
    let borrowed: Vec<(&StandardPose, f32)> =
        poses.iter().map(|(pose, weight)| (pose, *weight)).collect();
    blend_weighted(&borrowed)
}
