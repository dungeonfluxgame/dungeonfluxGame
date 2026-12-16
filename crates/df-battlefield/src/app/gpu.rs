//! WebGPU surface/device initialization, canvas sizing, and browser timer helpers shared across
//! `df-battlefield` pages.

use wasm_bindgen_futures::JsFuture;
use web_sys::{HtmlCanvasElement, Window};

use crate::splat::depth_target;

pub(crate) struct Gpu {
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) config: wgpu::SurfaceConfiguration,
    pub(crate) view_format: wgpu::TextureFormat,
    pub(crate) depth: wgpu::TextureView,
    /// Whether the device has timestamp queries (GPU timing).
    pub(crate) timestamps: bool,
}

/// Resolves after `milliseconds`.
pub(crate) async fn sleep_ms(window: &Window, milliseconds: u32) {
    let delay = i32::try_from(milliseconds).unwrap_or(i32::MAX);
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        // A refused timer resolves never; the caller's loop then waits for the page to close.
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, delay);
    });
    // The promise only resolves.
    let _ = JsFuture::from(promise).await;
}

/// The canvas's size in device pixels and CSS pixels, read from the DOM once per frame.
pub(crate) fn canvas_size(window: &Window, canvas: &HtmlCanvasElement) -> (u32, u32, (f32, f32)) {
    let ratio = window.device_pixel_ratio();
    let css_width = canvas.client_width();
    let css_height = canvas.client_height();
    // Client sizes are small non-negative CSS pixel counts.
    let size = |css: i32| ((f64::from(css.max(1)) * ratio).round() as u32).max(1);
    (
        size(css_width),
        size(css_height),
        (css_width as f32, css_height as f32),
    )
}

impl Gpu {
    pub(crate) async fn new(
        canvas: &HtmlCanvasElement,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|error| error.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .map_err(|error| error.to_string())?;
        // The splat pool needs large storage buffers; ask for what CounterSplat's host asks for.
        let limits = adapter.limits();
        let required_limits = wgpu::Limits {
            max_texture_dimension_2d: limits.max_texture_dimension_2d.clamp(8192, 16384),
            max_storage_buffer_binding_size: limits
                .max_storage_buffer_binding_size
                .clamp(128 << 20, 1 << 30),
            max_buffer_size: limits.max_buffer_size.clamp(256 << 20, 1 << 30),
            ..wgpu::Limits::default()
        };
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let required_features = if timestamps {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_features,
                required_limits,
                ..Default::default()
            })
            .await
            .map_err(|error| error.to_string())?;
        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| format.is_srgb())
            .or_else(|| capabilities.formats.first().copied())
            .ok_or("the canvas has no format")?;
        let view_format = format.add_srgb_suffix();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: Default::default(),
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: *capabilities
                .alpha_modes
                .first()
                .ok_or("the canvas has no alpha mode")?,
            view_formats: if view_format == format {
                vec![]
            } else {
                vec![view_format]
            },
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let depth = depth_target(&device, width, height);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            view_format,
            depth,
            timestamps,
        })
    }

    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        let limit = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, limit), height.clamp(1, limit));
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.depth = depth_target(&self.device, width, height);
    }
}
