//! Export dialog: CSV / TSV / JSON / INSERT / UPDATE to a file or the clipboard.

use std::sync::Arc;

use eframe::egui;
use rimble_core::export::{ExportFormat, SqlTarget, export};
use rimble_core::result::ResultSet;
use rimble_core::sql::{Dialect, TableRef};

use super::Outcome;

/// The rows given to the dialog.
pub enum ExportRows {
    /// Every loaded row.
    All(Arc<ResultSet>),
    /// Only the rows picked in the grid's `#` column.
    Selected(Arc<ResultSet>),
}

pub struct ExportDialog {
    data: Arc<ResultSet>,
    selected: bool,
    dialect: Dialect,
    format: ExportFormat,
    /// `table` or `schema.table`.
    table_name: String,
    /// Comma-separated key columns for UPDATE.
    key_columns: String,
    file_stem: String,
    message: Option<Result<String, String>>,
}

impl ExportDialog {
    pub fn new(rows: ExportRows, dialect: Dialect, table: Option<&TableRef>, key_columns: &[String]) -> Self {
        let (data, selected) = match rows {
            ExportRows::All(d) => (d, false),
            ExportRows::Selected(d) => (d, true),
        };
        let table_name = match table {
            Some(t) => t.schema.as_ref().map_or_else(|| t.name.clone(), |s| format!("{s}.{}", t.name)),
            None => "table_name".to_owned(),
        };
        let key_columns = if key_columns.is_empty() {
            data.columns.first().map(|c| c.name.clone()).unwrap_or_default()
        } else {
            key_columns.join(", ")
        };
        let file_stem = table.map_or_else(|| "query_result".to_owned(), |t| t.name.clone());
        Self { data, selected, dialect, format: ExportFormat::Csv, table_name, key_columns, file_stem, message: None }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Outcome {
        ui.heading("出力");
        let scope = if self.selected { "選択した" } else { "読み込み済みの" };
        ui.weak(format!("{scope}{}行を出力します。", self.data.rows.len()));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for format in ExportFormat::ALL {
                ui.selectable_value(&mut self.format, format, format.label());
            }
        });
        if self.format.needs_table() {
            egui::Grid::new("export-sql").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                ui.label("テーブル名");
                ui.text_edit_singleline(&mut self.table_name);
                ui.end_row();
                if self.format == ExportFormat::SqlUpdate {
                    ui.label("キー列");
                    ui.add(egui::TextEdit::singleline(&mut self.key_columns).hint_text("id, ...（カンマ区切り）"));
                    ui.end_row();
                }
            });
        }
        ui.add_space(8.0);
        match &self.message {
            Some(Ok(m)) => {
                ui.colored_label(egui::Color32::from_rgb(60, 170, 90), m);
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            None => {}
        }
        let mut outcome = Outcome::Keep;
        ui.horizontal(|ui| {
            if ui.button("ファイルに保存…").clicked() {
                self.message = Some(self.save_to_file());
            }
            if ui.button("クリップボードにコピー").clicked() {
                self.message = Some(self.render().map(|text| {
                    ui.ctx().copy_text(text);
                    "コピーしました".to_owned()
                }));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("閉じる").clicked() {
                    outcome = Outcome::Close;
                }
            });
        });
        outcome
    }

    fn render(&self) -> Result<String, String> {
        let target = SqlTarget {
            dialect: self.dialect,
            table: parse_table_name(&self.table_name)?,
            key_columns: self.key_columns.split(',').map(str::trim).filter(|k| !k.is_empty()).map(str::to_owned).collect(),
        };
        export(&self.data, self.format, &target)
    }

    fn save_to_file(&self) -> Result<String, String> {
        let text = self.render()?;
        let file_name = format!("{}.{}", self.file_stem, self.format.extension());
        let Some(path) = rfd::FileDialog::new().set_file_name(&file_name).save_file() else {
            return Err("保存をキャンセルしました".to_owned());
        };
        std::fs::write(&path, text).map_err(|e| format!("{} に保存できません: {e}", path.display()))?;
        Ok(format!("{} に保存しました", path.display()))
    }
}

/// `schema.table` → schema + table; a bare name has no schema.
fn parse_table_name(name: &str) -> Result<TableRef, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("テーブル名を入力してください".to_owned());
    }
    Ok(match name.split_once('.') {
        Some((schema, table)) => TableRef::new(Some(schema.trim()), table.trim()),
        None => TableRef::new(None, name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_table_name_splits_schema() {
        assert_eq!(parse_table_name("app.users").unwrap(), TableRef::new(Some("app"), "users"));
        assert_eq!(parse_table_name(" users ").unwrap(), TableRef::new(None, "users"));
    }
}
