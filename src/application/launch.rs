// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The launch path: the event loop, the window, and the first frame.

use crate::application::env::{CompileMode, LaunchOptions};
use crate::application::services::frame_times;
use crate::application::services::screenshot;
use crate::application::state::workspace::AppState;
use crate::application::views::render::root_logic;
use crate::application::views::{UI_FONT, default_property_set};
use crate::application::widgets::shortcuts::{PickerKey, sync_focus_fallback};
use masonry::core::{ErasedAction, WidgetId};
use masonry_winit::app::{
    AppDriver, DriverCtx, MasonryState, MasonryUserEvent, WgpuContext, WindowId,
};
use std::cell::Cell;
use std::path::Path as FsPath;
use std::rc::Rc;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::error::EventLoopError;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Theme;
use xilem::view::sized_box;
use xilem::{EventLoopBuilder, Xilem};

pub(crate) fn run(
    event_loop: EventLoopBuilder,
    path: Option<&FsPath>,
) -> Result<(), EventLoopError> {
    let (config, config_error) = crate::application::services::config::load();
    config.apply();
    let options = LaunchOptions::current();
    // A capture compiles its previews before it renders its one frame; a window compiles them
    // on worker threads.
    CompileMode::set_current(options.compile_mode);
    let mut app = AppState::open(path);
    if path.is_none() && options.specimen.is_some() && app.workspace.is_none() {
        app.dispatch(crate::application::command::AppAction::NewFont);
    }
    // RUNEBENDER_GLYPH=<name> starts in the editor on that glyph, so
    // a headless screenshot reaches edit mode without clicks.
    if let Some(workspace) = app.workspace.as_mut() {
        options.apply(workspace);
        // A settings file that cannot be used falls back to defaults, so say so.
        if let Some(error) = config_error {
            workspace.note = error;
        }
    } else if let Some(opening) = app.opening.as_mut() {
        opening.startup_notice = config_error;
    }
    // Headless: render one frame and exit. No window, no event loop.
    if let Some(capture) = &options.capture {
        if let Some(workspace) = app.workspace.as_mut() {
            options.apply_capture(workspace);
        }

        // The harness needs a root widget with a concrete type, so wrap
        // the app's root view in a sized box.
        // The capture keeps the logical layout fixed at its size and applies the device-pixel
        // scale to it, so a scale of 2 is a true 2x proof and not a larger, reflowed window.
        let background = app.background();
        screenshot::render_to(
            app,
            background,
            |app: &mut AppState| sized_box(root_logic(app)),
            capture.size,
            capture.scale,
            &capture.path,
            capture.panel_layout,
        );
        return Ok(());
    }
    refresh_stale_ai_clients_on_launch();
    // Xilem builds our first view (and installs the muda menu) before winit
    // starts its AppKit launch callback. Winit's default application-only menu
    // would then replace ours. Runebender owns the complete native menu bar.
    #[cfg(target_os = "macos")]
    let event_loop = {
        use winit::platform::macos::EventLoopBuilderExtMacOS as _;
        let mut event_loop = event_loop;
        event_loop.with_default_menu(false);
        event_loop
    };
    let initial_background = app.background();
    let initial_theme = app.active_palette().window_theme();
    let window_theme = Rc::new(Cell::new(initial_theme));
    let theme_for_view = window_theme.clone();
    #[cfg(target_os = "macos")]
    let initial_transparency = app.active_palette().blur_background;
    let window_id = WindowId::next();
    let application = Xilem::new(app, move |app| {
        theme_for_view.set(app.active_palette().window_theme());
        #[cfg(target_os = "macos")]
        if let Some(workspace) = app.workspace.as_mut() {
            workspace.fullscreen = crate::application::services::window::is_fullscreen();
        }
        #[cfg(target_os = "macos")]
        crate::application::services::window::set_backdrop(app.active_palette().backdrop_style());
        let background = app.background();
        #[cfg(target_os = "macos")]
        let background = if crate::application::services::window::backdrop_active() {
            xilem::Color::TRANSPARENT
        } else {
            background
        };
        let content = root_logic(app);
        // RUNEBENDER_FRAME_STATS=1 renders every frame and reports the cadence on stderr.
        let content = if options.frame_stats {
            xilem::core::one_of::OneOf2::A(crate::application::widgets::frame_stats::frame_stats(
                content,
            ))
        } else {
            xilem::core::one_of::OneOf2::B(content)
        };
        #[cfg(target_os = "macos")]
        let content = xilem::view::resize_observer(
            |app: &mut AppState, _| {
                if let Some(workspace) = app.workspace.as_mut() {
                    workspace.fullscreen = crate::application::services::window::is_fullscreen();
                }
                crate::application::services::window::set_backdrop(
                    app.active_palette().backdrop_style(),
                );
            },
            content,
        );
        #[cfg(target_os = "macos")]
        let content = crate::application::services::window::with_backdrop(
            content,
            app.active_palette().blur_background,
        );
        // An open document cannot shrink the window past its panels' minimum widths.
        // The option is reactive, so collapsing a dock lowers the limit.
        let min_width = app.workspace.as_ref().map(|workspace| {
            crate::application::views::render::workspace_min_width(
                workspace.left_collapsed,
                workspace.right_collapsed,
                workspace.palette.shadow_offset,
            )
        });
        let view = xilem::window(window_id, "Runebender", content)
            // Stock widgets follow the active theme; the window swaps them on a theme change.
            .with_default_properties(app.active_palette().widget_properties())
            .with_options(|options| {
                let options = options
                    .with_initial_inner_size(LogicalSize::new(
                        crate::application::design::DEFAULT_WINDOW_WIDTH,
                        crate::application::design::DEFAULT_WINDOW_HEIGHT,
                    ))
                    .on_close(AppState::request_quit)
                    .on_file_drop(AppState::file_dropped);
                let options = match min_width {
                    Some(width) => options.with_min_inner_size(LogicalSize::new(width, 0.0)),
                    None => options,
                };
                // On macOS the header row is the title bar: content runs under
                // the transparent system bar and pads for traffic lights.
                #[cfg(target_os = "macos")]
                let options = {
                    use xilem::WindowOptionsExtMacOS as _;
                    options
                        // Preserve the opaque native window while blur is disabled.
                        // The backdrop setup makes the window clear itself when the
                        // View menu turns blur on later.
                        .with_transparent(initial_transparency)
                        .with_titlebar_transparent(true)
                        .with_fullsize_content_view(true)
                        .with_title_hidden(true)
                };
                options
            })
            .with_base_color(background);
        std::iter::once(view)
    })
    .with_font(xilem::Blob::new(Arc::new(UI_FONT)))
    .with_font(xilem::Blob::new(Arc::new(
        crate::application::views::UI_FONT_MEDIUM,
    )))
    .with_default_base_color(initial_background);
    // The pinned Xilem WindowOptions lacks a native appearance setter.
    // Its public Masonry driver path supports both initial and live winit themes.
    let event_loop = {
        let mut event_loop = event_loop;
        event_loop.build()?
    };
    let proxy = event_loop.create_proxy();
    let (driver, mut windows) = application
        .into_driver_and_windows(move |event| proxy.send_event(event).map_err(|error| error.0));
    for window in &mut windows {
        window.attributes = window.attributes.clone().with_theme(Some(initial_theme));
    }
    let driver = WindowAppearanceDriver {
        inner: driver,
        theme: window_theme,
        applied: initial_theme,
        last_window: None,
    };
    if let Some(target) = &options.frame_times {
        frame_times::enable(target);
    }
    // This is `masonry_winit::app::run_with` with a clock around each event.
    let _ = masonry::app::try_init_tracing();
    let mut event_loop_state = TimedEventLoop {
        state: MasonryState::new(event_loop.create_proxy(), windows, default_property_set()),
        driver,
        modifiers: winit::keyboard::ModifiersState::empty(),
    };
    event_loop.run_app(&mut event_loop_state)
}

