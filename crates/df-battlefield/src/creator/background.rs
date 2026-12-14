//! Keep the full HDR scene and its depth while the camera is stationary.
//! Dynamic objects, atmosphere, post and overlays are always rendered anew.
use super::{Cutaway, Gpu, Mat4, SplatLevel};
use crate::camera::CameraFrame;

#[derive(PartialEq, Clone, Copy)]
struct View {
    vp: Mat4,
    size: [u32; 2],
    stage: [f32; 3],
    sky: u64,
}

#[derive(Default)]
pub(crate) struct Background {
    key: Option<View>,
    previous: Option<View>,
    pub(crate) targets: Option<[wgpu::Texture; 2]>,
    pub reused: bool,
}

impl Background {
    pub fn invalidate(&mut self) {
        self.key = None;
    }

    #[allow(clippy::too_many_arguments, reason = "shares encoder and splats")]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        splats: &mut SplatLevel,
        camera: &CameraFrame,
        cutaway: &Cutaway,
        tabletop: bool,
        shadows: bool,
        sky: u64,
        seconds: f32,
    ) {
        let view = View {
            vp: camera.view_projection(),
            size: [camera.width, camera.height],
            stage: cutaway.centre_m,
            sky,
        };
        let live = [scene.texture(), gpu.depth.texture()];
        let size = live[0].size();
        self.reused = self.key == Some(view);
        if self.reused
            && let Some(saved) = &self.targets
        {
            // A stationary tabletop clears depth before figures. No later pass
            // needs scan depth, so do not copy it back on every cached frame.
            for (from, to) in saved
                .iter()
                .zip(live)
                .take(if tabletop { 1 } else { 2 })
                .skip(usize::from(shadows))
            {
                encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), size);
            }
            return;
        }
        self.invalidate();
        let stationary = self.previous.replace(view) == Some(view);
        splats.update(camera, seconds);
        splats.draw(
            &gpu.queue,
            encoder,
            scene,
            &gpu.depth,
            camera,
            Some(cutaway),
        );
        // The shadow compositor reads the pristine scan even during camera
        // motion. Only promote settled frames for reuse across animation.
        let settled = stationary && splats.settled();
        if !settled && !shadows {
            return;
        }
        self.capture(gpu, encoder, scene);
        self.key = settled.then_some(view);
    }

    pub(crate) fn capture(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
    ) {
        let live = [scene.texture(), gpu.depth.texture()];
        let size = live[0].size();
        if self
            .targets
            .as_ref()
            .is_none_or(|saved| saved[0].size() != size)
        {
            self.targets = Some(live.map(|source| {
                gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("creator static stage"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: source.format(),
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            }));
        }
        if let Some(saved) = &self.targets {
            for (from, to) in live.into_iter().zip(saved) {
                encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), size);
            }
        }
    }
}
