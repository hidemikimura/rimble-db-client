//! Table tab: browse a table page by page with WHERE / ORDER BY, edit cells and commit.

use std::sync::Arc;

use eframe::egui::{self, Key, Margin, Modifiers, RichText, Sense, vec2};
use rimble_core::db::TableSchema;
use rimble_core::edit::{EditBuffer, RowId};
use rimble_core::result::{QueryOutcome, QueryReport, ResultSet};
use rimble_core::sql::{Dialect, TableRef, order_by_column};
use uuid::Uuid;

use crate::actions::Action;
use crate::grid::{self, GridAction, GridState, GridView};
use crate::icons::{self, Icon, ICON_SIZE};
use crate::theme::palette;

/// Rows per page (LIMIT).
pub const DEFAULT_ROW_LIMIT: usize = 1000;
const MAX_ROW_LIMIT: usize = 1_000_000;

pub struct TableTab {
    pub id: u64,
    pub connection: Uuid,
    pub database: String,
    pub table: TableRef,
    pub schema: Option<TableSchema>,
    pub where_clause: String,
    pub order_by: String,
    /// Rows per page.
    pub limit: usize,
    /// Zero-based page shown.
    pub page: usize,
    /// The last load found rows after this page.
    pub has_next: bool,
    /// Rows the WHERE matches, once counted (counting can be slow, so it is on request).
    pub total: Option<u64>,
    pub counting: bool,
    pub data: Arc<ResultSet>,
    pub edits: EditBuffer,
    pub grid: GridState,
    pub sort: Option<(usize, bool)>,
    pub loading: bool,
    pub status: Option<Result<String, String>>,
}

impl TableTab {
    pub fn new(id: u64, connection: Uuid, database: String, table: TableRef) -> Self {
        Self {
            id,
            connection,
            database,
            table,
            schema: None,
            where_clause: String::new(),
            order_by: String::new(),
            limit: DEFAULT_ROW_LIMIT,
            page: 0,
            has_next: false,
            total: None,
            counting: false,
            data: Arc::default(),
            edits: EditBuffer::default(),
            grid: GridState::default(),
            sort: None,
            loading: false,
            status: None,
        }
    }

    pub fn primary_key(&self) -> &[String] {
        self.schema.as_ref().map_or(&[], |s| s.primary_key.as_slice())
    }

    /// First row of the current page, counted from 0.
    pub fn offset(&self) -> usize {
        self.page.saturating_mul(self.limit)
    }

    /// The last page, once the total is known.
    fn last_page(&self) -> Option<usize> {
        self.total.map(|n| usize::try_from(n.saturating_sub(1)).unwrap_or(usize::MAX) / self.limit.max(1))
    }

    /// Start again from the first page with the total unknown (WHERE or data changed).
    fn restart(&mut self) {
        self.page = 0;
        self.total = None;
    }

    pub fn apply_count(&mut self, result: Result<QueryReport, String>) {
        self.counting = false;
        let count = match result {
            Ok(QueryReport { outcome: QueryOutcome::Rows(rs), .. }) => {
                rs.rows.first().and_then(|r| r.first().cloned().flatten()).and_then(|v| v.parse::<u64>().ok())
            }
            Ok(_) => None,
            Err(e) => {
                self.status = Some(Err(format!("件数を数えられませんでした: {e}")));
                return;
            }
        };
        self.total = count;
    }

    pub fn apply_loaded(&mut self, result: Result<(TableSchema, QueryReport), String>) {
        self.loading = false;
        match result {
            Ok((schema, report)) => {
                let data = match report.outcome {
                    QueryOutcome::Rows(rs) => rs.with_column_types(&schema.columns),
                    QueryOutcome::Affected(_) => ResultSet::default(),
                };
                // One extra row was fetched to see whether a next page exists.
                self.has_next = data.rows.len() > self.limit;
                let data = ResultSet { rows: data.rows.into_iter().take(self.limit).collect(), ..data };
                self.status = Some(Ok(format!("{} ms", report.elapsed.as_millis())));
                self.data = Arc::new(data);
                self.schema = Some(schema);
                self.edits = EditBuffer::default();
                self.grid.reset();
            }
            Err(e) => self.status = Some(Err(e)),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, project: Uuid, dialect: Dialect) -> Vec<Action> {
        let mut actions = Vec::new();
        let reload = Action::LoadTable { project, tab: self.id };
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            self.total = None;
            actions.push(reload.clone());
        }
        self.toolbar(ui, project, dialect, &reload, &mut actions);
        self.filter_bar(ui, &reload, &mut actions);
        ui.add_space(4.0);

        let view = GridView {
            data: &self.data,
            order: None,
            edits: Some(&self.edits),
            editable: !self.loading,
            sort: self.sort,
            key_columns: self.schema.as_ref().map_or(&[], |s| s.primary_key.as_slice()),
            first_row_number: self.offset(),
        };
        for action in grid::show(ui, ("table", self.id), &view, &mut self.grid) {
            self.apply_grid_action(action, dialect, &reload, &mut actions);
        }
        actions
    }