/// Silently update previously installed Runebender MCP configs when the app bundle moved,
/// without blocking window startup on filesystem I/O.
fn refresh_stale_ai_clients_on_launch() {
    if cfg!(test) {
        return;
    }
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .or_else(|| {
                let mut path = std::env::var_os("HOMEDRIVE")?;
                path.push(std::env::var_os("HOMEPATH")?);
                Some(path)
            })
            .map(std::path::PathBuf::from)
    } else {
        std::env::var_os("HOME").map(std::path::PathBuf::from)
    };
    let (Some(home), Ok(binary)) = (
        home,
        std::env::current_exe().and_then(std::fs::canonicalize),
    ) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("ai-client-refresh".into())
        .spawn(move || {
            let status = crate::cli::mcp::install::detect_installed_ai_clients(&home, &binary);
            if !status.has_stale_binary_path {
                return;
            }
            if let Err(error) =
                crate::cli::mcp::install::refresh_existing_for_desktop(&home, &binary)
            {
                tracing::warn!(%error, "Could not refresh existing AI client configuration");
            }
        });
}

/// The Masonry event loop, with each window event reported to the frame time recorder.
///
/// It forwards every callback to [`MasonryState`] as the stock Masonry handler does.
/// The recorder is off unless `RUNEBENDER_FRAME_TIMES` is set, and then a callback costs one
/// read of a flag.
struct TimedEventLoop<D> {
    state: MasonryState,
    driver: D,
    modifiers: winit::keyboard::ModifiersState,
}

