//! Add / edit connection form.

use eframe::egui;
use rimble_core::model::{ConnectionConfig, DbKind, SslMode, glob_match};
use uuid::Uuid;

use super::Outcome;
use crate::actions::Action;

pub struct ConnectionDialog {
    pub project: Uuid,
    pub config: ConnectionConfig,
    pub password: String,
    pub is_new: bool,
    /// False when the stored password could not be read; an empty field then means "unchanged".
    password_known: bool,
    pub testing: bool,
    pub test_result: Option<Result<String, String>>,
    error: Option<String>,
    /// The visible-database list as typed: names or patterns, separated by commas.
    visible_text: String,
    /// The server's databases, once fetched for picking.
    database_list: Option<Result<Vec<String>, String>>,
    fetching_databases: bool,
    /// Actions started inside the form this frame (outside the button row).
    pending: Vec<Action>,
}

const DATABASE_LIST_HEIGHT: f32 = 160.0;
const DATABASE_LIST_WIDTH: f32 = 300.0;

/// `"a, b_*\nc"` → `["a", "b_*", "c"]`.
fn parse_names(text: &str) -> Vec<String> {
    text.split([',', '\n', ' ']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

impl ConnectionDialog {
    pub fn new(project: Uuid, config: ConnectionConfig, password: Option<String>, is_new: bool) -> Self {
        let password_known = password.is_some();
        let password = password.unwrap_or_default();
        let visible_text = config.visible_databases.join(", ");
        Self {
            project,
            config,
            password,
            is_new,
            password_known,
            testing: false,
            test_result: None,
            error: None,
            visible_text,
            database_list: None,
            fetching_databases: false,
            pending: Vec::new(),
        }
    }

    pub fn apply_database_list(&mut self, result: Result<Vec<String>, String>) {
        self.fetching_databases = false;
        self.database_list = Some(result);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) -> Outcome {
        ui.heading(if self.is_new { "接続を追加" } else { "接続を編集" });
        ui.add_space(8.0);
        egui::Grid::new("connection-form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("名前");
            let placeholder = self.config.display_name();
            ui.add(egui::TextEdit::singleline(&mut self.config.name).hint_text(placeholder));
            ui.end_row();

            ui.label("種類");
            self.kind_selector(ui);
            ui.end_row();

            ui.label("ホスト");
            ui.text_edit_singleline(&mut self.config.host);
            ui.end_row();

            ui.label("ポート");
            ui.add(egui::DragValue::new(&mut self.config.port).range(1..=u16::MAX));
            ui.end_row();

            ui.label("ユーザー");
            ui.text_edit_singleline(&mut self.config.user);
            ui.end_row();

            ui.label("パスワード");
            let hint = if self.password_known { "" } else { "（変更しない）" };
            ui.add(egui::TextEdit::singleline(&mut self.password).password(true).hint_text(hint));
            ui.end_row();

            ui.label("データベース");
            let hint = if self.config.kind == DbKind::Postgres { "postgres" } else { "（任意）" };
            ui.add(egui::TextEdit::singleline(&mut self.config.database).hint_text(hint));
            ui.end_row();

            ui.label("表示する DB");
            self.visible_databases_field(ui);
            ui.end_row();
            if self.database_list.is_some() {
                ui.label("");
                self.database_checklist(ui);
                ui.end_row();
            }

            ui.label("SSL");
            egui::ComboBox::from_id_salt("ssl-mode").selected_text(self.config.ssl_mode.label()).show_ui(ui, |ui| {
                for mode in SslMode::ALL {
                    ui.selectable_value(&mut self.config.ssl_mode, mode, mode.label());
                }
            });
            ui.end_row();
        });
        ui.weak("パスワードは macOS のキーチェーンに保存されます。");
        self.config.visible_databases = parse_names(&self.visible_text);
        ui.add_space(8.0);

        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        match &self.test_result {
            Some(Ok(version)) => {
                ui.colored_label(egui::Color32::from_rgb(60, 170, 90), format!("接続できました: {version}"));
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("接続できません: {e}"));
            }
            None => {}
        }
        match self.buttons(ui) {
            Outcome::Keep if !self.pending.is_empty() => Outcome::Act(std::mem::take(&mut self.pending)),
            outcome => outcome,
        }
    }

    /// Names or `*` / `?` patterns, and a button that fetches the server's list to tick.
    fn visible_databases_field(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.visible_text).hint_text("すべて（例: aqsell, aqsell_*）").desired_width(220.0))
                .on_hover_text("ツリーに表示するデータベース。カンマ区切りで、* と ? のワイルドカードが使えます。空ならすべて表示");
            let label = if self.database_list.is_some() { "一覧を更新" } else { "一覧から選ぶ" };
            if ui.add_enabled(!self.fetching_databases, egui::Button::new(label)).clicked() {
                match self.config.validate() {
                    Ok(()) => {
                        self.fetching_databases = true;
                        self.pending.push(Action::FetchDatabaseList { config: self.config.clone(), password: self.password.clone() });
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            if self.fetching_databases {
                ui.spinner();
            }
        });
    }

    fn database_checklist(&mut self, ui: &mut egui::Ui) {
        let names = match &self.database_list {
            Some(Ok(names)) => names.clone(),
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, format!("一覧を取得できません: {e}"));
                return;
            }
            None => return,
        };
        let mut entries = parse_names(&self.visible_text);
        egui::Frame::new().fill(ui.visuals().text_edit_bg_color()).corner_radius(6).inner_margin(6).show(ui, |ui| {
            // A grid cell lays out horizontally; the list must go top to bottom.
            ui.set_width(DATABASE_LIST_WIDTH);
            let list = egui::ScrollArea::vertical()
                .min_scrolled_height(DATABASE_LIST_HEIGHT)
                .max_height(DATABASE_LIST_HEIGHT)
                .auto_shrink([false, true]);
            list.show(ui, |ui| {
                ui.vertical(|ui| {
                    for name in &names {
                        let mut on = entries.contains(name);
                        let by_pattern = !on && entries.iter().any(|p| glob_match(p, name));
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut on, name).changed() {
                                if on {
                                    entries.push(name.clone());
                                } else {
                                    entries.retain(|e| e != name);
                                }
                                self.visible_text = entries.join(", ");
                            }
                            if by_pattern {
                                ui.weak("（パターンで表示）");
                            }
                        });
                    }
                });
            });
        });
    }

    fn kind_selector(&mut self, ui: &mut egui::Ui) {
        let before = self.config.kind;
        egui::ComboBox::from_id_salt("db-kind").selected_text(before.label()).show_ui(ui, |ui| {
            for kind in DbKind::ALL {
                ui.selectable_value(&mut self.config.kind, kind, kind.label());
            }
        });
        let after = self.config.kind;
        // Follow the new engine's defaults unless the user changed them.
        if before != after {
            if self.config.port == before.default_port() {
                self.config.port = after.default_port();
            }
            if self.config.user == before.default_user() {
                self.config.user = after.default_user().to_owned();
            }
        }
    }

    fn buttons(&mut self, ui: &mut egui::Ui) -> Outcome {
        let mut outcome = Outcome::Keep;
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.testing, egui::Button::new("接続テスト")).clicked() {
                match self.config.validate() {
                    Ok(()) => {
                        self.testing = true;
                        self.test_result = None;
                        outcome = Outcome::Act(vec![Action::TestConnection {
                            config: self.config.clone(),
                            password: self.password.clone(),
                        }]);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            if self.testing {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("保存").clicked() {
                    match self.config.validate() {
                        Ok(()) => {
                            outcome = Outcome::CloseWith(vec![Action::SaveConnection {
                                project: self.project,
                                config: self.config.clone(),
                                password: (self.password_known || !self.password.is_empty()).then(|| self.password.clone()),
                            }]);
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                if ui.button("キャンセル").clicked() {
                    outcome = Outcome::Close;
                }
            });
        });
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_split_on_commas_spaces_and_lines() {
        assert_eq!(parse_names(" a, b_*\nc  d,,"), ["a", "b_*", "c", "d"]);
        assert!(parse_names("  ").is_empty());
    }
}
