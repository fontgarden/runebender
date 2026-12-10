// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! An icon command's hint, attached to the control so it follows its lifetime.

use std::sync::{Arc, Mutex};

use masonry::accesskit::{Node, Role};
use masonry::core::{
    AccessCtx, ChildrenIds, EventCtx, Layer, LayerType, LayoutCtx, MeasureCtx, MutateCtx,
    NewWidget, NoAction, PaintCtx, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx,
    StyleProperty, UpdateCtx, Widget, WidgetId, WidgetPod,
};
use masonry::imaging::Painter;
use masonry::kurbo::{Axis, Point, Rect, Size};
use masonry::layers::Tooltip;
use masonry::layout::{LayoutSize, LenReq, Length, SizeDef};
use masonry::properties::{
    Background, BorderColor, BorderWidth, ContentColor, CornerRadius, Padding,
};
use masonry::widgets::Label;

use crate::application::design::theme::Palette;
use crate::application::design::{ControlKind, ControlStyle, Space, UI_FONT_FAMILY};

/// One command hint at a time in this workspace, whether shown by hover or focus.
#[derive(Clone, Default)]
pub(crate) struct CommandHintOwner(Arc<Mutex<Option<(WidgetId, WidgetId)>>>);

impl PartialEq for CommandHintOwner {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct CommandHint {
    text: Arc<str>,
    pub(super) shortcut: Option<String>,
    style: ControlStyle,
    caption_size: f32,
    control_height: f64,
    active: CommandHintOwner,
}

impl CommandHint {
    pub(super) fn new(
        pal: &Palette,
        title: &str,
        shortcut: Option<String>,
        active: &CommandHintOwner,
    ) -> Self {
        let text = match shortcut.as_deref() {
            Some(keys) => {
                let display = keys.replace("Control+", "Ctrl+").replace("Meta+", "Cmd+");
                format!("{title}  ({})", display.replace(' ', " / "))
            }
            None => title.to_owned(),
        };
        Self {
            text: text.into(),
            shortcut,
            style: ControlStyle::new(pal, ControlKind::Secondary),
            caption_size: pal.typography.caption_size,
            control_height: pal.layout.control_height,
            active: active.clone(),
        }
    }

    pub(super) fn show(&self, ctx: &mut UpdateCtx<'_>, below_control: bool) -> Rect {
        let control = ctx.window_transform().transform_rect_bbox(ctx.border_box());
        let owner = ctx.widget_id();
        let mut active = self.active.0.lock().expect("hint owner lock poisoned");
        if let Some(id) = ctx.get_attached_layer::<HintLayer>()
            && *active == Some((owner, id))
        {
            return control;
        }
        let gap = Space::Sm.px();
        let above = control.y0 - self.control_height - gap;
        let y = if below_control || above < 0.0 {
            control.y1 + gap
        } else {
            above
        };
        let face = self.style.face(false, false);
        let label = Label::new(Arc::clone(&self.text))
            .with_style(StyleProperty::FontFamily(UI_FONT_FAMILY.into()))
            .with_style(StyleProperty::FontSize(self.caption_size))
            .prepare()
            .with_props((
                Padding::from_vh(Space::Xs.length(), Space::Md.length()),
                Background::Color(face.fill),
                ContentColor::new(face.ink),
                BorderWidth {
                    width: Length::px(self.style.stroke()),
                },
                BorderColor {
                    color: face.outline,
                },
                CornerRadius {
                    radius: Length::px(self.style.radius()),
                },
            ));
        let hint = NewWidget::new(HintLayer {
            tooltip: NewWidget::new(Tooltip::new(label)).to_pod(),
            owner,
            anchor: control,
        });
        let previous = active.replace((owner, hint.id()));
        drop(active);
        if let Some((previous_owner, id)) = previous
            && previous_owner != owner
        {
            ctx.mutate_later(previous_owner, move |mut previous| {
                HintLayer::remove_from(&mut previous.ctx, id);
            });
        }
        ctx.create_attached_layer(
            LayerType::Tooltip(self.text.to_string()),
            hint,
            Point::new(0.0, y),
        );
        control
    }
}

/// Align Masonry’s measured tooltip with the button's trailing edge inside the window.
/// The button owns dismissal on hover, focus and section changes.
pub(super) struct HintLayer {
    tooltip: WidgetPod<Tooltip>,
    owner: WidgetId,
    anchor: Rect,
}

impl HintLayer {
    fn remove_from(ctx: &mut MutateCtx<'_>, id: WidgetId) {
        // Blur, collapse, or a newer hint may already have retired this layer.
        if ctx.get_attached_layer::<Self>() == Some(id) {
            ctx.remove_layer(id);
        }
    }
}

impl Widget for HintLayer {
    type Action = NoAction;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.tooltip);
    }
    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.tooltip.id()])
    }
    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        request: LenReq,
        cross: Option<Length>,
    ) -> Length {
        let natural = ctx.compute_length(
            &mut self.tooltip,
            request.into(),
            LayoutSize::maybe(axis.cross(), cross),
            axis,
            cross,
        );
        if axis == Axis::Horizontal {
            Length::px(self.anchor.x1.max(natural.get()))
        } else {
            natural
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        let tooltip = ctx.compute_size(&mut self.tooltip, SizeDef::MAX, size.into());
        ctx.run_layout(&mut self.tooltip, tooltip);
        ctx.place_child(
            &mut self.tooltip,
            Point::new((size.width - tooltip.width).max(0.0), 0.0),
        );
    }
    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}
    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }
    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}
    fn accepts_pointer_interaction(&self) -> bool {
        false
    }
    fn as_layer(&mut self) -> Option<&mut dyn Layer> {
        Some(self)
    }
}

impl Layer for HintLayer {
    fn capture_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        let dismiss = match event {
            PointerEvent::Move(update) => {
                let p = update
                    .current
                    .position
                    .to_logical::<f64>(ctx.scale_factor());
                !self.anchor.contains(Point::new(p.x, p.y))
            }
            PointerEvent::Down(_)
            | PointerEvent::Scroll(_)
            | PointerEvent::Gesture(_)
            | PointerEvent::Leave(_)
            | PointerEvent::Cancel(_) => true,
            _ => false,
        };
        if dismiss {
            let id = ctx.widget_id();
            ctx.mutate_later(self.owner, move |mut owner| {
                Self::remove_from(&mut owner.ctx, id);
            });
        }
    }
}
