//! Modal dialogs. Only one is open at a time.

pub mod connection;
pub mod dump;
pub mod export;

use eframe::egui;
use rimble_core::sql::RowChange;
use uuid::Uuid;

pub use connection::ConnectionDialog;
pub use dump::{DumpDialog, DumpJob};
pub use export::{ExportDialog, ExportRows};

use crate::actions::Action;

pub enum Dialog {
    Connection(ConnectionDialog),
    Export(ExportDialog),
    Dump(DumpDialog),
    ProjectName { project: Option<Uuid>, name: String },
    Confirm { message: String, confirm_label: String, action: Action },
    Commit { project: Uuid, tab: u64, preview: String, changes: Vec<RowChange> },
}

/// Result of showing a dialog for one frame.
pub enum Outcome {
    Keep,
    Close,
    /// Stay open and run these actions.
    Act(Vec<Action>),
    CloseWith(Vec<Action>),
}

/// Shows the open dialog, closing it when asked. Returns actions to run.
pub fn show(ctx: &egui::Context, dialog: &mut Option<Dialog>) -> Vec<Action> {
    let Some(current) = dialog.as_mut() else { return Vec::new() };
    let response = egui::Modal::new(egui::Id::unique("rimble-dialog")).show(ctx, |ui| {
        ui.set_min_width(420.0);
        match current {
            Dialog::Connection(d) => d.ui(ui),
            Dialog::Export(d) => d.ui(ui),
            Dialog::Dump(d) => d.ui(ui),
            Dialog::ProjectName { project, name } => project_name_ui(ui, *project, name),
            Dialog::Confirm { message, confirm_label, action } => confirm_ui(ui, message, confirm_label, action),
            Dialog::Commit { project, tab, preview, changes } => commit_ui(ui, *project, *tab, preview, changes),
        }
    });
    // A running dump must be stopped with its own button, not by Esc or a click outside.
    let busy = matches!(current, Dialog::Dump(d) if d.is_running());
    let outcome = if response.should_close() && !busy { Outcome::Close } else { response.inner };
    match outcome {
        Outcome::Keep => Vec::new(),
        Outcome::Act(actions) => actions,
        Outcome::Close => {
            *dialog = None;
            Vec::new()
        }
        Outcome::CloseWith(actions) => {
            *dialog = None;
            actions
        }
    }
}

fn project_name_ui(ui: &mut egui::Ui, project: Option<Uuid>, name: &mut String) -> Outcome {
    ui.heading(if project.is_some() { "プロジェクト名を変更" } else { "新しいプロジェクト" });
    ui.add_space(8.0);
    let response = ui.add(egui::TextEdit::singleline(name).hint_text("プロジェクト名").desired_width(f32::INFINITY));
    response.request_focus();
    let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    ui.add_space(8.0);
    let mut outcome = Outcome::Keep;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let valid = !name.trim().is_empty();
            if ui.add_enabled(valid, egui::Button::new("OK")).clicked() || (entered && valid) {
                outcome = Outcome::CloseWith(vec![Action::SaveProjectName { project, name: name.trim().to_owned() }]);
            }
            if ui.button("キャンセル").clicked() {
                outcome = Outcome::Close;
            }
        });
    });
    outcome
}

fn confirm_ui(ui: &mut egui::Ui, message: &str, confirm_label: &str, action: &Action) -> Outcome {
    ui.label(message);
    ui.add_space(8.0);
    let mut outcome = Outcome::Keep;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(confirm_label).clicked() {
            outcome = Outcome::CloseWith(vec![action.clone()]);
        }
        if ui.button("キャンセル").clicked() {
            outcome = Outcome::Close;
        }
    });
    outcome
}

fn commit_ui(ui: &mut egui::Ui, project: Uuid, tab: u64, preview: &mut String, changes: &[RowChange]) -> Outcome {
    ui.heading("変更をコミット");
    ui.label(format!("次の{}件のSQLを1つのトランザクションで実行します。", changes.len()));
    ui.add_space(4.0);
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        ui.add(egui::TextEdit::multiline(preview).code_editor().desired_width(640.0).interactive(false));
    });
    ui.add_space(8.0);
    let mut outcome = Outcome::Keep;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button("コミット").clicked() {
            outcome = Outcome::CloseWith(vec![Action::Commit { project, tab, changes: changes.to_vec() }]);
        }
        if ui.button("キャンセル").clicked() {
            outcome = Outcome::Close;
        }
    });
    outcome
}
