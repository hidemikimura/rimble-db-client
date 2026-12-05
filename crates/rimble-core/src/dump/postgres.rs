//! PostgreSQL dump. PostgreSQL has no SHOW CREATE TABLE, so the DDL is built from
//! the catalogs, using the server's own pg_get_*def functions wherever they exist.
//!
//! Order: extensions, schemas, enum types, sequences, functions, tables (with
//! their primary key / unique / check constraints), views, then data, sequence
//! values, indexes, foreign keys, triggers and materialized views.

use super::{DataColumn, DumpContext, DumpOptions, InsertBatch, ValueKind, banner, text};
use crate::db::{DbConn, DbResult};
use crate::result::{Cell, is_numeric_type};
use crate::sql::{Dialect, TableRef, literal, quote_ident, quote_table};

const D: Dialect = Dialect::Postgres;

/// Schemas the user created (system and extension-owned ones excluded). `{n}` is the pg_namespace alias.
fn user_schema(n: &str) -> String {
    format!(
        "{n}.nspname NOT IN ('pg_catalog', 'information_schema') AND {n}.nspname NOT LIKE 'pg\\_%' \
         AND NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.objid = {n}.oid AND e.deptype = 'e')"
    )
}

/// Not created by an extension. `{oid}` is the object's oid expression.
fn not_extension(oid: &str) -> String {
    format!("NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.objid = {oid} AND e.deptype = 'e')")
}

const HEADER: &str = "SET client_encoding = 'UTF8';\n\
SET standard_conforming_strings = on;\n\
SET check_function_bodies = false;\n\
SET client_min_messages = warning;\n\n";

struct Table {
    oid: String,
    table: TableRef,
    quoted: String,
}

struct Sequence {
    quoted: String,
    /// Quoted table owning the sequence (serial or identity column).
    owner_table: Option<String>,
    create: Option<String>,
    owned_by: Option<String>,
    setval: Option<String>,
}

pub(super) async fn dump(conn: &mut DbConn, db: &str, options: &DumpOptions, ctx: &mut DumpContext<'_>) -> DbResult<()> {
    // Fixed text formats so values read back exactly, inside one snapshot.
    conn.execute(
        "SET DateStyle = ISO; SET IntervalStyle = postgres; SET extra_float_digits = 3; SET bytea_output = 'hex'; \
         BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
    )
    .await?;
    let tables = list_tables(conn, options).await?;
    // Only sequences of dumped tables, plus free-standing ones in a full dump.
    let sequences: Vec<Sequence> = list_sequences(conn)
        .await?
        .into_iter()
        .filter(|s| match &s.owner_table {
            Some(owner) => tables.iter().any(|t| &t.quoted == owner),
            None => options.is_full(),
        })
        .collect();

    ctx.write(&banner(D, db, options))?;
    ctx.write(HEADER)?;
    if options.structure {
        write_preamble(conn, ctx, options, &tables, &sequences).await?;
    }
    ctx.start_tables(tables.len());
    for t in &tables {
        ctx.start_table(&t.table.label())?;
        if options.structure {
            write_table(conn, ctx, t).await?;
        }
        if options.data {
            copy_table(conn, ctx, t).await?;
        }
        ctx.finish_table();
    }
    if options.structure {
        write_views(conn, ctx, options, "v").await?;
    }
    if options.data {
        for v in sequences.iter().filter_map(|s| s.setval.as_ref()) {
            ctx.statement(v)?;
        }
    }
    if options.structure {
        write_after_data(conn, ctx, &tables, &sequences).await?;
        write_views(conn, ctx, options, "m").await?;
    }
    conn.execute("COMMIT").await
}

async fn list_tables(conn: &mut DbConn, options: &DumpOptions) -> DbResult<Vec<Table>> {
    // Partitioned tables are dumped as plain tables holding all their partitions' rows.
    let rows = conn
        .rows(&format!(
            "SELECT c.oid, n.nspname, c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'p') AND NOT c.relispartition AND {} AND {} ORDER BY n.nspname, c.relname",
            user_schema("n"),
            not_extension("c.oid")
        ))
        .await?;
    Ok(rows
        .iter()
        .filter(|r| options.includes(&text(r, 1), &text(r, 2)))
        .map(|r| {
            let table = TableRef::new(Some(&text(r, 1)), &text(r, 2));
            Table { oid: text(r, 0), quoted: quote_table(D, &table), table }
        })
        .collect())
}