fn native_picker_key(
    key: &winit::keyboard::Key,
    modifiers: winit::keyboard::ModifiersState,
) -> Option<PickerKey> {
    use masonry::core::keyboard::Modifiers;
    use winit::keyboard::{Key, NamedKey};

    let text = match key {
        Key::Named(NamedKey::ArrowDown) => "ArrowDown",
        Key::Named(NamedKey::ArrowUp) => "ArrowUp",
        Key::Character(text) => text.as_str(),
        _ => return None,
    };
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::META, modifiers.super_key());
    mods.set(Modifiers::CONTROL, modifiers.control_key());
    mods.set(Modifiers::SHIFT, modifiers.shift_key());
    mods.set(Modifiers::ALT, modifiers.alt_key());
    let primary = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CONTROL
    };
    PickerKey::for_key(text, mods, primary)
}

impl<D: AppDriver> ApplicationHandler<MasonryUserEvent> for TimedEventLoop<D> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.state.handle_resumed(event_loop, &mut self.driver);
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.state.handle_suspended(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: winit::window::WindowId,
        event: WindowEvent,
    ) {
        if let WindowEvent::ModifiersChanged(modifiers) = &event {
            self.modifiers = modifiers.state();
        } else if matches!(event, WindowEvent::Focused(false)) {
            self.modifiers = winit::keyboard::ModifiersState::empty();
        } else if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state.is_pressed()
            && let Some(command) = native_picker_key(&key.logical_key, self.modifiers)
            && self
                .state
                .roots()
                .filter(|root| root.get_layer_root(0).ctx().is_window_focused())
                .any(|root| command.handle(root))
        {
            return;
        }
        if let WindowEvent::KeyboardInput { .. } = &event {
            for root in self.state.roots() {
                sync_focus_fallback(root);
            }
        }
        let started = frame_times::start();
        // The name of the event and whether the user caused it; `None` for a redraw.
        let kind = match &event {
            WindowEvent::RedrawRequested => None,
            WindowEvent::CursorMoved { .. } => Some(("pointer move", true)),
            WindowEvent::MouseInput { .. } => Some(("pointer button", true)),
            WindowEvent::MouseWheel { .. }
            | WindowEvent::PinchGesture { .. }
            | WindowEvent::PanGesture { .. } => Some(("scroll", true)),
            WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_) => Some(("key", true)),
            WindowEvent::Touch(_) => Some(("touch", true)),
            WindowEvent::Resized(_) => Some(("resize", false)),
            _ => Some(("window event", false)),
        };
        self.state
            .handle_window_event(event_loop, window, event, &mut self.driver);
        match kind {
            None => frame_times::redraw(started),
            Some((name, user)) => frame_times::input(name, started, user),
        }
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        device: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        self.state
            .handle_device_event(event_loop, device, event, &mut self.driver);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: MasonryUserEvent) {
        let started = frame_times::start();
        self.state
            .handle_user_event(event_loop, event, &mut self.driver);
        frame_times::input("background result", started, false);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.state.handle_about_to_wait(event_loop);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        self.state.handle_new_events(event_loop, cause);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.state.handle_exiting(event_loop);
        frame_times::finish();
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.state.handle_memory_warning(event_loop);
    }
}