    /// Rows the export dialog writes: the rows picked in the `#` column, or all when none.
    pub fn export_rows(&self) -> Vec<usize> {
        self.grid.selected_loaded_rows(None)
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, project: Uuid, dialect: Dialect, reload: &Action, actions: &mut Vec<Action>) {
        let pal = palette(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let idle = !self.loading;
            if icons::button(ui, Icon::Refresh, "再読み込み（⌘R）", idle).clicked() {
                self.total = None;
                actions.push(reload.clone());
            }
            ui.add_space(4.0);
            let size = ui
                .add(egui::DragValue::new(&mut self.limit).range(1..=MAX_ROW_LIMIT).speed(10).suffix(" 行/ページ"))
                .on_hover_text("1ページの行数（LIMIT）。ドラッグまたはダブルクリックで変更");
            if size.changed() {
                self.page = 0;
            }
            icons::separator(ui);
            self.pager(ui, project, reload, actions);
            icons::separator(ui);

            if icons::button(ui, Icon::Plus, "行を追加", idle).clicked() {
                self.grid.cancel_editing();
                self.edits = self.edits.with_new_row();
                self.grid.select(RowId::New(self.edits.new_row_count() - 1), 0);
            }
            let chosen = self.grid.chosen_rows();
            let tip = if chosen.len() > 1 { format!("{} 行を削除（⌘⌫）", chosen.len()) } else { "行を削除（⌘⌫）".to_owned() };
            if icons::button(ui, Icon::Minus, &tip, idle && !chosen.is_empty()).clicked() {
                self.grid.cancel_editing();
                for action in grid::delete_actions(&chosen) {
                    self.apply_grid_action(action, dialect, reload, actions);
                }
            }
            let pending = self.edits.pending_rows();
            if icons::button(ui, Icon::Undo, "変更を破棄", idle && pending > 0).clicked() {
                self.grid.cancel_editing();
                self.edits = EditBuffer::default();
            }
            let tint = (pending > 0).then_some(pal.accent);
            let commit_tip = if pending > 0 { format!("コミット（{pending} 行）") } else { "コミット".to_owned() };
            if icons::tinted_button(ui, Icon::Submit, &commit_tip, idle && pending > 0, tint).clicked() {
                actions.push(Action::PrepareCommit { project, tab: self.id });
            }
            if pending > 0 {
                ui.label(RichText::new(format!("{pending} 件の変更")).color(pal.accent));
            }
            icons::separator(ui);
            let tip = super::export_tip(self.export_rows().len());
            if icons::button(ui, Icon::Export, &tip, !self.data.columns.is_empty()).clicked() {
                actions.push(Action::OpenExport { project, tab: self.id });
            }
            ui.add_space(8.0);
            if self.loading {
                ui.spinner();
            }
            self.status_label(ui);
        });
    }

    /// ⏮ ◀ 1–300 / 1,234 行 ▶ ⏭. Paging needs no uncommitted edits.
    fn pager(&mut self, ui: &mut egui::Ui, project: Uuid, reload: &Action, actions: &mut Vec<Action>) {
        let pal = palette(ui);
        let idle = !self.loading && self.edits.is_empty();
        let mut go = None;
        if icons::button(ui, Icon::First, "最初のページ", idle && self.page > 0).clicked() {
            go = Some(0);
        }
        if icons::button(ui, Icon::Prev, "前のページ", idle && self.page > 0).clicked() {
            go = Some(self.page - 1);
        }
        let shown = self.data.rows.len();
        let range = if shown == 0 {
            "0 行".to_owned()
        } else {
            format!("{}–{}", grouped(self.offset() as u64 + 1), grouped((self.offset() + shown) as u64))
        };
        ui.label(RichText::new(range).monospace());
        match self.total {
            Some(n) => {
                ui.label(RichText::new(format!("/ {} 行", grouped(n))).color(pal.weak));
            }
            None if self.counting => {
                ui.spinner();
            }
            None => {
                let count = ui.add_enabled(!self.loading, egui::Button::new(RichText::new("/ 件数").color(pal.weak)).frame(false));
                if count.on_hover_text("総件数を数えます（COUNT(*)）。大きなテーブルでは時間がかかります").clicked() {
                    actions.push(Action::CountRows { project, tab: self.id });
                }
            }
        }
        if icons::button(ui, Icon::Next, "次のページ", idle && self.has_next).clicked() {
            go = Some(self.page + 1);
        }
        let last = self.last_page().filter(|&l| l > self.page);
        let last_tip = if self.total.is_some() { "最後のページ" } else { "最後のページ（先に件数を数えてください）" };
        if icons::button(ui, Icon::Last, last_tip, idle && last.is_some()).clicked() {
            go = last;
        }
        if let Some(page) = go {
            self.page = page;
            actions.push(reload.clone());
        }
    }

    fn status_label(&self, ui: &mut egui::Ui) {
        let pal = palette(ui);
        if self.schema.is_some() && self.primary_key().is_empty() {
            ui.label(RichText::new("主キーが無いため追加のみ可").color(pal.weak))
                .on_hover_text("主キーが無いテーブルは、行の更新・削除ができません");
        }
        match &self.status {
            Some(Ok(text)) => {
                ui.label(RichText::new(text).color(pal.weak));
            }
            Some(Err(e)) => {
                let text = RichText::new(e.as_str()).color(pal.error);
                ui.add(egui::Label::new(text).truncate()).on_hover_text(e.as_str());
            }
            None => {}
        }
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui, reload: &Action, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            let w = clause_field(ui, Icon::Filter, "WHERE", &mut self.where_clause, "例: id > 100", half);
            let o = clause_field(ui, Icon::Sort, "ORDER BY", &mut self.order_by, "例: created_at DESC", half);
            let submitted = (w.lost_focus() || o.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
            if submitted && !self.loading {
                self.restart();
                actions.push(reload.clone());
            }
        });
    }

    fn apply_grid_action(&mut self, action: GridAction, dialect: Dialect, reload: &Action, actions: &mut Vec<Action>) {
        match action {
            GridAction::SortBy(_) if !self.edits.is_empty() => {
                self.status = Some(Err("未コミットの変更があります。コミットするか破棄してから並べ替えてください".to_owned()));
            }
            GridAction::SortBy(col) => {
                let (col, descending) = super::next_sort(self.sort, col);
                if let Some(c) = self.data.columns.get(col) {
                    self.order_by = order_by_column(dialect, &c.name, descending);
                    self.sort = Some((col, descending));
                    self.page = 0;
                    actions.push(reload.clone());
                }
            }
            GridAction::SetCell(row, col, value) => self.edits = self.edits.with_cell(&self.data, row, col, value),
            GridAction::DeleteRow(row) => {
                if matches!(row, RowId::New(_)) {
                    // Later added rows move up, so selected ids would point at other rows.
                    self.grid.clear_row_selection();
                }
                self.edits = self.edits.with_row_deleted(row);
            }
            GridAction::RestoreRow(row) => self.edits = self.edits.with_row_restored(row),
        }
    }
}