async fn list_sequences(conn: &mut DbConn) -> DbResult<Vec<Sequence>> {
    let rows = conn
        .rows(&format!(
            "SELECT n.nspname, c.relname, format_type(s.seqtypid, NULL), s.seqincrement, s.seqmin, s.seqmax, \
                    s.seqstart, s.seqcache, s.seqcycle, d.deptype, tn.nspname, t.relname, a.attname, ps.last_value \
             FROM pg_sequence s JOIN pg_class c ON c.oid = s.seqrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_depend d ON d.objid = c.oid AND d.classid = 'pg_class'::regclass \
                  AND d.refobjsubid > 0 AND d.deptype IN ('a', 'i') \
             LEFT JOIN pg_class t ON t.oid = d.refobjid LEFT JOIN pg_namespace tn ON tn.oid = t.relnamespace \
             LEFT JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = d.refobjsubid \
             LEFT JOIN pg_sequences ps ON ps.schemaname = n.nspname AND ps.sequencename = c.relname \
             WHERE {} AND {} ORDER BY n.nspname, c.relname",
            user_schema("n"),
            not_extension("c.oid")
        ))
        .await?;
    Ok(rows.iter().map(|r| sequence(r)).collect())
}

fn sequence(r: &[Cell]) -> Sequence {
    let quoted = quote_table(D, &TableRef::new(Some(&text(r, 0)), &text(r, 1)));
    let dep = text(r, 9);
    let owner = (!dep.is_empty()).then(|| (quote_table(D, &TableRef::new(Some(&text(r, 10)), &text(r, 11))), text(r, 12)));
    let create = (dep != "i").then(|| {
        format!(
            "CREATE SEQUENCE IF NOT EXISTS {quoted} AS {} INCREMENT BY {} MINVALUE {} MAXVALUE {} START WITH {} CACHE {}{}",
            text(r, 2),
            text(r, 3),
            text(r, 4),
            text(r, 5),
            text(r, 6),
            text(r, 7),
            if text(r, 8) == "t" { " CYCLE" } else { " NO CYCLE" }
        )
    });
    let owned_by = match (&owner, dep.as_str()) {
        (Some((table, col)), "a") => Some(format!("ALTER SEQUENCE {quoted} OWNED BY {table}.{}", quote_ident(D, col))),
        _ => None,
    };
    // An identity column's sequence is recreated by CREATE TABLE, perhaps under
    // another name, so it is found through its column; other sequences keep their name.
    let setval = r.get(13).cloned().flatten().map(|last| {
        let target = match (&owner, dep.as_str()) {
            (Some((table, col)), "i") => format!("pg_get_serial_sequence({}, {})", lit(table), lit(col)),
            _ => lit(&quoted),
        };
        format!("SELECT pg_catalog.setval({target}, {last}, true)")
    });
    Sequence { quoted, owner_table: owner.map(|(table, _)| table), create, owned_by, setval }
}

fn lit(s: &str) -> String {
    literal(D, &Some(s.to_owned()), false)
}

/// Everything the tables depend on, plus DROPs when asked.
async fn write_preamble(
    conn: &mut DbConn,
    ctx: &mut DumpContext<'_>,
    options: &DumpOptions,
    tables: &[Table],
    sequences: &[Sequence],
) -> DbResult<()> {
    if options.drop_existing {
        for t in tables {
            ctx.statement(&format!("DROP TABLE IF EXISTS {} CASCADE", t.quoted))?;
        }
    }
    if options.is_full() {
        let exts = conn
            .rows("SELECT e.extname, n.nspname FROM pg_extension e JOIN pg_namespace n ON n.oid = e.extnamespace \
                   WHERE e.extname <> 'plpgsql' ORDER BY e.extname")
            .await?;
        for r in &exts {
            ctx.statement(&format!(
                "CREATE EXTENSION IF NOT EXISTS {} WITH SCHEMA {}",
                quote_ident(D, &text(r, 0)),
                quote_ident(D, &text(r, 1))
            ))?;
        }
    }
    let schemas = conn
        .first_column(&format!(
            "SELECT n.nspname FROM pg_namespace n WHERE {} AND n.nspname <> 'public' ORDER BY 1",
            user_schema("n")
        ))
        .await?;
    for s in &schemas {
        ctx.statement(&format!("CREATE SCHEMA IF NOT EXISTS {}", quote_ident(D, s)))?;
    }
    write_enums(conn, ctx, options.drop_existing).await?;
    for s in sequences {
        if let Some(create) = &s.create {
            if options.drop_existing {
                ctx.statement(&format!("DROP SEQUENCE IF EXISTS {} CASCADE", s.quoted))?;
            }
            ctx.statement(create)?;
        }
    }
    if options.is_full() {
        let functions = conn
            .first_column(&format!(
                "SELECT pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE p.prokind IN ('f', 'p') AND {} AND {} ORDER BY p.oid",
                user_schema("n"),
                not_extension("p.oid")
            ))
            .await?;
        for f in &functions {
            ctx.write("\n")?;
            ctx.statement(f)?;
        }
    }
    ctx.write("\n")
}

