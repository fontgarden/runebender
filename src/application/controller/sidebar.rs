// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The sidebar's filters and the grid selection.

use crate::application::state::font_model as model;
use crate::application::state::workspace::{
    FilteredKey, MissingGlyphPopover, Mode, Sel, Sort, Workspace,
};
use crate::application::views::modes::glyph_grid::{Cell, CellMetrics};
use crate::application::widgets::popover_overlay::RowClick;
use runebender::GlyphCategory;
use runebender::outline::glyph_paths::round_units;
use std::collections::HashSet;
use std::sync::Arc;

impl Workspace {
    /// The cells that pass the sidebar filter and the current search scope,
    /// syntax, and glyph-name case options.
    pub(crate) fn filtered_cells(&self) -> Arc<Vec<Cell>> {
        // The common unfiltered view can share the existing immutable cells.
        // This also lets the grid skip comparing an unchanged cell list.
        let specimen_pin = self.specimen_pin_key();
        if specimen_pin.is_none()
            && self.filters.filter.is_empty()
            && self.filters.sel == Sel::Category(GlyphCategory::All)
            && self.filters.sort == Sort::Name
        {
            return self.cells.clone();
        }
        let key = FilteredKey {
            cells: self.cells.clone(),
            revision: self.font.project.document_revision(),
            filter: self.filters.filter.clone(),
            sel: self.filters.sel,
            sort: self.filters.sort,
            regex: self.filters.search_regex,
            mode: self.filters.search_mode,
            case: self.filters.search_case,
            specimen_pin,
        };
        if let Some((last, cells)) = self.filters.filtered.borrow().as_ref()
            && last.cells_are(&key)
        {
            return cells.clone();
        }
        let q = if self.filters.search_case {
            self.filters.filter.clone()
        } else {
            self.filters.filter.to_lowercase()
        };
        let unicode_query = q.to_lowercase();
        let unicode_query = unicode_query
            .trim_start_matches("u+")
            .trim_start_matches("0x");
        let by_name = self.filters.search_mode != 2;
        let by_unicode = self.filters.search_mode != 1;
        let re = self
            .filters
            .search_regex
            .then_some(self.filters.search_re.as_ref())
            .flatten();
        let out: Vec<Cell> = self
            .cells
            .iter()
            .filter(|c| {
                if !self.cell_matches_sel(c.index) {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                if self.filters.search_regex && re.is_none() {
                    return false;
                }
                let name_hit = by_name
                    && match re {
                        Some((names, _)) => names.is_match(&c.name),
                        None if self.filters.search_case => c.name.contains(&q),
                        None => c.name.to_lowercase().contains(&q),
                    };
                if name_hit {
                    return true;
                }
                by_unicode
                    && self.font.glyphs[c.index].codepoints.iter().any(|cp| {
                        let hex = format!("{cp:04x}");
                        match re {
                            Some((_, unicode)) => unicode.is_match(&hex),
                            None => !unicode_query.is_empty() && hex.contains(unicode_query),
                        }
                    })
            })
            .cloned()
            .collect();
        let mut out = out;
        match self.filters.sort {
            Sort::Name => {}
            Sort::Unicode => {
                out.sort_by_key(|c| c.codepoint.map(|cp| cp as u32).unwrap_or(u32::MAX));
            }
            Sort::GlyphOrder => {
                if let Some(source) = self.font.project.source_id(self.font.active())
                    && let Some(order) = self.font.project.document_glyph_order(source)
                {
                    let mut rank = std::collections::HashMap::with_capacity(order.len());
                    for (index, name) in order.into_iter().enumerate() {
                        rank.entry(name).or_insert(index);
                    }
                    out.sort_by(|a, b| {
                        let ra = rank.get(a.name.as_ref()).copied().unwrap_or(usize::MAX);
                        let rb = rank.get(b.name.as_ref()).copied().unwrap_or(usize::MAX);
                        ra.cmp(&rb).then_with(|| a.index.cmp(&b.index))
                    });
                }
            }
        }
        // Non-Latin GF glyphsets (e.g. GF Arabic Core) include shared ASCII/punctuation.
        // Partition the primary script's glyphs first so selecting GF Arabic Core shows
        // Arabic immediately at row 1 instead of four pages of ASCII Latin.
        if let Some(filter) = Self::coverage_filter_for(self.filters.sel)
            && runebender::ui::sidebar::filter_has_non_latin_primary_script(&filter.id)
        {
            out.sort_by_key(|c| {
                let entry = &self.font.glyphs[c.index];
                !runebender::ui::sidebar::filter_primary_script_matches(
                    &entry.name,
                    &entry.codepoints,
                    &filter.id,
                )
                .unwrap_or(false)
            });
        }
        // During a live specimen-to-font build, keep populated glyphs and uppercase/lowercase
        // letter slots pinned at the top of the overview grid so streaming waves appear right
        // under the Specimen Theater instead of hidden below empty punctuation rows.
        if specimen_pin.is_some()
            && self.filters.filter.is_empty()
            && self.filters.sel == Sel::Category(GlyphCategory::All)
            && self.filters.sort == Sort::Name
        {
            let intake = self.specimen_intake.as_ref();
            out.sort_by_key(|cell| {
                let populated = !cell.outline.elements().is_empty()
                    || intake.is_some_and(|state| state.populated_all.contains(cell.name.as_ref()));
                let tier = if populated {
                    0_u8
                } else if cell.codepoint.is_some_and(|ch| ch.is_ascii_alphanumeric()) {
                    1
                } else {
                    2
                };
                let script_group = match cell.codepoint {
                    Some(ch) if ch.is_ascii_uppercase() => 0_u8,
                    Some(ch) if ch.is_ascii_lowercase() => 1,
                    Some(ch) if ch.is_ascii_digit() => 2,
                    Some('&') => 3,
                    Some(_) => 4,
                    None => 5,
                };
                let cp_rank = cell.codepoint.map_or(u32::MAX, u32::from);
                (tier, script_group, cp_rank, cell.index)
            });
        }
        let out = Arc::new(out);
        *self.filters.filtered.borrow_mut() = Some((key, out.clone()));
        out
    }

    /// Does the glyph at `index` pass the active sidebar selection?
    pub(crate) fn cell_matches_sel(&self, index: usize) -> bool {
        self.matches_selection(&self.font.glyphs[index], self.filters.sel)
    }

    fn matches_selection(&self, entry: &model::GlyphEntry, selection: Sel) -> bool {
        use runebender::ui::sidebar as sb;
        let name = &entry.name;
        let codepoints = &entry.codepoints;
        match selection {
            Sel::Category(GlyphCategory::All) => true,
            Sel::Category(cat) => entry.category == cat,
            Sel::Subfilter(cat, sub) => {
                entry.category == cat && sb::glyph_matches_subfilter(name, codepoints, sub)
            }
            Sel::Language(i) => sb::language_groups()
                .get(i)
                .is_some_and(|group| sb::glyph_matches_language_group(name, codepoints, group)),
            Sel::LanguageFilter(gi, fi) => sb::language_groups()
                .get(gi)
                .and_then(|group| group.filters.get(fi))
                .is_some_and(|filter| sb::glyph_matches_character_filter(name, codepoints, filter)),
            Sel::Filter(i) => {
                sb::builtin_filters()
                    .get(i)
                    .is_some_and(|filter| match filter.id.as_str() {
                        "exporting" => self.font.glyph_is_exported(name),
                        "incompatible" => self.font.glyph_is_incompatible(name),
                        _ => filter.glyphset.as_ref().is_some_and(|set| {
                            sb::glyph_matches_character_filter(name, codepoints, set)
                        }),
                    })
            }
        }
    }

    fn match_count(&self, selection: Sel) -> usize {
        self.font
            .glyphs
            .iter()
            .filter(|entry| self.matches_selection(entry, selection))
            .count()
    }

    fn coverage_inventory(&self) -> (HashSet<&str>, HashSet<u32>) {
        let names = self
            .font
            .glyphs
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        let codepoints = self
            .font
            .glyphs
            .iter()
            .flat_map(|entry| entry.codepoints.iter().copied())
            .collect();
        (names, codepoints)
    }

    /// How many glyphs in the font match language group `i`.
    pub(crate) fn language_count(&self, i: usize) -> usize {
        self.font
            .glyph_count(0, (i, 0), || self.match_count(Sel::Language(i)))
    }

    /// The count of matching glyphs or distinct covered targets, as appropriate to the filter.
    pub(crate) fn filter_present(&self, i: usize) -> usize {
        let filter = runebender::ui::sidebar::builtin_filters().get(i);
        self.font.glyph_count(1, (i, 0), || {
            if filter.is_some_and(|filter| filter.id == "incompatible") {
                self.font.incompatible_count()
            } else if let Some(set) = filter.and_then(|filter| filter.glyphset.as_ref()) {
                let (names, codepoints) = self.coverage_inventory();
                set.covered_targets(&names, &codepoints)
            } else {
                self.match_count(Sel::Filter(i))
            }
        })
    }

    pub(crate) fn coverage_filter_for(
        selection: Sel,
    ) -> Option<&'static runebender::ui::sidebar::CharacterFilter> {
        use runebender::ui::sidebar::{builtin_filters, language_groups};
        let set = match selection {
            Sel::Filter(i) => builtin_filters().get(i)?.glyphset.as_ref()?,
            Sel::LanguageFilter(group, row) => language_groups().get(group)?.filters.get(row)?,
            _ => return None,
        };
        set.expected_count.map(|_| set)
    }

