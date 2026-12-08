//! Query tab: SQL editor on top, results below.

use std::ops::Range;
use std::sync::Arc;

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{self, Align2, Key, Margin, Modifiers, RichText, Sense, TextStyle, vec2};
use rimble_core::completion::{self, Catalog};
use rimble_core::history::QueryHistory;
use rimble_core::result::{QueryOutcome, QueryReport, ResultSet};
use rimble_core::sql::Dialect;
use rimble_core::sql_format::format_sql;
use uuid::Uuid;

use crate::actions::Action;
use crate::backend::SessionKey;
use crate::grid::{self, GridAction, GridState, GridView};
use crate::icons::{self, Icon, ICON_SIZE};
use crate::state::Loadable;
use crate::theme::palette;

use super::query_completion::{self, Command, Popup};
use super::query_history::{self, ListState, Pick};

/// Most rows kept from one query; the rest are read and discarded.
pub const QUERY_MAX_ROWS: usize = 10_000;
const EDITOR_DEFAULT_HEIGHT: f32 = 240.0;
/// Space around line numbers in the editor gutter.
const GUTTER_PADDING: f32 = 18.0;

pub struct QueryTab {
    pub id: u64,
    pub connection: Uuid,
    pub database: Option<String>,
    pub title: String,
    pub sql: String,
    pub result: Option<Arc<ResultSet>>,
    order: Option<Vec<usize>>,
    sort: Option<(usize, bool)>,
    pub status: Option<Result<String, String>>,
    pub running: bool,
    pub grid: GridState,
    /// Character range selected in the editor during the last frame.
    selection: Option<Range<usize>>,
    /// Tables and columns offered by completion.
    pub catalog: Loadable<Arc<Catalog>>,
    popup: Option<Popup>,
    /// Last cursor position in the editor (character index), kept while the
    /// history list has the focus, so a pasted entry lands where the cursor was.
    last_cursor: Option<usize>,
    pub history_open: bool,
    history_list: ListState,
}

impl QueryTab {
    pub fn new(id: u64, connection: Uuid, database: Option<String>, title: String) -> Self {
        Self {
            id,
            connection,
            database,
            title,
            sql: String::new(),
            result: None,
            order: None,
            sort: None,
            status: None,
            running: false,
            grid: GridState::default(),
            selection: None,
            catalog: Loadable::Idle,
            popup: None,
            last_cursor: None,
            history_open: false,
            history_list: ListState::default(),
        }
    }

    fn editor_id(&self) -> egui::Id {
        egui::Id::unique(("query-editor-text", self.id))
    }

    /// Each query tab has its own session, so session state (SET, BEGIN) stays private to it.
    /// Rows the export dialog writes: the rows picked in the `#` column (in the
    /// shown order), or all when none.
    pub fn export_rows(&self) -> Vec<usize> {
        self.grid.selected_loaded_rows(self.order.as_deref())
    }

    pub fn session_key(&self) -> SessionKey {
        SessionKey { connection: self.connection, database: self.database.clone(), owner: Some(self.id) }
    }

