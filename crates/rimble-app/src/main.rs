//! Rimble DB Client — a fast, light GUI client for MySQL, MariaDB and PostgreSQL.

mod actions;
mod backend;
mod controller;
mod dialogs;
#[cfg(feature = "dev-tools")]
mod devtools;
mod grid;
mod icons;
mod sql_highlight;
mod state;
mod tabs;
mod theme;
mod update;
mod views;

use eframe::egui;

use crate::backend::Backend;
use crate::state::State;

const APP_NAME: &str = "Rimble DB Client";

struct RimbleApp {
    state: State,
    backend: Backend,
    #[cfg(feature = "dev-tools")]
    script: Option<devtools::Script>,
}

impl RimbleApp {
    fn new(cc: &eframe::CreationContext<'_>) -> std::io::Result<Self> {
        theme::install(&cc.egui_ctx);
        Ok(Self {
            state: State::load(),
            backend: Backend::new(cc.egui_ctx.clone())?,
            #[cfg(feature = "dev-tools")]
            script: devtools::Script::from_env(),
        })
    }
}

impl eframe::App for RimbleApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.backend.drain(&mut self.state);
        #[cfg(feature = "dev-tools")]
        devtools::report_first_frame();

        let mut actions = Vec::new();
        #[cfg(feature = "dev-tools")]
        if let Some(script) = self.script.as_mut() {
            actions.extend(script.tick(ui.ctx(), &mut self.state, &self.backend));
        }
        actions.extend(controller::update::tick(ui.ctx(), &self.state));
        views::update_bar(ui, &self.state.updater, &mut actions);
        views::project_bar(ui, &self.state, &mut actions);
        if let Some(project) = self.state.active_project {
            views::project(ui, &mut self.state, project, &mut actions);
        }
        actions.extend(dialogs::show(ui.ctx(), &mut self.state.dialog));

        for action in actions {
            controller::apply(&mut self.state, &self.backend, action);
        }
    }
}

fn main() -> eframe::Result {
    #[cfg(feature = "dev-tools")]
    devtools::mark_start();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([720.0, 480.0])
            // An empty icon keeps the app bundle's icon in the Dock; without it
            // eframe replaces it with its default egui logo while running.
            .with_icon(std::sync::Arc::new(egui::IconData::default())),
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(RimbleApp::new(cc)?))))
}
