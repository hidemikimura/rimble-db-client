//! PostgreSQL session using the simple (text) query protocol.

use std::sync::Arc;

use futures_util::{StreamExt, pin_mut};
use postgres_native_tls::MakeTlsConnector;
use tokio_postgres::config::SslMode as PgSslMode;
use tokio_postgres::{Client, SimpleQueryMessage};

use super::{DbError, DbResult, RowSink, check_affected};
use crate::model::{ConnectionConfig, SslMode};
use crate::result::{Column, QueryOutcome, ResultSet};
use crate::sql::{Dialect, RowChange, TableRef};

pub use tokio_postgres::CancelToken;

/// PostgreSQL requires a database; this one always exists.
const DEFAULT_DATABASE: &str = "postgres";

pub struct PgConn {
    client: Client,
}

impl From<tokio_postgres::Error> for DbError {
    fn from(e: tokio_postgres::Error) -> Self {
        let message = match e.as_db_error() {
            Some(db) => format!("{}: {}", db.severity(), db.message()),
            None => e.to_string(),
        };
        DbError { message, connection_lost: e.is_closed() }
    }
}

fn tls_connector() -> DbResult<MakeTlsConnector> {
    // Like libpq's prefer/require: encrypt, but do not verify the certificate.
    let connector = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()
        .map_err(|e| DbError::new(format!("TLSの初期化に失敗しました: {e}")))?;
    Ok(MakeTlsConnector::new(connector))
}

impl PgConn {
    pub async fn open(config: &ConnectionConfig, password: &str, database: Option<&str>) -> DbResult<Self> {
        let mut pg = tokio_postgres::Config::new();
        pg.host(config.host.trim())
            .port(config.port)
            .user(config.user.trim())
            .password(password)
            .dbname(database.unwrap_or(DEFAULT_DATABASE))
            .application_name("Rimble DB Client")
            .connect_timeout(super::CONNECT_TIMEOUT)
            .ssl_mode(match config.ssl_mode {
                SslMode::Disable => PgSslMode::Disable,
                SslMode::Prefer => PgSslMode::Prefer,
                SslMode::Require => PgSslMode::Require,
            });
        let (client, connection) = pg.connect(tls_connector()?).await?;
        // The connection task ends with the client; its error surfaces on the next call.
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Self { client })
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.client.cancel_token()
    }

    pub async fn query(&mut self, sql: &str, max_rows: usize) -> DbResult<QueryOutcome> {
        let stream = self.client.simple_query_raw(sql).await?;
        pin_mut!(stream);
        let mut last = QueryOutcome::Affected(0);
        let mut current: Option<ResultSet> = None;
        while let Some(message) = stream.next().await {
            match message? {
                SimpleQueryMessage::RowDescription(cols) => current = Some(new_result_set(&cols)),
                SimpleQueryMessage::Row(row) => {
                    if let Some(rs) = current.as_mut() {
                        if rs.rows.len() < max_rows {
                            rs.rows.push((0..row.len()).map(|i| row.get(i).map(str::to_owned)).collect());
                        } else {
                            rs.truncated = true;
                        }
                    }
                }
                SimpleQueryMessage::CommandComplete(n) => {
                    last = match current.take() {
                        Some(rs) => QueryOutcome::Rows(rs),
                        None => QueryOutcome::Affected(n),
                    };
                }
                _ => {}
            }
        }
        Ok(last)
    }

    pub async fn for_each_row(&mut self, sql: &str, f: &mut RowSink<'_>) -> DbResult<()> {
        let stream = self.client.simple_query_raw(sql).await?;
        pin_mut!(stream);
        while let Some(message) = stream.next().await {
            if let SimpleQueryMessage::Row(row) = message? {
                f((0..row.len()).map(|i| row.get(i).map(str::to_owned)).collect())?;
            }
        }
        Ok(())
    }

    pub async fn apply_changes(&mut self, table: &TableRef, changes: &[RowChange]) -> DbResult<u64> {
        let tx = self.client.transaction().await?;
        let mut total = 0;
        for change in changes {
            // Literal SQL lets the server coerce text to each column's type.
            let affected = tx.execute(&change.to_sql(Dialect::Postgres, table), &[]).await?;
            check_affected(change, affected)?; // dropping `tx` rolls back
            total += affected;
        }
        tx.commit().await?;
        Ok(total)
    }
}

fn new_result_set(cols: &Arc<[tokio_postgres::SimpleColumn]>) -> ResultSet {
    ResultSet { columns: cols.iter().map(|c| Column::untyped(c.name())).collect(), ..Default::default() }
}

pub async fn cancel(token: CancelToken) -> DbResult<()> {
    token.cancel_query(tls_connector()?).await.map_err(DbError::from)
}
