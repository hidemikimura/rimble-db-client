//! Application state: saved projects plus the UI state of each project.

use std::collections::HashMap;
use std::path::PathBuf;

use rimble_core::history::{self, HistoryEntry, QueryHistory};
use rimble_core::model::{ConnectionConfig, DbKind, Project};
use rimble_core::sql::TableRef;
use rimble_core::storage::{self, Workspace};
use uuid::Uuid;

use crate::backend::SessionKey;
use crate::dialogs::Dialog;
use crate::tabs::Tab;

/// Something fetched in the background.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DbNode {
    pub name: String,
    pub tables: Loadable<Vec<TableRef>>,
}

/// A node of the left-panel tree, used for expansion and selection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeKey {
    Connection(Uuid),
    Database(Uuid, String),
    Tables(Uuid, String),
    Table(Uuid, String, TableRef),
}

/// Left-panel tree: connection → databases → tables.
#[derive(Debug, Default)]
pub struct TreeState {
    pub databases: HashMap<Uuid, Loadable<Vec<DbNode>>>,
    pub expanded: std::collections::HashSet<NodeKey>,
    pub selected: Option<NodeKey>,
    pub filter: String,
    /// Keeps every node expanded (used by the development script driver).
    pub force_open: bool,
}

impl TreeState {
    pub fn is_expanded(&self, key: &NodeKey) -> bool {
        self.force_open || self.expanded.contains(key)
    }

    pub fn toggle(&mut self, key: NodeKey) {
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
        }
    }

    pub fn db_node_mut(&mut self, connection: Uuid, database: &str) -> Option<&mut DbNode> {
        match self.databases.get_mut(&connection) {
            Some(Loadable::Ready(nodes)) => nodes.iter_mut().find(|n| n.name == database),
            _ => None,
        }
    }

    /// The tables the tree has loaded for one database (empty if not loaded yet).
    pub fn table_names(&self, connection: Uuid, database: &str) -> Vec<TableRef> {
        match self.databases.get(&connection) {
            Some(Loadable::Ready(nodes)) => nodes
                .iter()
                .find(|n| n.name == database)
                .and_then(|n| match &n.tables {
                    Loadable::Ready(tables) => Some(tables.clone()),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub fn database_names(&self, connection: Uuid) -> Vec<String> {
        match self.databases.get(&connection) {
            Some(Loadable::Ready(nodes)) => nodes.iter().map(|n| n.name.clone()).collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct ProjectView {
    pub tree: TreeState,
    pub tabs: Vec<Tab>,
    pub active_tab: Option<u64>,
}

impl ProjectView {
    pub fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id() == id)
    }
}

pub struct State {
    storage_path: Option<PathBuf>,
    pub workspace: Workspace,
    pub views: HashMap<Uuid, ProjectView>,
    pub active_project: Option<Uuid>,
    pub dialog: Option<Dialog>,
    /// Message shown in the status bar (errors and confirmations).
    pub notice: Option<Notice>,
    pub updater: crate::update::Updater,
    /// SQL run in query tabs, newest first.
    pub history: QueryHistory,
    history_path: Option<PathBuf>,
    next_tab_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

/// Name of the project created on first launch.
const FIRST_PROJECT_NAME: &str = "マイプロジェクト";

impl State {
    pub fn load() -> Self {
        // RIMBLE_DATA_FILE points at another projects file (handy for testing).
        let storage_path = std::env::var_os("RIMBLE_DATA_FILE").map(PathBuf::from).or_else(storage::default_path);
        let (mut workspace, notice) = match storage_path.as_deref().map(storage::load) {
            Some(Ok(ws)) => (ws, None),
            Some(Err(e)) => (Workspace::default(), Some(Notice { text: unreadable_notice(storage_path.as_deref(), e), is_error: true })),
            None => (Workspace::default(), Some(Notice { text: "保存先フォルダが見つかりません".into(), is_error: true })),
        };
        if workspace.projects.is_empty() {
            workspace.projects.push(Project::new(FIRST_PROJECT_NAME));
        }
        let active_project = workspace.projects.first().map(|p| p.id);
        let history_path = storage_path.as_deref().map(history::path_next_to);
        let (history, notice) = match history_path.as_deref().map(history::load) {
            Some(Err(e)) => (QueryHistory::default(), notice.or(Some(Notice { text: format!("履歴を読み込めません: {e}"), is_error: true }))),
            Some(Ok(h)) => (h, notice),
            None => (QueryHistory::default(), notice),
        };
        Self {
            storage_path,
            workspace,
            views: HashMap::new(),
            active_project,
            dialog: None,
            notice,
            updater: crate::update::Updater::default(),
            history,
            history_path,
            next_tab_id: 1,
        }
    }

    pub fn save(&mut self) {
        let Some(path) = self.storage_path.clone() else { return };
        if let Err(e) = storage::save(&path, &self.workspace) {
            self.error(e);
        }
    }

    /// Replaces the history and saves it.
    pub fn replace_history(&mut self, updated: QueryHistory) {
        self.history = updated;
        let Some(path) = self.history_path.clone() else { return };
        if let Err(e) = history::save(&path, &self.history) {
            self.error(format!("履歴を保存できません: {e}"));
        }
    }

    pub fn record_history(&mut self, entry: HistoryEntry) {
        let updated = self.history.with_entry(entry);
        self.replace_history(updated);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { text: text.into(), is_error: true });
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { text: text.into(), is_error: false });
    }

    pub fn project(&self, id: Uuid) -> Option<&Project> {
        self.workspace.projects.iter().find(|p| p.id == id)
    }

    /// Replaces a project with an updated copy and saves.
    pub fn replace_project(&mut self, updated: Project) {
        if let Some(slot) = self.workspace.projects.iter_mut().find(|p| p.id == updated.id) {
            *slot = updated;
        }
        self.save();
    }

    pub fn connection(&self, project: Uuid, connection: Uuid) -> Option<&ConnectionConfig> {
        self.project(project)?.connections.iter().find(|c| c.id == connection)
    }

    pub fn view_mut(&mut self, project: Uuid) -> &mut ProjectView {
        self.views.entry(project).or_default()
    }

    pub fn tab_mut(&mut self, project: Uuid, tab: u64) -> Option<&mut Tab> {
        self.views.get_mut(&project)?.tab_mut(tab)
    }

    pub fn next_tab_id(&mut self) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        id
    }
}

/// Moves the unreadable file aside (so saving can't destroy it) and explains.
fn unreadable_notice(path: Option<&std::path::Path>, error: String) -> String {
    match path.map(storage::back_up_unreadable) {
        Some(Ok(backup)) => format!("{error}。元のファイルを {} に退避しました", backup.display()),
        Some(Err(e)) => format!("{error}。{e}"),
        None => error,
    }
}

/// The session shared by the tree and table tabs of one database.
/// PostgreSQL needs a session per database; MySQL can reach every database from one.
pub fn shared_session(config: &ConnectionConfig, database: Option<&str>) -> SessionKey {
    let database = match config.kind {
        DbKind::Postgres => database.map(str::to_owned),
        DbKind::MySql | DbKind::MariaDb => None,
    };
    SessionKey { connection: config.id, database, owner: None }
}
