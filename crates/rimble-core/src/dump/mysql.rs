//! MySQL / MariaDB dump: SHOW CREATE output for the structure, streamed INSERTs for rows.

use std::collections::HashMap;

use super::{DataColumn, DumpContext, DumpOptions, InsertBatch, ValueKind, banner, text};
use crate::db::{DbConn, DbResult};
use crate::result::is_numeric_type;
use crate::sql::{Dialect, literal, quote_ident};

const D: Dialect = Dialect::MySql;
/// SQL mode while loading: allows zero dates and explicit 0 in AUTO_INCREMENT columns. Keep in sync with HEADER.
const DUMP_SQL_MODE: &str = "NO_AUTO_VALUE_ON_ZERO";

/// Column types read as HEX() and written as 0x... so bytes survive exactly.
const BINARY_TYPES: [&str; 16] = [
    "binary", "varbinary", "tinyblob", "blob", "mediumblob", "longblob", "bit", "geometry", "point", "linestring",
    "polygon", "multipoint", "multilinestring", "multipolygon", "geometrycollection", "geomcollection",
];

const HEADER: &str = "SET NAMES utf8mb4;\n\
SET @OLD_FOREIGN_KEY_CHECKS = @@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS = 0;\n\
SET @OLD_UNIQUE_CHECKS = @@UNIQUE_CHECKS, UNIQUE_CHECKS = 0;\n\
SET @OLD_SQL_MODE = @@SQL_MODE, SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO';\n\
SET @OLD_TIME_ZONE = @@TIME_ZONE, TIME_ZONE = '+00:00';\n\n";

const FOOTER: &str = "\nSET TIME_ZONE = @OLD_TIME_ZONE;\n\
SET SQL_MODE = @OLD_SQL_MODE;\n\
SET UNIQUE_CHECKS = @OLD_UNIQUE_CHECKS;\n\
SET FOREIGN_KEY_CHECKS = @OLD_FOREIGN_KEY_CHECKS;\n";

pub(super) async fn dump(conn: &mut DbConn, db: &str, options: &DumpOptions, ctx: &mut DumpContext<'_>) -> DbResult<()> {
    // Same zone as the script's header, so TIMESTAMP values round-trip; one snapshot for everything.
    conn.execute(
        "SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ; SET time_zone = '+00:00'; \
         START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY",
    )
    .await?;
    let db_lit = literal(D, &Some(db.to_owned()), false);
    let objects = conn
        .rows(&format!(
            "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = {db_lit} ORDER BY TABLE_NAME"
        ))
        .await?;
    let (mut tables, mut views) = (Vec::new(), Vec::new());
    for row in &objects {
        let name = text(row, 0);
        if !options.includes(db, &name) {
            continue;
        }
        if text(row, 1) == "VIEW" { views.push(name) } else { tables.push(name) }
    }
    let columns = data_columns(conn, &db_lit).await?;

    ctx.write(&banner(D, db, options))?;
    ctx.write(HEADER)?;
    ctx.start_tables(tables.len());
    for table in &tables {
        ctx.start_table(table)?;
        let quoted = quote_ident(D, table);
        if options.structure {
            ctx.write(&format!("--\n-- テーブル {quoted}\n--\n"))?;
            if options.drop_existing {
                ctx.statement(&format!("DROP TABLE IF EXISTS {quoted}"))?;
            }
            let ddl = conn.rows(&format!("SHOW CREATE TABLE {quoted}")).await?;
            ctx.statement(&ddl.first().map(|r| text(r, 1)).unwrap_or_default())?;
            ctx.write("\n")?;
        }
        if options.data {
            copy_table(conn, ctx, table, columns.get(table).map_or(&[], Vec::as_slice)).await?;
        }
        ctx.finish_table();
    }
    if options.structure {
        write_views(conn, ctx, &views, options.drop_existing).await?;
        write_triggers(conn, ctx, db, &db_lit, options).await?;
        if options.is_full() {
            write_routines(conn, ctx, &db_lit, options.drop_existing).await?;
        }
    }
    ctx.write(FOOTER)?;
    conn.execute("COMMIT").await
}

/// Copyable (non-generated) columns of every table, by table name.
async fn data_columns(conn: &mut DbConn, db_lit: &str) -> DbResult<HashMap<String, Vec<DataColumn>>> {
    let rows = conn
        .rows(&format!(
            "SELECT TABLE_NAME, COLUMN_NAME, DATA_TYPE FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = {db_lit} AND COALESCE(GENERATION_EXPRESSION, '') = '' \
             ORDER BY TABLE_NAME, ORDINAL_POSITION"
        ))
        .await?;
    let mut map: HashMap<String, Vec<DataColumn>> = HashMap::new();
    for row in rows {
        let ty = text(&row, 2).to_ascii_lowercase();
        let kind = if BINARY_TYPES.contains(&ty.as_str()) {
            ValueKind::Hex
        } else if is_numeric_type(&ty) {
            ValueKind::Number
        } else {
            ValueKind::Text
        };
        map.entry(text(&row, 0)).or_default().push(DataColumn { name: text(&row, 1), kind });
    }
    Ok(map)
}

