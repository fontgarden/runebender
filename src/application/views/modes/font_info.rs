// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The center-panel Font Info view: tabbed font metadata, master metrics,
//! variable designspace configuration, and OpenType features.

use std::sync::Arc;

use masonry::layout::{Dim, Length};
use masonry::properties::types::CrossAxisAlignment;
use masonry::properties::{Dimensions, Padding};
use xilem::WidgetView;
use xilem::style::Style;
use xilem::view::FlexExt as _;
use xilem::view::{FlexSpacer, flex_col, flex_row, sized_box};

use crate::application::design::recipes::keyline::bottom_keyline;
use crate::application::design::recipes::{Group, Row, button, rows::body_of, section_rule};
use crate::application::design::typography::label;
use crate::application::design::{
    ControlKind, ControlStyle, HEADER_TAB_HEIGHT, HEADER_TAB_TEXT_INSET, Region, Space, row,
};
use crate::application::state::workspace::{FontInfoTab, Workspace};
use crate::application::views::panels::glyph_editor_info::{dimensions_group, features_groups};
use crate::application::views::panels::sections::{
    designspace_axes_groups, designspace_instances_group, designspace_masters_group,
    font_info_identity_groups, font_info_legal_groups, font_master_hinting_groups,
    font_master_metrics_groups,
};
use crate::application::widgets::scroll_viewport::portal;

const TABS: [(FontInfoTab, &str); 4] = [
    (FontInfoTab::Font, "Font"),
    (FontInfoTab::Masters, "Masters"),
    (FontInfoTab::Axes, "Axes & Instances"),
    (FontInfoTab::Features, "Features"),
];

/// The tabbed Font Info center pane.
pub(crate) fn font_info_view(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let body = match app.font_info_tab {
        FontInfoTab::Font => font_tab(app).boxed(),
        FontInfoTab::Masters => masters_tab(app).boxed(),
        FontInfoTab::Axes => axes_tab(app).boxed(),
        FontInfoTab::Features => features_tab(app).boxed(),
    };
    let scroll = portal(sized_box(body).padding(Space::Lg)).constrain_horizontal(true);
    crate::application::design::recipes::proof::surface(
        pal,
        flex_col((tab_bar(app), scroll.flex(1.0)))
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .gap(Space::None),
    )
}

fn tab_bar(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let tabs: Vec<_> = TABS
        .into_iter()
        .map(|(tab, title)| {
            let style = ControlStyle::new(pal, ControlKind::Toggle)
                .selected(pal, app.font_info_tab == tab)
                .with_radius(HEADER_TAB_HEIGHT * 0.5);
            sized_box(
                button(
                    style,
                    label(title)
                        .text_size(pal.typography.body_size)
                        .color(style.ink()),
                    move |app| app.font_info_tab = tab,
                )
                .padding(Padding::horizontal(Length::px(HEADER_TAB_TEXT_INSET))),
            )
            .dims(Dimensions::new(
                Dim::Auto,
                Dim::Fixed(Length::px(HEADER_TAB_HEIGHT)),
            ))
        })
        .collect();
    let family = app
        .font
        .font_info()
        .names
        .family_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or("Untitled");
    let master_count = app.font.master_count();
    let master_noun = if master_count == 1 {
        "master"
    } else {
        "masters"
    };
    let summary = format!("{family} · {master_count} {master_noun}");
    bottom_keyline(
        sized_box(
            row(
                Region::Inline,
                (
                    row(Region::Inline, tabs),
                    FlexSpacer::Flex(1.0),
                    label(summary)
                        .text_size(pal.typography.caption_size)
                        .color(pal.text_muted),
                ),
            )
            .padding(Padding::from_vh(
                Length::px(pal.layout.panel_inset),
                Space::Lg.length(),
            )),
        )
        .dims(Dimensions::new(Dim::Stretch, Dim::Auto)),
        pal.divider,
        pal.stroke,
    )
}

fn two_column_groups(
    app: &Workspace,
    left: Vec<Group>,
    right: Vec<Group>,
) -> impl WidgetView<Workspace> + use<> {
    flex_row((body_of(app, left).flex(1.0), body_of(app, right).flex(1.0)))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .gap(Space::Lg)
}

fn font_tab(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    two_column_groups(
        app,
        font_info_identity_groups(app),
        font_info_legal_groups(app),
    )
}

fn masters_tab(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    let pal = &app.palette;
    let names = app.font.master_names();
    let active = app.font.active();
    let selector = Group::new(
        "Active Master",
        vec![Row::Chips {
            items: names,
            chosen: Some(active),
            on_pick: Arc::new(Workspace::set_master),
        }],
    );
    let mut right = font_master_hinting_groups(app);
    right.push(dimensions_group(app));
    if let Some(manage) = designspace_masters_group(app) {
        right.push(manage);
    }
    flex_col((
        body_of(app, vec![selector]),
        section_rule(pal),
        two_column_groups(app, font_master_metrics_groups(app), right),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Stretch)
    .gap(Length::px(pal.layout.group_gap))
}

fn axes_tab(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    use xilem::core::one_of::Either;
    match (
        designspace_axes_groups(app),
        designspace_instances_group(app),
    ) {
        (Some(axes), Some(instances)) => Either::A(two_column_groups(app, axes, vec![instances])),
        (Some(axes), None) => Either::B(body_of(app, axes)),
        (None, Some(instances)) => Either::B(body_of(app, vec![instances])),
        (None, None) => Either::B(body_of(
            app,
            vec![Group::new(
                "Variable Designspace",
                vec![Row::meta(
                    "Single-master source. Open a designspace or lilufo with axes to configure axis mappings, cross-axis rules, and named instances."
                        .into(),
                )],
            )],
        )),
    }
}

fn features_tab(app: &Workspace) -> impl WidgetView<Workspace> + use<> {
    body_of(app, features_groups(app))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::views::render::app_logic;
    use crate::application::views::render::panel_resize_tests_support::{
        context, workspace_for_layout,
    };
    use masonry_testing::TestHarness;
    use xilem::core::View;

    #[test]
    fn font_info_renders_all_four_tabs_in_center_pane() {
        let mut app = workspace_for_layout();
        app.open_font_info();
        for (tab, slug) in [
            (FontInfoTab::Font, "font"),
            (FontInfoTab::Masters, "masters"),
            (FontInfoTab::Axes, "axes"),
            (FontInfoTab::Features, "features"),
        ] {
            app.font_info_tab = tab;
            let view = sized_box(app_logic(&mut app));
            let (pod, _) = view.build(&mut context(), &mut app);
            let mut harness = TestHarness::create_with_size(
                crate::application::design::stock::widget_properties(&app.palette),
                pod.new_widget,
                (1280, 760),
            );
            let image = harness.render();
            if let Ok(dir) = std::env::var("RUNEBENDER_FONT_INFO_PROOF_DIR") {
                let path = std::path::Path::new(&dir).join(format!("{slug}.png"));
                image.save(path).expect("save font info proof");
            }
        }
    }
}