    pub fn apply_result(&mut self, result: Result<QueryReport, String>) {
        self.running = false;
        match result {
            Ok(report) => {
                let ms = report.elapsed.as_millis();
                match report.outcome {
                    QueryOutcome::Rows(rs) => {
                        let note = if rs.truncated { format!("（先頭{QUERY_MAX_ROWS}行のみ表示）") } else { String::new() };
                        self.status = Some(Ok(format!("{}行{note}  ({ms} ms)", rs.rows.len())));
                        self.result = Some(Arc::new(rs));
                    }
                    QueryOutcome::Affected(n) => {
                        self.status = Some(Ok(format!("{n}行に影響しました  ({ms} ms)")));
                        self.result = None;
                        // DDL may have changed tables: reload what completion offers.
                        self.catalog = Loadable::Idle;
                    }
                }
                self.order = None;
                self.sort = None;
                self.grid.reset();
            }
            Err(e) => self.status = Some(Err(e)),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, project: Uuid, dialect: Dialect, databases: &[String], history: &QueryHistory) -> Vec<Action> {
        let mut actions = Vec::new();
        if matches!(self.catalog, Loadable::Idle) {
            self.catalog = Loadable::Loading;
            actions.push(Action::LoadCatalog { project, tab: self.id });
        }
        let run_shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let mut run = run_shortcut;
        if ui.input_mut(|i| i.consume_key(Modifiers::ALT | Modifiers::COMMAND, Key::L)) {
            self.format(ui.ctx(), dialect);
        }
        let editor_frame = egui::Frame::new().inner_margin(Margin { left: 0, right: 0, top: 0, bottom: 6 });
        egui::Panel::top(("query-editor", self.id))
            .resizable(true)
            .default_size(EDITOR_DEFAULT_HEIGHT)
            .frame(editor_frame)
            .show(ui, |ui| {
                run |= self.toolbar(ui, project, dialect, databases, history, &mut actions);
                self.editor(ui, dialect);
            });
        if run && !self.running {
            let sql = selected_text(&self.sql, self.selection.clone()).trim().to_owned();
            if !sql.is_empty() {
                actions.push(Action::RunQuery { project, tab: self.id, sql });
            }
        }
        self.results(ui, project, &mut actions);
        actions
    }

    /// Returns true when Run was clicked.
    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        project: Uuid,
        dialect: Dialect,
        databases: &[String],
        history: &QueryHistory,
        actions: &mut Vec<Action>,
    ) -> bool {
        let pal = palette(ui);
        let mut run = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let idle = !self.running;
            run = icons::tinted_button(ui, Icon::Play, "実行（⌘↩、選択中ならその部分だけ）", idle, Some(pal.success)).clicked();
            if icons::tinted_button(ui, Icon::Stop, "停止", self.running, Some(pal.error)).clicked() {
                actions.push(Action::CancelQuery { project, tab: self.id });
            }
            let can_format = !self.sql.trim().is_empty();
            if icons::button(ui, Icon::Format, "SQL を整形（⌥⌘L、選択中ならその部分だけ）", can_format).clicked() {
                self.format(ui.ctx(), dialect);
            }
            self.history_button(ui, history, actions);
            if self.running {
                ui.add_space(6.0);
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.database_picker(ui, project, databases, actions);
                if let Loadable::Failed(e) = &self.catalog {
                    ui.label(RichText::new("補完の読み込みに失敗").color(pal.weak)).on_hover_text(e.as_str());
                }
            });
        });
        run
    }

    /// The 実行履歴 button and its list.
    fn history_button(&mut self, ui: &mut egui::Ui, history: &QueryHistory, actions: &mut Vec<Action>) {
        let button = icons::button(ui, Icon::History, "実行履歴（クリックでエディタに貼り付け）", true);
        if button.clicked() {
            self.history_open = !self.history_open;
            self.history_list.opened();
        }
        let mut pick = None;
        egui::Popup::from_response(&button)
            .id(egui::Id::unique(("query-history", self.id)))
            .open_bool(&mut self.history_open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(query_history::POPUP_WIDTH)
            .show(|ui| pick = query_history::list(ui, &mut self.history_list, history, self.connection));
        match pick {
            Some(Pick::Insert(sql)) => self.paste(ui.ctx(), &sql, false),
            Some(Pick::Replace(sql)) => self.paste(ui.ctx(), &sql, true),
            Some(Pick::Delete(id)) => actions.push(Action::DeleteHistoryEntry(id)),
            Some(Pick::ClearAll) => {
                self.history_open = false;
                actions.push(Action::ConfirmClearHistory);
            }
            None => {}
        }
    }

    /// Puts history SQL into the editor: over the selection or at the last
    /// cursor position, or in place of everything. Closes the list.
    pub fn paste(&mut self, ctx: &egui::Context, sql: &str, replace_all: bool) {
        self.history_open = false;
        self.popup = None;
        let total = self.sql.chars().count();
        let range = if replace_all {
            0..total
        } else {
            self.selection.clone().unwrap_or_else(|| {
                let at = self.last_cursor.unwrap_or(total).min(total);
                at..at
            })
        };
        // Pasting after existing text on the same line starts a new line.
        let needs_newline = !replace_all
            && range.start > 0
            && range.start == total
            && !self.sql.ends_with('\n');
        let text = if needs_newline { format!("\n{sql}") } else { sql.to_owned() };
        let (start, end) = (char_to_byte(&self.sql, range.start), char_to_byte(&self.sql, range.end));
        self.sql.replace_range(start..end, &text);
        self.selection = None;
        let cursor = range.start + text.chars().count();
        self.last_cursor = Some(cursor);
        self.set_cursor(ctx, cursor);
        ctx.memory_mut(|m| m.request_focus(self.editor_id()));
    }

    fn database_picker(&self, ui: &mut egui::Ui, project: Uuid, databases: &[String], actions: &mut Vec<Action>) {
        let pal = palette(ui);
        let current = self.database.clone().unwrap_or_else(|| "（既定のDB）".to_owned());
        egui::ComboBox::from_id_salt(("query-db", self.id)).selected_text(current).show_ui(ui, |ui| {
            for db in databases {
                if ui.selectable_label(self.database.as_deref() == Some(db), db).clicked() && self.database.as_deref() != Some(db) {
                    actions.push(Action::SetQueryDatabase { project, tab: self.id, database: Some(db.clone()) });
                }
            }
            if databases.is_empty() {
                ui.weak("左のツリーで接続を開くと選べます");
            }
        });
        let (rect, _) = ui.allocate_exact_size(vec2(ICON_SIZE + 4.0, ICON_SIZE + 4.0), Sense::hover());
        icons::paint(ui.painter(), rect, Icon::Database, pal.icon_db);
    }

    fn editor(&mut self, ui: &mut egui::Ui, dialect: Dialect) {
        let pal = palette(ui);
        let id = self.editor_id();
        let focused = ui.memory(|m| m.has_focus(id));
        let explicit = focused && query_completion::explicit_trigger(ui);
        if focused && let Some(popup) = self.popup.as_mut() {
            match query_completion::handle_keys(ui, popup) {
                Some(Command::Accept) => self.accept_completion(ui.ctx()),
                Some(Command::Close) => self.popup = None,
                None => {}
            }
        }
        let len_before = self.sql.len();
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap_width: f32| {
            // No wrapping, so every visual row is one source line for the gutter.
            let job = crate::sql_highlight::highlight(ui, text.as_str(), f32::INFINITY);
            ui.fonts_mut(|f| f.layout_job(job))
        };
        let font = TextStyle::Monospace.resolve(ui.style());
        let digits = self.sql.lines().count().max(1).to_string().len().max(2);
        let gutter = digits as f32 * font.size * 0.62 + GUTTER_PADDING;
        egui::Frame::new().fill(ui.visuals().text_edit_bg_color()).corner_radius(6).show(ui, |ui| {
            egui::ScrollArea::both().id_salt(("query-editor-scroll", self.id)).auto_shrink(false).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let gutter_left = ui.cursor().left();
                    ui.add_space(gutter);
                    let output = egui::TextEdit::multiline(&mut self.sql)
                        .id(id)
                        .code_editor()
                        .event_filter(editor_event_filter(self.popup.is_some()))
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .desired_rows(10)
                        .hint_text("SQLを入力して ⌘↩ で実行")
                        .layouter(&mut layouter)
                        .show(ui);
                    paint_line_numbers(ui, &output, gutter_left, gutter, font, pal.weak);
                    self.selection = output.cursor_range.filter(|r| !r.is_empty()).map(|r| {
                        let range = r.as_sorted_char_range();
                        range.start.0..range.end.0
                    });
                    if let Some(r) = output.cursor_range {
                        self.last_cursor = Some(r.primary.index.0);
                    }
                    let cursor = output.cursor_range.filter(|r| r.is_empty()).map(|r| r.primary.index.0);
                    let typed = output.response.changed() && self.sql.len() > len_before;
                    self.update_popup(cursor, typed, explicit, output.response.changed(), dialect);
                    self.show_popup(ui, &output, id);
                });
            });
        });
    }

    /// Opens, refreshes or closes the completion list after an editor frame.
    fn update_popup(&mut self, cursor: Option<usize>, typed: bool, explicit: bool, changed: bool, dialect: Dialect) {
        let Some(cursor) = cursor else {
            self.popup = None;
            return;
        };
        let after_trigger_char = cursor > 0
            && self.sql.chars().nth(cursor - 1).is_some_and(|c| c == '.' || c.is_alphanumeric() || c == '_');
        if explicit || (changed && (self.popup.is_some() || (typed && after_trigger_char))) {
            self.popup = self.complete(cursor, explicit, dialect);
        } else if self.popup.as_ref().is_some_and(|p| p.cursor != cursor) {
            self.popup = None;
        }
    }

    fn complete(&self, cursor: usize, explicit: bool, dialect: Dialect) -> Option<Popup> {
        let empty = Catalog::default();
        let catalog = match &self.catalog {
            Loadable::Ready(c) => c.as_ref(),
            _ => &empty,
        };
        completion::complete(&self.sql, cursor, catalog, dialect, explicit).map(|c| Popup::new(c, cursor))
    }

    fn show_popup(&mut self, ui: &egui::Ui, output: &egui::text_edit::TextEditOutput, id: egui::Id) {
        let Some(popup) = self.popup.as_mut() else { return };
        let anchor = output.galley.pos_from_cursor(CCursor::new(popup.completion.replace.start));
        let at = output.galley_pos + anchor.left_bottom().to_vec2() + vec2(-4.0, 2.0);
        let (clicked, hovered) = query_completion::show(ui.ctx(), id.with("completion"), at, popup);
        if let Some(index) = clicked {
            popup.selected = index;
            self.accept_completion(ui.ctx());
            ui.memory_mut(|m| m.request_focus(id));
        } else if !ui.memory(|m| m.has_focus(id)) && !hovered {
            self.popup = None;
        }
    }

    /// Replaces the typed word with the selected candidate.
    pub fn accept_completion(&mut self, ctx: &egui::Context) {
        let Some(popup) = self.popup.take() else { return };
        let Some(candidate) = popup.candidate() else { return };
        let range = popup.completion.replace.clone();
        let (start, end) = (char_to_byte(&self.sql, range.start), char_to_byte(&self.sql, range.end));
        self.sql.replace_range(start..end, &candidate.insert);
        self.set_cursor(ctx, range.start + candidate.insert.chars().count());
    }

    /// Formats the selection, or the whole text when nothing is selected.
    pub fn format(&mut self, ctx: &egui::Context, dialect: Dialect) {
        let range = self.selection.clone().unwrap_or(0..self.sql.chars().count());
        let (start, end) = (char_to_byte(&self.sql, range.start), char_to_byte(&self.sql, range.end));
        let formatted = format_sql(dialect, &self.sql[start..end]);
        if formatted.is_empty() || formatted == self.sql[start..end] {
            return;
        }
        self.sql.replace_range(start..end, &formatted);
        self.popup = None;
        self.selection = None;
        self.set_cursor(ctx, range.start + formatted.chars().count());
    }

    fn set_cursor(&self, ctx: &egui::Context, char_index: usize) {
        let id = self.editor_id();
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(char_index))));
        state.store(ctx, id);
    }

    /// For the development script driver: completes at the end of the text.
    #[cfg(feature = "dev-tools")]
    pub fn complete_at_end(&mut self, ctx: &egui::Context, dialect: Dialect) {
        let cursor = self.sql.chars().count();
        self.set_cursor(ctx, cursor);
        ctx.memory_mut(|m| m.request_focus(self.editor_id()));
        self.popup = self.complete(cursor, true, dialect);
    }

    fn results(&mut self, ui: &mut egui::Ui, project: Uuid, actions: &mut Vec<Action>) {
        let pal = palette(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.label(RichText::new("結果").strong());
            ui.add_space(8.0);
            match &self.status {
                Some(Ok(text)) => {
                    ui.label(RichText::new(text).color(pal.weak));
                }
                Some(Err(e)) => {
                    ui.add(egui::Label::new(RichText::new(e.as_str()).color(pal.error)).truncate()).on_hover_text(e.as_str());
                }
                None => {
                    ui.label(RichText::new("⌘↩ で実行すると結果がここに表示されます").color(pal.weak));
                }
            }
            if self.result.as_ref().is_some_and(|r| !r.columns.is_empty()) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tip = super::export_tip(self.export_rows().len());
                    if icons::button(ui, Icon::Export, &tip, true).clicked() {
                        actions.push(Action::OpenExport { project, tab: self.id });
                    }
                });
            }
        });
        ui.add_space(2.0);
        let Some(data) = self.result.clone() else { return };
        let view =
            GridView { data: &data, order: self.order.as_deref(), edits: None, editable: false, sort: self.sort, key_columns: &[], first_row_number: 0 };
        for action in grid::show(ui, ("query", self.id), &view, &mut self.grid) {
            if let GridAction::SortBy(col) = action {
                let (col, descending) = super::next_sort(self.sort, col);
                self.order = Some(super::sorted_order(&data, col, descending));
                self.sort = Some((col, descending));
            }
        }
    }
}

