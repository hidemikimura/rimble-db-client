//! MySQL / MariaDB session over the text protocol.

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, OptsBuilder, Params, SslOpts, TxOpts, Value};

use super::{DbError, DbResult, RowSink, bytes_to_text, check_affected};
use crate::model::{ConnectionConfig, SslMode};
use crate::result::{Cell, Column, QueryOutcome, ResultSet};
use crate::sql::{Dialect, RowChange, TableRef};

pub struct MySqlConn {
    conn: Conn,
}

impl From<mysql_async::Error> for DbError {
    fn from(e: mysql_async::Error) -> Self {
        let lost = matches!(
            e,
            mysql_async::Error::Io(_) | mysql_async::Error::Driver(mysql_async::DriverError::ConnectionClosed)
        );
        DbError { message: e.to_string(), connection_lost: lost }
    }
}

impl MySqlConn {
    pub async fn open(config: &ConnectionConfig, password: &str, database: Option<&str>) -> DbResult<Self> {
        let base = OptsBuilder::default()
            .ip_or_hostname(config.host.trim())
            .tcp_port(config.port)
            .user(Some(config.user.trim()))
            .pass(Some(password))
            .db_name(database)
            .prefer_socket(false)
            // Report matched (not changed) rows, so commits can verify each key hit one row.
            .client_found_rows(true);
        // Like libpq's prefer/require: encrypt, but do not verify the certificate.
        let tls = SslOpts::default().with_danger_accept_invalid_certs(true).with_danger_skip_domain_validation(true);
        let conn = match config.ssl_mode {
            SslMode::Disable => Conn::new(base).await?,
            SslMode::Require => Conn::new(base.ssl_opts(Some(tls))).await?,
            SslMode::Prefer => match Conn::new(base.clone().ssl_opts(Some(tls))).await {
                Ok(conn) => conn,
                Err(_) => Conn::new(base).await?,
            },
        };
        Ok(Self { conn })
    }

    pub fn id(&self) -> u32 {
        self.conn.id()
    }

    pub async fn close(self) {
        // The server drops the session either way; a failed goodbye is not actionable.
        let _ = self.conn.disconnect().await;
    }

    pub async fn query(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryOutcome> {
        let mut result = self.conn.query_iter(sql).await?;
        let last = loop {
            let columns: Vec<Column> = result.columns_ref().iter().map(to_column).collect();
            let affected = result.affected_rows();
            let mut rows = Vec::new();
            let mut truncated = false;
            while let Some(row) = result.next().await? {
                if rows.len() < max_rows {
                    rows.push(row.unwrap_raw().into_iter().map(to_cell).collect());
                } else {
                    truncated = true;
                }
            }
            let outcome = if columns.is_empty() {
                QueryOutcome::Affected(affected)
            } else {
                QueryOutcome::Rows(ResultSet { columns, rows, truncated })
            };
            if result.is_empty() {
                break outcome;
            }
        };
        Ok(last)
    }

    pub async fn for_each_row(&mut self, sql: &str, f: &mut RowSink<'_>) -> DbResult<()> {
        let mut result = self.conn.query_iter(sql).await?;
        while let Some(row) = result.next().await? {
            f(row.unwrap_raw().into_iter().map(to_cell).collect())?;
        }
        Ok(())
    }

    pub async fn apply_changes(&mut self, table: &TableRef, changes: &[RowChange]) -> DbResult<u64> {
        let mut tx = self.conn.start_transaction(TxOpts::default()).await?;
        let mut total = 0;
        for change in changes {
            let p = change.to_parameterized(Dialect::MySql, table);
            let params: Vec<Value> = p.params.into_iter().map(|c| c.map_or(Value::NULL, |s| Value::Bytes(s.into_bytes()))).collect();
            let params = if params.is_empty() { Params::Empty } else { Params::Positional(params) };
            tx.exec_drop(p.sql, params).await?;
            let affected = tx.affected_rows();
            check_affected(change, affected)?; // dropping `tx` rolls back
            total += affected;
        }
        tx.commit().await?;
        Ok(total)
    }
}

fn to_column(c: &mysql_async::Column) -> Column {
    let ty = c.column_type();
    let type_name = format!("{ty:?}").trim_start_matches("MYSQL_TYPE_").to_ascii_lowercase();
    Column { name: c.name_str().into_owned(), type_name, numeric: ty.is_numeric_type() }
}

fn to_cell(v: Option<Value>) -> Cell {
    match v? {
        Value::NULL => None,
        Value::Bytes(b) => Some(bytes_to_text(b)),
        // Only the binary protocol yields these; render them plainly just in case.
        Value::Int(i) => Some(i.to_string()),
        Value::UInt(u) => Some(u.to_string()),
        Value::Float(f) => Some(f.to_string()),
        Value::Double(d) => Some(d.to_string()),
        other => Some(other.as_sql(true).trim_matches('\'').to_owned()),
    }
}
