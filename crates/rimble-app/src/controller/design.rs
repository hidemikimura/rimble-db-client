//! Table designer: open, load, apply changes, and drop tables.

use futures_util::FutureExt;
use rimble_core::ddl::{self, load_design};
use rimble_core::model::DbKind;
use rimble_core::sql::TableRef;
use uuid::Uuid;

use crate::actions::Action;
use crate::backend::{Backend, op};
use crate::dialogs::Dialog;
use crate::state::{State, shared_session};
use crate::tabs::{DesignTab, Tab};

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::OpenDesign { project, connection, database, table } => open(state, backend, project, connection, database, table),
        Action::LoadDesign { project, tab } => load(state, backend, project, tab),
        Action::ApplyDesign { project, tab } => apply_design(state, backend, project, tab),
        Action::ConfirmDropTable { project, connection, database, table } => confirm_drop(state, project, connection, database, table),
        Action::DropTable { project, connection, database, table } => drop_table(state, backend, project, connection, database, table),
        _ => {}
    }
}

fn open(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid, database: String, table: Option<TableRef>) {
    let Some(config) = state.connection(project, connection).cloned() else { return };
    if let Some(table) = &table {
        let existing = state.view_mut(project).tabs.iter().find_map(|t| match t {
            Tab::Design(d) if d.connection == connection && d.database == database && d.original.is_some() && &d.table() == table => {
                Some(d.id)
            }
            _ => None,
        });
        if let Some(id) = existing {
            state.view_mut(project).active_tab = Some(id);
            return;
        }
    }
    let id = state.next_tab_id();
    let tab = match &table {
        Some(t) => DesignTab::existing(id, connection, database.clone(), t),
        None => {
            // MySQL tables live in the database itself; PostgreSQL ones in a schema.
            let schema = if config.kind == DbKind::Postgres { "public".to_owned() } else { database.clone() };
            DesignTab::new_table(id, connection, database, Some(schema), config.kind.dialect())
        }
    };
    let view = state.view_mut(project);
    view.tabs.push(Tab::Design(tab));
    view.active_tab = Some(id);
    if table.is_some() {
        load(state, backend, project, id);
    }
}

fn design_tab(state: &mut State, project: Uuid, tab: u64) -> Option<&mut DesignTab> {
    match state.tab_mut(project, tab) {
        Some(Tab::Design(d)) => Some(d),
        _ => None,
    }
}

fn load(state: &mut State, backend: &Backend, project: Uuid, tab: u64) {
    let Some(connection) = design_tab(state, project, tab).map(|d| d.connection) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(d) = design_tab(state, project, tab) else { return };
    d.loading = true;
    let table = d.table();
    let key = shared_session(&config, Some(&d.database));
    let work = op(move |c| async move { load_design(c, &table).await }.boxed());
    backend.run(&config, key, work, move |s, _, result| {
        if let Some(d) = design_tab(s, project, tab) {
            d.apply_loaded(result);
        }
    });
}

fn apply_design(state: &mut State, backend: &Backend, project: Uuid, tab: u64) {
    let Some(connection) = design_tab(state, project, tab).map(|d| d.connection) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(d) = design_tab(state, project, tab) else { return };
    let statements = match d.statements(config.kind.dialect()) {
        Ok(s) if s.is_empty() => return,
        Ok(s) => s,
        Err(e) => {
            d.status = Some(Err(e));
            return;
        }
    };
    d.applying = true;
    d.status = None;
    let before = d.original.as_ref().map(|o| o.table_ref());
    let after = d.design.table_ref();
    let database = d.database.clone();
    let key = shared_session(&config, Some(&database));
    let work = op(move |c| async move { ddl::apply(c, &statements).await }.boxed());
    backend.run(&config, key, work, move |s, b, result| {
        let Some(d) = design_tab(s, project, tab) else { return };
        d.applying = false;
        match result {
            Ok(()) => {
                let created = before.is_none();
                d.status = Some(Ok(if created { "テーブルを作成しました".to_owned() } else { "変更を反映しました".to_owned() }));
                // Load what the server now has, under the (possibly new) name.
                d.original = Some(rimble_core::ddl::TableDesign { schema: after.schema.clone(), name: after.name.clone(), ..Default::default() });
                d.design = d.original.clone().unwrap_or_default();
                load(s, b, project, tab);
                after_table_changed(s, b, project, connection, &database, before.as_ref(), &after);
            }
            Err(e) => d.status = Some(Err(e)),
        }
    });
}

/// Refreshes the tree and reloads table tabs showing the changed table.
fn after_table_changed(
    state: &mut State,
    backend: &Backend,
    project: Uuid,
    connection: Uuid,
    database: &str,
    before: Option<&TableRef>,
    after: &TableRef,
) {
    crate::controller::apply(state, backend, Action::LoadTables { project, connection, database: database.to_owned() });
    let Some(before) = before else { return };
    let mut reload = Vec::new();
    for t in state.view_mut(project).tabs.iter_mut() {
        if let Tab::Table(tt) = t
            && tt.connection == connection
            && tt.database == database
            && &tt.table == before
        {
            tt.table = after.clone();
            tt.schema = None; // columns may have changed
            reload.push(tt.id);
        }
    }
    for tab in reload {
        crate::controller::apply(state, backend, Action::LoadTable { project, tab });
    }
}

fn confirm_drop(state: &mut State, project: Uuid, connection: Uuid, database: String, table: TableRef) {
    let Some(config) = state.connection(project, connection) else { return };
    let sql = ddl::drop_table(config.kind.dialect(), &table);
    state.dialog = Some(Dialog::Confirm {
        message: format!(
            "テーブル {} を削除します。中のデータもすべて消え、元に戻せません。\n\n{sql};",
            table.label()
        ),
        confirm_label: "削除する".to_owned(),
        action: Action::DropTable { project, connection, database, table },
    });
}

fn drop_table(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid, database: String, table: TableRef) {
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let sql = ddl::drop_table(config.kind.dialect(), &table);
    let key = shared_session(&config, Some(&database));
    let work = op(move |c| async move { ddl::apply(c, &[sql]).await }.boxed());
    backend.run(&config, key, work, move |s, b, result| match result {
        Ok(()) => {
            s.info(format!("テーブル {} を削除しました", table.label()));
            close_tabs_of(s, b, project, connection, &database, &table);
            crate::controller::apply(s, b, Action::LoadTables { project, connection, database });
        }
        Err(e) => s.error(format!("テーブル {} を削除できませんでした: {e}", table.label())),
    });
}

fn close_tabs_of(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid, database: &str, table: &TableRef) {
    let ids: Vec<u64> = state
        .view_mut(project)
        .tabs
        .iter()
        .filter(|t| match t {
            Tab::Table(tt) => tt.connection == connection && tt.database == database && &tt.table == table,
            Tab::Design(d) => d.connection == connection && d.database == database && d.original.is_some() && &d.table() == table,
            Tab::Query(_) => false,
        })
        .map(Tab::id)
        .collect();
    for tab in ids {
        crate::controller::apply(state, backend, Action::CloseTab { project, tab, force: true });
    }
}
