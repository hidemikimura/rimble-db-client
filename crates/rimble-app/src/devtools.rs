//! Development-only scripted driver (feature `dev-tools`): runs UI steps from
//! `RIMBLE_SCRIPT` and saves screenshots, so the UI can be checked without a person.
//!
//! Steps are separated by `|`:
//! `conn:mysql:33306` · `open:<db>:<schema>:<table>` · `where:<clause>` · `checkupdate` · `installupdate` · `visibledbs:<a,b_*>` · `editconn` · `fetchdbs` · `limit:<rows per page>` · `nextpage` · `count` · `rowclick:<row>:<plain|shift|cmd>` · `query:<db>:<sql>` · `sql:<text>` · `complete` · `accept` · `format` · `history` · `historypick:<index>` ·
//! `edit:<row>:<col>:<value>` · `newrow` · `commit` · `export` · `dumpdialog:<db>` · `dump:<db>:<sql path>` ·
//! `design:<db>:<schema>:<table>` · `newtable:<db>` · `designname:<name>` · `designcol:<name>:<type>` ·
//! `designindex:<name>:<column>` · `designfk:<name>:<column>:<table>.<column>` · `designapply` · `droptable:<db>:<schema>:<table>` · `confirm` · `shot:<png path>` · `quit`

use std::sync::Arc;

use eframe::egui;
use rimble_core::edit::RowId;
use rimble_core::model::{ConnectionConfig, DbKind};
use rimble_core::sql::TableRef;

use crate::actions::Action;
use crate::backend::Backend;
use crate::state::State;
use crate::tabs::Tab;

/// Frames to wait after each step (local databases answer well within this).
const FRAMES_PER_STEP: u32 = 45;
const TEST_PASSWORD: &str = "rimble";

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
static FIRST_FRAME: std::sync::Once = std::sync::Once::new();

pub fn mark_start() {
    let _ = STARTED.set(std::time::Instant::now());
}

/// Prints the time from `main` to the first UI frame, once.
pub fn report_first_frame() {
    FIRST_FRAME.call_once(|| {
        if let Some(start) = STARTED.get() {
            eprintln!("first frame after {} ms", start.elapsed().as_millis());
        }
    });
}

pub struct Script {
    steps: Vec<String>,
    next: usize,
    wait: u32,
}

impl Script {
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var("RIMBLE_SCRIPT").ok()?;
        Some(Self { steps: raw.split('|').map(str::to_owned).collect(), next: 0, wait: FRAMES_PER_STEP })
    }

    /// Runs at most one step per call; returns actions for the controller.
    pub fn tick(&mut self, ctx: &egui::Context, state: &mut State, backend: &Backend) -> Vec<Action> {
        ctx.request_repaint();
        if self.wait > 0 {
            self.wait -= 1;
            return Vec::new();
        }
        let Some(step) = self.steps.get(self.next).cloned() else { return Vec::new() };
        self.next += 1;
        self.wait = FRAMES_PER_STEP;
        run_step(&step, ctx, state, backend)
    }
}