/// A rounded input with an icon and a keyword label, e.g. "▽ WHERE | id > 100".
/// Enter applies it (handled by the caller).
fn clause_field(ui: &mut egui::Ui, icon: Icon, keyword: &str, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let pal = palette(ui);
    let fill = ui.visuals().text_edit_bg_color();
    let inner = egui::Frame::new()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(Margin { left: 6, right: 6, top: 2, bottom: 2 })
        .show(ui, |ui| {
            ui.set_width(width - 12.0);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ICON_SIZE + 2.0, ICON_SIZE + 4.0), Sense::hover());
                icons::paint(ui.painter(), rect, icon, pal.weak);
                ui.label(RichText::new(keyword).monospace().color(pal.weak));
                // The field is taller than its text, and a plain hint uses the proportional
                // font: center both so they line up with the keyword label.
                let edit = egui::TextEdit::singleline(text)
                    .hint_text(RichText::new(hint).monospace())
                    .code_editor()
                    .align(egui::Align2::LEFT_CENTER)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY);
                ui.add(edit)
            })
            .inner
        });
    inner.inner
}

/// `1234567` → `1,234,567`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab() -> TableTab {
        TableTab::new(1, Uuid::nil(), "db".into(), TableRef::new(None, "t"))
    }

    #[test]
    fn groups_digits_by_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(1234567), "1,234,567");
    }

    #[test]
    fn pages_follow_limit_and_total() {
        let mut t = tab();
        t.limit = 100;
        t.page = 3;
        assert_eq!(t.offset(), 300);
        assert_eq!(t.last_page(), None);
        t.total = Some(250);
        assert_eq!(t.last_page(), Some(2));
        t.total = Some(300);
        assert_eq!(t.last_page(), Some(2));
        t.total = Some(0);
        assert_eq!(t.last_page(), Some(0));
    }

    #[test]
    fn extra_row_marks_a_next_page_and_is_dropped() {
        let mut t = tab();
        t.limit = 2;
        let rows = (0..3).map(|i| vec![Some(i.to_string())]).collect();
        let rs = ResultSet { columns: vec![], rows, truncated: false };
        let report = QueryReport { outcome: QueryOutcome::Rows(rs), elapsed: std::time::Duration::ZERO };
        t.apply_loaded(Ok((TableSchema::default(), report)));
        assert!(t.has_next);
        assert_eq!(t.data.rows.len(), 2);
    }
}
