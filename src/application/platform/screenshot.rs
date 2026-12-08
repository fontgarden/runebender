// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Render one frame to a PNG with no window and no event loop.
//!
//! Every visual decision in this editor is made by looking at a PNG, and
//! an agent cannot see its own work any other way. Xilem has no headless
//! path for an application, so the application carries one.
//!
//! This used to be built on `masonry_testing::TestHarness`, which is less
//! code and was wrong in a way that took a while to notice. The harness
//! builds its `RenderRoot` with `use_system_fonts: false` and a fixed
//! test font, because a snapshot test wants to be deterministic. The real
//! window sets it to `true`. So the screenshots rendered different text
//! than the running application, silently: the sidebar's Arabic and
//! Hebrew script icons came out as nothing at all, which reads exactly
//! like a font-fallback bug in the framework rather than a setting in the
//! tool being used to look for bugs.
//!
//! So this drives a `RenderRoot` directly, with the options the winit
//! runner uses. It is a little more code, and it renders what the
//! application renders.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::{cell::RefCell, rc::Rc};

use crate::application::design::controls::icon_button::IconWidget;
use crate::application::design::theme::Palette;
use masonry::accesskit::{Role, Toggled, TreeUpdate};
use masonry::app::{
    RenderRoot, RenderRootOptions, RenderRootSignal, VisualLayerKind, WindowSizePolicy,
};
use masonry::core::{DefaultProperties, Widget, WidgetRef, WindowEvent};
use masonry::dpi::PhysicalSize;
use masonry::imaging::Painter;
use masonry::imaging::record::{Scene, replay_transformed};
use masonry::imaging::render::ImageRenderer as _;
use masonry::kurbo::{Affine, Rect};
use serde_json::{Value, json};
use xilem::core::{ProxyError, RawProxy, SendMessage, ViewId};
use xilem::{ViewCtx, WidgetView};

use xilem::Color;

/// Collect command hit targets from the same laid-out widgets that paint the capture.
fn collect_command_layout(
    widget: WidgetRef<'_, dyn Widget>,
    commands: &mut BTreeMap<String, Vec<Value>>,
) {
    let ctx = widget.ctx();
    if ctx.is_stashed() {
        return;
    }
    if let Some(icon) = widget.downcast::<IconWidget>()
        && let Some(title) = icon.command_title()
    {
        let rect = ctx.window_transform().transform_rect_bbox(ctx.border_box());
        commands.entry(title.to_owned()).or_default().push(json!({
            "x": rect.x0, "y": rect.y0, "width": rect.width(), "height": rect.height(),
            "disabled": ctx.is_disabled(),
        }));
    }
    for child in widget.children() {
        collect_command_layout(child, commands);
    }
}

fn logical_bounds(rect: masonry::accesskit::Rect, scale: f64) -> Value {
    json!({
        "x": rect.x0 / scale, "y": rect.y0 / scale,
        "width": rect.width() / scale, "height": rect.height() / scale,
    })
}

/// The semantic bounds of named inputs and choices, including any nested scroll transforms.
/// Leave input contents out of the layout report.
fn collect_form_layout(
    node: &accesskit_consumer::Node<'_>,
    scale: f64,
    fields: &mut BTreeMap<String, Vec<Value>>,
    choices: &mut BTreeMap<String, Vec<Value>>,
) {
    if node.is_hidden() {
        return;
    }
    let toggled = node.toggled();
    if (node.is_text_input() || toggled.is_some())
        && let Some(label) = node
            .label()
            .or_else(|| node.data().placeholder().map(str::to_owned))
        && !label.is_empty()
        && let Some(rect) = node.bounding_box()
    {
        let mut target = logical_bounds(rect, scale);
        target["disabled"] = json!(node.is_disabled());
        if let Some(state) = toggled {
            target["toggled"] = match state {
                Toggled::True => json!(true),
                Toggled::False => json!(false),
                Toggled::Mixed => json!("mixed"),
            };
            choices.entry(label).or_default().push(target);
        } else {
            // A named field group encloses the stock editor and its painted border.
            // With no such group only the editable text region is known.
            let group = std::iter::successors(node.parent(), |parent| parent.parent())
                .find(|parent| parent.role() != Role::GenericContainer);
            if let Some(group) = group
                && group.role() == Role::Group
                && group.label().as_deref() == Some(label.as_str())
                && let Some(control) = group.bounding_box()
            {
                target["controlBounds"] = logical_bounds(control, scale);
            }
            fields.entry(label).or_default().push(target);
        }
    }
    if !node.is_text_input() {
        for child in node.children() {
            collect_form_layout(&child, scale, fields, choices);
        }
    }
}