fn run_step(step: &str, ctx: &egui::Context, state: &mut State, backend: &Backend) -> Vec<Action> {
    let Some(project) = state.active_project else { return Vec::new() };
    let parts: Vec<&str> = step.splitn(4, ':').collect();
    let first_conn = state.project(project).and_then(|p| p.connections.last()).map(|c| c.id);
    let active_tab = state.views.get(&project).and_then(|v| v.active_tab);
    match parts.as_slice() {
        ["conn", kind, port] => {
            let kind = match *kind {
                "pg" => DbKind::Postgres,
                "mariadb" => DbKind::MariaDb,
                _ => DbKind::MySql,
            };
            let config = ConnectionConfig {
                name: format!("{} test", kind.label()),
                port: port.parse().unwrap_or(kind.default_port()),
                ..ConnectionConfig::new(kind)
            };
            backend.preset_password(config.id, TEST_PASSWORD);
            let updated = state.project(project).map(|p| p.with_connection(config));
            if let Some(p) = updated {
                state.replace_project(p);
            }
            state.view_mut(project).tree.force_open = true;
            Vec::new()
        }
        ["open", db, schema, table] => first_conn
            .map(|connection| Action::OpenTable {
                project,
                connection,
                database: (*db).to_owned(),
                table: TableRef::new(Some(schema), table),
            })
            .into_iter()
            .collect(),
        ["query", db, sql @ ..] => {
            let Some(connection) = first_conn else { return Vec::new() };
            crate::controller::apply(state, backend, Action::OpenQuery { project, connection, database: Some((*db).to_owned()) });
            let Some(tab) = state.views.get(&project).and_then(|v| v.active_tab) else { return Vec::new() };
            let sql = sql.join(":");
            if let Some(Tab::Query(q)) = state.tab_mut(project, tab) {
                q.sql = sql.clone();
            }
            vec![Action::RunQuery { project, tab, sql }]
        }
        ["edit", row, col, value] => {
            if let Some(Tab::Table(t)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                let (row, col) = (row.parse().unwrap_or(0), col.parse().unwrap_or(0));
                t.edits = t.edits.with_cell(&t.data, RowId::Existing(row), col, Some((*value).to_owned()));
            }
            Vec::new()
        }
        ["editnew", row, col, value] => {
            if let Some(Tab::Table(t)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                let (row, col) = (row.parse().unwrap_or(0), col.parse().unwrap_or(0));
                t.edits = t.edits.with_cell(&t.data, RowId::New(row), col, Some((*value).to_owned()));
            }
            Vec::new()
        }
        ["newrow"] => {
            if let Some(Tab::Table(t)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                t.edits = t.edits.with_new_row();
            }
            Vec::new()
        }
        ["commit"] => active_tab.map(|tab| Action::PrepareCommit { project, tab }).into_iter().collect(),
        ["export"] => active_tab.map(|tab| Action::OpenExport { project, tab }).into_iter().collect(),
        ["confirm"] => match state.dialog.take() {
            Some(crate::dialogs::Dialog::Commit { project, tab, changes, .. }) => vec![Action::Commit { project, tab, changes }],
            Some(crate::dialogs::Dialog::Confirm { action, .. }) => vec![action],
            other => {
                state.dialog = other;
                Vec::new()
            }
        },
        ["design", db, schema, table] => first_conn
            .map(|connection| Action::OpenDesign {
                project,
                connection,
                database: (*db).to_owned(),
                table: Some(TableRef::new(Some(schema), table)),
            })
            .into_iter()
            .collect(),
        ["newtable", db] => first_conn
            .map(|connection| Action::OpenDesign { project, connection, database: (*db).to_owned(), table: None })
            .into_iter()
            .collect(),
        ["designname", name] => {
            if let Some(Tab::Design(d)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                d.design.name = (*name).to_owned();
            }
            Vec::new()
        }
        ["designcol", name, ty] => {
            if let Some(Tab::Design(d)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                d.design.columns.push(rimble_core::ddl::ColumnDef::new(*name, *ty));
            }
            Vec::new()
        }
        ["designindex", name, column] => {
            if let Some(Tab::Design(d)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                let kind = rimble_core::ddl::IndexKind::Index;
                d.design.indexes.push(rimble_core::ddl::IndexDef::new(kind, *name, vec![(*column).to_owned()]));
            }
            Vec::new()
        }
        ["designfk", name, column, target] => {
            let (ref_table, ref_column) = target.split_once('.').unwrap_or((target, "id"));
            if let Some(Tab::Design(d)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                d.design.foreign_keys.push(rimble_core::ddl::ForeignKeyDef {
                    name: (*name).to_owned(),
                    columns: vec![(*column).to_owned()],
                    ref_table: TableRef::new(None, ref_table),
                    ref_columns: vec![(*ref_column).to_owned()],
                    on_delete: rimble_core::ddl::FkAction::Cascade,
                    ..Default::default()
                });
            }
            Vec::new()
        }
        ["droptable", db, schema, table] => first_conn
            .map(|connection| Action::ConfirmDropTable {
                project,
                connection,
                database: (*db).to_owned(),
                table: TableRef::new(Some(schema), table),
            })
            .into_iter()
            .collect(),
        ["limit", n] => {
            if let Some(Tab::Table(t)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                t.limit = n.parse().unwrap_or(t.limit);
                t.page = 0;
            }
            active_tab.map(|tab| Action::LoadTable { project, tab }).into_iter().collect()
        }
        ["nextpage"] => {
            if let Some(Tab::Table(t)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                t.page += 1;
            }
            active_tab.map(|tab| Action::LoadTable { project, tab }).into_iter().collect()
        }
        ["rowclick", row, mode] => {
            let mode = match *mode {
                "shift" => crate::grid::ClickMode::Extend,
                "cmd" => crate::grid::ClickMode::Toggle,
                _ => crate::grid::ClickMode::Replace,
            };
            let row = row.parse().unwrap_or(0);
            match active_tab.and_then(|id| state.tab_mut(project, id)) {
                Some(Tab::Table(t)) => t.grid.click_row_in_load_order(row, mode),
                Some(Tab::Query(q)) => q.grid.click_row_in_load_order(row, mode),
                _ => {}
            }
            Vec::new()
        }
        ["count"] => active_tab.map(|tab| Action::CountRows { project, tab }).into_iter().collect(),
        ["visibledbs", patterns] => {
            let Some(connection) = first_conn else { return Vec::new() };
            let updated = state.project(project).and_then(|p| {
                let config = p.connections.iter().find(|c| c.id == connection)?;
                let visible_databases = patterns.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
                Some(p.with_connection(ConnectionConfig { visible_databases, ..config.clone() }))
            });
            if let Some(p) = updated {
                state.replace_project(p);
            }
            vec![Action::Refresh { project, connection }]
        }
        ["editconn"] => first_conn.map(|connection| Action::EditConnection { project, connection }).into_iter().collect(),
        ["fetchdbs"] => match &state.dialog {
            Some(crate::dialogs::Dialog::Connection(d)) => {
                vec![Action::FetchDatabaseList { config: d.config.clone(), password: TEST_PASSWORD.to_owned() }]
            }
            _ => Vec::new(),
        },
        ["checkupdate"] => vec![Action::CheckForUpdates { manual: true }],
        ["installupdate"] => vec![Action::InstallUpdate { confirmed: true }],
        ["where", clause] => {
            if let Some(Tab::Table(t)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                t.where_clause = (*clause).to_owned();
            }
            Vec::new()
        }
        ["designapply"] => active_tab.map(|tab| Action::ApplyDesign { project, tab }).into_iter().collect(),
        ["dumpdialog", db] => first_conn
            .map(|connection| Action::OpenDump { project, connection, database: (*db).to_owned() })
            .into_iter()
            .collect(),
        ["dump", db, path] => first_conn
            .map(|connection| Action::StartDump {
                project,
                connection,
                database: (*db).to_owned(),
                options: rimble_core::dump::DumpOptions::default(),
                path: (*path).into(),
            })
            .into_iter()
            .collect(),
        ["close-dialog"] => {
            state.dialog = None;
            Vec::new()
        }
        ["shot", path] => {
            let path = (*path).to_owned();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                if let Err(e) = save_png(&path, &image) {
                    eprintln!("screenshot failed: {e}");
                }
            })));
            Vec::new()
        }
        ["sql", text @ ..] => {
            if let Some(Tab::Query(q)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                q.sql = text.join(":");
            }
            Vec::new()
        }
        ["history"] => {
            if let Some(Tab::Query(q)) = active_tab.and_then(|id| state.tab_mut(project, id)) {
                q.history_open = true;
            }
            Vec::new()
        }
        ["historypick", index] => {
            let sql = index.parse::<usize>().ok().and_then(|i| state.history.entries.get(i)).map(|e| e.sql.clone());
            if let (Some(sql), Some(Tab::Query(q))) = (sql, active_tab.and_then(|id| state.tab_mut(project, id))) {
                q.paste(ctx, &sql, false);
            }
            Vec::new()
        }
        ["complete"] | ["accept"] | ["format"] => {
            let dialect = first_conn.and_then(|c| state.connection(project, c)).map(|c| c.kind.dialect());
            if let (Some(dialect), Some(Tab::Query(q))) = (dialect, active_tab.and_then(|id| state.tab_mut(project, id))) {
                match parts[0] {
                    "complete" => q.complete_at_end(ctx, dialect),
                    "accept" => q.accept_completion(ctx),
                    _ => q.format(ctx, dialect),
                }
            }
            Vec::new()
        }
        ["quit"] => {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            Vec::new()
        }
        _ => {
            eprintln!("unknown step: {step}");
            Vec::new()
        }
    }
}

fn save_png(path: &str, image: &Arc<egui::ColorImage>) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let [w, h] = image.resolution();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
    writer.write_image_data(&bytes).map_err(|e| e.to_string())
}
