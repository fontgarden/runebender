// Copyright 2026 the Runebender Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The sidebar's filters and the grid selection.

use crate::application::design;
use crate::application::state::font_model as model;
use crate::application::state::workspace::{FilteredKey, Mode, Sel, Sort, Workspace};
use crate::application::views::modes::glyph_grid::{Cell, CellMetrics};
use runebender::GlyphCategory;
use runebender::outline::glyph_paths::round_units;
use std::sync::Arc;

impl Workspace {
    /// The cells that pass the current search + category filter. The two
    /// toggles beside the search box set the scope (name, unicode, both)
    /// and whether the match is case-sensitive.
    pub(crate) fn filtered_cells(&self) -> Arc<Vec<Cell>> {
        // The common unfiltered view can share the existing immutable cells.
        // This also lets the grid skip comparing an unchanged cell list.
        if self.filters.filter.is_empty()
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
                let name_hit = by_name
                    && match re {
                        Some(re) => re.is_match(&c.name),
                        None if self.filters.search_case => c.name.contains(&q),
                        None => c.name.to_lowercase().contains(&q),
                    };
                if name_hit {
                    return true;
                }
                by_unicode
                    && c.codepoint
                        .map(|cp| format!("{:04x}", cp as u32).contains(unicode_query))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        let mut out = out;
        match self.filters.sort {
            Sort::Name => {}
            Sort::Unicode => {
                out.sort_by_key(|c| c.codepoint.map(|cp| cp as u32).unwrap_or(u32::MAX));
            }
        }
        let out = Arc::new(out);
        *self.filters.filtered.borrow_mut() = Some((key, out.clone()));
        out
    }

    /// Codepoints of a glyph entry (the cache keeps only the first).
    pub(crate) fn entry_codepoints(entry: &model::GlyphEntry) -> Option<u32> {
        entry.codepoint.map(u32::from)
    }

    /// Does the glyph at `index` pass the active sidebar selection?
    pub(crate) fn cell_matches_sel(&self, index: usize) -> bool {
        use runebender::ui::sidebar as sb;
        let entry = &self.font.glyphs[index];
        match self.filters.sel {
            Sel::Category(GlyphCategory::All) => true,
            Sel::Category(cat) => entry.category == cat,
            Sel::Subfilter(cat, sub) => {
                entry.category == cat
                    && sb::glyph_matches_subfilter(
                        &entry.name,
                        Self::entry_codepoints(entry).as_slice(),
                        sub,
                    )
            }
            Sel::LanguageFilter(gi, fi) => sb::language_groups()
                .get(gi)
                .and_then(|g| g.filters.get(fi))
                .map(|f| {
                    sb::glyph_matches_character_filter(
                        &entry.name,
                        Self::entry_codepoints(entry).as_slice(),
                        f,
                    )
                })
                .unwrap_or(false),
            Sel::Language(i) => sb::language_groups()
                .get(i)
                .map(|g| {
                    sb::glyph_matches_language_group(
                        &entry.name,
                        Self::entry_codepoints(entry).as_slice(),
                        g,
                    )
                })
                .unwrap_or(false),
            Sel::Filter(i) => sb::builtin_filters()
                .get(i)
                .and_then(|b| b.glyphset.as_ref())
                .map(|f| {
                    sb::glyph_matches_character_filter(
                        &entry.name,
                        Self::entry_codepoints(entry).as_slice(),
                        f,
                    )
                })
                .unwrap_or(false),
        }
    }

    /// How many glyphs in the font match language group `i`.
    pub(crate) fn language_count(&self, i: usize) -> usize {
        use runebender::ui::sidebar as sb;
        let Some(g) = sb::language_groups().get(i) else {
            return 0;
        };
        self.font.glyph_count(0, (i, 0), || {
            self.font
                .glyphs
                .iter()
                .filter(|e| {
                    sb::glyph_matches_language_group(
                        &e.name,
                        Self::entry_codepoints(e).as_slice(),
                        g,
                    )
                })
                .count()
        })
    }

    /// Present-count for GF-coverage filter `i` (glyphs the font has).
    pub(crate) fn filter_present(&self, i: usize) -> usize {
        use runebender::ui::sidebar as sb;
        let Some(f) = sb::builtin_filters()
            .get(i)
            .and_then(|b| b.glyphset.as_ref())
        else {
            return 0;
        };
        self.font.glyph_count(1, (i, 0), || {
            self.font
                .glyphs
                .iter()
                .filter(|e| {
                    sb::glyph_matches_character_filter(
                        &e.name,
                        Self::entry_codepoints(e).as_slice(),
                        f,
                    )
                })
                .count()
        })
    }