/// A proxy that drops messages: nothing can arrive in one frame.
#[derive(Debug)]
struct NoProxy;

impl RawProxy for NoProxy {
    fn send_message(&self, _path: Arc<[ViewId]>, _message: SendMessage) -> Result<(), ProxyError> {
        Ok(())
    }

    fn dyn_debug(&self) -> &dyn std::fmt::Debug {
        self
    }
}

/// Apply layer lifecycle signals synchronously, as the window runner and test
/// harness do. Other signals are irrelevant to a one-frame image.
///
/// Returns whether the widget tree asked for a new frame, which a window would render and
/// present.
fn process_layer_signals(
    root: &mut RenderRoot,
    signals: &Rc<RefCell<Vec<RenderRootSignal>>>,
) -> bool {
    let mut frame_requested = false;
    loop {
        let pending = std::mem::take(&mut *signals.borrow_mut());
        if pending.is_empty() {
            return frame_requested;
        }
        for signal in pending {
            match signal {
                RenderRootSignal::RequestRedraw | RenderRootSignal::RequestAnimFrame => {
                    frame_requested = true;
                }
                RenderRootSignal::NewLayer(_, widget, position) => {
                    root.add_layer(widget, position);
                }
                RenderRootSignal::RemoveLayer(id) => root.remove_layer(id),
                RenderRootSignal::RepositionLayer(id, position) => {
                    root.reposition_layer(id, position);
                }
                _ => {}
            }
        }
    }
}

/// A headless application: the state, its view tree, and the widget tree they produce,
/// driven by hand instead of by a window.
///
/// `render_to` uses it for one frame; the frame benchmarks drive it through a whole
/// gesture so the work of each step can be timed on its own.
pub(crate) struct Headless<State: 'static, V: WidgetView<State>> {
    /// The application state the view reads.
    pub(crate) app: State,
    ctx: ViewCtx,
    view: V,
    view_state: V::ViewState,
    root: RenderRoot,
    properties: Arc<DefaultProperties>,
    signals: Rc<RefCell<Vec<RenderRootSignal>>>,
    scale: f64,
    physical_size: PhysicalSize<u32>,
}

