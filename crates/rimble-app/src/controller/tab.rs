//! Tab actions: opening, closing, loading tables, committing and running queries.

use std::sync::Arc;

use futures_util::FutureExt;
use rimble_core::history::HistoryEntry;
use rimble_core::result::ResultSet;
use rimble_core::sql::{RowChange, TableRef, build_count, build_select};
use uuid::Uuid;

use crate::actions::Action;
use crate::backend::{Backend, op};
use crate::dialogs::{Dialog, ExportDialog, ExportRows};
use crate::state::{Loadable, State, shared_session};
use crate::tabs::query_tab::QUERY_MAX_ROWS;
use crate::tabs::{QueryTab, Tab, TableTab};

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::OpenTable { project, connection, database, table } => open_table(state, backend, project, connection, database, table),
        Action::OpenQuery { project, connection, database } => open_query(state, project, connection, database),
        Action::SelectTab { project, tab } => state.view_mut(project).active_tab = Some(tab),
        Action::CloseTab { project, tab, force } => close_tab(state, backend, project, tab, force),
        Action::LoadTable { project, tab } => load_table(state, backend, project, tab),
        Action::CountRows { project, tab } => count_rows(state, backend, project, tab),
        Action::PrepareCommit { project, tab } => prepare_commit(state, project, tab),
        Action::Commit { project, tab, changes } => commit(state, backend, project, tab, changes),
        Action::RunQuery { project, tab, sql } => run_query(state, backend, project, tab, sql),
        Action::CancelQuery { project, tab } => {
            if let Some(Tab::Query(q)) = state.tab_mut(project, tab) {
                backend.cancel(&q.session_key());
            }
        }
        Action::SetQueryDatabase { project, tab, database } => {
            if let Some(Tab::Query(q)) = state.tab_mut(project, tab) {
                backend.close_session(&q.session_key());
                q.database = database;
                q.catalog = Loadable::Idle;
            }
        }
        Action::LoadCatalog { project, tab } => load_catalog(state, backend, project, tab),
        Action::OpenExport { project, tab } => open_export(state, project, tab),
        _ => {}
    }
}

fn open_table(state: &mut State, backend: &Backend, project: Uuid, connection: Uuid, database: String, table: TableRef) {
    let existing = state.view_mut(project).tabs.iter().find_map(|t| match t {
        Tab::Table(tt) if tt.connection == connection && tt.database == database && tt.table == table => Some(tt.id),
        _ => None,
    });
    if let Some(id) = existing {
        state.view_mut(project).active_tab = Some(id);
        return;
    }
    let id = state.next_tab_id();
    let view = state.view_mut(project);
    view.tabs.push(Tab::Table(TableTab::new(id, connection, database, table)));
    view.active_tab = Some(id);
    load_table(state, backend, project, id);
}

fn open_query(state: &mut State, project: Uuid, connection: Uuid, database: Option<String>) {
    let Some(config) = state.connection(project, connection) else { return };
    let name = config.display_name();
    let id = state.next_tab_id();
    let view = state.view_mut(project);
    let number = view.tabs.iter().filter(|t| matches!(t, Tab::Query(_))).count() + 1;
    let title = format!("クエリ {number} — {name}");
    view.tabs.push(Tab::Query(QueryTab::new(id, connection, database, title)));
    view.active_tab = Some(id);
}

fn close_tab(state: &mut State, backend: &Backend, project: Uuid, tab: u64, force: bool) {
    let view = state.view_mut(project);
    let Some(index) = view.tabs.iter().position(|t| t.id() == tab) else { return };
    if !force && view.tabs[index].has_unsaved_changes() {
        let title = view.tabs[index].title();
        state.dialog = Some(Dialog::Confirm {
            message: format!("「{title}」には未コミットの変更があります。破棄して閉じますか？"),
            confirm_label: "破棄して閉じる".to_owned(),
            action: Action::CloseTab { project, tab, force: true },
        });
        return;
    }
    if let Tab::Query(q) = view.tabs.remove(index) {
        backend.close_session(&q.session_key());
    }
    if view.active_tab == Some(tab) {
        view.active_tab = view.tabs.get(index.min(view.tabs.len().saturating_sub(1))).map(Tab::id);
    }
}

fn load_table(state: &mut State, backend: &Backend, project: Uuid, tab: u64) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(Tab::Table(t)) = state.tab_mut(project, tab) else { return };
    if !t.edits.is_empty() {
        t.status = Some(Err("未コミットの変更があります。コミットするか破棄してから再読み込みしてください".to_owned()));
        return;
    }
    t.loading = true;
    // One row more than a page tells whether a next page exists.
    let sql = build_select(config.kind.dialect(), &t.table, &t.where_clause, &t.order_by, t.limit + 1, t.offset());
    let table = t.table.clone();
    let cached_schema = t.schema.clone();
    let key = shared_session(&config, Some(&t.database));
    let load = op(move |c| {
        async move {
            let schema = match cached_schema {
                Some(s) => s,
                None => c.table_schema(&table).await?,
            };
            let report = c.query(&sql, usize::MAX).await?;
            Ok((schema, report))
        }
        .boxed()
    });
    backend.run(&config, key, load, move |s, _, result| {
        if let Some(Tab::Table(t)) = s.tab_mut(project, tab) {
            t.apply_loaded(result);
        }
    });
}

