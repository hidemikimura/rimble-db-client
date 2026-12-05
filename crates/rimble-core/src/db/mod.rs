//! Database connections. One `DbConn` is a single server session; all values are
//! read through the text protocol and carried as strings.

mod mysql;
mod postgres;

use std::time::Duration;

use crate::model::{ConnectionConfig, DbKind};
use crate::result::{Column, QueryReport};
use crate::sql::{Dialect, RowChange, TableRef, literal};

/// How long to wait for a server before giving up on connecting.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DbError {
    pub message: String,
    /// True when the session is unusable and should be reopened.
    pub connection_lost: bool,
}

impl DbError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), connection_lost: false }
    }

    pub fn lost(message: impl Into<String>) -> Self {
        Self { message: message.into(), connection_lost: true }
    }
}

pub type DbResult<T> = Result<T, DbError>;

/// Receives streamed rows; returning an error stops the query.
pub type RowSink<'a> = dyn FnMut(Vec<crate::result::Cell>) -> DbResult<()> + Send + 'a;

/// Columns of a table plus the primary key columns, in key order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableSchema {
    pub columns: Vec<Column>,
    pub primary_key: Vec<String>,
}

/// Every UPDATE/DELETE from a table edit must match exactly this many rows.
pub const ROWS_PER_KEYED_CHANGE: u64 = 1;

pub enum DbConn {
    MySql(mysql::MySqlConn),
    Postgres(postgres::PgConn),
}

impl DbConn {
    /// Opens a session. `database` overrides the configured default database.
    pub async fn open(config: &ConnectionConfig, password: &str, database: Option<&str>) -> DbResult<Self> {
        config.validate().map_err(DbError::new)?;
        let database = database.map(str::to_owned).or_else(|| Some(config.database.clone()).filter(|d| !d.is_empty()));
        let open = async {
            match config.kind {
                DbKind::MySql | DbKind::MariaDb => {
                    mysql::MySqlConn::open(config, password, database.as_deref()).await.map(DbConn::MySql)
                }
                DbKind::Postgres => {
                    postgres::PgConn::open(config, password, database.as_deref()).await.map(DbConn::Postgres)
                }
            }
        };
        tokio::time::timeout(CONNECT_TIMEOUT, open)
            .await
            .map_err(|_| DbError::lost(format!("接続がタイムアウトしました（{}秒）", CONNECT_TIMEOUT.as_secs())))?
    }

    pub fn dialect(&self) -> Dialect {
        match self {
            DbConn::MySql(_) => Dialect::MySql,
            DbConn::Postgres(_) => Dialect::Postgres,
        }
    }

