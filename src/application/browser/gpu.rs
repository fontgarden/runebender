// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Experimental direct presentation of the editor's retained scene on a browser GPU surface.

use super::BrowserEditor;
use imaging_vello_hybrid::{VelloHybridRenderer, VelloHybridSceneSink};
use masonry::imaging::record::replay;
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

#[wasm_bindgen(
    inline_js = "export function report_loss(id) { queueMicrotask(() => window.dispatchEvent(new CustomEvent('runebender-device-lost', {detail: id}))); }"
)]
extern "C" {
    fn report_loss(id: u32);
}

/// A canvas surface and its renderer, independently replaceable while editing.
#[wasm_bindgen]
#[expect(
    unnameable_types,
    missing_debug_implementations,
    reason = "opaque JS handle"
)]
pub struct GpuPresenter {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    renderer: VelloHybridRenderer,
    scene: vello_hybrid::Scene,
}

#[wasm_bindgen]
impl GpuPresenter {
    /// Request only the named backend, so a successful frame identifies its renderer.
    pub async fn open(
        canvas: HtmlCanvasElement,
        backend: String,
        id: u32,
    ) -> Result<Self, JsError> {
        let backends = match backend.as_str() {
            "webgpu" => wgpu::Backends::BROWSER_WEBGPU,
            "webgl2" => wgpu::Backends::GL,
            _ => return Err(JsError::new("unknown GPU backend")),
        };
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        if !surface.get_capabilities(&adapter).formats.contains(&format) {
            return Err(JsError::new(
                "canvas does not support the Imaging RGBA8 target",
            ));
        }
        let mut config = surface
            .get_default_config(&adapter, 1, 1)
            .ok_or_else(|| JsError::new("incompatible canvas surface"))?;
        config.format = format;
        let limits = adapter.limits();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: limits.max_texture_dimension_2d,
                    max_buffer_size: limits.max_buffer_size,
                    ..wgpu::Limits::downlevel_webgl2_defaults()
                },
                ..Default::default()
            })
            .await?;
        if backends == wgpu::Backends::BROWSER_WEBGPU {
            device.set_device_lost_callback(move |_, _| report_loss(id));
        }
        let renderer = VelloHybridRenderer::new(device.clone(), queue);
        surface.configure(&device, &config);
        Ok(Self {
            surface,
            config,
            device,
            renderer,
            scene: vello_hybrid::Scene::new(1, 1),
        })
    }

    /// Rasterize the shared scene directly into the current surface texture.
    pub fn paint(&mut self, editor: &mut BrowserEditor, elapsed_ms: f64) -> Result<(), JsError> {
        let (width, height) = editor.host.dimensions();
        if width == 0 || height == 0 {
            return Ok(());
        }
        let limit = self.device.limits().max_texture_dimension_2d;
        if width.max(height) > limit {
            return Err(JsError::new(
                "canvas exceeds this device's texture size limit",
            ));
        }
        if (width, height) != (self.config.width, self.config.height) {
            self.scene = vello_hybrid::Scene::new(width.try_into()?, height.try_into()?);
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
        let target = match self.surface.get_current_texture() {
            Ok(texture) => texture,
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                self.surface.configure(&self.device, &self.config);
                self.surface.get_current_texture()?
            }
            Err(error) => return Err(error.into()),
        };
        let scene = editor.host.scene(elapsed_ms);
        scene
            .validate()
            .map_err(imaging_vello_hybrid::Error::InvalidScene)?;
        // Reset the drawing commands while retaining Vello's glyph caches and tile storage.
        self.scene.reset();
        {
            let mut sink = VelloHybridSceneSink::with_renderer(&mut self.scene, &mut self.renderer);
            replay(&scene, &mut sink);
            sink.finish()?;
        }
        let view = target
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.renderer
            .render_to_texture_view(&self.scene, &view, width, height)?;
        target.present();
        Ok(())
    }
}
