//! Table designer tab: create a table or change an existing one (columns, primary
//! key, unique constraints, indexes, foreign keys). Shows the exact SQL before applying it.

use eframe::egui::{self, RichText, TextStyle};
use rimble_core::ddl::{self, ColumnDef, IndexDef, IndexKind, TableDesign};
use rimble_core::sql::{Dialect, TableRef};
use uuid::Uuid;

use crate::actions::Action;
use crate::icons::{self, Icon};
use crate::theme::palette;

pub(super) const NAME_WIDTH: f32 = 150.0;
const TYPE_WIDTH: f32 = 150.0;
const DEFAULT_WIDTH: f32 = 140.0;
const COMMENT_WIDTH: f32 = 160.0;
const SQL_PREVIEW_HEIGHT: f32 = 180.0;

pub struct DesignTab {
    pub id: u64,
    pub connection: Uuid,
    /// Database the tree shows the table under (the session's database on PostgreSQL).
    pub database: String,
    /// As loaded from the server; `None` while designing a new table.
    pub original: Option<TableDesign>,
    pub design: TableDesign,
    /// What "undo" goes back to: the original, or the starting point of a new table.
    baseline: TableDesign,
    pub loading: bool,
    pub applying: bool,
    pub status: Option<Result<String, String>>,
}

impl DesignTab {
    /// A new table, starting with an auto-numbered `id` primary key.
    pub fn new_table(id: u64, connection: Uuid, database: String, schema: Option<String>, dialect: Dialect) -> Self {
        let id_type = if dialect == Dialect::Postgres { "integer" } else { "int" };
        let id_column = ColumnDef { nullable: false, auto_increment: true, ..ColumnDef::new("id", id_type) };
        let design = TableDesign { schema, columns: vec![id_column], primary_key: vec!["id".into()], ..Default::default() };
        Self { id, connection, database, original: None, baseline: design.clone(), design, loading: false, applying: false, status: None }
    }

    pub fn existing(id: u64, connection: Uuid, database: String, table: &TableRef) -> Self {
        let design = TableDesign { schema: table.schema.clone(), name: table.name.clone(), ..Default::default() };
        Self { id, connection, database, original: None, baseline: design.clone(), design, loading: true, applying: false, status: None }
    }

    pub fn is_new(&self) -> bool {
        self.original.is_none() && !self.loading
    }

    /// The table this tab edits, as it is called in the database now.
    pub fn table(&self) -> TableRef {
        match &self.original {
            Some(o) => o.table_ref(),
            None => self.design.table_ref(),
        }
    }

    pub fn title(&self) -> String {
        if self.is_new() {
            let name = if self.design.name.is_empty() { "新しいテーブル".to_owned() } else { self.design.name.clone() };
            format!("{name}（新規）")
        } else {
            format!("{} の構造", self.table().label())
        }
    }

    pub fn has_unsaved_changes(&self) -> bool {
        !self.loading && self.design != self.baseline
    }

    pub fn apply_loaded(&mut self, result: Result<TableDesign, String>) {
        self.loading = false;
        match result {
            Ok(design) => {
                self.original = Some(design.clone());
                self.baseline = design.clone();
                self.design = design;
            }
            Err(e) => self.status = Some(Err(e)),
        }
    }

    /// The statements that would run now, or why the design is not valid.
    pub fn statements(&self, dialect: Dialect) -> Result<Vec<String>, String> {
        match &self.original {
            Some(o) => ddl::alter_table(dialect, o, &self.design),
            None => ddl::create_table(dialect, &self.design),
        }
    }