    /// Runs any SQL (possibly several statements) and reports the last result.
    pub async fn query(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryReport> {
        let started = std::time::Instant::now();
        let outcome = match self {
            DbConn::MySql(c) => c.query(sql, max_rows).await?,
            DbConn::Postgres(c) => c.query(sql, max_rows).await?,
        };
        Ok(QueryReport { outcome, elapsed: started.elapsed() })
    }

    pub async fn list_databases(&mut self) -> DbResult<Vec<String>> {
        let sql = match self {
            DbConn::MySql(_) => "SHOW DATABASES",
            DbConn::Postgres(_) => {
                "SELECT datname FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY datname"
            }
        };
        self.first_column(sql).await
    }

    /// Tables and views. For MySQL `database` selects the schema; PostgreSQL lists
    /// every user schema of the database this session is connected to.
    pub async fn list_tables(&mut self, database: &str) -> DbResult<Vec<TableRef>> {
        let dialect = self.dialect();
        let sql = match dialect {
            Dialect::MySql => format!(
                "SELECT TABLE_SCHEMA, TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = {} ORDER BY TABLE_NAME",
                literal(dialect, &Some(database.to_owned()), false)
            ),
            Dialect::Postgres => "SELECT table_schema, table_name FROM information_schema.tables \
                 WHERE table_schema NOT IN ('pg_catalog', 'information_schema') AND table_schema NOT LIKE 'pg_toast%' \
                 ORDER BY table_schema = 'public' DESC, table_schema, table_name"
                .to_owned(),
        };
        let rows = self.rows(&sql).await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| match r.as_slice() {
                [Some(schema), Some(name), ..] => Some(TableRef::new(Some(schema), name)),
                _ => None,
            })
            .collect())
    }

    /// Tables and their columns, for completion. MySQL reads `database` (or the
    /// session's current one when `None`); PostgreSQL reads every user schema of
    /// the database this session is connected to.
    pub async fn catalog(&mut self, database: Option<&str>) -> DbResult<crate::completion::Catalog> {
        let dialect = self.dialect();
        let sql = match dialect {
            Dialect::MySql => {
                let schema = database.map_or("DATABASE()".to_owned(), |d| literal(dialect, &Some(d.to_owned()), false));
                format!(
                    "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME FROM information_schema.COLUMNS \
                     WHERE TABLE_SCHEMA = {schema} ORDER BY TABLE_NAME, ORDINAL_POSITION"
                )
            }
            Dialect::Postgres => "SELECT table_schema, table_name, column_name FROM information_schema.columns \
                 WHERE table_schema NOT IN ('pg_catalog', 'information_schema') AND table_schema NOT LIKE 'pg_toast%' \
                 ORDER BY table_schema = 'public' DESC, table_schema, table_name, ordinal_position"
                .to_owned(),
        };
        let rows = self.rows(&sql).await?;
        Ok(crate::completion::Catalog::from_rows(rows.into_iter().filter_map(|r| match r.as_slice() {
            [schema, Some(table), Some(column), ..] => Some((schema.clone(), table.clone(), column.clone())),
            _ => None,
        })))
    }

    pub async fn table_schema(&mut self, table: &TableRef) -> DbResult<TableSchema> {
        let dialect = self.dialect();
        let schema = literal(dialect, &table.schema, false);
        let name = literal(dialect, &Some(table.name.clone()), false);
        let columns_sql = format!(
            "SELECT column_name, data_type FROM information_schema.columns \
             WHERE table_schema = {schema} AND table_name = {name} ORDER BY ordinal_position"
        );
        let pk_sql = format!(
            "SELECT kcu.column_name FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name \
             AND tc.table_schema = kcu.table_schema AND tc.table_name = kcu.table_name \
             WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = {schema} AND tc.table_name = {name} \
             ORDER BY kcu.ordinal_position"
        );
        let columns = self
            .rows(&columns_sql)
            .await?
            .into_iter()
            .filter_map(|r| match r.as_slice() {
                [Some(n), t, ..] => Some(Column::new(n.clone(), t.clone().unwrap_or_default())),
                _ => None,
            })
            .collect();
        let primary_key = self.first_column(&pk_sql).await?;
        Ok(TableSchema { columns, primary_key })
    }

    /// Applies all changes in one transaction. Rolls back unless every UPDATE /
    /// DELETE matches exactly one row. Returns the number of affected rows.
    pub async fn apply_changes(&mut self, table: &TableRef, changes: &[RowChange]) -> DbResult<u64> {
        match self {
            DbConn::MySql(c) => c.apply_changes(table, changes).await,
            DbConn::Postgres(c) => c.apply_changes(table, changes).await,
        }
    }

    /// Asks the server to stop the query running on this session's connection.
    pub fn canceller(&self, config: &ConnectionConfig, password: &str) -> Canceller {
        match self {
            DbConn::MySql(c) => Canceller::MySql { config: config.clone(), password: password.to_owned(), id: c.id() },
            DbConn::Postgres(c) => Canceller::Postgres(c.cancel_token()),
        }
    }

    pub async fn close(self) {
        match self {
            DbConn::MySql(c) => c.close().await,
            DbConn::Postgres(c) => drop(c),
        }
    }

    /// Runs `sql` and calls `f` for each row as it arrives, without keeping rows in memory.
    /// Stops at the first error `f` returns.
    pub(crate) async fn for_each_row(&mut self, sql: &str, f: &mut RowSink<'_>) -> DbResult<()> {
        match self {
            DbConn::MySql(c) => c.for_each_row(sql, f).await,
            DbConn::Postgres(c) => c.for_each_row(sql, f).await,
        }
    }

    /// Runs statements whose results are not needed.
    pub(crate) async fn execute(&mut self, sql: &str) -> DbResult<()> {
        self.query(sql, 0).await.map(|_| ())
    }

    pub(crate) async fn rows(&mut self, sql: &str) -> DbResult<Vec<Vec<crate::result::Cell>>> {
        match self.query(sql, usize::MAX).await?.outcome {
            crate::result::QueryOutcome::Rows(rs) => Ok(rs.rows),
            crate::result::QueryOutcome::Affected(_) => Ok(Vec::new()),
        }
    }

    pub(crate) async fn first_column(&mut self, sql: &str) -> DbResult<Vec<String>> {
        Ok(self.rows(sql).await?.into_iter().filter_map(|r| r.into_iter().next().flatten()).collect())
    }
}