    /// How many glyphs a category's subfilter holds.
    pub(crate) fn subfilter_count(&self, cat: GlyphCategory, sub: &str) -> usize {
        use runebender::ui::sidebar as sb;
        self.font
            .glyphs
            .iter()
            .filter(|e| {
                e.category == cat
                    && sb::glyph_matches_subfilter(
                        &e.name,
                        Self::entry_codepoints(e).as_slice(),
                        sub,
                    )
            })
            .count()
    }

    /// How many glyphs a language group's filter holds, and how many
    /// it expects.
    pub(crate) fn language_filter_count(&self, gi: usize, fi: usize) -> (usize, Option<usize>) {
        use runebender::ui::sidebar as sb;
        let Some(f) = sb::language_groups()
            .get(gi)
            .and_then(|g| g.filters.get(fi))
        else {
            return (0, None);
        };
        let present = self.font.glyph_count(2, (gi, fi), || {
            self.font
                .glyphs
                .iter()
                .filter(|e| {
                    sb::glyph_matches_character_filter(
                        &e.name,
                        Self::entry_codepoints(e).as_slice(),
                        f,
                    )
                })
                .count()
        });
        (present, f.expected_count)
    }

    /// Compile the search as a regular expression, when that is on.
    /// A pattern that does not parse leaves no expression, and the
    /// search matches nothing until it does.
    pub(crate) fn rebuild_search_regex(&mut self) {
        self.filters.search_re = if self.filters.search_regex && !self.filters.filter.is_empty() {
            let pattern = if self.filters.search_case {
                self.filters.filter.clone()
            } else {
                format!("(?i){}", self.filters.filter)
            };
            regex::Regex::new(&pattern).ok()
        } else {
            None
        };
    }

    pub(crate) fn category_count(&self, cat: GlyphCategory) -> usize {
        if cat == GlyphCategory::All {
            self.font.glyphs.len()
        } else {
            self.font
                .glyphs
                .iter()
                .filter(|g| g.category == cat)
                .count()
        }
    }

    pub(crate) fn cell_metrics(&self, cell: f64) -> CellMetrics {
        CellMetrics {
            cell,
            padding: 8.0,
            padding_y: 8.0,
            align_panel_corners: true,
            captions_below: true,
            baseline_offset: Some(self.font.font_info().metrics.resolved().cap_height * 0.5),
            upm: self.font.units_per_em(),
            detail: self.detail,
        }
    }

    /// Metrics for the editor's compact glyph rail.
    pub(crate) fn rail_cell_metrics(&self) -> CellMetrics {
        CellMetrics {
            cell: self.rail_cell_size,
            padding: design::RAIL_GRID_INSET,
            padding_y: design::RAIL_GRID_INSET,
            align_panel_corners: false,
            // A neural item has no code point to recognize it by, so it keeps its name.
            captions_below: self.font.project.is_neural(),
            baseline_offset: None,
            upm: self.font.units_per_em(),
            detail: false,
        }
    }

    /// How many glyphs a coverage filter is still missing.
    pub(crate) fn filter_missing(&self, index: usize) -> usize {
        let filters = runebender::ui::sidebar::builtin_filters();
        let Some(set) = filters.get(index).and_then(|f| f.glyphset.as_ref()) else {
            return 0;
        };
        let expected = set
            .expected_count
            .unwrap_or_else(|| set.glyph_names.len().max(set.targets.len()));
        expected.saturating_sub(self.filter_present(index))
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
        use std::collections::HashSet;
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
        app.multi_selected = Arc::new(std::collections::HashSet::new());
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
        app.filters.filter = "A".into();
        assert!(app.filtered_cells().is_empty());
        app.filters.search_mode = 0;
        assert_eq!(app.filtered_cells().len(), 1);

        app.filters.search_mode = 1;
        app.filters.search_regex = true;
        app.filters.filter = "^A$".into();
        app.rebuild_search_regex();
        assert_eq!(app.filtered_cells().len(), 1);
        app.filters.sel = Sel::Category(GlyphCategory::Other);
        assert!(app.filtered_cells().is_empty());
        app.filters.filter.clear();
        assert!(app.filtered_cells().is_empty());
    }
}
