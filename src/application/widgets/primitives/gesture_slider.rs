// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Stock Masonry sliders with pointer-gesture boundaries for one-step editor undo.

use masonry::accesskit::{Node, Role};
use masonry::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, PaintCtx, PointerButton,
    PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, PropertySet, RegisterCtx,
    TextEvent, Update, UpdateCtx, Widget, WidgetMut, WidgetPod,
};
use masonry::kurbo::{Axis, Circle, Point, Size, Stroke};
use masonry::layout::{LenReq, Length};
use masonry::properties::{BorderColor, ThumbColor, ThumbRadius, TrackColor, TrackThickness};
use masonry::widgets::{Slider, SliderMoved};
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Color, Pod, ViewCtx};

use crate::application::design::theme::Palette;
use crate::application::design::{
    SLIDER_MASTER_DOT_RADIUS, SLIDER_THUMB_RADIUS, SLIDER_TRACK_THICKNESS,
};
use crate::application::state::workspace::Workspace;

#[derive(Debug, PartialEq)]
pub(crate) struct GestureEnded {
    cancelled: bool,
}

/// Whether the full designspace location coincides with a master.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AxisPosition {
    Master,
    BetweenMasters,
}

/// Pointer-only snap targets and their distance in slider units.
pub(crate) struct SliderSnap {
    pub(crate) values: Vec<f64>,
    pub(crate) tolerance: f64,
}

impl SliderSnap {
    fn snap(&self, value: f64) -> f64 {
        self.values
            .iter()
            .copied()
            .map(|target| (target, (target - value).abs()))
            .filter(|(_, distance)| *distance <= self.tolerance)
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map_or(value, |(target, _)| target)
    }
}

/// The overpainted thumb and its keyboard-focus ring follow the active theme.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ThumbStyle {
    outline: Color,
    fill: Color,
    hover_fill: Color,
    drag_fill: Color,
    disabled_opacity: f32,
    stroke: f64,
    focus: Color,
    focus_width: f64,
}

pub(crate) struct GestureSliderWidget {
    child: WidgetPod<Slider>,
    pointer_down: bool,
    pointer_focus: bool,
    value_from_pointer: bool,
    accessibility_name: Option<String>,
    axis_position: Option<AxisPosition>,
    min: f64,
    max: f64,
    value: f64,
    thumb: ThumbStyle,
}

impl GestureSliderWidget {
    fn child_mut<'a>(this: &'a mut WidgetMut<'_, Self>) -> WidgetMut<'a, Slider> {
        this.ctx.get_mut(&mut this.widget.child)
    }

    fn finish_gesture(&mut self) {
        self.value_from_pointer = false;
    }
}