async fn write_enums(conn: &mut DbConn, ctx: &mut DumpContext<'_>, drop: bool) -> DbResult<()> {
    let enums = conn
        .rows(&format!(
            "SELECT n.nspname, t.typname, string_agg(quote_literal(e.enumlabel), ', ' ORDER BY e.enumsortorder) \
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace JOIN pg_enum e ON e.enumtypid = t.oid \
             WHERE {} AND {} GROUP BY n.nspname, t.typname ORDER BY 1, 2",
            user_schema("n"),
            not_extension("t.oid")
        ))
        .await?;
    for r in &enums {
        let name = quote_table(D, &TableRef::new(Some(&text(r, 0)), &text(r, 1)));
        if drop {
            ctx.statement(&format!("DROP TYPE IF EXISTS {name} CASCADE"))?;
        }
        ctx.statement(&format!("CREATE TYPE {name} AS ENUM ({})", text(r, 2)))?;
    }
    Ok(())
}

async fn write_table(conn: &mut DbConn, ctx: &mut DumpContext<'_>, t: &Table) -> DbResult<()> {
    let columns = conn
        .rows(&format!(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod), a.attnotnull, pg_get_expr(d.adbin, d.adrelid), \
                    a.attidentity, a.attgenerated, \
                    (SELECT quote_ident(cn.nspname) || '.' || quote_ident(co.collname) FROM pg_collation co \
                     JOIN pg_namespace cn ON cn.oid = co.collnamespace JOIN pg_type ty ON ty.oid = a.atttypid \
                     WHERE co.oid = a.attcollation AND a.attcollation <> ty.typcollation) \
             FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = {} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            t.oid
        ))
        .await?;
    let constraints = conn
        .rows(&format!(
            "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = {} AND contype IN ('p', 'u', 'c', 'x') ORDER BY contype, conname",
            t.oid
        ))
        .await?;
    let mut lines: Vec<String> = columns.iter().map(|c| column_def(c)).collect();
    lines.extend(constraints.iter().map(|c| format!("CONSTRAINT {} {}", quote_ident(D, &text(c, 0)), text(c, 1))));
    ctx.write(&format!("--\n-- テーブル {}\n--\n", t.quoted))?;
    ctx.statement(&format!("CREATE TABLE {} (\n    {}\n)", t.quoted, lines.join(",\n    ")))?;
    ctx.write("\n")
}

/// `"name" type [COLLATE c] [GENERATED ... | DEFAULT expr] [NOT NULL]` from one catalog row.
fn column_def(c: &[Cell]) -> String {
    let mut def = format!("{} {}", quote_ident(D, &text(c, 0)), text(c, 1));
    if let Some(Some(collation)) = c.get(6) {
        def.push_str(&format!(" COLLATE {collation}"));
    }
    let default = text(c, 3);
    match (text(c, 4).as_str(), text(c, 5).as_str()) {
        (_, "s") => def.push_str(&format!(" GENERATED ALWAYS AS ({default}) STORED")),
        (_, "v") => def.push_str(&format!(" GENERATED ALWAYS AS ({default}) VIRTUAL")),
        ("a", _) => def.push_str(" GENERATED ALWAYS AS IDENTITY"),
        ("d", _) => def.push_str(" GENERATED BY DEFAULT AS IDENTITY"),
        _ if !default.is_empty() => def.push_str(&format!(" DEFAULT {default}")),
        _ => {}
    }
    if text(c, 2) == "t" {
        def.push_str(" NOT NULL");
    }
    def
}

async fn copy_table(conn: &mut DbConn, ctx: &mut DumpContext<'_>, t: &Table) -> DbResult<()> {
    let rows = conn
        .rows(&format!(
            "SELECT a.attname, format_type(a.atttypid, NULL), a.attidentity FROM pg_attribute a \
             WHERE a.attrelid = {} AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = '' ORDER BY a.attnum",
            t.oid
        ))
        .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let columns: Vec<DataColumn> = rows
        .iter()
        .map(|r| {
            let kind = if is_numeric_type(&text(r, 1)) { ValueKind::Number } else { ValueKind::Text };
            DataColumn { name: text(r, 0), kind }
        })
        .collect();
    let always_identity = rows.iter().any(|r| text(r, 2) == "a");
    let modifier = if always_identity { "OVERRIDING SYSTEM VALUE" } else { "" };
    let names: Vec<String> = columns.iter().map(|c| quote_ident(D, &c.name)).collect();
    ctx.write(&format!("-- データ {}\n", t.quoted))?;
    let batch = InsertBatch::new(D, &t.quoted, &columns, modifier);
    ctx.copy_rows(conn, &format!("SELECT {} FROM ONLY {}", names.join(", "), t.quoted), batch).await?;
    ctx.write("\n")
}

