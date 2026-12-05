//! Foreign key section of the table designer.

use eframe::egui::{self, RichText};
use rimble_core::ddl::{FkAction, ForeignKeyDef, TableDesign};
use rimble_core::sql::TableRef;

use super::design_tab::{NAME_WIDTH, section_header, sized};
use crate::icons::{self, Icon};
use crate::theme::palette;

const TABLE_WIDTH: f32 = 170.0;
const REF_COLUMNS_WIDTH: f32 = 120.0;

/// The foreign key list. `tables` are the tables of the same database, offered as
/// reference targets.
pub(super) fn foreign_keys_ui(ui: &mut egui::Ui, design: &mut TableDesign, tab_id: u64, tables: &[TableRef]) {
    section_header(ui, "外部キー", |ui| {
        if ui.button("＋ 外部キー").clicked() {
            let table = if design.name.is_empty() { "t" } else { design.name.as_str() };
            let name = format!("{table}_fk{}", design.foreign_keys.len() + 1);
            design.foreign_keys.push(ForeignKeyDef { name, ..Default::default() });
        }
    });
    if design.foreign_keys.is_empty() {
        ui.weak("ありません");
        return;
    }
    let column_names: Vec<String> = design.columns.iter().map(|c| c.name.clone()).collect();
    let own_schema = design.schema.clone();
    let mut removed = None;
    egui::Grid::new(("design-fks", tab_id)).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
        for h in ["名前", "列", "参照先テーブル", "参照先の列", "削除時", "更新時", ""] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        for (i, fk) in design.foreign_keys.iter_mut().enumerate() {
            let row_id = ui.make_persistent_id(("fk", tab_id, i));
            if let Some(def) = &fk.definition {
                read_only_row(ui, fk, def);
            } else {
                sized(ui, NAME_WIDTH * 1.4, egui::TextEdit::singleline(&mut fk.name));
                columns_picker(ui, &mut fk.columns, &column_names);
                ref_table_field(ui, row_id, &mut fk.ref_table, tables, own_schema.as_deref());
                parsed_field(ui, row_id.with("cols"), REF_COLUMNS_WIDTH, &mut fk.ref_columns, |v| v.join(", "), parse_list)
                    .on_hover_text("参照先の主キーまたはユニークな列を、列と同じ順にカンマ区切りで");
                action_combo(ui, row_id.with("del"), &mut fk.on_delete);
                action_combo(ui, row_id.with("upd"), &mut fk.on_update);
            }
            if icons::button(ui, Icon::Close, "外部キーを削除", true).clicked() {
                removed = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = removed {
        design.foreign_keys.remove(i);
    }
}

fn read_only_row(ui: &mut egui::Ui, fk: &ForeignKeyDef, def: &str) {
    ui.label(&fk.name);
    ui.label(fk.columns.join(", "));
    ui.label(RichText::new(def).monospace().color(palette(ui).weak))
        .on_hover_text("この画面では編集できない形の外部キーです（削除はできます）");
    for _ in 0..3 {
        ui.label("");
    }
}

fn columns_picker(ui: &mut egui::Ui, columns: &mut Vec<String>, column_names: &[String]) {
    let label = if columns.is_empty() { "（列を選ぶ）".to_owned() } else { columns.join(", ") };
    ui.menu_button(label, |ui| {
        ui.weak("チェックした順に並びます");
        for name in column_names {
            let mut on = columns.contains(name);
            if ui.checkbox(&mut on, name).changed() {
                if on {
                    columns.push(name.clone());
                } else {
                    columns.retain(|c| c != name);
                }
            }
        }
    });
}

fn ref_table_field(ui: &mut egui::Ui, id: egui::Id, table: &mut TableRef, tables: &[TableRef], own_schema: Option<&str>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        parsed_field(ui, id.with("table"), TABLE_WIDTH, table, format_table, parse_table)
            .on_hover_text("別のスキーマ（データベース）のテーブルは「スキーマ.テーブル」と書きます");
        ui.menu_button("▾", |ui| {
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for t in tables {
                    // Same-schema tables are written without the schema, as loaded ones are.
                    let target = if t.schema.as_deref() == own_schema { TableRef::new(None, &t.name) } else { t.clone() };
                    if ui.button(t.label()).clicked() {
                        *table = target;
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text("同じデータベースのテーブルから選ぶ");
    });
}

fn action_combo(ui: &mut egui::Ui, id: egui::Id, action: &mut FkAction) {
    egui::ComboBox::from_id_salt(id).selected_text(action.sql()).show_ui(ui, |ui| {
        for a in FkAction::ALL {
            ui.selectable_value(action, a, a.sql());
        }
    });
}

/// A text field editing a parsed value. The typed text is kept between frames, so
/// half-typed input ("id,") is not normalised away; it is reset when the value
/// changes from elsewhere.
fn parsed_field<T: PartialEq + Clone + Send + Sync + 'static>(
    ui: &mut egui::Ui,
    id: egui::Id,
    width: f32,
    value: &mut T,
    format: impl Fn(&T) -> String,
    parse: impl Fn(&str) -> T,
) -> egui::Response {
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .filter(|t| parse(t) == *value)
        .unwrap_or_else(|| format(value));
    let response = sized(ui, width, egui::TextEdit::singleline(&mut text).code_editor());
    if response.changed() {
        *value = parse(&text);
    }
    ui.data_mut(|d| d.insert_temp(id, text));
    response
}

fn parse_list(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn format_table(t: &TableRef) -> String {
    match &t.schema {
        Some(s) => format!("{s}.{}", t.name),
        None => t.name.clone(),
    }
}

fn parse_table(text: &str) -> TableRef {
    match text.trim().split_once('.') {
        Some((schema, name)) => TableRef::new(Some(schema.trim()), name.trim()),
        None => TableRef::new(None, text.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_tables_parse_leniently() {
        assert_eq!(parse_list(" a, b ,,"), ["a", "b"]);
        assert_eq!(parse_table("app.users"), TableRef::new(Some("app"), "users"));
        assert_eq!(parse_table(" users "), TableRef::new(None, "users"));
        assert_eq!(format_table(&parse_table("app.users")), "app.users");
    }
}
