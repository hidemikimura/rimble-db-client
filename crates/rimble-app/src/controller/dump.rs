//! Database dumps: open the dialog, run the dump on its own session, report back.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::FutureExt;
use rimble_core::dump::{DumpOptions, DumpProgress, DumpStats, dump};
use uuid::Uuid;

use crate::actions::Action;
use crate::backend::{Backend, SessionKey, op};
use crate::dialogs::{Dialog, DumpDialog, DumpJob};
use crate::state::{Loadable, State};

pub fn apply(state: &mut State, backend: &Backend, action: Action) {
    match action {
        Action::OpenDump { project, connection, database } => open(state, project, connection, database),
        Action::StartDump { project, connection, database, options, path } => {
            start(state, backend, project, connection, database, options, path);
        }
        Action::CancelDump => cancel(state, backend),
        _ => {}
    }
}

fn open(state: &mut State, project: Uuid, connection: Uuid, database: String) {
    let Some(name) = state.connection(project, connection).map(|c| c.display_name()) else { return };
    let tables = state.view_mut(project).tree.db_node_mut(connection, &database).and_then(|node| match &node.tables {
        Loadable::Ready(tables) => Some(tables.clone()),
        _ => None,
    });
    state.dialog = Some(Dialog::Dump(DumpDialog::new(project, connection, database, name, tables)));
}

fn dump_dialog(state: &mut State) -> Option<&mut DumpDialog> {
    match state.dialog.as_mut() {
        Some(Dialog::Dump(d)) => Some(d),
        _ => None,
    }
}

fn start(
    state: &mut State,
    backend: &Backend,
    project: Uuid,
    connection: Uuid,
    database: String,
    options: DumpOptions,
    path: PathBuf,
) {
    let Some(config) = state.connection(project, connection).cloned() else { return };
    // A session of its own: the dump changes session settings and holds a snapshot transaction.
    let key = SessionKey { connection, database: Some(database.clone()), owner: Some(state.next_tab_id()) };
    let Some(dialog) = dump_dialog(state) else { return };
    let file = match File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            dialog.result = Some(Err(format!("ファイルを作成できませんでした: {e}")));
            return;
        }
    };
    let progress = Arc::new(Mutex::new(DumpProgress::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    dialog.job = Some(DumpJob { key: key.clone(), path: path.clone(), progress: progress.clone(), cancel: cancel.clone() });

    let repaint = backend.repaint_handle();
    let work = op(move |conn| {
        async move {
            let mut out = BufWriter::new(file);
            let mut report = |p: &DumpProgress| {
                *progress.lock().unwrap_or_else(PoisonError::into_inner) = p.clone();
                repaint.request_repaint();
            };
            dump(conn, &database, &options, &mut out, &mut report, &cancel).await
        }
        .boxed()
    });
    let done_key = key.clone();
    backend.run(&config, key, work, move |s, b, result| {
        b.close_session(&done_key);
        finish(s, &path, result);
    });
}

fn finish(state: &mut State, path: &Path, result: Result<DumpStats, String>) {
    let file_name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let message = match result {
        Ok(stats) => Ok(format!("{file_name} に保存しました（{} テーブル・{} 行）", stats.tables, stats.rows)),
        // An incomplete script would restore half a database, so it is removed.
        Err(e) => Err(match std::fs::remove_file(path) {
            Ok(()) => format!("{e}（途中までのファイルは削除しました）"),
            Err(rm) => format!("{e}（途中までのファイル {file_name} を削除できませんでした: {rm}）"),
        }),
    };
    match &message {
        Ok(text) => state.info(text.clone()),
        Err(text) => state.error(text.clone()),
    }
    if let Some(dialog) = dump_dialog(state) {
        dialog.job = None;
        dialog.result = Some(message);
    }
}

fn cancel(state: &mut State, backend: &Backend) {
    let Some(job) = dump_dialog(state).and_then(|d| d.job.as_ref()) else { return };
    job.cancel.store(true, Ordering::Relaxed);
    // Also stop the statement running now, so a long table read ends promptly.
    backend.cancel(&job.key);
}