    /// `tables` are the tables of the same database, offered as foreign key targets.
    pub fn ui(&mut self, ui: &mut egui::Ui, project: Uuid, dialect: Dialect, tables: &[TableRef]) -> Vec<Action> {
        let mut actions = Vec::new();
        let statements = self.statements(dialect);
        self.toolbar(ui, project, &statements, &mut actions);
        if self.loading {
            ui.spinner();
            return actions;
        }
        let idle = !self.applying;
        egui::ScrollArea::vertical().id_salt(("design", self.id)).auto_shrink(false).show(ui, |ui| {
            ui.add_enabled_ui(idle, |ui| {
                self.table_fields(ui, dialect);
                ui.add_space(10.0);
                self.columns_ui(ui, dialect);
                ui.add_space(10.0);
                self.indexes_ui(ui);
                ui.add_space(10.0);
                super::design_fk::foreign_keys_ui(ui, &mut self.design, self.id, tables);
            });
            ui.add_space(10.0);
            sql_preview(ui, &statements);
        });
        actions
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, project: Uuid, statements: &Result<Vec<String>, String>, actions: &mut Vec<Action>) {
        let pal = palette(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let idle = !self.applying && !self.loading;
            let ready = statements.as_ref().is_ok_and(|s| !s.is_empty());
            let tip = if self.is_new() { "テーブルを作成" } else { "変更を適用" };
            if icons::tinted_button(ui, Icon::Submit, tip, idle && ready, ready.then_some(pal.accent)).clicked() {
                actions.push(Action::ApplyDesign { project, tab: self.id });
            }
            if ready {
                ui.label(RichText::new(tip).color(pal.accent));
            }
            if icons::button(ui, Icon::Undo, "編集を取り消す", idle && self.has_unsaved_changes()).clicked() {
                self.design = self.baseline.clone();
            }
            if self.original.is_some() && icons::button(ui, Icon::Refresh, "サーバーから読み込み直す", idle).clicked() {
                actions.push(Action::LoadDesign { project, tab: self.id });
            }
            ui.add_space(8.0);
            if self.applying {
                ui.spinner();
            }
            match &self.status {
                Some(Ok(text)) => {
                    ui.label(RichText::new(text).color(pal.success));
                }
                Some(Err(e)) => {
                    ui.add(egui::Label::new(RichText::new(e.as_str()).color(pal.error)).truncate()).on_hover_text(e.as_str());
                }
                None => {}
            }
        });
        ui.add_space(4.0);
    }

    fn table_fields(&mut self, ui: &mut egui::Ui, dialect: Dialect) {
        egui::Grid::new(("design-table", self.id)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("テーブル名");
            ui.add(egui::TextEdit::singleline(&mut self.design.name).hint_text("例: users").desired_width(260.0));
            ui.end_row();
            if dialect == Dialect::Postgres {
                ui.label("スキーマ");
                let new = self.is_new();
                let schema = self.design.schema.get_or_insert_with(|| "public".to_owned());
                ui.add_enabled(new, egui::TextEdit::singleline(schema).desired_width(260.0))
                    .on_disabled_hover_text("既存のテーブルのスキーマは変えられません");
                ui.end_row();
            }
            ui.label("コメント");
            ui.add(egui::TextEdit::singleline(&mut self.design.comment).desired_width(420.0));
            ui.end_row();
        });
    }

    fn columns_ui(&mut self, ui: &mut egui::Ui, dialect: Dialect) {
        section_header(ui, "列", |ui| {
            if ui.button("＋ 列を追加").clicked() {
                let n = self.design.columns.len() + 1;
                self.design.columns.push(ColumnDef::new(format!("column{n}"), ddl::common_types(dialect)[0]));
            }
        });
        let auto_label = if dialect == Dialect::Postgres { "IDENTITY" } else { "自動採番" };
        let mut removed = None;
        let mut renames = Vec::new();
        egui::Grid::new(("design-columns", self.id)).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
            for h in ["PK", "名前", "型", "NULL 可", "デフォルト", auto_label, "コメント", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for (i, c) in self.design.columns.iter_mut().enumerate() {
                let mut in_key = self.design.primary_key.contains(&c.name);
                if ui.checkbox(&mut in_key, "").on_hover_text("主キー（チェックした順ではなく列の順で並びます）").changed() {
                    set_key_member(&mut self.design.primary_key, &c.name, in_key);
                }
                if let Some(expr) = &c.generated {
                    generated_row(ui, c, expr);
                } else {
                    let before = c.name.clone();
                    sized(ui, NAME_WIDTH, egui::TextEdit::singleline(&mut c.name));
                    if c.name != before {
                        renames.push((before, c.name.clone()));
                    }
                    type_field(ui, &mut c.type_name, dialect);
                    ui.checkbox(&mut c.nullable, "");
                    sized(ui, DEFAULT_WIDTH, egui::TextEdit::singleline(&mut c.default).hint_text("なし").code_editor())
                        .on_hover_text("SQL の式で書きます。例: 'abc'、0、CURRENT_TIMESTAMP");
                    ui.checkbox(&mut c.auto_increment, "");
                    sized(ui, COMMENT_WIDTH, egui::TextEdit::singleline(&mut c.comment));
                }
                if icons::button(ui, Icon::Close, "列を削除", true).clicked() {
                    removed = Some(i);
                }
                ui.end_row();
            }
        });
        for (old, new) in renames {
            rename_references(&mut self.design, &old, &new);
        }
        if let Some(i) = removed {
            remove_column(&mut self.design, i);
        }
        // Keep the key in column order, whatever order the boxes were ticked in.
        let order: Vec<String> = self.design.columns.iter().map(|c| c.name.clone()).collect();
        self.design.primary_key.sort_by_key(|k| order.iter().position(|c| c == k));
    }

    fn indexes_ui(&mut self, ui: &mut egui::Ui) {
        let table = if self.design.name.is_empty() { "t".to_owned() } else { self.design.name.clone() };
        section_header(ui, "インデックス・ユニーク制約", |ui| {
            for kind in [IndexKind::Index, IndexKind::Unique] {
                if ui.button(format!("＋ {}", kind.label())).clicked() {
                    let suffix = if kind == IndexKind::Unique { "uq" } else { "idx" };
                    let name = format!("{table}_{suffix}{}", self.design.indexes.len() + 1);
                    let first = self.design.columns.first().map(|c| c.name.clone()).into_iter().collect();
                    self.design.indexes.push(IndexDef::new(kind, name, first));
                }
            }
        });
        if self.design.indexes.is_empty() {
            ui.weak("ありません");
            return;
        }
        let column_names: Vec<String> = self.design.columns.iter().map(|c| c.name.clone()).collect();
        let mut removed = None;
        egui::Grid::new(("design-indexes", self.id)).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
            for h in ["種類", "名前", "列", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for (i, index) in self.design.indexes.iter_mut().enumerate() {
                if let Some(def) = &index.definition {
                    ui.label(index.kind.label());
                    ui.label(&index.name);
                    ui.label(RichText::new(def).monospace().color(palette(ui).weak))
                        .on_hover_text("この画面では編集できない形のインデックスです（削除はできます）");
                } else {
                    egui::ComboBox::from_id_salt(("index-kind", i)).selected_text(index.kind.label()).show_ui(ui, |ui| {
                        for kind in [IndexKind::Index, IndexKind::Unique] {
                            ui.selectable_value(&mut index.kind, kind, kind.label());
                        }
                    });
                    sized(ui, NAME_WIDTH * 1.6, egui::TextEdit::singleline(&mut index.name));
                    index_columns_picker(ui, index, &column_names);
                }
                if icons::button(ui, Icon::Close, "削除", true).clicked() {
                    removed = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = removed {
            self.design.indexes.remove(i);
        }
    }
}

pub(super) fn section_header(ui: &mut egui::Ui, title: &str, buttons: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong().size(ui.text_style_height(&TextStyle::Body) * 1.1));
        ui.add_space(12.0);
        buttons(ui);
    });
    ui.add_space(2.0);
}

