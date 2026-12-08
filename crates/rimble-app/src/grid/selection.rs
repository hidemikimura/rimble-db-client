//! Whole-row selection made by clicking the grid's `#` column.
//!
//! Rows are kept as `RowId`s so the selection survives client-side sorting; the
//! anchor is the row a Shift+click range starts from.

use rimble_core::edit::RowId;

/// How a click on a row number changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickMode {
    /// Plain click: only this row.
    Replace,
    /// ⌘ or Ctrl+click: add or remove this row.
    Toggle,
    /// Shift+click: every row from the anchor to this one.
    Extend,
}

impl ClickMode {
    pub fn from_modifiers(m: &eframe::egui::Modifiers) -> Self {
        if m.shift {
            Self::Extend
        } else if m.command || m.ctrl {
            Self::Toggle
        } else {
            Self::Replace
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowSelection {
    rows: Vec<RowId>,
    anchor: Option<RowId>,
}

impl RowSelection {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The selected rows, in the order they were picked.
    pub fn rows(&self) -> &[RowId] {
        &self.rows
    }

    pub fn contains(&self, row: RowId) -> bool {
        self.rows.contains(&row)
    }

    /// The selected rows in display order. `display_index` maps a row to its position.
    pub fn in_display_order(&self, display_index: impl Fn(RowId) -> usize) -> Vec<RowId> {
        let mut rows = self.rows.clone();
        rows.sort_by_key(|&r| display_index(r));
        rows
    }

    /// The selection after clicking `row`'s number. `display_index` and `row_at`
    /// convert between rows and their positions in the grid.
    pub fn clicked(
        &self,
        row: RowId,
        mode: ClickMode,
        display_index: impl Fn(RowId) -> usize,
        row_at: impl Fn(usize) -> RowId,
    ) -> Self {
        match mode {
            ClickMode::Replace => Self { rows: vec![row], anchor: Some(row) },
            ClickMode::Toggle if self.contains(row) => {
                Self { rows: self.rows.iter().copied().filter(|&r| r != row).collect(), anchor: Some(row) }
            }
            ClickMode::Toggle => Self { rows: self.rows.iter().copied().chain([row]).collect(), anchor: Some(row) },
            ClickMode::Extend => {
                let anchor = self.anchor.unwrap_or(row);
                let (a, b) = (display_index(anchor), display_index(row));
                Self { rows: (a.min(b)..=a.max(b)).map(row_at).collect(), anchor: Some(anchor) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(indices: &[usize]) -> Vec<RowId> {
        indices.iter().map(|&i| RowId::Existing(i)).collect()
    }

    /// Rows shown in reverse order (as if sorted descending), 10 rows.
    fn reversed(row: RowId) -> usize {
        match row {
            RowId::Existing(r) => 9 - r,
            RowId::New(i) => 10 + i,
        }
    }

    fn reversed_at(i: usize) -> RowId {
        RowId::Existing(9 - i)
    }

    fn click(s: &RowSelection, row: usize, mode: ClickMode) -> RowSelection {
        s.clicked(RowId::Existing(row), mode, reversed, reversed_at)
    }

    #[test]
    fn plain_click_selects_only_that_row() {
        let s = click(&RowSelection::default(), 3, ClickMode::Replace);
        let s = click(&s, 5, ClickMode::Replace);
        assert_eq!(s.in_display_order(reversed), rows(&[5]));
    }

    #[test]
    fn toggle_adds_and_removes_rows() {
        let s = click(&RowSelection::default(), 3, ClickMode::Replace);
        let s = click(&s, 5, ClickMode::Toggle);
        assert_eq!(s.in_display_order(reversed), rows(&[5, 3]));
        let s = click(&s, 3, ClickMode::Toggle);
        assert_eq!(s.in_display_order(reversed), rows(&[5]));
    }

    #[test]
    fn shift_click_selects_the_displayed_range_from_the_anchor() {
        let s = click(&RowSelection::default(), 7, ClickMode::Replace);
        let s = click(&s, 4, ClickMode::Extend);
        assert_eq!(s.in_display_order(reversed), rows(&[7, 6, 5, 4]));
        // The anchor stays, so a second Shift+click re-ranges from row 7.
        let s = click(&s, 8, ClickMode::Extend);
        assert_eq!(s.in_display_order(reversed), rows(&[8, 7]));
    }

    #[test]
    fn shift_click_without_anchor_selects_the_row() {
        let s = click(&RowSelection::default(), 2, ClickMode::Extend);
        assert_eq!(s.in_display_order(reversed), rows(&[2]));
    }

    #[test]
    fn modifiers_choose_the_mode() {
        use eframe::egui::Modifiers;
        assert_eq!(ClickMode::from_modifiers(&Modifiers::NONE), ClickMode::Replace);
        assert_eq!(ClickMode::from_modifiers(&Modifiers::SHIFT), ClickMode::Extend);
        assert_eq!(ClickMode::from_modifiers(&Modifiers::COMMAND), ClickMode::Toggle);
        assert_eq!(ClickMode::from_modifiers(&Modifiers::CTRL), ClickMode::Toggle);
    }
}
