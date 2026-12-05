//! Database dump: the structure (DDL) and data of one database written as an SQL
//! script, like mysqldump / pg_dump but without needing those tools installed.
//!
//! Rows are streamed from the server straight into the output, so memory use stays
//! flat however large the tables are. Everything is read inside one read-only,
//! repeatable-read transaction, so the dump is a consistent snapshot.

mod mysql;
mod postgres;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::db::{DbConn, DbError, DbResult};
use crate::result::Cell;
use crate::sql::{Dialect, TableRef, is_number_literal, literal, quote_ident};

/// Rows per multi-row INSERT statement.
const MAX_ROWS_PER_INSERT: usize = 100;
/// An INSERT is cut short once its text passes this size (well below server packet limits).
const MAX_INSERT_BYTES: usize = 1024 * 1024;
/// Progress is reported at most once per this many rows.
const PROGRESS_EVERY_ROWS: u64 = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpOptions {
    /// CREATE statements for tables, views, indexes, triggers, ...
    pub structure: bool,
    /// INSERT statements for table rows.
    pub data: bool,
    /// DROP ... IF EXISTS before each CREATE, so the script can overwrite.
    pub drop_existing: bool,
    /// Tables / views to dump; `None` dumps everything, including routines.
    pub tables: Option<Vec<TableRef>>,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self { structure: true, data: true, drop_existing: false, tables: None }
    }
}

impl DumpOptions {
    /// True when the table `schema.name` is part of the dump. A selected table
    /// without a schema matches that name in any schema.
    pub fn includes(&self, schema: &str, name: &str) -> bool {
        self.tables
            .as_ref()
            .is_none_or(|ts| ts.iter().any(|t| t.name == name && t.schema.as_deref().is_none_or(|s| s == schema)))
    }

    /// Whole-database objects (routines, types, extensions) go in only for a full dump.
    pub fn is_full(&self) -> bool {
        self.tables.is_none()
    }
}

/// Where the dump is, for a progress display.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DumpProgress {
    /// The table being read, if any.
    pub current: String,
    pub tables_done: usize,
    pub tables_total: usize,
    pub rows: u64,
}

/// What a finished dump wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DumpStats {
    pub tables: usize,
    pub rows: u64,
}

/// Writes the dump of `database` to `out`. `conn` must be a session of its own:
/// the dump changes session settings and holds a transaction while it runs.
/// Set `cancel` to stop; the dump then fails with a "cancelled" error.
pub async fn dump(
    conn: &mut DbConn,
    database: &str,
    options: &DumpOptions,
    out: &mut (dyn Write + Send),
    progress: &mut (dyn FnMut(&DumpProgress) + Send),
    cancel: &AtomicBool,
) -> DbResult<DumpStats> {
    if !options.structure && !options.data {
        return Err(DbError::new("構造とデータのどちらかを選んでください"));
    }
    let mut ctx = DumpContext { out, progress, cancel, state: DumpProgress::default() };
    match conn.dialect() {
        Dialect::MySql => mysql::dump(conn, database, options, &mut ctx).await?,
        Dialect::Postgres => postgres::dump(conn, database, options, &mut ctx).await?,
    }
    ctx.out.flush().map_err(io_error)?;
    Ok(DumpStats { tables: ctx.state.tables_done, rows: ctx.state.rows })
}

/// Output, progress and cancellation shared by the dialect-specific writers.
struct DumpContext<'a> {
    out: &'a mut (dyn Write + Send),
    progress: &'a mut (dyn FnMut(&DumpProgress) + Send),
    cancel: &'a AtomicBool,
    state: DumpProgress,
}