impl Widget for GestureSliderWidget {
    type Action = GestureEnded;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        _: LenReq,
        cross: Option<Length>,
    ) -> Length {
        ctx.redirect_measurement(&mut self.child, axis, cross)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        ctx.run_layout(&mut self.child, size);
        ctx.place_child(&mut self.child, Point::ORIGIN);
        ctx.derive_baselines(&self.child);
    }

    fn paint(
        &mut self,
        _: &mut PaintCtx<'_>,
        _: &PropertiesRef<'_>,
        _: &mut masonry::imaging::Painter<'_>,
    ) {
    }

    fn post_paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _: &PropertiesRef<'_>,
        painter: &mut masonry::imaging::Painter<'_>,
    ) {
        let progress =
            ((self.value - self.min) / (self.max - self.min).max(f64::EPSILON)).clamp(0.0, 1.0);
        let width = ctx.content_box().width();
        let thumb_x = SLIDER_THUMB_RADIUS + progress * (width - SLIDER_THUMB_RADIUS * 2.0).max(0.0);
        let focused = ctx.has_focus_target() && !self.pointer_focus && !ctx.is_disabled();
        let stroke = if focused {
            self.thumb.focus_width
        } else {
            self.thumb.stroke
        }
        .min(SLIDER_THUMB_RADIUS);
        let thumb = Circle::new(
            (thumb_x, ctx.content_box().height() / 2.0),
            SLIDER_THUMB_RADIUS - stroke / 2.0,
        );
        let outline = if focused {
            self.thumb.focus
        } else {
            self.thumb.outline
        };
        let dragging = self.pointer_down && !ctx.is_disabled();
        let fill = if dragging {
            self.thumb.drag_fill
        } else if ctx.has_hovered() && !ctx.is_disabled() {
            self.thumb.hover_fill
        } else {
            self.thumb.fill
        };
        let dim_if_disabled = |color: Color| {
            if ctx.is_disabled() {
                color.with_alpha(self.thumb.disabled_opacity)
            } else {
                color
            }
        };
        // Cover the stock knob before painting the themed keyline or focus ring.
        painter
            .fill(
                Circle::new(thumb.center, SLIDER_THUMB_RADIUS),
                dim_if_disabled(fill),
            )
            .draw();
        painter
            .stroke(thumb, &Stroke::new(stroke), dim_if_disabled(outline))
            .draw();
        if self.axis_position == Some(AxisPosition::Master) {
            painter
                .fill(
                    Circle::new(thumb.center, SLIDER_MASTER_DOT_RADIUS),
                    dim_if_disabled(outline),
                )
                .draw();
        }
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if ctx.is_disabled() {
            return;
        }
        ctx.request_post_paint();
        // The stock slider retains capture, focus, values and accessibility.
        // Its Down action is queued before this bubbled event; the view reads these
        // flags only after dispatch completes, so the first value joins the gesture.
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary) | None,
                ..
            }) => {
                self.pointer_down = true;
                self.pointer_focus = true;
                self.value_from_pointer = true;
            }
            PointerEvent::Move(_) if self.pointer_down => {
                self.value_from_pointer = true;
            }
            PointerEvent::Up(PointerButtonEvent {
                button: Some(PointerButton::Primary) | None,
                ..
            }) if self.pointer_down => {
                self.pointer_down = false;
                ctx.submit_action::<GestureEnded>(GestureEnded { cancelled: false });
            }
            PointerEvent::Cancel(_) if self.pointer_down => {
                self.pointer_down = false;
                ctx.submit_action::<GestureEnded>(GestureEnded { cancelled: true });
            }
            _ => {}
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        if matches!(event, TextEvent::Keyboard(_)) {
            if self.pointer_focus {
                self.pointer_focus = false;
                ctx.request_post_paint();
            }
            self.value_from_pointer = false;
        }
    }

    fn on_access_event(
        &mut self,
        _: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        _: &AccessEvent,
    ) {
        self.value_from_pointer = false;
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(event, Update::ChildFocusChanged(false)) {
            self.pointer_focus = false;
        }
        if matches!(
            event,
            Update::ChildFocusChanged(_)
                | Update::ChildHoveredChanged(_)
                | Update::DisabledChanged(_)
        ) {
            ctx.request_post_paint();
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::Group
    }

    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, node: &mut Node) {
        if let Some(name) = &self.accessibility_name {
            node.set_label(name.clone());
        }
        if let Some(position) = self.axis_position {
            node.set_description(match position {
                AxisPosition::Master => "At a master",
                AxisPosition::BetweenMasters => "Between masters",
            });
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }
}

pub(crate) struct GestureSliderView<F, E> {
    min: f64,
    max: f64,
    value: f64,
    step: Option<f64>,
    accessibility_name: Option<String>,
    axis_position: Option<AxisPosition>,
    pointer_snap: Option<SliderSnap>,
    track: Color,
    thumb: ThumbStyle,
    on_change: F,
    on_end: E,
}