async fn copy_table(conn: &mut DbConn, ctx: &mut DumpContext<'_>, table: &str, columns: &[DataColumn]) -> DbResult<()> {
    if columns.is_empty() {
        return Ok(());
    }
    let quoted = quote_ident(D, table);
    let select_list: Vec<String> = columns
        .iter()
        .map(|c| {
            let q = quote_ident(D, &c.name);
            if c.kind == ValueKind::Hex { format!("HEX({q})") } else { q }
        })
        .collect();
    ctx.write(&format!("-- データ {quoted}\n"))?;
    let batch = InsertBatch::new(D, &quoted, columns, "");
    ctx.copy_rows(conn, &format!("SELECT {} FROM {quoted}", select_list.join(", ")), batch).await?;
    ctx.write("\n")
}

async fn write_views(conn: &mut DbConn, ctx: &mut DumpContext<'_>, views: &[String], drop: bool) -> DbResult<()> {
    for view in views {
        ctx.check_cancel()?;
        let quoted = quote_ident(D, view);
        ctx.write(&format!("--\n-- ビュー {quoted}\n--\n"))?;
        if drop {
            ctx.statement(&format!("DROP VIEW IF EXISTS {quoted}"))?;
        }
        let ddl = conn.rows(&format!("SHOW CREATE VIEW {quoted}")).await?;
        ctx.statement(&strip_definer(&ddl.first().map(|r| text(r, 1)).unwrap_or_default()))?;
        ctx.write("\n")?;
    }
    Ok(())
}

/// Written after the data so loading rows does not fire them.
async fn write_triggers(
    conn: &mut DbConn,
    ctx: &mut DumpContext<'_>,
    db: &str,
    db_lit: &str,
    options: &DumpOptions,
) -> DbResult<()> {
    let triggers = conn
        .rows(&format!(
            "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE FROM information_schema.TRIGGERS \
             WHERE TRIGGER_SCHEMA = {db_lit} ORDER BY EVENT_OBJECT_TABLE, ACTION_ORDER"
        ))
        .await?;
    for row in triggers.iter().filter(|r| options.includes(db, &text(r, 1))) {
        let quoted = quote_ident(D, &text(row, 0));
        if options.drop_existing {
            ctx.statement(&format!("DROP TRIGGER IF EXISTS {quoted}"))?;
        }
        let ddl = conn.rows(&format!("SHOW CREATE TRIGGER {quoted}")).await?;
        let (mode, body) = ddl.first().map(|r| (text(r, 1), text(r, 2))).unwrap_or_default();
        write_compound(ctx, &mode, &body)?;
    }
    Ok(())
}

async fn write_routines(conn: &mut DbConn, ctx: &mut DumpContext<'_>, db_lit: &str, drop: bool) -> DbResult<()> {
    let routines = conn
        .rows(&format!(
            "SELECT ROUTINE_NAME, ROUTINE_TYPE FROM information_schema.ROUTINES \
             WHERE ROUTINE_SCHEMA = {db_lit} ORDER BY ROUTINE_TYPE, ROUTINE_NAME"
        ))
        .await?;
    for row in &routines {
        let kind = if text(row, 1) == "FUNCTION" { "FUNCTION" } else { "PROCEDURE" };
        let quoted = quote_ident(D, &text(row, 0));
        let ddl = conn.rows(&format!("SHOW CREATE {kind} {quoted}")).await?;
        let (mode, body) = ddl.first().map(|r| (text(r, 1), text(r, 2))).unwrap_or_default();
        if body.is_empty() {
            ctx.write(&format!("-- {kind} {quoted} は権限が無いため定義を読めませんでした\n"))?;
            continue;
        }
        if drop {
            ctx.statement(&format!("DROP {kind} IF EXISTS {quoted}"))?;
        }
        write_compound(ctx, &mode, &body)?;
    }
    Ok(())
}

/// Trigger / routine bodies contain `;`, so the mysql client needs another delimiter.
/// They keep the SQL mode they were created with (MySQL stores it with them).
fn write_compound(ctx: &mut DumpContext<'_>, sql_mode: &str, body: &str) -> DbResult<()> {
    let mode = literal(D, &Some(sql_mode.to_owned()), false);
    ctx.write(&format!(
        "SET SQL_MODE = {mode};\nDELIMITER ;;\n{} ;;\nDELIMITER ;\nSET SQL_MODE = '{DUMP_SQL_MODE}';\n\n",
        strip_definer(body).trim_end()
    ))
}

/// Removes `DEFINER=user@host ` so the script restores under whoever runs it.
fn strip_definer(sql: &str) -> String {
    let Some(start) = sql.find("DEFINER=") else { return sql.to_owned() };
    let rest = &sql[start + "DEFINER=".len()..];
    let mut quote: Option<char> = None;
    let mut end = rest.len();
    for (i, c) in rest.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '`' || c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                end = i;
                break;
            }
            None => {}
        }
    }
    let after = rest[end..].trim_start();
    format!("{}{after}", &sql[..start])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_definer_removes_quoted_user_and_host() {
        let view = "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1";
        assert_eq!(strip_definer(view), "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1");
        let trig = "CREATE DEFINER=`a b`@`localhost` TRIGGER t BEFORE INSERT ON x FOR EACH ROW SET NEW.a = 1";
        assert_eq!(strip_definer(trig), "CREATE TRIGGER t BEFORE INSERT ON x FOR EACH ROW SET NEW.a = 1");
        assert_eq!(strip_definer("CREATE VIEW v AS select 1"), "CREATE VIEW v AS select 1");
    }
}
