// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! WARP can fault in its compute shader compiler before Vello draws the first frame.
//! Choose the CPU renderer before creating those pipelines, using the actual surface adapter.

use imaging::{ImageBufferTarget, ImageRenderer, ImageRendererError, RgbaImage};
use imaging_vello_cpu::VelloCpuRenderer;
use upstream::PreparedFrame;
use upstream::texture_render as gpu;
pub use upstream::texture_render::RenderTarget;
use wgpu::{Adapter, Backend, DeviceType, TexelCopyBufferLayout};

// DXGI identifies the Microsoft Basic Render Driver by these IDs.
// The display adapter can have the same name without being the software device.
fn is_warp(backend: Backend, kind: DeviceType, vendor: u32, device: u32) -> bool {
    backend == Backend::Dx12 && kind == DeviceType::Cpu && vendor == 0x1414 && device == 0x8c
}

/// Select the renderer once per adapter and reuse its resources across redraws.
#[derive(Debug, Default)]
pub struct Renderer {
    gpu: gpu::Renderer,
    adapter: Option<Adapter>,
    software: Option<Box<SoftwareFrame>>,
}

impl Renderer {
    /// Backend description for Masonry's diagnostics, before a surface exists.
    pub const BACKEND_NAME: &str = "imaging_vello (imaging_vello_cpu on WARP)";

    /// Create an empty renderer. GPU pipelines are built lazily by the upstream renderer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Render a complete window frame, propagating errors to Masonry before presentation.
    pub fn render_to_texture(
        &mut self,
        target: RenderTarget<'_>,
        frame: PreparedFrame<'_>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        if self.adapter.as_ref() != Some(target.adapter) {
            let info = target.adapter.get_info();
            let warp = is_warp(info.backend, info.device_type, info.vendor, info.device);
            tracing::info!(adapter = %info.name, backend = ?info.backend, warp, "Window renderer selected");
            self.software = warp.then(|| Box::new(SoftwareFrame::new()));
            self.adapter = Some(target.adapter.clone());
        }
        let Some(software) = &mut self.software else {
            return Ok(self.gpu.render_to_texture(target, frame)?);
        };

        // The surface can be resized while Masonry acquires its next texture.
        // The target is a copy destination in straight RGBA8, matching Vello CPU's output.
        let size = target.texture.size();
        let pixels = software.rasterize(PreparedFrame {
            width: size.width,
            height: size.height,
            ..frame
        })?;
        target.queue.write_texture(
            target.texture.as_image_copy(),
            &pixels.data,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pixels.width * 4),
                rows_per_image: None,
            },
            size,
        );
        Ok(())
    }
}

#[derive(Debug)]
struct SoftwareFrame {
    renderer: VelloCpuRenderer,
    pixels: RgbaImage,
}

impl SoftwareFrame {
    fn new() -> Self {
        Self {
            renderer: VelloCpuRenderer::new(1, 1),
            pixels: RgbaImage::new(1, 1),
        }
    }

    fn rasterize(
        &mut self,
        mut frame: PreparedFrame<'_>,
    ) -> Result<&RgbaImage, ImageRendererError> {
        self.pixels.resize(frame.width, frame.height);
        self.renderer.render_source_into(
            &mut frame,
            ImageBufferTarget::from_rgba_image(&mut self.pixels),
        )?;
        Ok(&self.pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imaging::Painter;
    use imaging::kurbo::{Affine, Rect};
    use imaging::peniko::Color;
    use imaging::record::Scene;
    use upstream::Layer;

    #[test]
    fn only_the_dx12_software_adapter_uses_the_fallback() {
        assert!(is_warp(Backend::Dx12, DeviceType::Cpu, 0x1414, 0x8c));
        for kind in [
            DeviceType::IntegratedGpu,
            DeviceType::DiscreteGpu,
            DeviceType::VirtualGpu,
        ] {
            assert!(!is_warp(Backend::Dx12, kind, 0x1414, 0x8c));
        }
        assert!(!is_warp(Backend::Dx12, DeviceType::Cpu, 0x8086, 0x8c));
        assert!(!is_warp(Backend::Dx12, DeviceType::Cpu, 0x1414, 0x8d));
        assert!(!is_warp(Backend::Vulkan, DeviceType::Cpu, 0x1414, 0x8c));
    }

    #[test]
    fn software_frame_preserves_overlay_scale_and_clears_on_resize() {
        let mut software = SoftwareFrame::new();
        let mut base = Scene::new();
        let mut overlay = Scene::new();
        Painter::new(&mut base).fill_rect(Rect::new(0.0, 0.0, 3.0, 1.0), Color::WHITE);
        Painter::new(&mut overlay)
            .fill_rect(Rect::new(0.0, 0.0, 1.0, 1.0), Color::from_rgb8(255, 0, 0));
        let layers = [Layer {
            scene: &overlay,
            transform: Affine::translate((1.0, 0.0)),
        }];
        let frame = PreparedFrame::new(7, 2, 2.0, Color::BLACK, &base, &layers);
        let pixels = software.rasterize(frame).unwrap();
        assert_eq!(&pixels.data[4..8], &[255, 255, 255, 255]);
        assert_eq!(&pixels.data[8..16], &[255, 0, 0, 255, 255, 0, 0, 255]);
        assert_eq!(&pixels.data[24..28], &[0, 0, 0, 255]);

        let empty = Scene::new();
        let resized = PreparedFrame::new(3, 1, 1.0, Color::BLACK, &empty, &[]);
        let pixels = software.rasterize(resized).unwrap();
        assert_eq!(pixels.data, [0, 0, 0, 255].repeat(3));
    }
}
