//! Virtualized result grid shared by table and query tabs: selection, copying,
//! header-click sorting and (for table tabs) inline editing.
//!
//! Clicking a cell selects that cell; clicking a row number in the `#` column
//! selects whole rows (Shift+click for a range, ⌘ or Ctrl+click to add or remove).

mod selection;

use eframe::egui::{self, Align, Key, Layout, RichText, Sense, TextStyle, vec2};
use egui_extras::{Column, TableBuilder};
use rimble_core::edit::{EditBuffer, RowId};
use rimble_core::export::rows_as_tsv;
use rimble_core::result::{Cell, ResultSet};

pub use self::selection::ClickMode;
use self::selection::RowSelection;
use crate::icons::{self, Icon};
use crate::theme::palette;

/// Longest text shown inside a cell; the full value is still copied and edited.
const MAX_CELL_CHARS: usize = 200;
/// Rows sampled to guess column widths.
const WIDTH_SAMPLE_ROWS: usize = 50;
const MIN_COL_WIDTH: f32 = 50.0;
const MAX_COL_WIDTH: f32 = 360.0;

/// Space taken by the column icon in a header.
const HEADER_ICON_WIDTH: f32 = 18.0;
/// Vertical padding added to the text height for grid rows.
const ROW_PADDING: f32 = 9.0;

#[derive(Debug, Clone, PartialEq)]
struct Editing {
    row: RowId,
    col: usize,
    text: String,
    /// Text the editor started with; leaving it unchanged records no edit
    /// (so opening a NULL or DEFAULT cell and clicking away keeps it as is).
    original: String,
    /// Id of the cell's text field, known after its first frame.
    widget: Option<egui::Id>,
}

impl Editing {
    fn finish(&self) -> Option<GridAction> {
        (self.text != self.original).then(|| GridAction::SetCell(self.row, self.col, Some(self.text.clone())))
    }
}

/// Per-grid UI state kept by the owning tab.
#[derive(Debug, Default)]
pub struct GridState {
    /// The cell cursor (arrow keys, editing, copying one value).
    selected: Option<(RowId, usize)>,
    /// Whole rows picked in the `#` column; when not empty, copy and delete act on them.
    rows: RowSelection,
    editing: Option<Editing>,
    widths: Vec<f32>,
    /// Bumped when new data arrives so egui forgets old column widths.
    generation: u64,
}

impl GridState {
    pub fn reset(&mut self) {
        *self = GridState { generation: self.generation + 1, ..Default::default() };
    }

    /// Selects a cell, dropping any whole-row selection.
    pub fn select(&mut self, row: RowId, col: usize) {
        self.selected = Some((row, col));
        self.rows = RowSelection::default();
    }

    /// Drops an in-progress cell edit without recording it.
    pub fn cancel_editing(&mut self) {
        self.editing = None;
    }

    /// Rows that row actions apply to, unordered: the selected rows, else the
    /// row of the selected cell.
    pub fn chosen_rows(&self) -> Vec<RowId> {
        if self.rows.is_empty() { self.selected.map(|(r, _)| r).into_iter().collect() } else { self.rows.rows().to_vec() }
    }

    /// Loaded rows picked in the `#` column, in display order (`order` as in
    /// `GridView::order`). Added rows are left out. Empty when no row is picked.
    pub fn selected_loaded_rows(&self, order: Option<&[usize]>) -> Vec<usize> {
        let position = |r: usize| order.and_then(|o| o.iter().position(|&i| i == r)).unwrap_or(r);
        let mut rows: Vec<usize> =
            self.rows.rows().iter().filter_map(|r| if let RowId::Existing(i) = r { Some(*i) } else { None }).collect();
        rows.sort_by_key(|&r| position(r));
        rows
    }

    /// Forgets the row selection, e.g. after added rows were removed and their ids moved.
    pub fn clear_row_selection(&mut self) {
        self.rows = RowSelection::default();
    }

