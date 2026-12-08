// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The proof strip's model view: a trained font's drawing of the text, with the strand and a
//! node at every caret index, drawn and handled as `post-opentype/docs/VIEWER.md` says. A
//! click moves the caret, a drag selects, and dragging any node pulls that letter and the
//! rest of its word. Once clicked, the strip takes the keyboard: typing, Space, Backspace,
//! Delete and the arrows edit its text; Escape gives the keyboard back to the editor.

use crate::application::design::areas::model_strip;
use masonry::accesskit::{Node, Role};
use masonry::core::keyboard::{Key, KeyState, NamedKey};
use masonry::core::{
    AccessCtx, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, PaintCtx, PointerButton,
    PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx, TextEvent, Update,
    UpdateCtx, Widget,
};
use masonry::imaging::Painter;
use masonry::kurbo::{
    Affine, Arc as Arc2, Axis, BezPath, Cap, Circle, Join, Point, Rect, Shape as _, Size, Stroke,
    Vec2,
};
use masonry::layout::{LenReq, Length};
use std::sync::Arc;
use xilem::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use xilem::{Color, Pod, ViewCtx};

use crate::application::platform::model::ModelRender;

/// What the strip reports upward. Distances are in font units, y up.
#[derive(Debug)]
pub(crate) enum ModelStripEvent {
    /// The caret moved to a caret index; `extend` keeps the anchor, making a selection.
    Caret {
        index: usize,
        extend: bool,
    },
    DragStart(usize),
    Drag {
        node: usize,
        delta: Vec2,
    },
    DragEnd,
    /// Typed text replaces the selection, as in the web demo.
    Insert(String),
    /// Backspace (`forward` false) or Delete: the selection, else one letter.
    Erase {
        forward: bool,
    },
    /// Move the caret by `by` letters in reading order; `extend` selects.
    Step {
        by: isize,
        extend: bool,
    },
    Home {
        extend: bool,
    },
    End {
        extend: bool,
    },
}

/// The colors the strip is drawn with: the names of `docs/VIEWER.md` section 3.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StripInks {
    pub ground: Color,
    /// The thin dark edge around every mark, as around the glyph grid's swatches.
    pub outline: Color,
    pub ink: Color,
    pub strand: Color,
    pub active: Color,
    pub ring: Color,
    pub cloud: Color,
}

/// Sizes from the web demo, in strip pixels.
const NODE_RADIUS: f64 = 5.5;
const ACTIVE_RADIUS: f64 = 10.0;
const RING_RADIUS: f64 = 15.0;
/// The active node and its ring are one target, with a little slack.
const ACTIVE_HIT: f64 = 24.0;
/// Any other node is a target the size of its dot, with a little slack.
const NODE_HIT: f64 = 12.0;
/// One turn of the ring.
const RING_PERIOD: f64 = 1.6;

/// What the pointer is doing.
#[derive(Clone, Copy)]
enum Gesture {
    /// Dragging the active node: the node, where the drag began, and the transform then,
    /// which stays put so the stretching word does not move under the pointer.
    Node(usize, Point, Affine),
    /// Selecting from the caret index where the press landed.
    Select,
}

pub(crate) struct ModelStripWidget {
    render: Option<Arc<ModelRender>>,
    inks: StripInks,
    size: Size,
    gesture: Option<Gesture>,
    /// Seconds since the strip appeared, for the ring's turn.
    clock: f64,
    /// Where the pointer is, in strip pixels: a dragged node is drawn here, under the hand.
    pointer: Point,
}

impl ModelStripWidget {
    /// Font units to the strip, fitting the drawing and its nodes.
    fn transform(&self) -> Affine {
        let Some(render) = &self.render else {
            return Affine::IDENTITY;
        };
        let bounds = render
            .paths
            .iter()
            .filter(|path| !path.elements().is_empty())
            .map(|path| path.bounding_box())
            .chain(
                render
                    .nodes
                    .iter()
                    .map(|node| Rect::from_center_size(*node, (1.0, 1.0))),
            )
            .reduce(|bounds, next| bounds.union(next))
            .unwrap_or(Rect::ZERO);
        crate::application::views::panels::preview::proof_transform(bounds, 0.0, self.size)
    }

