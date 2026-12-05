//! Carries out `Action`s: updates state and starts background work.

mod connection;
mod design;
mod dump;
mod project;
mod tab;
pub mod update;

use crate::actions::Action;
use crate::backend::Backend;
use crate::state::State;

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::NewProject
        | Action::RenameProject(_)
        | Action::SaveProjectName { .. }
        | Action::ConfirmDeleteProject(_)
        | Action::DeleteProject(_)
        | Action::SelectProject(_) => project::apply(state, backend, action),

        Action::AddConnection { .. }
        | Action::EditConnection { .. }
        | Action::SaveConnection { .. }
        | Action::ConfirmDeleteConnection { .. }
        | Action::DeleteConnection { .. }
        | Action::Refresh { .. }
        | Action::TestConnection { .. }
        | Action::FetchDatabaseList { .. }
        | Action::LoadDatabases { .. }
        | Action::LoadTables { .. } => connection::apply(state, backend, action),

        Action::OpenTable { .. }
        | Action::OpenQuery { .. }
        | Action::SelectTab { .. }
        | Action::CloseTab { .. }
        | Action::LoadTable { .. }
        | Action::CountRows { .. }
        | Action::PrepareCommit { .. }
        | Action::Commit { .. }
        | Action::RunQuery { .. }
        | Action::CancelQuery { .. }
        | Action::SetQueryDatabase { .. }
        | Action::LoadCatalog { .. }
        | Action::OpenExport { .. } => tab::apply(state, backend, action),

        Action::OpenDesign { .. }
        | Action::LoadDesign { .. }
        | Action::ApplyDesign { .. }
        | Action::ConfirmDropTable { .. }
        | Action::DropTable { .. } => design::apply(state, backend, action),

        Action::OpenDump { .. } | Action::StartDump { .. } | Action::CancelDump => dump::apply(state, backend, action),

        Action::DeleteHistoryEntry(id) => {
            let updated = state.history.without(id);
            state.replace_history(updated);
        }
        Action::ConfirmClearHistory => {
            state.dialog = Some(crate::dialogs::Dialog::Confirm {
                message: format!("実行履歴（{} 件）をすべて消去しますか？元に戻せません。", state.history.entries.len()),
                confirm_label: "消去".to_owned(),
                action: Action::ClearHistory,
            });
        }
        Action::ClearHistory => {
            let updated = state.history.cleared();
            state.replace_history(updated);
        }

        Action::CheckForUpdates { .. } | Action::InstallUpdate { .. } | Action::DismissUpdate | Action::OpenUrl(_) => {
            update::apply(state, backend, action)
        }
    }
}