/// Make a neutral slider whose pointer values share one editor gesture.
/// `on_change` receives true for pointer values, false for keyboard/accessibility.
/// `on_end` receives true on pointer cancellation and false on release.
pub(crate) fn gesture_slider<F, E>(
    pal: &Palette,
    min: f64,
    max: f64,
    value: f64,
    on_change: F,
    on_end: E,
) -> GestureSliderView<F, E>
where
    F: Fn(&mut Workspace, f64, bool) + Send + Sync + 'static,
    E: Fn(&mut Workspace, bool) + Send + Sync + 'static,
{
    let stroke = pal.stroke.max(SLIDER_TRACK_THICKNESS);
    GestureSliderView {
        min,
        max,
        value,
        step: None,
        accessibility_name: None,
        axis_position: None,
        pointer_snap: None,
        track: pal.slider_track(),
        thumb: ThumbStyle {
            outline: pal.text_muted,
            fill: pal.slider_thumb,
            hover_fill: pal.slider_thumb_active,
            drag_fill: pal.slider_drag_fill(),
            disabled_opacity: pal.opacity.disabled,
            stroke,
            focus: pal.focus_ring,
            focus_width: pal.stroke_emphasis.max(stroke),
        },
        on_change,
        on_end,
    }
}

impl<F, E> GestureSliderView<F, E> {
    pub(crate) fn axis_position(mut self, position: Option<AxisPosition>) -> Self {
        self.axis_position = position;
        self
    }

    pub(crate) fn pointer_snap(mut self, snap: Option<SliderSnap>) -> Self {
        self.pointer_snap = snap;
        self
    }

    /// Label the accessibility group containing the stock slider.
    pub(crate) fn accessibility_name(mut self, name: impl Into<String>) -> Self {
        self.accessibility_name = Some(name.into());
        self
    }

    pub(crate) fn step(mut self, step: f64) -> Self {
        self.step = (step.is_finite() && step > 0.0).then_some(step);
        self
    }
}

impl<F, E> ViewMarker for GestureSliderView<F, E> {}