    /// Rows that row actions (copy, delete) apply to, in display order: the
    /// selected rows, else the row of the selected cell.
    pub fn target_rows(&self, view: &GridView<'_>) -> Vec<RowId> {
        if self.rows.is_empty() {
            self.selected.map(|(r, _)| r).into_iter().collect()
        } else {
            self.rows.in_display_order(|r| view.display_index(r))
        }
    }

    /// Applies a click on `row`'s number. The cell cursor follows to that row.
    fn click_row(&mut self, view: &GridView<'_>, row: RowId, mode: ClickMode) {
        self.rows = self.rows.clicked(row, mode, |r| view.display_index(r), |i| view.row_id(i));
        let col = self.selected.map_or(0, |(_, c)| c);
        self.selected = Some((row, col));
    }

    /// `click_row` for a grid shown in load order (no client-side sort).
    #[cfg(feature = "dev-tools")]
    pub fn click_row_in_load_order(&mut self, row: usize, mode: ClickMode) {
        self.rows = self.rows.clicked(RowId::Existing(row), mode, |r| match r {
            RowId::Existing(i) => i,
            RowId::New(i) => usize::MAX - i,
        }, RowId::Existing);
        let col = self.selected.map_or(0, |(_, c)| c);
        self.selected = Some((RowId::Existing(row), col));
    }

    /// Right-clicking keeps a selection that includes `row`, otherwise selects `row` alone.
    fn context_row(&mut self, view: &GridView<'_>, row: RowId) {
        if !self.rows.contains(row) {
            self.click_row(view, row, ClickMode::Replace);
        }
    }
}

/// Delete actions for `rows`, last first, so removing an added row does not
/// shift the index of the added rows still to delete.
pub fn delete_actions(rows: &[RowId]) -> Vec<GridAction> {
    let mut rows = rows.to_vec();
    rows.sort_unstable_by(|a, b| b.cmp(a));
    rows.into_iter().map(GridAction::DeleteRow).collect()
}

/// What the user asked for this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridAction {
    SortBy(usize),
    SetCell(RowId, usize, Cell),
    DeleteRow(RowId),
    RestoreRow(usize),
}

pub struct GridView<'a> {
    pub data: &'a ResultSet,
    /// Display order of loaded rows (for client-side sorting); `None` = as loaded.
    pub order: Option<&'a [usize]>,
    /// Present for editable table tabs.
    pub edits: Option<&'a EditBuffer>,
    /// False while a load or commit is running, so edits made meanwhile can't be lost.
    pub editable: bool,
    pub sort: Option<(usize, bool)>,
    /// Primary-key columns, marked with a key in the header.
    pub key_columns: &'a [String],
    /// Number shown for the first row minus one (the page offset of a paged table).
    pub first_row_number: usize,
}

impl GridView<'_> {
    fn row_count(&self) -> usize {
        self.data.rows.len() + self.edits.map_or(0, EditBuffer::new_row_count)
    }

    fn row_id(&self, display_index: usize) -> RowId {
        let loaded = self.data.rows.len();
        if display_index < loaded {
            RowId::Existing(self.order.and_then(|o| o.get(display_index).copied()).unwrap_or(display_index))
        } else {
            RowId::New(display_index - loaded)
        }
    }

    fn display_index(&self, row: RowId) -> usize {
        match row {
            RowId::Existing(r) => self.order.and_then(|o| o.iter().position(|&i| i == r)).unwrap_or(r),
            RowId::New(i) => self.data.rows.len() + i,
        }
    }

    /// `None` means "not set" (only for added rows).
    fn value(&self, row: RowId, col: usize) -> Option<&Cell> {
        match self.edits {
            Some(e) => e.value(self.data, row, col),
            None => match row {
                RowId::Existing(r) => self.data.rows.get(r).and_then(|c| c.get(col)),
                RowId::New(_) => None,
            },
        }
    }

    fn row_cells(&self, row: RowId) -> Vec<Cell> {
        (0..self.data.columns.len()).map(|c| self.value(row, c).cloned().flatten()).collect()
    }
}