impl DumpContext<'_> {
    fn write(&mut self, text: &str) -> DbResult<()> {
        self.out.write_all(text.as_bytes()).map_err(io_error)
    }

    /// Writes a statement followed by `;` and a newline.
    fn statement(&mut self, sql: &str) -> DbResult<()> {
        self.write(sql.trim_end().trim_end_matches(';'))?;
        self.write(";\n")
    }

    fn check_cancel(&self) -> DbResult<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(DbError::new("ダンプを中止しました"));
        }
        Ok(())
    }

    fn start_tables(&mut self, total: usize) {
        self.state.tables_total = total;
        (self.progress)(&self.state);
    }

    fn start_table(&mut self, label: &str) -> DbResult<()> {
        self.check_cancel()?;
        self.state.current = label.to_owned();
        (self.progress)(&self.state);
        Ok(())
    }

    fn finish_table(&mut self) {
        self.state.tables_done += 1;
        self.state.current.clear();
        (self.progress)(&self.state);
    }

    fn add_row(&mut self) -> DbResult<()> {
        self.state.rows += 1;
        if self.state.rows.is_multiple_of(PROGRESS_EVERY_ROWS) {
            self.check_cancel()?;
            (self.progress)(&self.state);
        }
        Ok(())
    }

    /// Streams `select` and writes the rows as INSERTs built by `batch`.
    async fn copy_rows(&mut self, conn: &mut DbConn, select: &str, mut batch: InsertBatch) -> DbResult<()> {
        let mut sink = |row: Vec<Cell>| -> DbResult<()> {
            if let Some(stmt) = batch.push(&row) {
                self.write(&stmt)?;
            }
            self.add_row()
        };
        conn.for_each_row(select, &mut sink).await?;
        if let Some(stmt) = batch.finish() {
            self.write(&stmt)?;
        }
        Ok(())
    }
}

fn io_error(e: std::io::Error) -> DbError {
    DbError::new(format!("ファイルに書き込めませんでした: {e}"))
}

/// How a column's text value is written back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    /// Unquoted when it is a plain number.
    Number,
    Text,
    /// MySQL binary column read through HEX(); written as 0x....
    Hex,
}

/// A column copied by the dump.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DataColumn {
    name: String,
    kind: ValueKind,
}

/// Collects rows into multi-row INSERT statements.
struct InsertBatch {
    dialect: Dialect,
    kinds: Vec<ValueKind>,
    /// `INSERT INTO t (a, b) VALUES` (plus anything between, e.g. OVERRIDING SYSTEM VALUE).
    prefix: String,
    text: String,
    rows: usize,
}

impl InsertBatch {
    fn new(dialect: Dialect, table: &str, columns: &[DataColumn], modifier: &str) -> Self {
        let names: Vec<String> = columns.iter().map(|c| quote_ident(dialect, &c.name)).collect();
        let modifier = if modifier.is_empty() { String::new() } else { format!(" {modifier}") };
        Self {
            dialect,
            kinds: columns.iter().map(|c| c.kind).collect(),
            prefix: format!("INSERT INTO {table} ({}){modifier} VALUES\n", names.join(", ")),
            text: String::new(),
            rows: 0,
        }
    }

    /// Adds a row; returns a finished statement when the batch is full.
    fn push(&mut self, row: &[Cell]) -> Option<String> {
        if self.rows > 0 {
            self.text.push_str(",\n");
        }
        self.text.push('(');
        for (i, (cell, kind)) in row.iter().zip(&self.kinds).enumerate() {
            if i > 0 {
                self.text.push_str(", ");
            }
            self.text.push_str(&value(self.dialect, *kind, cell));
        }
        self.text.push(')');
        self.rows += 1;
        (self.rows >= MAX_ROWS_PER_INSERT || self.text.len() >= MAX_INSERT_BYTES).then(|| self.take())
    }

    fn finish(mut self) -> Option<String> {
        (self.rows > 0).then(|| self.take())
    }

    fn take(&mut self) -> String {
        self.rows = 0;
        format!("{}{};\n", self.prefix, std::mem::take(&mut self.text))
    }
}

fn value(dialect: Dialect, kind: ValueKind, cell: &Cell) -> String {
    let Some(v) = cell else { return "NULL".to_owned() };
    match kind {
        ValueKind::Number if is_number_literal(v) => v.clone(),
        ValueKind::Hex if v.is_empty() => "''".to_owned(),
        ValueKind::Hex => format!("0x{v}"),
        ValueKind::Number | ValueKind::Text => match dialect {
            Dialect::MySql => mysql_text(v),
            Dialect::Postgres => literal(dialect, cell, false),
        },
    }
}