impl<State: AsRef<Palette> + 'static, V> Headless<State, V>
where
    V: WidgetView<State>,
    V::Widget: Sized,
{
    /// Build `logic(app)` at `size` logical pixels and `scale` device pixels per logical one.
    ///
    /// `logic` has to return a view with a concrete widget type, because every rebuild
    /// downcasts the root back to it. Wrapping the application's root view in a `sized_box`
    /// is enough.
    pub(crate) fn new(
        mut app: State,
        logic: impl Fn(&mut State) -> V,
        size: (u32, u32),
        scale: f64,
    ) -> Self {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("screenshot: no tokio runtime"),
        );
        let mut ctx = ViewCtx::new(Arc::new(NoProxy), runtime);

        let view = logic(&mut app);
        let (pod, view_state) = view.build(&mut ctx, &mut app);

        let signals = Rc::new(RefCell::new(Vec::new()));
        let signal_sink = signals.clone();
        let physical = |logical: u32| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "rounded and clamped screenshot pixel extent"
            )]
            {
                (f64::from(logical) * scale)
                    .round()
                    .clamp(1.0, f64::from(u32::MAX)) as u32
            }
        };
        let physical_size = PhysicalSize::new(physical(size.0), physical(size.1));
        let properties = app.as_ref().widget_properties();
        let mut root = RenderRoot::new(
            pod.new_widget.erased(),
            move |signal| signal_sink.borrow_mut().push(signal),
            RenderRootOptions {
                default_properties: properties.clone(),
                // The setting this file exists for.
                use_system_fonts: true,
                size_policy: WindowSizePolicy::User,
                size: physical_size,
                scale_factor: scale,
                test_font: None,
            },
        );
        process_layer_signals(&mut root, &signals);

        root.register_fonts(xilem::Blob::new(Arc::new(
            crate::application::design::typography::UI_FONT,
        )));
        root.register_fonts(xilem::Blob::new(Arc::new(
            crate::application::design::typography::UI_FONT_MEDIUM,
        )));
        Self {
            app,
            ctx,
            view,
            view_state,
            root,
            properties,
            signals,
            scale,
            physical_size,
        }
    }

    /// Run the app logic again and rebuild the widget tree from the new view.
    ///
    /// Returns whether the rebuild made the widget tree ask for a new frame.
    pub(crate) fn rebuild(&mut self, logic: impl Fn(&mut State) -> V) -> bool {
        let again = logic(&mut self.app);
        let properties = self.app.as_ref().widget_properties();
        if !Arc::ptr_eq(&properties, &self.properties) {
            self.root.set_default_properties(properties.clone());
            self.root
                .handle_window_event(WindowEvent::Rescale(self.scale));
            self.properties = properties;
        }
        let Self {
            ctx,
            view,
            view_state,
            root,
            app,
            ..
        } = self;
        root.edit_base_layer(|mut root_widget| {
            let root_widget = root_widget.downcast::<V::Widget>();
            again.rebuild(view, view_state, ctx, root_widget, app);
        });
        *view = again;
        process_layer_signals(root, &self.signals)
    }

    /// Deliver an animation frame `elapsed` after the previous one.
    pub(crate) fn anim_frame(&mut self, elapsed: Duration) {
        self.root
            .handle_window_event(WindowEvent::AnimFrame(elapsed));
        process_layer_signals(&mut self.root, &self.signals);
    }

    #[cfg(test)]
    /// Deliver a pointer event, in physical pixels, and run the passes it asks for.
    pub(crate) fn pointer(&mut self, event: masonry::core::PointerEvent) {
        self.root.handle_pointer_event(event);
        process_layer_signals(&mut self.root, &self.signals);
    }

    #[cfg(test)]
    /// Run the paint pass, recording the scene of every layer without rasterizing it.
    pub(crate) fn redraw(&mut self) -> masonry::app::VisualLayerPlan {
        self.root.redraw().0
    }

    #[cfg(test)]
    /// The first widget of type `W` in the base layer, depth first.
    pub(crate) fn find_widget<W: Widget + masonry::core::FromDynWidget + ?Sized>(
        &self,
    ) -> Option<WidgetRef<'_, W>> {
        fn walk<'w, W: Widget + masonry::core::FromDynWidget + ?Sized>(
            widget: WidgetRef<'w, dyn Widget>,
        ) -> Option<WidgetRef<'w, W>> {
            if let Some(found) = widget.downcast::<W>() {
                return Some(found);
            }
            widget.children().into_iter().find_map(walk::<W>)
        }
        walk::<W>(self.root.get_layer_root(0))
    }

    /// Rasterize the current frame over `background` with its matching accessibility update.
    fn render_image(&mut self, background: Color) -> (image::RgbaImage, Option<TreeUpdate>) {
        let (layers, tree) = self.root.redraw();
        let physical_size = self.physical_size;
        let mut scene = Scene::new();
        {
            let mut painter = Painter::new(&mut scene);
            painter.fill_rect(
                Rect::new(
                    0.0,
                    0.0,
                    f64::from(physical_size.width),
                    f64::from(physical_size.height),
                ),
                background,
            );
            for layer in &layers.layers {
                if let VisualLayerKind::Scene(layer_scene) = &layer.kind {
                    replay_transformed(
                        layer_scene,
                        &mut scene,
                        Affine::scale(self.scale) * layer.transform,
                    );
                }
            }
        }

        let mut renderer = imaging_vello_cpu::VelloCpuRenderer::new(1, 1);
        let rendered = renderer
            .render_source(&mut scene, physical_size.width, physical_size.height)
            .expect("screenshot: render failed");
        let image = image::RgbaImage::from_vec(rendered.width, rendered.height, rendered.data)
            .expect("screenshot: bad image buffer");
        (image, tree)
    }
}