/// Right-aligned line numbers left of the editor, one per source line.
/// Keys the editor keeps instead of letting egui move focus. Esc normally
/// leaves the editor; while the completion list is open it only closes the list
/// (egui drops focus on Esc before any widget sees the key, so the filter must say so).
fn editor_event_filter(completion_open: bool) -> egui::EventFilter {
    egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: completion_open }
}

fn paint_line_numbers(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    left: f32,
    width: f32,
    font: egui::FontId,
    color: egui::Color32,
) {
    let painter = ui.painter();
    let right = left + width - GUTTER_PADDING / 2.0;
    let mut line = 1;
    let mut starts_line = true;
    for row in &output.galley.rows {
        if starts_line {
            let rect = row.rect().translate(output.galley_pos.to_vec2());
            painter.text(egui::pos2(right, rect.center().y), Align2::RIGHT_CENTER, line.to_string(), font.clone(), color);
            line += 1;
        }
        starts_line = row.ends_with_newline;
    }
}

/// Byte offset of character `char_index` (the end when past it).
fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices().nth(char_index).map_or(text.len(), |(b, _)| b)
}

/// The selected part of `sql` (character range), or all of it.
fn selected_text(sql: &str, selection: Option<Range<usize>>) -> &str {
    let Some(range) = selection else { return sql };
    let (start, end) = (char_to_byte(sql, range.start), char_to_byte(sql, range.end));
    if start < end { &sql[start..end] } else { sql }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab_with(sql: &str) -> QueryTab {
        let mut tab = QueryTab::new(1, Uuid::new_v4(), None, "q".into());
        tab.sql = sql.to_owned();
        tab
    }

    /// Runs one frame of the editor with `events` as this frame's input.
    fn editor_frame(ctx: &egui::Context, tab: &mut QueryTab, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| tab.editor(ui, Dialect::MySql));
        output.textures_delta.clear();
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    }

    #[test]
    fn escape_closes_the_completion_list_and_keeps_typing_in_the_editor() {
        let ctx = egui::Context::default();
        let mut tab = tab_with("");
        ctx.memory_mut(|m| m.request_focus(tab.editor_id()));
        editor_frame(&ctx, &mut tab, Vec::new());
        for c in "SEL".chars() {
            editor_frame(&ctx, &mut tab, vec![egui::Event::Text(c.to_string())]);
        }
        assert!(tab.popup.is_some(), "typing a word opens the list");

        editor_frame(&ctx, &mut tab, vec![key(egui::Key::Escape)]);
        assert!(tab.popup.is_none(), "Esc closes the list");
        assert!(ctx.memory(|m| m.has_focus(tab.editor_id())), "and the editor keeps focus");

        editor_frame(&ctx, &mut tab, vec![egui::Event::Text("ECT 1".into())]);
        assert_eq!(tab.sql, "SELECT 1");

        // With no list open, Esc leaves the editor as before.
        editor_frame(&ctx, &mut tab, vec![key(egui::Key::Escape)]);
        assert!(!ctx.memory(|m| m.has_focus(tab.editor_id())));
    }

    #[test]
    fn paste_puts_history_at_the_cursor_or_over_everything() {
        let ctx = egui::Context::default();
        let mut tab = tab_with("");
        tab.paste(&ctx, "select 1", false);
        assert_eq!(tab.sql, "select 1");

        // At the end of existing text: on a new line.
        tab.paste(&ctx, "select 2", false);
        assert_eq!(tab.sql, "select 1\nselect 2");

        // At a remembered cursor position.
        let mut tab = tab_with("ab");
        tab.last_cursor = Some(1);
        tab.paste(&ctx, "X", false);
        assert_eq!(tab.sql, "aXb");

        // Over the selection.
        let mut tab = tab_with("select a from t");
        tab.selection = Some(7..8);
        tab.paste(&ctx, "b", false);
        assert_eq!(tab.sql, "select b from t");

        tab.history_open = true;
        tab.paste(&ctx, "select 3", true);
        assert_eq!(tab.sql, "select 3");
        assert!(!tab.history_open);
    }

    #[test]
    fn selected_text_uses_char_ranges() {
        assert_eq!(selected_text("SELECT 1; SELECT 2", None), "SELECT 1; SELECT 2");
        assert_eq!(selected_text("SELECT 1; SELECT 2", Some(10..18)), "SELECT 2");
        assert_eq!(selected_text("日本語 SELECT", Some(4..10)), "SELECT");
        assert_eq!(selected_text("abc", Some(5..9)), "abc");
    }
}
