//! Virtualized result grid shared by table and query tabs: selection, copying,
//! header-click sorting and (for table tabs) inline editing.

use eframe::egui::{self, Align, Key, Layout, RichText, Sense, TextStyle, vec2};
use egui_extras::{Column, TableBuilder};
use rimble_core::edit::{EditBuffer, RowId};
use rimble_core::export::rows_as_tsv;
use rimble_core::result::{Cell, ResultSet};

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
    selected: Option<(RowId, usize)>,
    editing: Option<Editing>,
    widths: Vec<f32>,
    /// Bumped when new data arrives so egui forgets old column widths.
    generation: u64,
}

impl GridState {
    pub fn reset(&mut self) {
        *self = GridState { generation: self.generation + 1, ..Default::default() };
    }

    pub fn select(&mut self, row: RowId, col: usize) {
        self.selected = Some((row, col));
    }

    /// Drops an in-progress cell edit without recording it.
    pub fn cancel_editing(&mut self) {
        self.editing = None;
    }

    pub fn selected_row(&self) -> Option<RowId> {
        self.selected.map(|(r, _)| r)
    }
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
                    let deleted = matches!(row_id, RowId::Existing(r) if view.edits.is_some_and(|e| e.is_deleted(r)));
                    row.col(|ui| {
                        let label = match row_id {
                            RowId::New(_) => "+".to_owned(),
                            RowId::Existing(_) => (view.first_row_number + display_index + 1).to_string(),
                        };
                        ui.label(RichText::new(label).monospace().color(palette(ui).weak));
                    });
                    for col in 0..view.data.columns.len() {
                        let (_, response) = row.col(|ui| {
                            cell_ui(ui, view, state, row_id, col, deleted, &mut actions);
                        });
                        if response.clicked() {
                            state.selected = Some((row_id, col));
                        }
                        if editable && !deleted && response.double_clicked() {
                            start_editing(view, state, row_id, col);
                        }
                        response.context_menu(|ui| {
                            state.selected = Some((row_id, col));
                            context_menu(ui, view, row_id, col, deleted, editable, &mut actions);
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
    }
    if state.selected == Some((row, col)) {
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

fn context_menu(
    ui: &mut egui::Ui,
    view: &GridView<'_>,
    row: RowId,
    col: usize,
    deleted: bool,
    editable: bool,
    actions: &mut Vec<GridAction>,
) {
    if ui.button("値をコピー").clicked() {
        ui.ctx().copy_text(view.value(row, col).cloned().flatten().unwrap_or_default());
        ui.close();
    }
    if ui.button("行をコピー（TSV）").clicked() {
        let cells = view.row_cells(row);
        ui.ctx().copy_text(rows_as_tsv(&view.data.columns, &[&cells], false));
        ui.close();
    }
    if ui.button("列名付きで行をコピー").clicked() {
        let cells = view.row_cells(row);
        ui.ctx().copy_text(rows_as_tsv(&view.data.columns, &[&cells], true));
        ui.close();
    }
    if ui.button("全行をコピー（TSV）").clicked() {
        let rows: Vec<Vec<Cell>> = (0..view.row_count()).map(|i| view.row_cells(view.row_id(i))).collect();
        let refs: Vec<&Vec<Cell>> = rows.iter().collect();
        ui.ctx().copy_text(rows_as_tsv(&view.data.columns, &refs, true));
        ui.close();
    }
    if !editable {
        return;
    }
    ui.separator();
    if !deleted && ui.button("NULLに設定").clicked() {
        actions.push(GridAction::SetCell(row, col, None));
        ui.close();
    }
    match row {
        RowId::Existing(r) if deleted => {
            if ui.button("削除を取り消す").clicked() {
                actions.push(GridAction::RestoreRow(r));
                ui.close();
            }
        }
        _ => {
            if ui.button("行を削除").clicked() {
                actions.push(GridAction::DeleteRow(row));
                ui.close();
            }
        }
    }
}

/// Arrow keys move the selection, Enter edits, Cmd+C copies, Delete marks the row.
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
    if copy {
        ui.ctx().copy_text(view.value(row, col).cloned().flatten().unwrap_or_default());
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
        state.selected = Some((view.row_id(i), c));
    }
    let editable = view.edits.is_some() && view.editable;
    let deleted = matches!(row, RowId::Existing(r) if view.edits.is_some_and(|e| e.is_deleted(r)));
    if editable && enter && !deleted {
        start_editing(view, state, row, col);
    }
    if editable && delete {
        actions.push(GridAction::DeleteRow(row));
    }
}

fn start_editing(view: &GridView<'_>, state: &mut GridState, row: RowId, col: usize) {
    let text = view.value(row, col).cloned().flatten().unwrap_or_default();
    state.selected = Some((row, col));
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
    fn display_text_cuts_lines_and_length() {
        assert_eq!(display_text("abc"), "abc");
        assert_eq!(display_text("a\nb"), "a…");
        let long = "x".repeat(MAX_CELL_CHARS + 5);
        assert_eq!(display_text(&long).chars().count(), MAX_CELL_CHARS + 1);
    }
}