pub fn show(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, view: &GridView<'_>, state: &mut GridState) -> Vec<GridAction> {
    let mut actions = Vec::new();
    if view.data.columns.is_empty() {
        ui.weak("列がありません");
        return actions;
    }
    if state.widths.len() != view.data.columns.len() {
        state.widths = guess_widths(ui, view.data);
    }
    finish_abandoned_edit(ui, view, state, &mut actions);
    handle_keys(ui, view, state, &mut actions);

    let row_height = ui.text_style_height(&TextStyle::Monospace) + ROW_PADDING;
    let editable = view.edits.is_some() && view.editable;
    let number_width = row_number_width(ui, view.first_row_number + view.row_count());
    let arrow_pressed = ui.input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp));
    let scroll_to = state.selected.filter(|_| arrow_pressed).map(|(row, _)| view.display_index(row));
    let click_mode = ui.input(|i| ClickMode::from_modifiers(&i.modifiers));
    egui::ScrollArea::horizontal().id_salt(("grid-h", &id)).show(ui, |ui| {
        let mut table = TableBuilder::new(ui)
            .id_salt(("grid", &id, state.generation))
            .striped(false)
            .resizable(true)
            .sense(Sense::click())
            .auto_shrink(false)
            .min_scrolled_height(0.0)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(number_width));
        for w in &state.widths {
            table = table.column(Column::initial(*w).at_least(MIN_COL_WIDTH).clip(true));
        }
        if let Some(index) = scroll_to {
            table = table.scroll_to_row(index, None);
        }
        table
            .header(row_height, |mut header| {
                header.col(|ui| {
                    ui.weak("#");
                });
                for i in 0..view.data.columns.len() {
                    header.col(|ui| {
                        if header_cell(ui, view, i) {
                            actions.push(GridAction::SortBy(i));
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(row_height, view.row_count(), |mut row| {
                    let display_index = row.index();
                    let row_id = view.row_id(display_index);
                    let deleted = is_deleted(view, row_id);
                    row.set_selected(state.rows.contains(row_id));
                    let (_, number) = row.col(|ui| {
                        let label = match row_id {
                            RowId::New(_) => "+".to_owned(),
                            RowId::Existing(_) => (view.first_row_number + display_index + 1).to_string(),
                        };
                        ui.label(RichText::new(label).monospace().color(palette(ui).weak));
                    });
                    if number.clicked() {
                        state.click_row(view, row_id, click_mode);
                    }
                    number.context_menu(|ui| {
                        state.context_row(view, row_id);
                        let rows = state.target_rows(view);
                        row_menu(ui, view, &rows, editable, &mut actions);
                    });
                    for col in 0..view.data.columns.len() {
                        let (_, response) = row.col(|ui| {
                            cell_ui(ui, view, state, row_id, col, deleted, &mut actions);
                        });
                        if response.clicked() {
                            state.select(row_id, col);
                        }
                        if editable && !deleted && response.double_clicked() {
                            start_editing(view, state, row_id, col);
                        }
                        response.context_menu(|ui| {
                            if !state.rows.contains(row_id) {
                                state.select(row_id, col);
                            }
                            context_menu(ui, view, state, row_id, col, editable, &mut actions);
                        });
                    }
                });
            });
    });
    actions
}

fn cell_ui(
    ui: &mut egui::Ui,
    view: &GridView<'_>,
    state: &mut GridState,
    row: RowId,
    col: usize,
    deleted: bool,
    actions: &mut Vec<GridAction>,
) {
    let rect = ui.max_rect();
    let pal = palette(ui);
    let modified = view.edits.is_some_and(|e| e.is_modified(row, col));
    let background = if deleted {
        Some(pal.deleted)
    } else if modified {
        Some(pal.modified)
    } else if matches!(row, RowId::New(_)) {
        Some(pal.inserted)
    } else {
        None
    };
    if let Some(color) = background {
        ui.painter().rect_filled(rect, 0.0, color);
        // The row highlight is painted under the cell, so repeat it over the edit colour.
        if let Some(fill) = ui.visuals().table.selected_row_fill.filter(|_| state.rows.contains(row)) {
            ui.painter().rect_filled(rect, 0.0, fill);
        }
    }
    if state.rows.is_empty() && state.selected == Some((row, col)) {
        ui.painter().rect_stroke(rect.shrink(1.0), 0.0, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }

    if let Some(editing) = state.editing.as_mut().filter(|e| e.row == row && e.col == col) {
        let response = ui.add(
            egui::TextEdit::singleline(&mut editing.text).font(TextStyle::Monospace).desired_width(f32::INFINITY).margin(0.0),
        );
        if editing.widget.is_none() {
            response.request_focus();
            editing.widget = Some(response.id);
        }
        if response.lost_focus() {
            let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
            if !cancelled {
                actions.extend(editing.finish());
            }
            state.editing = None;
        }
        return;
    }

    let text = match view.value(row, col) {
        None => RichText::new("<default>").monospace().color(pal.weak),
        Some(None) => RichText::new("<null>").monospace().color(pal.weak),
        Some(Some(v)) => RichText::new(display_text(v)).monospace(),
    };
    let text = if deleted { text.strikethrough() } else { text };
    let numeric = view.data.columns[col].numeric;
    let layout = if numeric { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
    ui.with_layout(layout, |ui| {
        ui.add(egui::Label::new(text).truncate().selectable(false).sense(Sense::empty()));
    });
}

/// Column icon (key for primary-key columns), name and sort arrow. Returns true when clicked.
fn header_cell(ui: &mut egui::Ui, view: &GridView<'_>, i: usize) -> bool {
    let pal = palette(ui);
    let col = &view.data.columns[i];
    let is_key = view.key_columns.iter().any(|k| k == &col.name);
    let (icon_rect, _) = ui.allocate_exact_size(vec2(HEADER_ICON_WIDTH, ui.available_height()), Sense::hover());
    let (icon, color) = if is_key { (Icon::Key, pal.icon_key) } else { (Icon::Column, pal.weak) };
    icons::paint(ui.painter(), icon_rect.shrink(1.5), icon, color);
    let arrow = match view.sort {
        Some((c, false)) if c == i => " ↑",
        Some((c, true)) if c == i => " ↓",
        _ => "",
    };
    let label = RichText::new(format!("{}{arrow}", col.name)).strong();
    let hover = if is_key { format!("{}（主キー）", col.type_name) } else { col.type_name.clone() };
    ui.add(egui::Button::new(label).frame(false)).on_hover_text(hover).clicked()
}

/// Menu for a cell: copy its value, NULL it, then the row actions.
fn context_menu(
    ui: &mut egui::Ui,
    view: &GridView<'_>,
    state: &GridState,
    row: RowId,
    col: usize,
    editable: bool,
    actions: &mut Vec<GridAction>,
) {
    if ui.button("値をコピー").clicked() {
        ui.ctx().copy_text(view.value(row, col).cloned().flatten().unwrap_or_default());
        ui.close();
    }
    if editable && !is_deleted(view, row) && ui.button("NULLに設定").clicked() {
        actions.push(GridAction::SetCell(row, col, None));
        ui.close();
    }
    ui.separator();
    row_menu(ui, view, &state.target_rows(view), editable, actions);
}

/// Copy, delete and restore for the selected rows (or the clicked row).
fn row_menu(ui: &mut egui::Ui, view: &GridView<'_>, rows: &[RowId], editable: bool, actions: &mut Vec<GridAction>) {
    let count = if rows.len() > 1 { format!("{} 行を", rows.len()) } else { "行を".to_owned() };
    if ui.button(format!("{count}コピー（TSV）")).clicked() {
        ui.ctx().copy_text(rows_tsv(view, rows, false));
        ui.close();
    }
    if ui.button(format!("列名付きで{count}コピー")).clicked() {
        ui.ctx().copy_text(rows_tsv(view, rows, true));
        ui.close();
    }
    if ui.button("全行をコピー（TSV）").clicked() {
        let all: Vec<RowId> = (0..view.row_count()).map(|i| view.row_id(i)).collect();
        ui.ctx().copy_text(rows_tsv(view, &all, true));
        ui.close();
    }
    if !editable {
        return;
    }
    let (deleted, live): (Vec<RowId>, Vec<RowId>) = rows.iter().partition(|&&r| is_deleted(view, r));
    if !live.is_empty() || !deleted.is_empty() {
        ui.separator();
    }
    if !deleted.is_empty() && ui.button("削除を取り消す").clicked() {
        actions.extend(deleted.iter().filter_map(|r| match r {
            RowId::Existing(i) => Some(GridAction::RestoreRow(*i)),
            RowId::New(_) => None,
        }));
        ui.close();
    }
    if !live.is_empty() && ui.button(format!("{count}削除")).clicked() {
        actions.extend(delete_actions(&live));
        ui.close();
    }
}

fn rows_tsv(view: &GridView<'_>, rows: &[RowId], with_header: bool) -> String {
    let cells: Vec<Vec<Cell>> = rows.iter().map(|&r| view.row_cells(r)).collect();
    let refs: Vec<&Vec<Cell>> = cells.iter().collect();
    rows_as_tsv(&view.data.columns, &refs, with_header)
}

fn is_deleted(view: &GridView<'_>, row: RowId) -> bool {
    matches!(row, RowId::Existing(r) if view.edits.is_some_and(|e| e.is_deleted(r)))
}

/// Arrow keys move the cell cursor (leaving row selection), Enter edits, Cmd+C copies
/// the cell or the selected rows, Cmd+Backspace marks the rows deleted.
fn handle_keys(ui: &egui::Ui, view: &GridView<'_>, state: &mut GridState, actions: &mut Vec<GridAction>) {
    let Some((row, col)) = state.selected else { return };
    let text_has_focus = ui.ctx().memory(|m| m.focused().is_some());
    if text_has_focus || state.editing.is_some() {
        return;
    }
    let (copy, up, down, left, right, enter, delete) = ui.input(|i| {
        (
            i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::ArrowLeft),
            i.key_pressed(Key::ArrowRight),
            i.key_pressed(Key::Enter),
            i.modifiers.command && i.key_pressed(Key::Backspace),
        )
    });
    if copy && state.rows.is_empty() {
        ui.ctx().copy_text(view.value(row, col).cloned().flatten().unwrap_or_default());
    } else if copy {
        ui.ctx().copy_text(rows_tsv(view, &state.target_rows(view), false));
    }
    let index = view.display_index(row);
    let last_row = view.row_count().saturating_sub(1);
    let last_col = view.data.columns.len().saturating_sub(1);
    let moved = match (up, down, left, right) {
        (true, ..) => Some((index.saturating_sub(1), col)),
        (_, true, ..) => Some(((index + 1).min(last_row), col)),
        (_, _, true, _) => Some((index, col.saturating_sub(1))),
        (.., true) => Some((index, (col + 1).min(last_col))),
        _ => None,
    };
    if let Some((i, c)) = moved {
        state.select(view.row_id(i), c);
    }
    let editable = view.edits.is_some() && view.editable;
    if editable && enter && !is_deleted(view, row) {
        start_editing(view, state, row, col);
    }
    if editable && delete {
        let live: Vec<RowId> = state.target_rows(view).into_iter().filter(|&r| !is_deleted(view, r)).collect();
        actions.extend(delete_actions(&live));
    }
}

fn start_editing(view: &GridView<'_>, state: &mut GridState, row: RowId, col: usize) {
    let text = view.value(row, col).cloned().flatten().unwrap_or_default();
    state.select(row, col);
    state.editing = Some(Editing { row, col, original: text.clone(), text, widget: None });
}

/// The cell editor can lose focus without seeing it (scrolled out of view, tab
/// switched). Record what was typed and leave edit mode in that case.
fn finish_abandoned_edit(ui: &egui::Ui, view: &GridView<'_>, state: &mut GridState, actions: &mut Vec<GridAction>) {
    let Some(editing) = &state.editing else { return };
    let Some(widget) = editing.widget else { return };
    if ui.ctx().memory(|m| m.has_focus(widget)) {
        return;
    }
    if ui.input(|i| i.key_pressed(Key::Escape)) || !view.editable {
        state.editing = None;
        return;
    }
    actions.extend(editing.finish());
    state.editing = None;
}

/// First line only, cut to `MAX_CELL_CHARS`.
fn display_text(value: &str) -> String {
    let first_line = value.lines().next().unwrap_or("");
    let multi_line = first_line.len() < value.len();
    let mut shown: String = first_line.chars().take(MAX_CELL_CHARS).collect();
    if multi_line || shown.len() < first_line.len() {
        shown.push('…');
    }
    shown
}

fn guess_widths(ui: &egui::Ui, data: &ResultSet) -> Vec<f32> {
    let char_width = ui.text_style_height(&TextStyle::Monospace) * 0.62;
    data.columns
        .iter()
        .enumerate()
        .map(|(i, col)| {
            let longest_value = data
                .rows
                .iter()
                .take(WIDTH_SAMPLE_ROWS)
                .map(|r| r.get(i).and_then(|c| c.as_deref()).map_or(4, |v| v.chars().count().min(MAX_CELL_CHARS)))
                .max()
                .unwrap_or(0);
            let chars = longest_value.max(col.name.chars().count() + 3);
            (chars as f32 * char_width + 16.0 + HEADER_ICON_WIDTH).clamp(MIN_COL_WIDTH, MAX_COL_WIDTH)
        })
        .collect()
}

fn row_number_width(ui: &egui::Ui, rows: usize) -> f32 {
    let digits = rows.max(1).to_string().len().max(2);
    digits as f32 * ui.text_style_height(&TextStyle::Monospace) * 0.62 + 12.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_loaded_rows_follow_the_shown_order_and_skip_added_rows() {
        let id = |r: RowId| match r {
            RowId::Existing(i) => i,
            RowId::New(i) => 100 + i,
        };
        let rows = [RowId::Existing(1), RowId::New(0), RowId::Existing(3)]
            .into_iter()
            .fold(RowSelection::default(), |s, r| s.clicked(r, ClickMode::Toggle, id, RowId::Existing));
        let state = GridState { rows, ..Default::default() };
        assert_eq!(state.selected_loaded_rows(None), [1, 3]);
        assert_eq!(state.selected_loaded_rows(Some(&[3, 2, 1, 0])), [3, 1]);
        assert!(GridState::default().selected_loaded_rows(None).is_empty());
    }

    #[test]
    fn delete_actions_remove_added_rows_last_first() {
        let actions = delete_actions(&[RowId::New(0), RowId::Existing(4), RowId::New(2)]);
        assert_eq!(
            actions,
            [GridAction::DeleteRow(RowId::New(2)), GridAction::DeleteRow(RowId::New(0)), GridAction::DeleteRow(RowId::Existing(4))]
        );
    }

    #[test]
    fn display_text_cuts_lines_and_length() {
        assert_eq!(display_text("abc"), "abc");
        assert_eq!(display_text("a\nb"), "a…");
        let long = "x".repeat(MAX_CELL_CHARS + 5);
        assert_eq!(display_text(&long).chars().count(), MAX_CELL_CHARS + 1);
    }
}