/// A MySQL string literal that keeps each row on one line, like mysqldump.
fn mysql_text(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('\'');
    for ch in v.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\u{1a}' => out.push_str("\\Z"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// One cell as text, empty for NULL.
fn text(row: &[Cell], i: usize) -> String {
    row.get(i).cloned().flatten().unwrap_or_default()
}

/// Header comment shared by both dialects.
fn banner(dialect: Dialect, database: &str, options: &DumpOptions) -> String {
    let kind = match dialect {
        Dialect::MySql => "MySQL / MariaDB",
        Dialect::Postgres => "PostgreSQL",
    };
    let content = match (options.structure, options.data) {
        (true, true) => "構造とデータ",
        (true, false) => "構造のみ",
        _ => "データのみ",
    };
    let restore = match dialect {
        Dialect::MySql => "mysql -u USER -p DB_NAME < this_file.sql",
        Dialect::Postgres => "psql -U USER -d DB_NAME -f this_file.sql",
    };
    let scope = if options.is_full() { "全体".to_owned() } else { format!("選択した{}個", options.tables.as_ref().map_or(0, Vec::len)) };
    format!(
        "-- Rimble DB Client ダンプ\n-- {kind} データベース: {database}（{scope}・{content}）\n-- 復元の例: {restore}\n\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<DataColumn> {
        vec![
            DataColumn { name: "id".into(), kind: ValueKind::Number },
            DataColumn { name: "name".into(), kind: ValueKind::Text },
            DataColumn { name: "data".into(), kind: ValueKind::Hex },
        ]
    }

    #[test]
    fn insert_batch_writes_multi_row_statements() {
        let mut b = InsertBatch::new(Dialect::MySql, "`t`", &cols(), "");
        assert_eq!(b.push(&[Some("1".into()), Some("it's\n".into()), Some("FF00".into())]), None);
        assert_eq!(b.push(&[Some("2".into()), None, Some(String::new())]), None);
        let stmt = b.finish().unwrap();
        assert_eq!(stmt, "INSERT INTO `t` (`id`, `name`, `data`) VALUES\n(1, 'it\\'s\\n', 0xFF00),\n(2, NULL, '');\n");
    }

    #[test]
    fn insert_batch_flushes_when_full() {
        let mut b = InsertBatch::new(Dialect::Postgres, "\"t\"", &cols()[..1], "OVERRIDING SYSTEM VALUE");
        let mut statements = Vec::new();
        for i in 0..MAX_ROWS_PER_INSERT + 1 {
            statements.extend(b.push(&[Some(i.to_string())]));
        }
        statements.extend(b.finish());
        assert_eq!(statements.len(), 2);
        assert!(statements[0].starts_with("INSERT INTO \"t\" (\"id\") OVERRIDING SYSTEM VALUE VALUES\n(0),"));
        assert!(statements[1].ends_with(&format!("({});\n", MAX_ROWS_PER_INSERT)));
    }

    #[test]
    fn values_quote_non_numbers_and_escape() {
        assert_eq!(value(Dialect::MySql, ValueKind::Number, &Some("1e5".into())), "1e5");
        assert_eq!(value(Dialect::MySql, ValueKind::Number, &Some("NaN".into())), "'NaN'");
        assert_eq!(value(Dialect::MySql, ValueKind::Text, &Some("a\\b\0".into())), "'a\\\\b\\0'");
        assert_eq!(value(Dialect::Postgres, ValueKind::Text, &Some("it's".into())), "'it''s'");
        assert_eq!(value(Dialect::Postgres, ValueKind::Text, &None), "NULL");
    }

    #[test]
    fn options_select_tables_by_schema_and_name() {
        let all = DumpOptions::default();
        assert!(all.includes("public", "x") && all.is_full());
        let some = DumpOptions { tables: Some(vec![TableRef::new(Some("app"), "users"), TableRef::new(None, "logs")]), ..all };
        assert!(some.includes("app", "users"));
        assert!(!some.includes("public", "users"));
        assert!(some.includes("any", "logs"));
        assert!(!some.is_full());
    }
}