    /// The caret index whose node is nearest `at`.
    fn index_at(&self, at: Point, t: Affine) -> Option<usize> {
        let render = self.render.as_ref()?;
        render
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (index, (t * *node).distance(at)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    /// The caret: the second of the selection.
    fn caret(&self) -> Option<usize> {
        let render = self.render.as_ref()?;
        Some(
            render
                .request
                .selection
                .1
                .min(render.nodes.len().saturating_sub(1)),
        )
    }
}

/// A disc with a 1 px ground rim, filled or, for a gap, hollow.
fn node(painter: &mut Painter<'_>, at: Point, radius: f64, hollow: bool, inks: &StripInks) {
    painter
        .fill(Circle::new(at, radius + 1.0), inks.outline)
        .draw();
    if hollow {
        // A ring: the strand's color with the ground inside, edged in and out.
        painter.fill(Circle::new(at, radius), inks.strand).draw();
        painter
            .fill(Circle::new(at, radius - 2.2), inks.outline)
            .draw();
        painter
            .fill(Circle::new(at, radius - 3.2), inks.ground)
            .draw();
    } else {
        painter.fill(Circle::new(at, radius), inks.strand).draw();
    }
}

/// The strand between parameters `u0` and `u1`, with a dark edge.
fn strand(
    painter: &mut Painter<'_>,
    render: &ModelRender,
    t: Affine,
    (u0, u1): (f64, f64),
    width: f64,
    color: Color,
    ground: Color,
    held: Option<(f64, Point)>,
) {
    let (lo, hi) = (u0.min(u1), u0.max(u1));
    let mut path = BezPath::new();
    for (u, point) in &render.strand {
        if *u < lo - 1e-9 || *u > hi + 1e-9 {
            continue;
        }
        // The dragged node's point is where the hand is.
        let at = match held {
            Some((held_u, hand)) if (held_u - *u).abs() < 1e-9 => hand,
            _ => t * *point,
        };
        if path.elements().is_empty() {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    let round = |w: f64| Stroke::new(w).with_caps(Cap::Round).with_join(Join::Round);
    painter.stroke(&path, &round(width + 2.0), ground).draw();
    painter.stroke(&path, &round(width), color).draw();
}

impl Widget for ModelStripWidget {
    type Action = ModelStripEvent;

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        len_req: LenReq,
        _cross: Option<Length>,
    ) -> Length {
        match len_req {
            LenReq::FitContent(space) => space,
            _ => Length::px(100.0),
        }
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        self.size = size;
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let inks = self.inks;
        painter.fill_rect(self.size.to_rect(), inks.ground);
        let Some(render) = self.render.clone() else {
            return;
        };
        let t = match self.gesture {
            Some(Gesture::Node(_, _, t)) => t,
            _ => self.transform(),
        };
        // The selection cloud sits behind the ink.
        for path in &render.outline {
            let path = t * path.clone();
            painter.fill(&path, inks.cloud).draw();
            painter
                .stroke(
                    &path,
                    &Stroke::new(model_strip::STRAND_KEYLINE),
                    inks.outline,
                )
                .draw();
            painter
                .stroke(&path, &Stroke::new(model_strip::STRAND), inks.active)
                .draw();
        }
        for path in &render.paths {
            painter.fill(&(t * path.clone()), inks.ink).draw();
        }
        let Some(caret) = self.caret() else {
            return;
        };
        // A dragged node stays under the hand; the ink follows it as the model allows.
        let held_node = match self.gesture {
            Some(Gesture::Node(node, ..)) => Some(node),
            _ => None,
        };
        let place = |index: usize| {
            if held_node == Some(index) {
                self.pointer
            } else {
                t * render.nodes[index]
            }
        };
        let held = held_node.and_then(|node| Some((*render.node_t.get(node)?, self.pointer)));
        // The whole strand and every node.
        let end = render.strand.last().map_or(0.0, |(u, _)| *u);
        strand(
            painter,
            &render,
            t,
            (0.0, end),
            2.0,
            inks.strand,
            inks.outline,
            held,
        );
        for index in 0..render.nodes.len() {
            let hollow = render.gaps.get(index).copied().unwrap_or(false);
            node(painter, place(index), NODE_RADIUS, hollow, &inks);
        }
        // The active node, and its turning half-ring.
        let at = place(caret);
        painter
            .fill(Circle::new(at, ACTIVE_RADIUS + 1.0), inks.outline)
            .draw();
        painter
            .fill(Circle::new(at, ACTIVE_RADIUS), inks.active)
            .draw();
        let theta = (self.clock % RING_PERIOD) / RING_PERIOD * std::f64::consts::TAU;
        let ring = Arc2::new(
            at,
            (RING_RADIUS, RING_RADIUS),
            theta,
            std::f64::consts::PI,
            0.0,
        );
        let ring: BezPath = ring.path_elements(0.1).collect();
        painter
            .stroke(&ring, &Stroke::new(model_strip::RING_KEYLINE), inks.outline)
            .draw();
        painter
            .stroke(&ring, &Stroke::new(model_strip::RING), inks.ring)
            .draw();
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary),
                state,
                ..
            }) => {
                // The strip takes the keyboard, as the web demo's canvas does: typing,
                // Space and the arrows edit this text, not the editor.
                ctx.request_focus();
                let at = ctx.local_position(state.position);
                self.pointer = at;
                let t = self.transform();
                let Some(render) = self.render.clone() else {
                    return;
                };
                // A press on any node makes it the caret and pulls it in one motion: the
                // active node by its node and ring, the others by their own dot. Anywhere
                // else moves the caret.
                let caret = self.caret();
                let node = render
                    .nodes
                    .iter()
                    .enumerate()
                    .map(|(index, node)| (index, (t * *node).distance(at)))
                    .filter(|(index, distance)| {
                        *distance
                            < if Some(*index) == caret {
                                ACTIVE_HIT
                            } else {
                                NODE_HIT
                            }
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(index, _)| index);
                if let Some(node) = node {
                    if Some(node) != caret {
                        ctx.submit_action::<ModelStripEvent>(ModelStripEvent::Caret {
                            index: node,
                            extend: false,
                        });
                    }
                    self.gesture = Some(Gesture::Node(node, at, t));
                    ctx.submit_action::<ModelStripEvent>(ModelStripEvent::DragStart(node));
                } else if let Some(index) = self.index_at(at, t) {
                    self.gesture = Some(Gesture::Select);
                    ctx.submit_action::<ModelStripEvent>(ModelStripEvent::Caret {
                        index,
                        extend: false,
                    });
                }
                ctx.capture_pointer();
                ctx.set_handled();
                ctx.request_render();
            }
            PointerEvent::Move(update) => {
                let at = ctx.local_position(update.current.position);
                self.pointer = at;
                match self.gesture {
                    Some(Gesture::Node(node, from, t)) => {
                        // Strip pixels back to font units: the transform's scale, with y up.
                        let scale = t.as_coeffs()[0].max(1e-9);
                        let delta = (at - from) / scale;
                        ctx.submit_action::<ModelStripEvent>(ModelStripEvent::Drag {
                            node,
                            delta: Vec2::new(delta.x, -delta.y),
                        });
                        ctx.set_handled();
                        // the node follows the hand now, before the new drawing arrives
                        ctx.request_render();
                    }
                    Some(Gesture::Select) => {
                        if let Some(index) = self.index_at(at, self.transform()) {
                            ctx.submit_action::<ModelStripEvent>(ModelStripEvent::Caret {
                                index,
                                extend: true,
                            });
                        }
                        ctx.set_handled();
                    }
                    None => {}
                }
            }
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                if matches!(self.gesture.take(), Some(Gesture::Node(..))) {
                    ctx.submit_action::<ModelStripEvent>(ModelStripEvent::DragEnd);
                }
                ctx.request_render();
            }
            _ => {}
        }
    }

    fn accepts_focus(&self) -> bool {
        true
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        let TextEvent::Keyboard(key) = event else {
            return;
        };
        // Command and Control keys stay the editor's: save, undo, quit.
        if key.modifiers.meta() || key.modifiers.ctrl() {
            return;
        }
        let extend = key.modifiers.shift();
        let event = match &key.key {
            Key::Character(text) => Some(ModelStripEvent::Insert(text.to_string())),
            Key::Named(NamedKey::Backspace) => Some(ModelStripEvent::Erase { forward: false }),
            Key::Named(NamedKey::Delete) => Some(ModelStripEvent::Erase { forward: true }),
            // Right-to-left text: Left goes on through the text, Right goes back.
            Key::Named(NamedKey::ArrowLeft) => Some(ModelStripEvent::Step { by: 1, extend }),
            Key::Named(NamedKey::ArrowRight) => Some(ModelStripEvent::Step { by: -1, extend }),
            Key::Named(NamedKey::Home) => Some(ModelStripEvent::Home { extend }),
            Key::Named(NamedKey::End) => Some(ModelStripEvent::End { extend }),
            Key::Named(NamedKey::Escape) => {
                if key.state == KeyState::Down {
                    ctx.resign_focus();
                }
                None
            }
            _ => return,
        };
        // A key's release is ours too, so Space never reaches the editor's pan.
        ctx.set_handled();
        if key.state == KeyState::Down
            && let Some(event) = event
        {
            ctx.submit_action::<ModelStripEvent>(event);
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(event, Update::WidgetAdded) {
            ctx.request_anim_frame();
        }
    }

    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        interval: u64,
    ) {
        // The ring turns while the strip shows, as in the web demo.
        self.clock += interval as f64 * 1e-9;
        ctx.request_paint_only();
        ctx.request_anim_frame();
    }

    fn accessibility_role(&self) -> Role {
        Role::Canvas
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

pub(crate) struct ModelStrip<F> {
    render: Option<Arc<ModelRender>>,
    inks: StripInks,
    on_event: F,
}

pub(crate) fn model_strip<F, Workspace: 'static>(
    render: Option<Arc<ModelRender>>,
    inks: StripInks,
    on_event: F,
) -> ModelStrip<F>
where
    F: Fn(&mut Workspace, ModelStripEvent) + 'static,
{
    ModelStrip {
        render,
        inks,
        on_event,
    }
}