impl<F, E> View<Workspace, (), ViewCtx> for GestureSliderView<F, E>
where
    F: Fn(&mut Workspace, f64, bool) + Send + Sync + 'static,
    E: Fn(&mut Workspace, bool) + Send + Sync + 'static,
{
    type Element = Pod<GestureSliderWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut Workspace) -> (Self::Element, Self::ViewState) {
        let mut slider = Slider::new(self.min, self.max, self.value);
        if let Some(step) = self.step {
            slider = slider.with_step(step);
        }
        let mut props = PropertySet::new();
        props.insert(TrackColor {
            active: self.track,
            inactive: self.track,
        });
        props.insert(TrackThickness(Length::px(SLIDER_TRACK_THICKNESS)));
        props.insert(ThumbColor(self.thumb.fill));
        props.insert(ThumbRadius(Length::px(SLIDER_THUMB_RADIUS)));
        props.insert(BorderColor {
            color: Color::TRANSPARENT,
        });
        let child = Pod::new_with_props(slider, props);
        ctx.record_action_source(child.new_widget.id());
        let pod = ctx.with_action_widget(|ctx| {
            ctx.create_pod(GestureSliderWidget {
                child: child.new_widget.to_pod(),
                pointer_down: false,
                pointer_focus: false,
                value_from_pointer: false,
                accessibility_name: self.accessibility_name.clone(),
                axis_position: self.axis_position,
                min: self.min,
                max: self.max,
                value: self.value,
                thumb: self.thumb,
            })
        });
        (pod, ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        _: &mut Self::ViewState,
        _: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut Workspace,
    ) {
        if self.accessibility_name != prev.accessibility_name {
            element.widget.accessibility_name = self.accessibility_name.clone();
            element.ctx.request_accessibility_update();
        }
        if self.axis_position != prev.axis_position {
            element.widget.axis_position = self.axis_position;
            element.ctx.request_accessibility_update();
            element.ctx.request_post_paint();
        }
        if self.min != prev.min
            || self.max != prev.max
            || self.value != prev.value
            || self.thumb != prev.thumb
        {
            element.widget.min = self.min;
            element.widget.max = self.max;
            element.widget.value = self.value;
            element.widget.thumb = self.thumb;
            element.ctx.request_post_paint();
        }
        let mut child = GestureSliderWidget::child_mut(&mut element);
        if self.min != prev.min || self.max != prev.max {
            Slider::set_range(&mut child, self.min, self.max);
        }
        if self.step != prev.step {
            Slider::set_step(&mut child, self.step);
        }
        if self.value != prev.value {
            Slider::set_value(&mut child, self.value);
        }
        if self.track != prev.track {
            child.insert_prop(TrackColor {
                active: self.track,
                inactive: self.track,
            });
        }
        if self.thumb.fill != prev.thumb.fill {
            child.insert_prop(ThumbColor(self.thumb.fill));
        }
    }

    fn teardown(
        &self,
        _: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        ctx.teardown_action_source(GestureSliderWidget::child_mut(&mut element));
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        _: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app: &mut Workspace,
    ) -> MessageResult<()> {
        if message.take_first().is_some() {
            return MessageResult::Stale;
        }
        if let Some(moved) = message.take_message::<SliderMoved>() {
            let from_pointer = element.widget.value_from_pointer;
            let mut value = moved.value;
            if from_pointer && let Some(snap) = &self.pointer_snap {
                value = snap.snap(value);
                if value != moved.value {
                    // The stock slider has already recorded the raw pointer value.
                    // Keep its keyboard starting point in sync even if the view value stays put.
                    Slider::set_value(&mut GestureSliderWidget::child_mut(&mut element), value);
                    if value == self.value {
                        return MessageResult::Nop;
                    }
                }
            }
            (self.on_change)(app, value, from_pointer);
            MessageResult::Action(())
        } else if let Some(end) = message.take_message::<GestureEnded>() {
            // Clear only after all earlier SliderMoved actions have been delivered.
            element.widget.finish_gesture();
            (self.on_end)(app, end.cancelled);
            MessageResult::Action(())
        } else {
            MessageResult::Stale
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::accesskit::{Action, ActionRequest, TreeId};
    use masonry::core::keyboard::{Key, NamedKey};
    use masonry_testing::{PRIMARY_MOUSE, TestHarness};

    fn harness() -> TestHarness<GestureSliderWidget> {
        TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            GestureSliderWidget {
                child: Slider::new(0.0, 100.0, 25.0)
                    .with_step(5.0)
                    .prepare()
                    .to_pod(),
                pointer_down: false,
                pointer_focus: false,
                value_from_pointer: false,
                accessibility_name: Some("Radius".into()),
                axis_position: None,
                min: 0.0,
                max: 100.0,
                value: 25.0,
                thumb: ThumbStyle {
                    outline: Color::BLACK,
                    fill: Color::from_rgb8(100, 100, 100),
                    hover_fill: Color::from_rgb8(140, 140, 140),
                    disabled_opacity: 0.4,
                    drag_fill: Color::from_rgb8(55, 55, 55),
                    stroke: SLIDER_TRACK_THICKNESS,
                    focus: Color::WHITE,
                    focus_width: 2.0,
                },
            }
            .prepare(),
            (200, 32),
        )
    }

    #[test]
    fn pointer_snaps_to_the_nearest_target_within_tolerance() {
        let snap = SliderSnap {
            values: vec![400.0, 415.0, 700.0],
            tolerance: 10.0,
        };
        for (value, expected) in [
            (399.0, 400.0),
            (401.0, 400.0),
            (390.0, 400.0),
            (389.0, 389.0),
            (408.0, 415.0),
            (550.0, 550.0),
            (695.0, 700.0),
        ] {
            assert_eq!(snap.snap(value), expected);
        }
    }

    #[test]
    fn keyboard_focus_paints_a_ring_around_the_thumb() {
        let mut harness = harness();
        let normal = harness.render();
        let slider = harness.edit_root_widget(|root| root.widget.child.id());
        harness.focus_on(Some(slider));
        let focused = harness.render();
        // Keyboard focus strengthens the ring and leaves the center for pointer feedback.
        assert!(focused.get_pixel(53, 10)[0] > normal.get_pixel(53, 10)[0]);
        assert_eq!(focused.get_pixel(53, 16), normal.get_pixel(53, 16));
        harness.focus_on(None);
        assert_eq!(harness.render(), normal);

        harness.mouse_move(Point::new(53.0, 16.0));
        harness.mouse_button_press(Some(PointerButton::Primary));
        harness.mouse_button_release(Some(PointerButton::Primary));
        harness.mouse_move(Point::new(250.0, 16.0));
        assert_eq!(harness.focused_widget_id(), Some(slider));
        assert_eq!(harness.render(), normal);

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowRight)));
        assert!(harness.render().get_pixel(53, 10)[0] > normal.get_pixel(53, 10)[0]);
    }

    #[test]
    fn thumb_center_shows_hover_drag_and_master_location() {
        let mut harness = harness();
        let center = |harness: &mut TestHarness<_>| harness.render().get_pixel(53, 16)[0];
        let rest = center(&mut harness);
        harness.mouse_move(Point::new(53.0, 16.0));
        let hover = center(&mut harness);
        assert_ne!(hover, rest);
        harness.mouse_button_press(Some(PointerButton::Primary));
        let drag = center(&mut harness);
        assert_ne!(drag, rest);
        assert_ne!(drag, hover);
        harness.mouse_button_release(Some(PointerButton::Primary));
        assert_eq!(center(&mut harness), hover);
        harness.mouse_move(Point::new(250.0, 16.0));
        harness.focus_on(None);
        harness.edit_root_widget(|mut root| {
            root.widget.axis_position = Some(AxisPosition::BetweenMasters);
            root.ctx.request_post_paint();
        });
        assert_eq!(center(&mut harness), rest);
        harness.edit_root_widget(|mut root| {
            root.widget.axis_position = Some(AxisPosition::Master);
            root.ctx.request_post_paint();
        });
        assert_ne!(center(&mut harness), rest);
    }

    #[test]
    fn pointer_values_begin_with_down_and_end_once_on_release() {
        let mut harness = harness();
        harness.mouse_move(Point::new(100.0, 16.0));
        harness.mouse_button_press(Some(PointerButton::Primary));
        assert_eq!(harness.pop_action::<SliderMoved>().unwrap().0.value, 50.0);
        assert!(harness.edit_root_widget(|root| root.widget.value_from_pointer));
        harness.mouse_move(Point::new(150.0, 16.0));
        harness.mouse_button_release(Some(PointerButton::Primary));
        assert_eq!(harness.pop_action::<SliderMoved>().unwrap().0.value, 75.0);
        assert!(harness.edit_root_widget(|root| root.widget.value_from_pointer));
        assert_eq!(
            harness.pop_action::<GestureEnded>().unwrap().0,
            GestureEnded { cancelled: false }
        );
        harness.edit_root_widget(|root| root.widget.finish_gesture());
        assert!(!harness.edit_root_widget(|root| root.widget.value_from_pointer));
        assert!(harness.pop_action_erased().is_none());
    }

    #[test]
    fn pointer_cancel_reports_cancellation_without_an_extra_release() {
        let mut harness = harness();
        harness.mouse_move(Point::new(100.0, 16.0));
        harness.mouse_button_press(Some(PointerButton::Primary));
        assert!(harness.pop_action::<SliderMoved>().is_some());
        harness.process_pointer_event(PointerEvent::Cancel(PRIMARY_MOUSE));
        assert_eq!(
            harness.pop_action::<GestureEnded>().unwrap().0,
            GestureEnded { cancelled: true }
        );
        harness.edit_root_widget(|root| root.widget.finish_gesture());
        harness.mouse_button_release(Some(PointerButton::Primary));
        assert!(harness.pop_action_erased().is_none());
    }

    #[test]
    fn stock_keyboard_and_accessibility_values_are_discrete_edits() {
        let mut harness = harness();
        let slider = harness.edit_root_widget(|root| root.widget.child.id());
        harness.focus_on(Some(slider));
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowRight)));
        assert_eq!(harness.pop_action::<SliderMoved>().unwrap().0.value, 30.0);
        assert!(!harness.edit_root_widget(|root| root.widget.value_from_pointer));
        harness.process_access_event(ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: slider.into(),
            data: Some(masonry::accesskit::ActionData::NumericValue(80.0)),
        });
        assert_eq!(harness.pop_action::<SliderMoved>().unwrap().0.value, 80.0);
        assert!(!harness.edit_root_widget(|root| root.widget.value_from_pointer));
        assert!(harness.pop_action_erased().is_none());
    }
}