/// Forward Xilem events while keeping the application's single native window themed.
struct WindowAppearanceDriver<D> {
    inner: D,
    theme: Rc<Cell<Theme>>,
    applied: Theme,
    last_window: Option<WindowId>,
}

impl<D> WindowAppearanceDriver<D> {
    fn sync_theme(&mut self, window_id: WindowId, ctx: &mut DriverCtx<'_>) {
        let theme = self.theme.get();
        if theme != self.applied {
            ctx.window(window_id).handle().set_theme(Some(theme));
            self.applied = theme;
        }
    }
}

impl<D: AppDriver> AppDriver for WindowAppearanceDriver<D> {
    fn on_action(
        &mut self,
        window_id: WindowId,
        ctx: &mut DriverCtx<'_>,
        widget_id: WidgetId,
        action: ErasedAction,
    ) {
        self.last_window = Some(window_id);
        let started = frame_times::start();
        self.inner.on_action(window_id, ctx, widget_id, action);
        sync_focus_fallback(ctx.render_root(window_id));
        frame_times::logic(started);
        self.sync_theme(window_id, ctx);
    }

    fn on_async_action(
        &mut self,
        window_id: WindowId,
        ctx: &mut DriverCtx<'_>,
        action: ErasedAction,
    ) {
        self.last_window = Some(window_id);
        let started = frame_times::start();
        self.inner.on_async_action(window_id, ctx, action);
        sync_focus_fallback(ctx.render_root(window_id));
        #[cfg(target_os = "macos")]
        if crate::application::menus::take_palette_request() {
            PickerKey::Open.handle(ctx.render_root(window_id));
        }
        frame_times::logic(started);
        self.sync_theme(window_id, ctx);
    }

    fn on_start(&mut self, state: &mut MasonryState) {
        self.inner.on_start(state);
        for root in state.roots() {
            sync_focus_fallback(root);
        }
    }

    fn on_close_requested(&mut self, window_id: WindowId, ctx: &mut DriverCtx<'_>) {
        // Closing cannot change the palette and may remove the window.
        if self.last_window == Some(window_id) {
            self.last_window = None;
        }
        self.inner.on_close_requested(window_id, ctx);
    }

    fn on_wgpu_ready(&mut self, wgpu: &WgpuContext<'_>) {
        self.inner.on_wgpu_ready(wgpu);
    }

    fn on_file_dropped(
        &mut self,
        window_id: WindowId,
        path: std::path::PathBuf,
        ctx: &mut DriverCtx<'_>,
    ) {
        self.last_window = Some(window_id);
        self.inner.on_file_dropped(window_id, path, ctx);
        self.sync_theme(window_id, ctx);
    }

    fn on_prepare_frame(&mut self, ctx: &mut DriverCtx<'_>) {
        let started = frame_times::start();
        self.inner.on_prepare_frame(ctx);
        if let Some(window_id) = self.last_window {
            sync_focus_fallback(ctx.render_root(window_id));
            self.sync_theme(window_id, ctx);
        }
        frame_times::logic(started);
    }
}
