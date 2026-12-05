//! Dump dialog: choose what to dump from one database, pick a file, watch progress.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::egui::{self, RichText};
use rimble_core::dump::{DumpOptions, DumpProgress};
use rimble_core::sql::TableRef;
use uuid::Uuid;

use super::Outcome;
use crate::actions::Action;
use crate::backend::SessionKey;
use crate::theme::palette;

const TABLE_LIST_HEIGHT: f32 = 220.0;

/// A dump that is running; shared with the background task.
pub struct DumpJob {
    pub key: SessionKey,
    pub path: PathBuf,
    pub progress: Arc<Mutex<DumpProgress>>,
    pub cancel: Arc<AtomicBool>,
}

impl DumpJob {
    pub fn progress(&self) -> DumpProgress {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

pub struct DumpDialog {
    pub project: Uuid,
    pub connection: Uuid,
    pub database: String,
    connection_name: String,
    structure: bool,
    data: bool,
    drop_existing: bool,
    /// Tables and views of the database with their checkbox, when the tree has loaded them.
    tables: Option<Vec<(TableRef, bool)>>,
    pick_tables: bool,
    pub job: Option<DumpJob>,
    pub result: Option<Result<String, String>>,
}

impl DumpDialog {
    pub fn new(project: Uuid, connection: Uuid, database: String, connection_name: String, tables: Option<Vec<TableRef>>) -> Self {
        Self {
            project,
            connection,
            database,
            connection_name,
            structure: true,
            data: true,
            drop_existing: false,
            tables: tables.map(|ts| ts.into_iter().map(|t| (t, true)).collect()),
            pick_tables: false,
            job: None,
            result: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.job.is_some()
    }

    fn options(&self) -> DumpOptions {
        let tables = match (&self.tables, self.pick_tables) {
            (Some(ts), true) => Some(ts.iter().filter(|(_, on)| *on).map(|(t, _)| t.clone()).collect()),
            _ => None,
        };
        DumpOptions { structure: self.structure, data: self.data, drop_existing: self.drop_existing, tables }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Outcome {
        let pal = palette(ui);
        ui.heading("ダンプを出力");
        ui.label(RichText::new(format!("{}（{}）を SQL ファイルに書き出します。", self.database, self.connection_name)).color(pal.weak));
        ui.add_space(8.0);
        ui.add_enabled_ui(!self.is_running(), |ui| self.options_ui(ui));
        ui.add_space(8.0);
        if let Some(job) = &self.job {
            progress_ui(ui, &job.progress());
            ui.label(RichText::new(format!("保存先: {}", job.path.display())).color(pal.weak));
        }
        match &self.result {
            Some(Ok(m)) => {
                ui.label(RichText::new(m).color(pal.success));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal.error));
            }
            None => {}
        }
        ui.add_space(8.0);
        self.buttons(ui)
    }

    fn options_ui(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("dump-options").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            ui.label("内容");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.structure, "構造（CREATE 文）");
                ui.checkbox(&mut self.data, "データ（INSERT 文）");
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut self.drop_existing, "既にあれば削除してから作成（DROP … IF EXISTS）")
                .on_hover_text("復元先に同じ名前のテーブルやビューがあると、消してから作り直します");
            ui.end_row();
            ui.label("対象");
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.pick_tables, false, "すべて");
                let can_pick = self.tables.is_some();
                if ui
                    .add_enabled(can_pick, egui::RadioButton::new(self.pick_tables, "テーブルを選ぶ"))
                    .on_disabled_hover_text("ツリーでこのデータベースのテーブル一覧を開くと選べます")
                    .clicked()
                {
                    self.pick_tables = true;
                }
            });
            ui.end_row();
        });
        if self.pick_tables {
            self.table_list(ui);
        }
        if !self.structure && !self.data {
            ui.label(RichText::new("構造とデータのどちらかを選んでください").color(palette(ui).error));
        }
    }

    fn table_list(&mut self, ui: &mut egui::Ui) {
        let Some(tables) = self.tables.as_mut() else { return };
        ui.horizontal(|ui| {
            if ui.small_button("すべて選択").clicked() {
                tables.iter_mut().for_each(|(_, on)| *on = true);
            }
            if ui.small_button("すべて解除").clicked() {
                tables.iter_mut().for_each(|(_, on)| *on = false);
            }
            let chosen = tables.iter().filter(|(_, on)| *on).count();
            ui.weak(format!("{chosen} / {} 個", tables.len()));
        });
        egui::Frame::new().fill(ui.visuals().text_edit_bg_color()).corner_radius(6).inner_margin(6).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(TABLE_LIST_HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
                for (table, on) in tables.iter_mut() {
                    ui.checkbox(on, table.label());
                }
            });
        });
    }

    fn buttons(&mut self, ui: &mut egui::Ui) -> Outcome {
        let mut outcome = Outcome::Keep;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(job) = &self.job {
                let cancelling = job.cancel.load(Ordering::Relaxed);
                if ui.add_enabled(!cancelling, egui::Button::new("中止")).clicked() {
                    outcome = Outcome::Act(vec![Action::CancelDump]);
                }
                return;
            }
            let options = self.options();
            let valid = (options.structure || options.data) && options.tables.as_ref().is_none_or(|t| !t.is_empty());
            if ui.add_enabled(valid, egui::Button::new("保存先を選んで開始…")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name(format!("{}.sql", self.database))
                    .add_filter("SQL", &["sql"])
                    .save_file()
            {
                self.result = None;
                outcome = Outcome::Act(vec![Action::StartDump {
                    project: self.project,
                    connection: self.connection,
                    database: self.database.clone(),
                    options,
                    path,
                }]);
            }
            let close_label = if self.result.as_ref().is_some_and(Result::is_ok) { "閉じる" } else { "キャンセル" };
            if ui.button(close_label).clicked() {
                outcome = Outcome::Close;
            }
        });
        outcome
    }
}

fn progress_ui(ui: &mut egui::Ui, p: &DumpProgress) {
    let fraction = if p.tables_total == 0 { 0.0 } else { p.tables_done as f32 / p.tables_total as f32 };
    let label = if p.current.is_empty() {
        format!("{} / {} テーブル・{} 行", p.tables_done, p.tables_total, p.rows)
    } else {
        format!("{} を出力中…（{} / {} テーブル・{} 行）", p.current, p.tables_done, p.tables_total, p.rows)
    };
    ui.add(egui::ProgressBar::new(fraction).text(label).animate(true));
}