/// A text field of a fixed width (grid cells otherwise shrink them to their content).
pub(super) fn sized(ui: &mut egui::Ui, width: f32, edit: egui::TextEdit<'_>) -> egui::Response {
    let height = ui.spacing().interact_size.y;
    ui.add_sized([width, height], edit)
}

fn generated_row(ui: &mut egui::Ui, c: &ColumnDef, expr: &str) {
    let weak = palette(ui).weak;
    ui.label(&c.name);
    ui.label(RichText::new(&c.type_name).monospace());
    ui.label(if c.nullable { "✓" } else { "" });
    ui.label(RichText::new(format!("生成列: {expr}")).monospace().color(weak))
        .on_hover_text("生成列はこの画面では変更できません（削除はできます）");
    ui.label("");
    ui.label(&c.comment);
}

fn type_field(ui: &mut egui::Ui, type_name: &mut String, dialect: Dialect) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        sized(ui, TYPE_WIDTH, egui::TextEdit::singleline(type_name).code_editor().hint_text("型"));
        ui.menu_button("▾", |ui| {
            for t in ddl::common_types(dialect) {
                if ui.button(*t).clicked() {
                    *type_name = (*t).to_owned();
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text("よく使う型から選ぶ");
    });
}

fn index_columns_picker(ui: &mut egui::Ui, index: &mut IndexDef, column_names: &[String]) {
    let label = if index.columns.is_empty() { "（列を選ぶ）".to_owned() } else { index.columns.join(", ") };
    ui.menu_button(label, |ui| {
        ui.weak("チェックした順に並びます");
        for name in column_names {
            let mut on = index.columns.contains(name);
            if ui.checkbox(&mut on, name).changed() {
                if on {
                    index.columns.push(name.clone());
                } else {
                    index.columns.retain(|c| c != name);
                }
            }
        }
    });
}

fn set_key_member(key: &mut Vec<String>, column: &str, member: bool) {
    key.retain(|k| k != column);
    if member {
        key.push(column.to_owned());
    }
}

/// Keeps the primary key, indexes and foreign keys pointing at a column after it is
/// renamed (including keys of this table that reference the table itself).
fn rename_references(design: &mut TableDesign, old: &str, new: &str) {
    let rename = |cols: &mut Vec<String>| cols.iter_mut().filter(|c| *c == old).for_each(|c| *c = new.to_owned());
    rename(&mut design.primary_key);
    for index in design.indexes.iter_mut().filter(|i| i.is_editable()) {
        rename(&mut index.columns);
    }
    let this = design.table_ref();
    let schema = design.schema.clone();
    for fk in design.foreign_keys.iter_mut().filter(|f| f.is_editable()) {
        rename(&mut fk.columns);
        let target_schema = fk.ref_table.schema.clone().or_else(|| schema.clone());
        if fk.ref_table.name == this.name && target_schema == this.schema {
            rename(&mut fk.ref_columns);
        }
    }
}

/// Removes a column and every reference to it; indexes left without columns go too.
fn remove_column(design: &mut TableDesign, i: usize) {
    let name = design.columns.remove(i).name;
    design.primary_key.retain(|k| k != &name);
    for index in design.indexes.iter_mut().filter(|i| i.is_editable()) {
        index.columns.retain(|c| c != &name);
    }
    design.indexes.retain(|i| !i.is_editable() || !i.columns.is_empty());
    // A foreign key missing one of its columns no longer means anything.
    design.foreign_keys.retain(|f| !f.columns.contains(&name));
}

fn sql_preview(ui: &mut egui::Ui, statements: &Result<Vec<String>, String>) {
    let pal = palette(ui);
    ui.label(RichText::new("実行する SQL").strong());
    match statements {
        Err(e) => {
            ui.label(RichText::new(e).color(pal.error));
        }
        Ok(s) if s.is_empty() => {
            ui.label(RichText::new("変更はありません").color(pal.weak));
        }
        Ok(s) => {
            let mut text = s.iter().map(|stmt| format!("{stmt};")).collect::<Vec<_>>().join("\n\n");
            egui::Frame::new().fill(ui.visuals().text_edit_bg_color()).corner_radius(6).inner_margin(8).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("design-sql").max_height(SQL_PREVIEW_HEIGHT).show(ui, |ui| {
                    ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY).interactive(false));
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design() -> TableDesign {
        TableDesign {
            name: "t".into(),
            columns: vec![ColumnDef::new("a", "int"), ColumnDef::new("b", "int")],
            primary_key: vec!["a".into()],
            indexes: vec![IndexDef::new(IndexKind::Index, "ix", vec!["a".into(), "b".into()])],
            ..Default::default()
        }
    }

    #[test]
    fn renaming_a_column_updates_key_and_indexes() {
        let mut d = design();
        rename_references(&mut d, "a", "x");
        assert_eq!(d.primary_key, ["x"]);
        assert_eq!(d.indexes[0].columns, ["x", "b"]);
    }

    #[test]
    fn removing_columns_cleans_up_references() {
        let mut d = design();
        remove_column(&mut d, 0);
        assert!(d.primary_key.is_empty());
        assert_eq!(d.indexes[0].columns, ["b"]);
        remove_column(&mut d, 0);
        assert!(d.indexes.is_empty(), "an index without columns is removed");
    }

    #[test]
    fn foreign_keys_follow_column_renames_and_removals() {
        let mut d = design();
        d.foreign_keys.push(rimble_core::ddl::ForeignKeyDef {
            name: "self_fk".into(),
            columns: vec!["b".into()],
            ref_table: TableRef::new(None, "t"),
            ref_columns: vec!["a".into()],
            ..Default::default()
        });
        // The grid renames the column itself, then its references.
        d.columns[0].name = "x".into();
        rename_references(&mut d, "a", "x");
        d.columns[1].name = "y".into();
        rename_references(&mut d, "b", "y");
        assert_eq!(d.foreign_keys[0].columns, ["y"]);
        assert_eq!(d.foreign_keys[0].ref_columns, ["x"], "a self-reference follows the rename");
        remove_column(&mut d, 1);
        assert!(d.foreign_keys.is_empty());
    }

    #[test]
    fn new_table_tab_is_unsaved_once_named() {
        let mut tab = DesignTab::new_table(1, Uuid::nil(), "db".into(), None, Dialect::MySql);
        assert!(!tab.has_unsaved_changes());
        tab.design.name = "users".into();
        assert!(tab.has_unsaved_changes());
        assert!(tab.title().contains("新規"));
    }
}
