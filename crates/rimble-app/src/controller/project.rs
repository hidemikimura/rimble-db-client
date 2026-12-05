//! Project actions.

use rimble_core::model::Project;

use crate::actions::Action;
use crate::backend::Backend;
use crate::dialogs::Dialog;
use crate::state::State;

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::NewProject => state.dialog = Some(Dialog::ProjectName { project: None, name: String::new() }),
        Action::RenameProject(id) => {
            if let Some(p) = state.project(id) {
                state.dialog = Some(Dialog::ProjectName { project: Some(id), name: p.name.clone() });
            }
        }
        Action::SaveProjectName { project: Some(id), name } => {
            if let Some(p) = state.project(id) {
                let renamed = Project { name, ..p.clone() };
                state.replace_project(renamed);
            }
        }
        Action::SaveProjectName { project: None, name } => {
            let project = Project::new(name);
            state.active_project = Some(project.id);
            state.workspace.projects.push(project);
            state.save();
        }
        Action::ConfirmDeleteProject(id) => {
            if let Some(p) = state.project(id) {
                state.dialog = Some(Dialog::Confirm {
                    message: format!("プロジェクト「{}」と、その接続設定をすべて削除しますか？", p.name),
                    confirm_label: "削除".to_owned(),
                    action: Action::DeleteProject(id),
                });
            }
        }
        Action::DeleteProject(id) => delete_project(state, backend, id),
        Action::SelectProject(id) => state.active_project = Some(id),
        _ => {}
    }
}

fn delete_project(state: &mut State, backend: &Backend, id: uuid::Uuid) {
    if state.workspace.projects.len() <= 1 {
        state.error("最後のプロジェクトは削除できません");
        return;
    }
    let Some(project) = state.project(id).cloned() else { return };
    for conn in &project.connections {
        backend.close_connection(conn.id);
        if let Err(e) = backend.forget_password(conn.id) {
            state.error(e);
        }
    }
    state.views.remove(&id);
    state.workspace.projects.retain(|p| p.id != id);
    if state.active_project == Some(id) {
        state.active_project = state.workspace.projects.first().map(|p| p.id);
    }
    state.save();
}
