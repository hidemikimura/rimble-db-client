//! Everything the UI can ask for. Views only emit actions; `apply` carries them out.

use std::path::PathBuf;

use rimble_core::dump::DumpOptions;
use rimble_core::model::ConnectionConfig;
use rimble_core::sql::{RowChange, TableRef};
use uuid::Uuid;

/// Not `Debug`: some variants carry a password.
#[derive(Clone)]
pub enum Action {
    NewProject,
    RenameProject(Uuid),
    SaveProjectName { project: Option<Uuid>, name: String },
    ConfirmDeleteProject(Uuid),
    DeleteProject(Uuid),
    SelectProject(Uuid),

    AddConnection { project: Uuid },
    EditConnection { project: Uuid, connection: Uuid },
    /// `password: None` leaves the stored password as it is.
    SaveConnection { project: Uuid, config: ConnectionConfig, password: Option<String> },
    ConfirmDeleteConnection { project: Uuid, connection: Uuid },
    DeleteConnection { project: Uuid, connection: Uuid },
    /// Closes the shared sessions and forgets the loaded tree; query tabs keep theirs.
    Refresh { project: Uuid, connection: Uuid },

    LoadDatabases { project: Uuid, connection: Uuid },
    LoadTables { project: Uuid, connection: Uuid, database: String },

    OpenTable { project: Uuid, connection: Uuid, database: String, table: TableRef },
    OpenQuery { project: Uuid, connection: Uuid, database: Option<String> },
    SelectTab { project: Uuid, tab: u64 },
    CloseTab { project: Uuid, tab: u64, force: bool },

    LoadTable { project: Uuid, tab: u64 },
    /// Counts the rows the table tab's WHERE matches (for paging).
    CountRows { project: Uuid, tab: u64 },
    PrepareCommit { project: Uuid, tab: u64 },
    Commit { project: Uuid, tab: u64, changes: Vec<RowChange> },

    RunQuery { project: Uuid, tab: u64, sql: String },
    CancelQuery { project: Uuid, tab: u64 },
    SetQueryDatabase { project: Uuid, tab: u64, database: Option<String> },
    /// Loads the tables and columns the query tab's completion offers.
    LoadCatalog { project: Uuid, tab: u64 },
    DeleteHistoryEntry(Uuid),
    ConfirmClearHistory,
    ClearHistory,

    OpenExport { project: Uuid, tab: u64 },

    /// `table: None` designs a new table.
    OpenDesign { project: Uuid, connection: Uuid, database: String, table: Option<TableRef> },
    LoadDesign { project: Uuid, tab: u64 },
    ApplyDesign { project: Uuid, tab: u64 },
    ConfirmDropTable { project: Uuid, connection: Uuid, database: String, table: TableRef },
    DropTable { project: Uuid, connection: Uuid, database: String, table: TableRef },

    OpenDump { project: Uuid, connection: Uuid, database: String },
    StartDump { project: Uuid, connection: Uuid, database: String, options: DumpOptions, path: PathBuf },
    CancelDump,

    TestConnection { config: ConnectionConfig, password: String },
    /// Lists the databases of the connection being edited, to pick which the tree shows.
    FetchDatabaseList { config: ConnectionConfig, password: String },

    // Updates
    CheckForUpdates { manual: bool },
    /// Downloads and installs the available update, then restarts. Asks first when
    /// tabs have unsaved edits, unless `confirmed`.
    InstallUpdate { confirmed: bool },
    DismissUpdate,
    OpenUrl(String),
}
