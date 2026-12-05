//! Update checks and installation.

use std::time::{Duration, Instant};

use eframe::egui;

use crate::actions::Action;
use crate::backend::Backend;
use crate::dialogs::Dialog;
use crate::state::State;
use crate::update::{self, Status};

/// Never schedule wake-ups closer than this (the next check is usually hours away).
const MIN_WAKE: Duration = Duration::from_secs(1);

/// Starts the automatic check when it is due, and wakes the UI for the next one.
pub fn tick(ctx: &egui::Context, state: &State) -> Vec<Action> {
    let now = Instant::now();
    if state.updater.auto_check_due(now) {
        return vec![Action::CheckForUpdates { manual: false }];
    }
    ctx.request_repaint_after(state.updater.next_check_in(now).max(MIN_WAKE));
    Vec::new()
}

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::CheckForUpdates { manual } => check(state, backend, manual),
        Action::InstallUpdate { confirmed } => install(state, backend, confirmed),
        Action::DismissUpdate => state.updater.dismiss(),
        Action::OpenUrl(url) => {
            if let Err(e) = std::process::Command::new("/usr/bin/open").arg(&url).spawn() {
                state.error(format!("{url} を開けません: {e}"));
            }
        }
        _ => {}
    }
}

fn check(state: &mut State, backend: &Backend, manual: bool) {
    if matches!(state.updater.status, Status::Checking { .. } | Status::Installing(_)) {
        return;
    }
    state.updater.start_check(manual);
    backend.run_blocking(update::fetch_manifest, |s, _, result| match s.updater.finish_check(result) {
        Some(Ok(text)) => s.info(text),
        Some(Err(e)) => s.error(e),
        None => {}
    });
}

fn install(state: &mut State, backend: &Backend, confirmed: bool) {
    let Status::Available(manifest) = state.updater.status.clone() else { return };
    let unsaved = state.views.values().flat_map(|v| v.tabs.iter()).any(|t| t.has_unsaved_changes());
    if unsaved && !confirmed {
        state.dialog = Some(Dialog::Confirm {
            message: "コミットしていない変更や、反映していないテーブル設計があります。更新して再起動すると失われます。".to_owned(),
            confirm_label: "更新して再起動".to_owned(),
            action: Action::InstallUpdate { confirmed: true },
        });
        return;
    }
    let Some(bundle) = update::current_bundle() else {
        state.error("開発用ビルドは自動更新できません。アプリをダウンロードし直してください");
        return;
    };
    state.updater.status = Status::Installing(format!("{} をダウンロードしています…", manifest.version));
    let target = bundle.clone();
    backend.run_blocking(
        move || update::install(&manifest, &target),
        move |s, b, result| match result.and_then(|()| update::relaunch(&bundle)) {
            Ok(()) => b.repaint_handle().send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => s.updater.status = Status::Failed(e),
        },
    );
}
