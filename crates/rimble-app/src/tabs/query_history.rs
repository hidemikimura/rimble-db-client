//! The query editor's history list: search, paste into the editor, delete.

use eframe::egui::{self, Align2, Rect, RichText, Sense, TextStyle, pos2, vec2};
use rimble_core::history::{self, HistoryEntry, QueryHistory};
use uuid::Uuid;

use crate::icons::{self, Icon};
use crate::theme::palette;

const ROW_HEIGHT: f32 = 42.0;
const LIST_HEIGHT: f32 = 360.0;
pub const POPUP_WIDTH: f32 = 640.0;
const REPLACE_WIDTH: f32 = 64.0;
const DELETE_WIDTH: f32 = 22.0;

/// What the user picked in the list.
pub enum Pick {
    /// Paste at the cursor (or over the selection).
    Insert(String),
    /// Replace the whole editor text.
    Replace(String),
    Delete(Uuid),
    ClearAll,
}

/// Search box and filter of the open list.
pub struct ListState {
    pub query: String,
    pub this_connection_only: bool,
    focus_search: bool,
}

impl Default for ListState {
    fn default() -> Self {
        Self { query: String::new(), this_connection_only: true, focus_search: true }
    }
}

impl ListState {
    /// Called when the list opens: focus the search box.
    pub fn opened(&mut self) {
        self.focus_search = true;
    }
}

pub fn list(ui: &mut egui::Ui, state: &mut ListState, history: &QueryHistory, connection: Uuid) -> Option<Pick> {
    let pal = palette(ui);
    let mut pick = None;
    ui.set_width(POPUP_WIDTH);
    ui.horizontal(|ui| {
        let search = ui.add(egui::TextEdit::singleline(&mut state.query).hint_text("履歴を検索").desired_width(300.0));
        if std::mem::take(&mut state.focus_search) {
            search.request_focus();
        }
        ui.checkbox(&mut state.this_connection_only, "この接続のみ");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let any = !history.entries.is_empty();
            if ui.add_enabled(any, egui::Button::new("すべて消去…")).clicked() {
                pick = Some(Pick::ClearAll);
            }
        });
    });
    ui.add_space(4.0);

    let filter = state.this_connection_only.then_some(connection);
    let entries: Vec<&HistoryEntry> = history.search(&state.query, filter).collect();
    if entries.is_empty() {
        let text = if history.entries.is_empty() { "履歴はまだありません。実行した SQL がここに残ります" } else { "一致する履歴はありません" };
        ui.add_space(12.0);
        ui.label(RichText::new(text).color(pal.weak));
        ui.add_space(12.0);
        return pick;
    }
    egui::ScrollArea::vertical().max_height(LIST_HEIGHT).auto_shrink([false, true]).show_rows(ui, ROW_HEIGHT, entries.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for entry in &entries[range] {
            if let Some(p) = row(ui, entry) {
                pick = Some(p);
            }
        }
    });
    ui.add_space(4.0);
    ui.label(RichText::new("クリックでカーソル位置に貼り付け ・「置き換え」でエディタの内容と入れ替え").small().color(pal.weak));
    pick
}

fn row(ui: &mut egui::Ui, entry: &HistoryEntry) -> Option<Pick> {
    let pal = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let delete_rect = Rect::from_center_size(pos2(rect.right() - DELETE_WIDTH / 2.0 - 4.0, rect.center().y), vec2(DELETE_WIDTH, DELETE_WIDTH));
    let replace_rect =
        Rect::from_center_size(pos2(delete_rect.left() - REPLACE_WIDTH / 2.0 - 4.0, rect.center().y), vec2(REPLACE_WIDTH, DELETE_WIDTH));
    let replace = ui.interact(replace_rect, response.id.with("replace"), Sense::click());
    let delete = ui.interact(delete_rect, response.id.with("delete"), Sense::click());
    let hovered = response.hovered() || replace.hovered() || delete.hovered();

    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, 5.0, pal.row_hover);
    }
    let small = TextStyle::Small.resolve(ui.style());
    let mono = TextStyle::Monospace.resolve(ui.style());
    let left = rect.left() + 8.0;
    let top = rect.top() + ROW_HEIGHT * 0.3;
    let bottom = rect.top() + ROW_HEIGHT * 0.72;

    let meta = format!("{}   {}", history::format_local_time(entry.executed_at), entry.database.as_deref().unwrap_or("（既定のDB）"));
    let meta_rect = painter.text(pos2(left, top), Align2::LEFT_CENTER, meta, small.clone(), pal.weak);
    let (status, color) = match &entry.error {
        Some(_) => ("エラー".to_owned(), pal.error),
        None => (format!("{} ms", entry.elapsed_ms), pal.weak),
    };
    painter.text(pos2(meta_rect.right() + 12.0, top), Align2::LEFT_CENTER, status, small.clone(), color);

    // One line of SQL, cut to fit (leaving room for the buttons).
    let text_right = if hovered { replace_rect.left() - 8.0 } else { rect.right() - 8.0 };
    let galley = painter.layout(entry.one_line(), mono, pal.text, f32::INFINITY);
    let clip = Rect::from_min_max(pos2(left, rect.top()), pos2(text_right, rect.bottom()));
    painter.with_clip_rect(clip).galley(pos2(left, bottom - galley.size().y / 2.0), galley, pal.text);

    if hovered {
        let fill = if replace.hovered() { pal.hover } else { pal.raised };
        painter.rect_filled(replace_rect, 4.0, fill);
        painter.text(replace_rect.center(), Align2::CENTER_CENTER, "置き換え", small, pal.text);
        if delete.hovered() {
            painter.rect_filled(delete_rect, 4.0, pal.hover);
        }
        icons::paint(painter, delete_rect.shrink(3.0), Icon::Close, pal.weak);
    }
    let _ = delete.clone().on_hover_text("履歴から削除");
    let response = response.on_hover_ui(|ui| {
        ui.label(RichText::new(&entry.sql).monospace());
        if let Some(e) = &entry.error {
            ui.label(RichText::new(e).color(pal.error));
        }
    });

    if delete.clicked() {
        Some(Pick::Delete(entry.id))
    } else if replace.clicked() {
        Some(Pick::Replace(entry.sql.clone()))
    } else if response.clicked() {
        Some(Pick::Insert(entry.sql.clone()))
    } else {
        None
    }
}