    pub(crate) fn selected_coverage_filter(
        &self,
    ) -> Option<&'static runebender::ui::sidebar::CharacterFilter> {
        Self::coverage_filter_for(self.filters.sel)
    }

    /// How many glyphs a category's subfilter holds.
    pub(crate) fn subfilter_count(&self, cat: GlyphCategory, sub: &'static str) -> usize {
        self.match_count(Sel::Subfilter(cat, sub))
    }

    /// How many glyphs or required targets a script's filter covers, and its coverage total.
    pub(crate) fn language_filter_count(&self, gi: usize, fi: usize) -> (usize, Option<usize>) {
        let Some(filter) = runebender::ui::sidebar::language_groups()
            .get(gi)
            .and_then(|group| group.filters.get(fi))
        else {
            return (0, None);
        };
        let present = self.font.glyph_count(2, (gi, fi), || {
            if filter.expected_count.is_some() {
                let (names, codepoints) = self.coverage_inventory();
                filter.covered_targets(&names, &codepoints)
            } else {
                self.match_count(Sel::LanguageFilter(gi, fi))
            }
        });
        (present, filter.expected_count)
    }

    /// Compile the search as a regular expression, when that is on.
    /// A pattern that does not parse leaves no expression, and the
    /// search matches nothing until it does.
    pub(crate) fn rebuild_search_regex(&mut self) {
        self.filters.search_re = if self.filters.search_regex && !self.filters.filter.is_empty() {
            let compile = |ignore_case| {
                regex::RegexBuilder::new(&self.filters.filter)
                    .case_insensitive(ignore_case)
                    .build()
                    .ok()
            };
            compile(true).and_then(|unicode| {
                let names = if self.filters.search_case {
                    compile(false)?
                } else {
                    unicode.clone()
                };
                Some((names, unicode))
            })
        } else {
            None
        };
    }

    pub(crate) fn category_count(&self, cat: GlyphCategory) -> usize {
        if cat == GlyphCategory::All {
            self.font.glyphs.len()
        } else {
            self.font.glyph_count(3, (cat as usize, 0), || {
                self.match_count(Sel::Category(cat))
            })
        }
    }

    pub(crate) fn cell_metrics(&self, cell: f64) -> CellMetrics {
        CellMetrics {
            cell,
            compact: false,
            baseline_offset: self.font.font_info().metrics.resolved().cap_height * 0.5,
            upm: self.font.units_per_em(),
            detail: self.detail,
        }
    }

    /// Metrics for the editor's compact glyph rail.
    pub(crate) fn rail_cell_metrics(&self) -> CellMetrics {
        CellMetrics {
            compact: true,
            detail: false,
            ..self.cell_metrics(self.rail_cell_size)
        }
    }

    /// Missing targets for a coverage filter, in canonical display order.
    pub(crate) fn missing_filter_targets(
        &self,
        set: &runebender::ui::sidebar::CharacterFilter,
    ) -> Vec<(String, Option<u32>)> {
        let (names, codepoints) = self.coverage_inventory();
        set.missing_targets(&names, &codepoints)
    }

    /// Open (or toggle closed) the anchored Missing Glyphs popover for `selection`.
    /// Also selects `selection` so clicking a coverage badge always filters the glyph grid.
    pub(crate) fn open_missing_popover(&mut self, selection: Sel, anchor: kurbo::Point) {
        self.filters.sel = selection;
        if self
            .filters
            .missing_review
            .as_ref()
            .is_some_and(|popover| popover.selection == selection)
        {
            self.filters.missing_review = None;
            return;
        }
        let Some(set) = Self::coverage_filter_for(selection) else {
            self.filters.missing_review = None;
            return;
        };
        let missing = self.missing_filter_targets(set);
        if missing.is_empty() {
            self.filters.missing_review = None;
            return;
        }
        let mut selected = HashSet::new();
        if let Some((first, _)) = missing.first() {
            selected.insert(first.clone());
        }
        self.filters.missing_review = Some(MissingGlyphPopover {
            selection,
            anchor,
            selected,
            anchor_index: Some(0),
        });
    }

    /// Handle a row click inside the Missing Glyphs popover (plain, Cmd-toggle, Shift-range, double-click).
    pub(crate) fn click_missing_popover_row(&mut self, index: usize, click: RowClick) {
        let Some(selection) = self.filters.missing_review.as_ref().map(|p| p.selection) else {
            return;
        };
        let Some(set) = Self::coverage_filter_for(selection) else {
            self.filters.missing_review = None;
            return;
        };
        let missing = self.missing_filter_targets(set);
        let Some((clicked_name, _)) = missing.get(index) else {
            return;
        };
        let clicked_name = clicked_name.clone();
        if click.double && !click.cmd && !click.shift {
            let single = HashSet::from([clicked_name]);
            self.generate_missing(set, Some(&single));
            return;
        }
        let Some(popover) = self.filters.missing_review.as_mut() else {
            return;
        };
        if click.shift {
            let start = popover
                .anchor_index
                .unwrap_or(index)
                .min(missing.len().saturating_sub(1));
            let (lo, hi) = if start <= index {
                (start, index)
            } else {
                (index, start)
            };
            for (name, _) in &missing[lo..=hi] {
                popover.selected.insert(name.clone());
            }
        } else if click.cmd {
            if !popover.selected.remove(&clicked_name) {
                popover.selected.insert(clicked_name);
            }
            popover.anchor_index = Some(index);
        } else {
            popover.selected.clear();
            popover.selected.insert(clicked_name);
            popover.anchor_index = Some(index);
        }
    }

    /// Select all missing glyphs in the open popover, or clear if all are already selected.
    pub(crate) fn toggle_select_all_missing(&mut self) {
        let Some(selection) = self.filters.missing_review.as_ref().map(|p| p.selection) else {
            return;
        };
        let Some(set) = Self::coverage_filter_for(selection) else {
            self.filters.missing_review = None;
            return;
        };
        let missing = self.missing_filter_targets(set);
        let Some(popover) = self.filters.missing_review.as_mut() else {
            return;
        };
        let all_selected = !missing.is_empty()
            && missing
                .iter()
                .all(|(name, _)| popover.selected.contains(name));
        if all_selected {
            popover.selected.clear();
            popover.anchor_index = None;
        } else {
            popover.selected = missing.into_iter().map(|(name, _)| name).collect();
            popover.anchor_index = Some(0);
        }
    }

    /// Generate the glyphs currently selected in the open Missing Glyphs popover.
    pub(crate) fn generate_missing_popover(&mut self) {
        let Some((selection, selected)) = self
            .filters
            .missing_review
            .as_ref()
            .map(|p| (p.selection, p.selected.clone()))
        else {
            return;
        };
        if selected.is_empty() {
            return;
        }
        let Some(set) = Self::coverage_filter_for(selection) else {
            self.filters.missing_review = None;
            return;
        };
        self.generate_missing(set, Some(&selected));
    }

    /// A click on a cell in either glyph grid: the overview's and the
    /// editor rail's. Both grids answer the modifiers the same way, so
    /// a range or a toggle works wherever the cells are. A plain click
    /// highlights a cell in the overview and opens it in the editor,
    /// which is the one thing the two grids are for differently.
    pub(crate) fn grid_pick(&mut self, index: usize, cmd: bool, shift: bool) {
        if !cmd && !shift && matches!(self.mode, Mode::Editor(_)) {
            // A plain click picks one glyph, as in the overview: it clears the multi-selection.
            self.grid_select(index, false, false);
            self.open_glyph(index);
        } else {
            self.grid_select(index, cmd, shift);
        }
    }

    pub(crate) fn grid_select(&mut self, index: usize, cmd: bool, shift: bool) {
        if cmd {
            let mut m: HashSet<usize> = (*self.multi_selected).clone();
            if let Some(primary) = self.selected {
                m.insert(primary);
            }
            if !m.remove(&index) {
                m.insert(index);
            }
            self.multi_selected = Arc::new(m);
        } else if shift {
            // Range from the current single selection to this index, in cell order.
            let cells = self.filtered_cells();
            let order: Vec<usize> = cells.iter().map(|c| c.index).collect();
            let a = self
                .selected
                .and_then(|s| order.iter().position(|&i| i == s));
            let b = order.iter().position(|&i| i == index);
            if let (Some(a), Some(b)) = (a, b) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                let mut m: HashSet<usize> = (*self.multi_selected).clone();
                m.extend(order[lo..=hi].iter().copied());
                self.multi_selected = Arc::new(m);
            }
        } else {
            self.multi_selected = Arc::new(HashSet::new());
        }
        self.selected = Some(index);
        // The overview panel edits the highlighted cell, so its boxes
        // have to follow the highlight.
        if matches!(self.mode, Mode::Overview)
            && let Some(entry) = self.font.glyphs.get(index)
        {
            self.inspector.name_buf = entry.name.clone();
            self.inspector.unicode_buf = entry
                .codepoint
                .map(|c| format!("{:04X}", c as u32))
                .unwrap_or_default();
            self.inspector.advance_buf = format!("{}", round_units(entry.advance));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_rail_grid_selects_ranges_and_toggles_like_the_overview() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/incompatible/Regular.ufo");
        let mut app = Workspace::open(&path).expect("the fixture opens");
        let count = app.font.glyphs.len();
        for name in ["b", "c", "d"] {
            app.filters.filter = name.into();
            app.new_glyph();
        }
        assert_eq!(app.font.glyphs.len(), count + 3);
        app.filters.sel = Sel::Category(GlyphCategory::All);
        app.filters.sort = Sort::Name;
        app.filters.filter.clear();
        let order: Vec<usize> = app.filtered_cells().iter().map(|c| c.index).collect();
        assert_eq!(order.len(), count + 3);

        // A plain click in the editor opens the glyph, as before.
        app.open_glyph(order[0]);
        assert!(matches!(app.mode, Mode::Editor(_)));
        app.grid_pick(order[1], false, false);
        assert!(matches!(app.mode, Mode::Editor(i) if i == order[1]));
        assert!(app.multi_selected.is_empty());

        // Shift extends a range from the open glyph, and the glyph in hand stays.
        app.grid_pick(order[3], false, true);
        assert!(matches!(app.mode, Mode::Editor(i) if i == order[1]));
        let mut selected: Vec<usize> = app.multi_selected.iter().copied().collect();
        selected.sort_unstable();
        let mut expected = order[1..=3].to_vec();
        expected.sort_unstable();
        assert_eq!(selected, expected);

        // Cmd toggles one cell out again.
        app.grid_pick(order[2], true, false);
        assert!(!app.multi_selected.contains(&order[2]));
        assert!(app.multi_selected.contains(&order[3]));

        // A plain click clears the multi-selection and opens that one glyph.
        app.grid_pick(order[0], false, false);
        assert!(app.multi_selected.is_empty());
        assert!(matches!(app.mode, Mode::Editor(i) if i == order[0]));

        // The overview answers the same clicks the same way, without opening.
        app.mode = Mode::Overview;
        app.multi_selected = Arc::new(HashSet::new());
        app.grid_pick(order[0], false, false);
        assert!(matches!(app.mode, Mode::Overview));
        assert_eq!(app.selected, Some(order[0]));
        app.grid_pick(order[2], false, true);
        assert_eq!(app.multi_selected.len(), 3);
    }

    #[test]
    fn glyph_search_preserves_scope_case_unicode_and_category() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/incompatible/Regular.ufo");
        let mut app = Workspace::open(&path).expect("the fixture opens");
        app.filters.sel = Sel::Category(GlyphCategory::All);
        app.filters.sort = Sort::Name;
        app.filters.filter.clear();
        assert!(Arc::ptr_eq(&app.filtered_cells(), &app.cells));
        assert_eq!(app.filtered_cells().len(), 1);

        app.filters.filter = "a".into();
        app.filters.search_mode = 1;
        app.filters.search_case = false;
        assert_eq!(app.filtered_cells().len(), 1);
        app.filters.search_case = true;
        assert!(app.filtered_cells().is_empty());

        app.filters.search_mode = 2;
        for query in ["U+0041", "0x0041"] {
            app.filters.filter = query.into();
            assert_eq!(app.filtered_cells().len(), 1);
        }
        for query in ["A", "U+", "0x"] {
            app.filters.filter = query.into();
            assert!(app.filtered_cells().is_empty());
        }
        app.filters.filter = "A".into();
        app.filters.search_mode = 0;
        assert_eq!(app.filtered_cells().len(), 1);

        app.filters.search_regex = true;
        app.filters.filter = "^004A$".into();
        // Hexadecimal matching ignores case even when glyph names match case.
        let index = app.cells[0].index;
        app.font.glyphs[index].codepoints = Arc::from([0x0041, 0x004A]);
        app.filters.search_mode = 2;
        app.rebuild_search_regex();
        assert_eq!(app.filtered_cells().len(), 1);
        app.filters.search_mode = 1;
        assert!(app.filtered_cells().is_empty());
        app.filters.filter = "^a$".into();
        app.rebuild_search_regex();
        assert!(app.filtered_cells().is_empty());
        app.filters.filter = "^A$".into();
        app.rebuild_search_regex();
        assert_eq!(app.filtered_cells().len(), 1);
        app.filters.filter = "A[".into();
        app.rebuild_search_regex();
        assert!(app.filtered_cells().is_empty());
        app.filters.filter = "^A$".into();
        app.rebuild_search_regex();
        app.filters.sel = Sel::Category(GlyphCategory::Other);
        assert!(app.filtered_cells().is_empty());
        app.filters.filter.clear();
        assert!(app.filtered_cells().is_empty());
    }

    #[test]
    fn missing_glyph_review_generates_only_selected_targets_across_masters() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/core/Core.designspace");
        let mut app = Workspace::open(&path).unwrap();
        let index = app.font.index_of("zero").unwrap();
        app.open_glyph(index);
        let arabic = runebender::ui::sidebar::language_groups()
            .iter()
            .position(|group| group.id == "Arab")
            .unwrap();
        app.filters.sel = Sel::LanguageFilter(arabic, 0);
        let set = app.selected_coverage_filter().unwrap();
        let before = app.missing_filter_targets(set);
        let first_seven: Vec<&str> = before.iter().take(7).map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            first_seven,
            vec![
                "hamza-ar",
                "alef-ar",
                "alef-ar.fina",
                "behDotless-ar",
                "behDotless-ar.fina",
                "behDotless-ar.medi",
                "behDotless-ar.init",
            ]
        );
        assert_eq!(
            runebender::ui::sidebar::glyph_preview_text("alef-ar.fina", None),
            "\u{200D}\u{0627}"
        );
        assert_eq!(
            runebender::ui::sidebar::glyph_preview_text("behDotless-ar.medi", None),
            "\u{200D}\u{066E}\u{200D}"
        );
        let sel = Sel::LanguageFilter(arabic, 0);
        // Exercise the popover's open, Shift-range, Cmd-toggle, and Select All workflow.
        app.open_missing_popover(sel, kurbo::Point::new(238.0, 270.0));
        assert!(
            app.filters.sel == sel,
            "clicking a coverage badge also selects that filter for the glyph grid"
        );
        assert_eq!(
            app.filters.missing_review.as_ref().unwrap().selected,
            HashSet::from(["hamza-ar".to_string()])
        );
        // Plain click selects alef-ar (index 1); Shift-click extends to alef-ar.fina (index 2).
        app.click_missing_popover_row(
            1,
            RowClick {
                cmd: false,
                shift: false,
                double: false,
            },
        );
        app.click_missing_popover_row(
            2,
            RowClick {
                cmd: false,
                shift: true,
                double: false,
            },
        );
        let selected = HashSet::from(["alef-ar".into(), "alef-ar.fina".into()]);
        assert_eq!(
            app.filters.missing_review.as_ref().unwrap().selected,
            selected
        );
        if let Ok(path) = std::env::var("RUNEBENDER_MISSING_GLYPHS_PROOF") {
            let mut preview_app = Workspace::open(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/incompatible/Regular.ufo"),
            )
            .expect("fixture opens");
            preview_app.collapsed.remove("Global Scripts");
            preview_app.filters.expanded_scripts.insert(arabic);
            preview_app.open_missing_popover(sel, kurbo::Point::new(236.0, 290.0));
            let background = preview_app.palette.panel;
            let _ = crate::application::services::screenshot::render_to(
                preview_app,
                background,
                |app| xilem::view::sized_box(crate::application::views::render::app_logic(app)),
                (1100, 720),
                1.0,
                &path,
                false,
            );
        }
        assert!(!before.iter().any(|(name, _)| name == "alef-ar.init"));
        app.generate_missing_popover();
        assert!(app.filters.missing_review.is_none());
        assert_eq!(
            app.font
                .project
                .document_glyph_codepoints("alef-ar")
                .unwrap(),
            vec![vec!['ا']; 2]
        );
        assert_eq!(
            app.font
                .project
                .document_glyph_codepoints("alef-ar.fina")
                .unwrap(),
            vec![Vec::<char>::new(); 2]
        );
        assert_eq!(app.missing_filter_targets(set).len(), before.len() - 2);
        assert_eq!(app.language_filter_count(arabic, 0).0, 2);
        assert!(matches!(app.mode, Mode::Editor(i) if Some(i) == app.font.index_of("zero")));
        let revision = app.font.project.document_revision();
        app.generate_missing(set, Some(&selected));
        assert_eq!(app.font.project.document_revision(), revision);
        app.undo_active_edit(false);
        assert_eq!(app.missing_filter_targets(set), before);
        assert_eq!(app.language_filter_count(arabic, 0).0, 0);
    }

    #[test]
    fn sidebar_filters_share_membership_and_use_secondary_unicodes() {
        use runebender::font::project::{Project, SourceInput};
        use runebender::ui::sidebar::{builtin_filters, language_groups};

        let mut font = norad::Font::new();
        for (name, codepoints) in [
            ("zero.tf", &[][..]),
            ("rename", &['A', 'א']),
            ("leftbrace", &['{']),
        ] {
            let mut glyph = norad::Glyph::new(name);
            glyph.codepoints = norad::Codepoints::new(codepoints.iter().copied());
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.lib.insert(
            "public.skipExportGlyphs".into(),
            plist::Value::Array(vec!["leftbrace".into()]),
        );
        let project = Project::from_source(SourceInput::from_font(font, "Sidebar.ufo".into()))
            .expect("valid source fixture");
        let mut app = Workspace::from_model(model::FontModel::from_project(project)).unwrap();

        app.filters.sel = Sel::Category(GlyphCategory::Number);
        assert_eq!(app.category_count(GlyphCategory::Number), 1);
        assert_eq!(app.filtered_cells()[0].name.as_ref(), "zero.tf");
        app.filters.sel = Sel::Subfilter(GlyphCategory::Number, "tabular");
        assert_eq!(app.subfilter_count(GlyphCategory::Number, "tabular"), 1);
        assert_eq!(app.filtered_cells()[0].name.as_ref(), "zero.tf");

        let hebrew = language_groups()
            .iter()
            .position(|group| group.id == "Hebr")
            .unwrap();
        app.filters.sel = Sel::Language(hebrew);
        assert_eq!(app.language_count(hebrew), 1);
        app.filters.search_mode = 2;
        app.filters.filter = "U+05D0".into();
        assert_eq!(app.filtered_cells()[0].name.as_ref(), "rename");
        app.filters.filter.clear();

        let filter = |id| {
            builtin_filters()
                .iter()
                .position(|filter| filter.id == id)
                .unwrap()
        };
        let latin = filter("GF_Latin_Core");
        app.filters.sel = Sel::Filter(latin);
        assert!(
            app.filtered_cells()
                .iter()
                .any(|cell| cell.name.as_ref() == "rename")
        );
        let missing = app.missing_filter_targets(app.selected_coverage_filter().unwrap());
        assert!(!missing.iter().any(|(name, _)| name == "A"));
        assert!(
            missing
                .iter()
                .any(|(name, value)| name == "B" && *value == Some(0x42))
        );

        let exporting = filter("exporting");
        app.filters.sel = Sel::Filter(exporting);
        assert_eq!(app.filter_present(exporting), 2);
        assert_eq!(app.filtered_cells().len(), app.filter_present(exporting));
        assert!(
            app.filtered_cells()
                .iter()
                .all(|cell| cell.name.as_ref() != "leftbrace")
        );
        assert!(app.selected_coverage_filter().is_none());
        let incompatible = filter("incompatible");
        app.filters.sel = Sel::Filter(incompatible);
        assert!(app.filtered_cells().is_empty());
    }

    #[test]
    fn japanese_hiragana_generation_uses_em_square_advance_and_undoes() {
        use runebender::font::project::{Project, SourceInput};
        use runebender::ui::sidebar::language_groups;

        let mut font = norad::Font::new();
        font.font_info.units_per_em = Some(1000.0.try_into().unwrap());
        let project = Project::from_source(SourceInput::from_font(font, "Kana.ufo".into()))
            .expect("valid source fixture");
        let mut app = Workspace::from_model(model::FontModel::from_project(project)).unwrap();

        let japanese = language_groups()
            .iter()
            .position(|group| group.id == "Jpan")
            .unwrap();
        let hira = &language_groups()[japanese].filters[0];
        assert_eq!(hira.id, "Jpan_Hiragana");
        let selected = HashSet::from(["a-hira".to_owned(), "i-hira".to_owned()]);
        app.generate_missing(hira, Some(&selected));

        let a_hira = app.font.glyphs[app.font.index_of("a-hira").unwrap()].advance;
        assert_eq!(
            a_hira, 1000.0,
            "generated Kana glyphs should use full UPM advance"
        );
        assert_eq!(app.language_filter_count(japanese, 0).0, 2);

        app.undo_active_edit(false);
        assert!(app.font.index_of("a-hira").is_none());
        assert_eq!(app.language_filter_count(japanese, 0).0, 0);
    }

    #[test]
    fn glyph_order_sort_follows_public_glyph_order_with_stable_tail() {
        use runebender::font::project::{Project, SourceInput};

        let mut font = norad::Font::new();
        for (name, cp) in [
            ("A", Some('A')),
            ("B", Some('B')),
            ("C", Some('C')),
            ("extra", None),
        ] {
            let mut glyph = norad::Glyph::new(name);
            if let Some(ch) = cp {
                glyph.codepoints.insert(ch);
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        font.lib.insert(
            "public.glyphOrder".into(),
            plist::Value::Array(vec!["C".into(), "A".into(), "B".into()]),
        );
        let project = Project::from_source(SourceInput::from_font(font, "Order.ufo".into()))
            .expect("valid glyph order fixture");
        let mut app = Workspace::from_model(model::FontModel::from_project(project)).unwrap();

        app.filters.sort = Sort::GlyphOrder;
        let cells = app.filtered_cells();
        let ordered: Vec<&str> = cells.iter().map(|cell| cell.name.as_ref()).collect();
        assert_eq!(ordered, vec!["C", "A", "B", "extra"]);
    }

    #[test]
    fn non_latin_gf_filter_leads_with_primary_script_glyphs() {
        use runebender::font::project::{Project, SourceInput};

        let mut font = norad::Font::new();
        for (name, cp) in [
            ("A", Some('A')),
            ("B", Some('B')),
            ("alef-ar", Some('\u{0627}')),
            ("beh-ar.init", None),
        ] {
            let mut glyph = norad::Glyph::new(name);
            if let Some(ch) = cp {
                glyph.codepoints.insert(ch);
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        let project = Project::from_source(SourceInput::from_font(font, "ArabicOrder.ufo".into()))
            .expect("valid arabic fixture");
        let mut app = Workspace::from_model(model::FontModel::from_project(project)).unwrap();

        let arabic_core = runebender::ui::sidebar::builtin_filters()
            .iter()
            .position(|filter| filter.id == "GF_Arabic_Core")
            .expect("GF_Arabic_Core exists");
        app.filters.sel = Sel::Filter(arabic_core);
        let cells = app.filtered_cells();
        let ordered: Vec<&str> = cells.iter().map(|cell| cell.name.as_ref()).collect();
        assert_eq!(
            ordered,
            vec!["alef-ar", "beh-ar.init", "A", "B"],
            "GF Arabic Core leads with Arabic glyphs ahead of shared ASCII"
        );
    }

    #[test]
    fn specimen_pin_puts_populated_glyphs_and_letters_first() {
        use runebender::font::project::{Project, SourceInput};

        let mut font = norad::Font::new();
        for (name, cp) in [
            ("space", Some(' ')),
            ("exclam", Some('!')),
            ("A", Some('A')),
            ("H", Some('H')),
            ("n", Some('n')),
        ] {
            let mut glyph = norad::Glyph::new(name);
            if let Some(ch) = cp {
                glyph.codepoints.insert(ch);
            }
            if name == "H" || name == "n" {
                glyph.contours.push(norad::Contour::new(
                    vec![
                        norad::ContourPoint::new(
                            0.0,
                            0.0,
                            norad::PointType::Line,
                            false,
                            None,
                            None,
                        ),
                        norad::ContourPoint::new(
                            100.0,
                            0.0,
                            norad::PointType::Line,
                            false,
                            None,
                            None,
                        ),
                        norad::ContourPoint::new(
                            100.0,
                            500.0,
                            norad::PointType::Line,
                            false,
                            None,
                            None,
                        ),
                    ],
                    None,
                ));
            }
            font.default_layer_mut().insert_glyph(glyph);
        }
        let project = Project::from_source(SourceInput::from_font(font, "SpecimenPin.ufo".into()))
            .expect("valid specimen pin fixture");
        let mut app = Workspace::from_model(model::FontModel::from_project(project)).unwrap();

        let mut intake = crate::application::state::workspace::SpecimenIntake::streaming();
        intake.populated_all.insert("H".into());
        intake.populated_all.insert("n".into());
        app.specimen_intake = Some(intake);

        let cells = app.filtered_cells();
        let ordered: Vec<&str> = cells.iter().map(|cell| cell.name.as_ref()).collect();
        assert_eq!(
            ordered,
            vec!["H", "n", "A", "space", "exclam"],
            "populated specimen glyphs come first, followed by unpopulated letters ahead of punctuation"
        );
    }
}
