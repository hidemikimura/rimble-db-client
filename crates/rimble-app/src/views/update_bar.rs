//! The bar above the project tabs that offers an update, shows its progress or why it failed.

use eframe::egui::{self, Margin, RichText};

use crate::actions::Action;
use crate::theme::palette;
use crate::update::{Status, Updater};

pub fn update_bar(ui: &mut egui::Ui, updater: &Updater, actions: &mut Vec<Action>) {
    if !matches!(updater.status, Status::Available(_) | Status::Installing(_) | Status::Failed(_)) {
        return;
    }
    let pal = palette(ui);
    let frame = egui::Frame::new().fill(pal.island).inner_margin(Margin { left: 12, right: 12, top: 6, bottom: 6 });
    egui::Panel::top("update").frame(frame).show_separator_line(false).show(ui, |ui| {
        ui.horizontal(|ui| match &updater.status {
            Status::Available(m) => {
                let text = format!("新しいバージョン {} があります（現在 {}）", m.version, Updater::version());
                ui.label(RichText::new(text).color(pal.accent));
                if ui.button(RichText::new("更新して再起動").strong()).clicked() {
                    actions.push(Action::InstallUpdate { confirmed: false });
                }
                if !m.notes_url.is_empty() && ui.button("リリースノート").clicked() {
                    actions.push(Action::OpenUrl(m.notes_url.clone()));
                }
                if ui.button("あとで").on_hover_text("次に起動するまで表示しません").clicked() {
                    actions.push(Action::DismissUpdate);
                }
            }
            Status::Installing(step) => {
                ui.spinner();
                ui.label(step);
            }
            Status::Failed(e) => {
                ui.add(egui::Label::new(RichText::new(format!("更新できませんでした: {e}")).color(pal.error)).truncate())
                    .on_hover_text(e);
                if ui.button("もう一度確認").clicked() {
                    actions.push(Action::CheckForUpdates { manual: true });
                }
                if ui.button("閉じる").clicked() {
                    actions.push(Action::DismissUpdate);
                }
            }
            Status::Idle | Status::Checking { .. } => {}
        });
    });
}