impl<F> ViewMarker for ModelStrip<F> {}

impl<F, Workspace: 'static> View<Workspace, (), ViewCtx> for ModelStrip<F>
where
    F: Fn(&mut Workspace, ModelStripEvent) + 'static,
{
    type Element = Pod<ModelStripWidget>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut Workspace) -> (Self::Element, Self::ViewState) {
        let widget = ModelStripWidget {
            render: self.render.clone(),
            inks: self.inks,
            size: Size::ZERO,
            gesture: None,
            clock: 0.0,
            pointer: Point::ZERO,
        };
        (ctx.with_action_widget(|ctx| ctx.create_pod(widget)), ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut Workspace,
    ) {
        let same = match (&self.render, &prev.render) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            element.widget.render = self.render.clone();
            element.ctx.request_render();
        }
        if self.inks != prev.inks {
            element.widget.inks = self.inks;
            element.ctx.request_render();
        }
    }

    fn teardown(&self, (): &mut Self::ViewState, _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

    fn message(
        &self,
        (): &mut Self::ViewState,
        message: &mut MessageCtx,
        _element: Mut<'_, Self::Element>,
        app: &mut Workspace,
    ) -> MessageResult<()> {
        match message.take_message::<ModelStripEvent>() {
            Some(event) => {
                (self.on_event)(app, *event);
                MessageResult::Action(())
            }
            None => MessageResult::Stale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masonry::core::keyboard::Code;
    use masonry::core::{KeyboardEvent, NewWidget};
    use masonry_testing::TestHarness;

    #[test]
    fn a_clicked_strip_takes_space_as_typing() {
        let widget = ModelStripWidget {
            render: None,
            inks: StripInks {
                ground: Color::BLACK,
                outline: Color::BLACK,
                ink: Color::WHITE,
                strand: Color::WHITE,
                active: Color::WHITE,
                ring: Color::WHITE,
                cloud: Color::WHITE,
            },
            size: Size::ZERO,
            gesture: None,
            clock: 0.0,
            pointer: Point::ZERO,
        };
        let mut harness = TestHarness::create_with_size(
            crate::application::views::default_property_set(),
            NewWidget::new(widget),
            (300, 100),
        );
        let id = harness.root_id();
        harness.mouse_click_on(id, Some(PointerButton::Primary));
        assert_eq!(harness.focused_widget_id(), Some(id));
        let key = |state| {
            TextEvent::Keyboard(KeyboardEvent {
                state,
                key: Key::Character(" ".into()),
                code: Code::Space,
                ..KeyboardEvent::default()
            })
        };
        harness.process_text_event(key(KeyState::Down));
        harness.process_text_event(key(KeyState::Up));
        let mut typed = Vec::new();
        while let Some((event, _)) = harness.pop_action::<ModelStripEvent>() {
            typed.push(format!("{event:?}"));
        }
        assert_eq!(typed, vec![r#"Insert(" ")"#.to_string()]);
    }
}
