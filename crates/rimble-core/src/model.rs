//! Persistent data model: projects and their connection settings.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Supported database engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DbKind {
    MySql,
    MariaDb,
    Postgres,
}

impl DbKind {
    pub const ALL: [DbKind; 3] = [DbKind::MySql, DbKind::MariaDb, DbKind::Postgres];

    pub fn label(self) -> &'static str {
        match self {
            DbKind::MySql => "MySQL",
            DbKind::MariaDb => "MariaDB",
            DbKind::Postgres => "PostgreSQL",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            DbKind::MySql | DbKind::MariaDb => 3306,
            DbKind::Postgres => 5432,
        }
    }

    pub fn default_user(self) -> &'static str {
        match self {
            DbKind::MySql | DbKind::MariaDb => "root",
            DbKind::Postgres => "postgres",
        }
    }

    pub fn dialect(self) -> crate::sql::Dialect {
        match self {
            DbKind::MySql | DbKind::MariaDb => crate::sql::Dialect::MySql,
            DbKind::Postgres => crate::sql::Dialect::Postgres,
        }
    }
}

/// TLS behaviour for a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SslMode {
    Disable,
    #[default]
    Prefer,
    Require,
}

impl SslMode {
    pub const ALL: [SslMode; 3] = [SslMode::Disable, SslMode::Prefer, SslMode::Require];

    pub fn label(self) -> &'static str {
        match self {
            SslMode::Disable => "無効",
            SslMode::Prefer => "可能なら使用",
            SslMode::Require => "必須",
        }
    }
}

/// A registered connection. The password is not stored here: it lives in the Keychain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: Uuid,
    pub name: String,
    pub kind: DbKind,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Database to connect to first. Required by PostgreSQL; optional for MySQL.
    #[serde(default)]
    pub database: String,
    #[serde(default)]
    pub ssl_mode: SslMode,
    /// Databases shown in the tree: names or `*` / `?` patterns. Empty shows all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_databases: Vec<String>,
}

impl ConnectionConfig {
    pub fn new(kind: DbKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            kind,
            host: "127.0.0.1".to_owned(),
            port: kind.default_port(),
            user: kind.default_user().to_owned(),
            database: String::new(),
            ssl_mode: SslMode::default(),
            visible_databases: Vec::new(),
        }
    }

    /// Whether the tree shows `database` (see `visible_databases`).
    pub fn shows_database(&self, database: &str) -> bool {
        self.visible_databases.is_empty() || self.visible_databases.iter().any(|p| glob_match(p, database))
    }

    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            format!("{}@{}:{}", self.user, self.host, self.port)
        } else {
            self.name.clone()
        }
    }

    /// Checks the fields a user must fill in. Returns a message for the UI.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty() {
            return Err("ホストを入力してください".to_owned());
        }
        if self.port == 0 {
            return Err("ポート番号が不正です".to_owned());
        }
        if self.user.trim().is_empty() {
            return Err("ユーザー名を入力してください".to_owned());
        }
        Ok(())
    }
}

/// `*` matches any run of characters and `?` any one character; the rest must match exactly.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Iterative matching with backtracking to the last `*`.
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ti));
                pi += 1;
            }
            Some(&c) if c == '?' || c == t[ti] => {
                pi += 1;
                ti += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    pi = sp + 1;
                    ti = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// A project groups several connections and is shown as one top-level tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub connections: Vec<ConnectionConfig>,
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        Self { id: Uuid::new_v4(), name: name.into(), connections: Vec::new() }
    }

    /// Returns a copy with the connection added, or replaced if its id already exists.
    pub fn with_connection(&self, conn: ConnectionConfig) -> Self {
        let mut connections: Vec<ConnectionConfig> =
            self.connections.iter().filter(|c| c.id != conn.id).cloned().collect();
        match self.connections.iter().position(|c| c.id == conn.id) {
            Some(pos) => connections.insert(pos, conn),
            None => connections.push(conn),
        }
        Self { connections, ..self.clone() }
    }

    pub fn without_connection(&self, id: Uuid) -> Self {
        let connections = self.connections.iter().filter(|c| c.id != id).cloned().collect();
        Self { connections, ..self.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_patterns() {
        assert!(glob_match("aqsell", "aqsell"));
        assert!(!glob_match("aqsell", "aqsell_dev"));
        assert!(glob_match("aqsell*", "aqsell_dev"));
        assert!(glob_match("*_dev", "shop_dev"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "ac"));
        assert!(glob_match("*a*b*", "xxaxxbxx"));
        assert!(!glob_match("*a*b", "xxbxxa"));
        assert!(glob_match("*", ""));
    }

    #[test]
    fn visible_databases_filter_the_tree() {
        let mut c = ConnectionConfig::new(DbKind::MySql);
        assert!(c.shows_database("anything"), "empty list shows all");
        c.visible_databases = vec!["shop".into(), "aq_*".into()];
        assert!(c.shows_database("shop") && c.shows_database("aq_1"));
        assert!(!c.shows_database("mysql"));
    }

    #[test]
    fn with_connection_appends_new_and_replaces_existing_in_place() {
        let a = ConnectionConfig::new(DbKind::MySql);
        let b = ConnectionConfig::new(DbKind::Postgres);
        let p = Project::new("p").with_connection(a.clone()).with_connection(b.clone());
        let renamed = ConnectionConfig { name: "renamed".into(), ..a.clone() };

        let updated = p.with_connection(renamed.clone());

        assert_eq!(updated.connections, vec![renamed, b]);
        assert_eq!(p.connections[0], a, "original project must not change");
    }

    #[test]
    fn without_connection_removes_by_id() {
        let a = ConnectionConfig::new(DbKind::MySql);
        let p = Project::new("p").with_connection(a.clone());
        assert!(p.without_connection(a.id).connections.is_empty());
    }

    #[test]
    fn validate_rejects_empty_host() {
        let c = ConnectionConfig { host: " ".into(), ..ConnectionConfig::new(DbKind::MariaDb) };
        assert!(c.validate().is_err());
    }

    #[test]
    fn display_name_falls_back_to_user_host_port() {
        let c = ConnectionConfig::new(DbKind::Postgres);
        assert_eq!(c.display_name(), "postgres@127.0.0.1:5432");
    }
}