/// Renders `logic(app)` once at `size`, writes it to `path`, and returns the state.
///
/// `logic` has to return a view with a concrete widget type, because the
/// rebuild below downcasts the root back to it. Wrapping the
/// application's root view in a `sized_box` is enough, and that is what
/// the caller does.
pub(crate) fn render_to<State, V, F>(
    app: State,
    background: Color,
    logic: F,
    size: (u32, u32),
    scale: f64,
    path: &str,
    panel_layout: bool,
) -> State
where
    State: AsRef<Palette> + 'static,
    V: WidgetView<State>,
    V::Widget: Sized,
    F: Fn(&mut State) -> V,
{
    let mut headless = Headless::new(app, &logic, size, scale);
    // One rebuild, so a view that fills its scene there is drawn. The
    // canvas view is the reason: it records nothing until rebuild.
    headless.rebuild(&logic);
    // A real window has already received its first idle animation frame by
    // the time it is useful to inspect it. Drive that frame here too, so
    // auto-hiding portal scrollbars do not get frozen visible in every
    // screenshot solely because this renderer exits after its first paint.
    headless.anim_frame(Duration::from_millis(500));
    if panel_layout {
        headless
            .root
            .handle_window_event(WindowEvent::EnableAccessTree);
    }
    let (image, update) = headless.render_image(background);
    image
        .save(path)
        .unwrap_or_else(|e| panic!("screenshot: could not write {path}: {e}"));
    eprintln!("wrote {path}");
    if panel_layout {
        let update = update.expect("the capture requested an accessibility tree for this frame");
        let tree = accesskit_consumer::Tree::new(update, true);
        let mut fields = BTreeMap::new();
        let mut choices = BTreeMap::new();
        collect_form_layout(&tree.state().root(), scale, &mut fields, &mut choices);
        let mut commands = BTreeMap::new();
        collect_command_layout(headless.root.get_layer_root(0), &mut commands);
        let layout = json!({
            "theme": headless.app.as_ref().id,
            "viewport": { "width": size.0, "height": size.1, "scale": scale },
            "commands": commands,
            "fields": fields,
            "choices": choices,
        });
        let output = Path::new(path).with_extension("json");
        let json = serde_json::to_string_pretty(&layout).expect("command layout is JSON data");
        std::fs::write(&output, json)
            .unwrap_or_else(|e| panic!("screenshot: could not write {}: {e}", output.display()));
        eprintln!("wrote {}", output.display());
    }
    headless.app
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::views::panels::sections::coordinates_section;
    use crate::application::views::render::panel_resize_tests_support::workspace_for_layout;
    use xilem::view::sized_box;

    #[test]
    fn a_headless_stock_field_paints_the_active_palette_on_open_and_rebuild() {
        let light = Arc::new(Palette::load("light"));
        let gray = Arc::new(Palette::load("gray"));
        let field = |_: &mut Arc<Palette>| {
            sized_box(crate::application::views::text_input(
                String::new(),
                |_, _| (),
            ))
        };
        let mut host = Headless::new(light.clone(), field, (100, 28), 1.0);
        let check_fill = |host: &mut Headless<_, _>, palette: &Palette| {
            let (image, _) = host.render_image(Color::TRANSPARENT);
            let rgba = palette.field().to_rgba8();
            assert_eq!(image.get_pixel(50, 14).0, [rgba.r, rgba.g, rgba.b, rgba.a]);
        };
        assert_ne!(light.field(), gray.field());
        check_fill(&mut host, &light);
        for palette in [gray, light] {
            host.app = palette.clone();
            host.rebuild(field);
            check_fill(&mut host, &palette);
        }
    }

    #[test]
    fn form_layout_reports_logical_text_and_control_bounds_at_both_scales() {
        let snapshot = |scale| {
            let mut app = workspace_for_layout();
            app.collapsed.remove("Coordinates");
            let mut headless = Headless::new(
                app,
                |app| sized_box(coordinates_section(app)),
                (246, 160),
                scale,
            );
            headless
                .root
                .handle_window_event(WindowEvent::EnableAccessTree);
            let update = headless.root.redraw().1.expect("capture tree");
            let tree = accesskit_consumer::Tree::new(update, true);
            let mut fields = BTreeMap::new();
            let mut choices = BTreeMap::new();
            collect_form_layout(&tree.state().root(), scale, &mut fields, &mut choices);
            (fields, choices)
        };
        let (fields, choices) = snapshot(1.0);
        let x = &fields["X position"][0];
        assert_eq!(x["controlBounds"]["height"], 28.0);
        assert!(x["height"].as_f64().unwrap() < 28.0);
        assert!(x.get("value").is_none());
        assert_eq!(choices["Center reference"][0]["toggled"], true);
        assert_eq!(snapshot(2.0), (fields, choices));
    }
}
