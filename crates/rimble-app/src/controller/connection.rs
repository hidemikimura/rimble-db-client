//! Connection actions and the lazily loaded tree.

use futures_util::FutureExt;
use rimble_core::model::{ConnectionConfig, DbKind};
use uuid::Uuid;

use crate::actions::Action;
use crate::backend::{Backend, op};
use crate::dialogs::{ConnectionDialog, Dialog};
use crate::state::{DbNode, Loadable, State, shared_session};

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::AddConnection { project } => {
            let config = ConnectionConfig::new(DbKind::MySql);
            state.dialog = Some(Dialog::Connection(ConnectionDialog::new(project, config, Some(String::new()), true)));
        }
        Action::EditConnection { project, connection } => {
            let Some(config) = state.connection(project, connection).cloned() else { return };
            let password = backend.password(connection).map_err(|e| state.error(e)).ok();
            state.dialog = Some(Dialog::Connection(ConnectionDialog::new(project, config, password, false)));
        }
        Action::SaveConnection { project, config, password } => {
            save_connection(state, backend, project, config, password.as_deref());
        }
        Action::ConfirmDeleteConnection { project, connection } => {
            let Some(config) = state.connection(project, connection) else { return };
            state.dialog = Some(Dialog::Confirm {
                message: format!("接続「{}」を削除しますか？", config.display_name()),
                confirm_label: "削除".to_owned(),
                action: Action::DeleteConnection { project, connection },
            });
        }
        Action::DeleteConnection { project, connection } => delete_connection(state, backend, project, connection),
        Action::Refresh { project, connection } => {
            backend.close_shared_sessions(connection);
            let view = state.view_mut(project);
            view.tree.databases.remove(&connection);
            // Tables may have changed: completion reloads its catalog.
            for tab in &mut view.tabs {
                if let crate::tabs::Tab::Query(q) = tab
                    && q.connection == connection
                {
                    q.catalog = crate::state::Loadable::Idle;
                }
            }
        }
        Action::TestConnection { config, password } => {
            backend.test_connection(config, password, |s, result| {
                if let Some(Dialog::Connection(d)) = &mut s.dialog {
                    d.testing = false;
                    d.test_result = Some(result);
                }
            });
        }
        Action::FetchDatabaseList { config, password } => {
            backend.fetch_databases(config, password, |s, result| {
                if let Some(Dialog::Connection(d)) = &mut s.dialog {
                    d.apply_database_list(result.map(user_databases_first));
                }
            });
        }
        Action::LoadDatabases { project, connection } => load_databases(state, backend, project, connection),
        Action::LoadTables { project, connection, database } => load_tables(state, backend, project, connection, database),
        _ => {}
    }
}

fn save_connection(state: &mut State, backend: &Backend, project: Uuid, config: ConnectionConfig, password: Option<&str>) {
    let Some(p) = state.project(project).cloned() else { return };
    if let Some(Err(e)) = password.map(|pw| backend.set_password(config.id, pw)) {
        state.error(e);
    }
    let id = config.id;
    let name = config.display_name();
    state.replace_project(p.with_connection(config));
    backend.close_connection(id);
    state.view_mut(project).tree.databases.remove(&id);
    if state.notice.as_ref().is_none_or(|n| !n.is_error) {
        state.info(format!("接続「{name}」を保存しました"));
    }
}

fn delete_connection(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid) {
    let Some(p) = state.project(project).cloned() else { return };
    backend.close_connection(connection);
    if let Err(e) = backend.forget_password(connection) {
        state.error(e);
    }
    let view = state.view_mut(project);
    view.tree.databases.remove(&connection);
    view.tabs.retain(|t| t.connection() != connection);
    if view.active_tab.is_some_and(|id| view.tab_mut(id).is_none()) {
        view.active_tab = view.tabs.last().map(|t| t.id());
    }
    state.replace_project(p.without_connection(connection));
}

fn load_databases(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid) {
    let Some(config) = state.connection(project, connection).cloned() else { return };
    state.view_mut(project).tree.databases.insert(connection, Loadable::Loading);
    let key = shared_session(&config, None);
    let filter = config.clone();
    backend.run(&config, key, op(|c| c.list_databases().boxed()), move |s, _, result| {
        let config = filter;
        let loaded = match result {
            Ok(names) => Loadable::Ready(
                user_databases_first(names)
                    .into_iter()
                    .filter(|name| config.shows_database(name))
                    .map(|name| DbNode { name, tables: Loadable::Idle })
                    .collect(),
            ),
            Err(e) => Loadable::Failed(e),
        };
        s.view_mut(project).tree.databases.insert(connection, loaded);
    });
}

fn load_tables(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid, database: String) {
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(node) = state.view_mut(project).tree.db_node_mut(connection, &database) else { return };
    node.tables = Loadable::Loading;
    let key = shared_session(&config, Some(&database));
    let db = database.clone();
    let list = op(move |c| async move { c.list_tables(&db).await }.boxed());
    backend.run(&config, key, list, move |s, _, result| {
        if let Some(node) = s.view_mut(project).tree.db_node_mut(connection, &database) {
            node.tables = match result {
                Ok(tables) => Loadable::Ready(tables),
                Err(e) => Loadable::Failed(e),
            };
        }
    });
}

/// Databases every server creates for itself; listed after the user's own.
const SYSTEM_DATABASES: [&str; 5] = ["information_schema", "mysql", "performance_schema", "sys", "postgres"];

fn user_databases_first(names: Vec<String>) -> Vec<String> {
    let (system, user): (Vec<String>, Vec<String>) = names.into_iter().partition(|n| SYSTEM_DATABASES.contains(&n.as_str()));
    user.into_iter().chain(system).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_databases_go_last_keeping_order() {
        let names = ["information_schema", "app", "mysql", "blog"].map(String::from).to_vec();
        assert_eq!(user_databases_first(names), ["app", "blog", "information_schema", "mysql"]);
    }
}