/// Handle that can stop a running query from another task.
#[derive(Clone)]
pub enum Canceller {
    MySql { config: ConnectionConfig, password: String, id: u32 },
    Postgres(postgres::CancelToken),
}

impl Canceller {
    pub async fn cancel(self) -> DbResult<()> {
        match self {
            Canceller::MySql { config, password, id } => {
                let mut conn = DbConn::open(&config, &password, None).await?;
                let result = conn.query(&format!("KILL QUERY {id}"), 0).await.map(|_| ());
                conn.close().await;
                result
            }
            Canceller::Postgres(token) => postgres::cancel(token).await,
        }
    }
}

/// Fails the commit when a keyed statement matched no row (changed or deleted
/// by someone else meanwhile) or several rows (the key is not unique).
/// MySQL sessions use CLIENT_FOUND_ROWS, so counts are matched rows there too.
fn check_affected(change: &RowChange, affected: u64) -> DbResult<()> {
    let is_keyed = matches!(change, RowChange::Update { .. } | RowChange::Delete { .. });
    if !is_keyed || affected == ROWS_PER_KEYED_CHANGE {
        return Ok(());
    }
    let reason = if affected == 0 {
        "対象の行が見つかりません（他で変更・削除された可能性があります）".to_owned()
    } else {
        format!("1行のつもりの変更が{affected}行に影響します。主キーを確認してください")
    };
    Err(DbError::new(format!("{reason}。ロールバックしました")))
}

/// Shows binary data that is not valid UTF-8 as a hex literal.
fn bytes_to_text(bytes: Vec<u8>) -> String {
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => {
            let bytes = e.into_bytes();
            let mut out = String::with_capacity(2 + bytes.len() * 2);
            out.push_str("0x");
            for b in bytes {
                out.push_str(&format!("{b:02X}"));
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sql::ColValue;

    #[test]
    fn bytes_to_text_keeps_utf8_and_hexes_binary() {
        assert_eq!(bytes_to_text("日本".as_bytes().to_vec()), "日本");
        assert_eq!(bytes_to_text(vec![0xff, 0x00]), "0xFF00");
    }

    #[test]
    fn check_affected_rejects_multi_row_updates() {
        let update = RowChange::Update { key: vec![], set: vec![ColValue::new("a", None, false)] };
        assert!(check_affected(&update, 1).is_ok());
        assert!(check_affected(&update, 0).is_err(), "no matching row");
        assert!(check_affected(&update, 2).is_err());
        let insert = RowChange::Insert { values: vec![] };
        assert!(check_affected(&insert, 5).is_ok());
    }
}