/// Plain views (`v`) right after the tables; materialized views (`m`) at the end, filled.
async fn write_views(conn: &mut DbConn, ctx: &mut DumpContext<'_>, options: &DumpOptions, kind: &str) -> DbResult<()> {
    let views = conn
        .rows(&format!(
            "SELECT n.nspname, c.relname, pg_get_viewdef(c.oid, true) FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind = '{kind}' AND {} AND {} ORDER BY c.oid",
            user_schema("n"),
            not_extension("c.oid")
        ))
        .await?;
    let what = if kind == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
    for r in views.iter().filter(|r| options.includes(&text(r, 0), &text(r, 1))) {
        ctx.check_cancel()?;
        let name = quote_table(D, &TableRef::new(Some(&text(r, 0)), &text(r, 1)));
        ctx.write(&format!("--\n-- ビュー {name}\n--\n"))?;
        if options.drop_existing {
            ctx.statement(&format!("DROP {what} IF EXISTS {name} CASCADE"))?;
        }
        let body = text(r, 2);
        ctx.statement(&format!("CREATE {what} {name} AS\n{}", body.trim().trim_end_matches(';')))?;
        ctx.write("\n")?;
    }
    Ok(())
}

/// Indexes, foreign keys and triggers go after the rows: loading is faster and
/// rows can be inserted in any table order.
async fn write_after_data(conn: &mut DbConn, ctx: &mut DumpContext<'_>, tables: &[Table], sequences: &[Sequence]) -> DbResult<()> {
    for s in sequences {
        if let Some(owned) = &s.owned_by {
            ctx.statement(owned)?;
        }
    }
    let mut foreign_keys = Vec::new();
    for t in tables {
        ctx.check_cancel()?;
        let indexes = conn
            .first_column(&format!(
                "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i WHERE i.indrelid = {} AND NOT EXISTS \
                 (SELECT 1 FROM pg_constraint c WHERE c.conindid = i.indexrelid AND c.conrelid = i.indrelid \
                  AND c.contype IN ('p', 'u', 'x')) ORDER BY 1",
                t.oid
            ))
            .await?;
        for index in &indexes {
            ctx.statement(index)?;
        }
        let fks = conn
            .rows(&format!(
                "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = {} AND contype = 'f' ORDER BY conname",
                t.oid
            ))
            .await?;
        foreign_keys.extend(fks.iter().map(|f| {
            format!("ALTER TABLE {} ADD CONSTRAINT {} {}", t.quoted, quote_ident(D, &text(f, 0)), text(f, 1))
        }));
        let triggers = conn
            .first_column(&format!(
                "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgrelid = {} AND NOT tgisinternal ORDER BY tgname",
                t.oid
            ))
            .await?;
        for trigger in &triggers {
            ctx.statement(trigger)?;
        }
    }
    for fk in &foreign_keys {
        ctx.statement(fk)?;
    }
    ctx.write("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(v: &str) -> Cell {
        Some(v.to_owned())
    }

    #[test]
    fn column_def_covers_defaults_identity_and_generated() {
        let plain = [cell("name"), cell("text"), cell("t"), None, cell(""), cell(""), None];
        assert_eq!(column_def(&plain), "\"name\" text NOT NULL");
        let serial = [cell("id"), cell("integer"), cell("t"), cell("nextval('t_id_seq'::regclass)"), cell(""), cell(""), None];
        assert_eq!(column_def(&serial), "\"id\" integer DEFAULT nextval('t_id_seq'::regclass) NOT NULL");
        let identity = [cell("id"), cell("bigint"), cell("t"), None, cell("a"), cell(""), None];
        assert_eq!(column_def(&identity), "\"id\" bigint GENERATED ALWAYS AS IDENTITY NOT NULL");
        let generated = [cell("total"), cell("numeric"), cell("f"), cell("(price * qty)"), cell(""), cell("s"), cell("\"C\"")];
        assert_eq!(column_def(&generated), "\"total\" numeric COLLATE \"C\" GENERATED ALWAYS AS ((price * qty)) STORED");
    }
}