fn count_rows(state: &mut State, backend: &Backend, project: Uuid, tab: u64) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(Tab::Table(t)) = state.tab_mut(project, tab) else { return };
    t.counting = true;
    let sql = build_count(config.kind.dialect(), &t.table, &t.where_clause);
    let key = shared_session(&config, Some(&t.database));
    let count = op(move |c| async move { c.query(&sql, 1).await }.boxed());
    backend.run(&config, key, count, move |s, _, result| {
        if let Some(Tab::Table(t)) = s.tab_mut(project, tab) {
            t.apply_count(result);
        }
    });
}

fn prepare_commit(state: &mut State, project: Uuid, tab: u64) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(dialect) = state.connection(project, connection).map(|c| c.kind.dialect()) else { return };
    let Some(Tab::Table(t)) = state.tab_mut(project, tab) else { return };
    match t.edits.to_changes(&t.data, t.primary_key()) {
        Ok(changes) => {
            let preview = changes.iter().map(|c| format!("{};", c.to_sql(dialect, &t.table))).collect::<Vec<_>>().join("\n");
            state.dialog = Some(Dialog::Commit { project, tab, preview, changes });
        }
        Err(e) => t.status = Some(Err(e)),
    }
}

fn commit(state: &mut State, backend: &Backend, project: Uuid, tab: u64, changes: Vec<RowChange>) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(Tab::Table(t)) = state.tab_mut(project, tab) else { return };
    t.loading = true;
    let table = t.table.clone();
    let key = shared_session(&config, Some(&t.database));
    let apply_changes = op(move |c| async move { c.apply_changes(&table, &changes).await }.boxed());
    backend.run(&config, key, apply_changes, move |s, b, result| {
        let Some(Tab::Table(t)) = s.tab_mut(project, tab) else { return };
        t.loading = false;
        match result {
            Ok(rows) => {
                t.edits = Default::default();
                t.total = None; // rows may have been added or deleted
                s.info(format!("コミットしました（{rows}行）"));
                super::apply(s, b, Action::LoadTable { project, tab });
            }
            Err(e) => t.status = Some(Err(format!("コミットできませんでした（ロールバック済み）: {e}"))),
        }
    });
}

fn run_query(state: &mut State, backend: &Backend, project: Uuid, tab: u64, sql: String) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(Tab::Query(q)) = state.tab_mut(project, tab) else { return };
    q.running = true;
    q.status = None;
    let database = q.database.clone();
    let started = std::time::Instant::now();
    let query_sql = sql.clone();
    let run = op(move |c| async move { c.query(&query_sql, QUERY_MAX_ROWS).await }.boxed());
    backend.run(&config, q.session_key(), run, move |s, _, result| {
        let (elapsed, error) = match &result {
            Ok(report) => (report.elapsed, None),
            Err(e) => (started.elapsed(), Some(e.clone())),
        };
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        s.record_history(HistoryEntry::new(sql, connection, database, elapsed_ms, error));
        if let Some(Tab::Query(q)) = s.tab_mut(project, tab) {
            q.apply_result(result);
        }
    });
}

/// Reads tables and columns on the database's shared session, so a long query
/// running in the tab does not hold completion back.
fn load_catalog(state: &mut State, backend: &Backend, project: Uuid, tab: u64) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(config) = state.connection(project, connection).cloned() else { return };
    let Some(Tab::Query(q)) = state.tab_mut(project, tab) else { return };
    q.catalog = Loadable::Loading;
    let database = q.database.clone().or_else(|| Some(config.database.clone()).filter(|d| !d.is_empty()));
    let key = shared_session(&config, database.as_deref());
    let load = op(move |c| async move { c.catalog(database.as_deref()).await }.boxed());
    backend.run(&config, key, load, move |s, _, result| {
        if let Some(Tab::Query(q)) = s.tab_mut(project, tab) {
            q.catalog = match result {
                Ok(catalog) => Loadable::Ready(std::sync::Arc::new(catalog)),
                Err(e) => Loadable::Failed(e),
            };
        }
    });
}

/// What to export: every loaded row when `picked` is empty, else only those rows.
fn only_rows(data: &Arc<ResultSet>, picked: &[usize]) -> ExportRows {
    if picked.is_empty() {
        ExportRows::All(data.clone())
    } else {
        ExportRows::Selected(Arc::new(data.with_rows(picked)))
    }
}

fn open_export(state: &mut State, project: Uuid, tab: u64) {
    let Some(connection) = state.tab_mut(project, tab).map(|t| t.connection()) else { return };
    let Some(dialect) = state.connection(project, connection).map(|c| c.kind.dialect()) else { return };
    let dialog = match state.tab_mut(project, tab) {
        Some(Tab::Table(t)) => {
            let data = only_rows(&t.data, &t.export_rows());
            ExportDialog::new(data, dialect, Some(&t.table), t.primary_key())
        }
        Some(Tab::Query(q)) => match &q.result {
            Some(data) => ExportDialog::new(only_rows(data, &q.export_rows()), dialect, None, &[]),
            None => return,
        },
        Some(Tab::Design(_)) | None => return,
    };
    state.dialog = Some(Dialog::Export(dialog));
}
