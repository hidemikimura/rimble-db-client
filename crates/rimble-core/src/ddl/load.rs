//! Reads an existing table's design from the catalogs.

use super::{ColumnDef, FkAction, ForeignKeyDef, IndexDef, IndexKind, TableDesign};
use crate::db::{DbConn, DbError, DbResult};
use crate::result::{Cell, is_numeric_type};
use crate::sql::{Dialect, TableRef, literal};

/// Separates names inside one aggregated catalog value (never part of a name in practice).
const NAME_SEPARATOR: char = '\u{1f}';

fn text(row: &[Cell], i: usize) -> String {
    row.get(i).cloned().flatten().unwrap_or_default()
}

fn opt(row: &[Cell], i: usize) -> Option<String> {
    row.get(i).cloned().flatten().filter(|s| !s.is_empty())
}

fn names(joined: &str) -> Vec<String> {
    if joined.is_empty() { Vec::new() } else { joined.split(NAME_SEPARATOR).map(str::to_owned).collect() }
}

/// Loads `table` with every column and index marked as original.
pub async fn load_design(conn: &mut DbConn, table: &TableRef) -> DbResult<TableDesign> {
    let mut design = match conn.dialect() {
        Dialect::MySql => load_mysql(conn, table).await?,
        Dialect::Postgres => load_postgres(conn, table).await?,
    };
    if design.columns.is_empty() {
        return Err(DbError::new(format!("テーブル {} が見つかりません", table.label())));
    }
    for c in &mut design.columns {
        c.original = Some(c.name.clone());
    }
    for i in &mut design.indexes {
        i.original = Some(i.name.clone());
    }
    for f in &mut design.foreign_keys {
        f.original = Some(f.name.clone());
    }
    Ok(design)
}

async fn load_mysql(conn: &mut DbConn, table: &TableRef) -> DbResult<TableDesign> {
    let d = Dialect::MySql;
    let schema = literal(d, &table.schema, false);
    let name = literal(d, &Some(table.name.clone()), false);
    let where_table = format!("TABLE_SCHEMA = {schema} AND TABLE_NAME = {name}");
    let version = conn.first_column("SELECT VERSION()").await?.into_iter().next().unwrap_or_default();
    let mariadb = version.contains("MariaDB");
    let info = conn.rows(&format!("SELECT TABLE_COLLATION, TABLE_COMMENT FROM information_schema.TABLES WHERE {where_table}")).await?;
    let (table_collation, comment) = info.first().map(|r| (text(r, 0), text(r, 1))).unwrap_or_default();
    let rows = conn
        .rows(&format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, COLUMN_COMMENT, COLLATION_NAME, \
                    GENERATION_EXPRESSION, DATA_TYPE \
             FROM information_schema.COLUMNS WHERE {where_table} ORDER BY ORDINAL_POSITION"
        ))
        .await?;
    let columns = rows.iter().map(|r| mysql_column(r, mariadb, &table_collation)).collect();
    let stats = conn
        .rows(&format!(
            "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, SUB_PART, INDEX_TYPE, COLLATION \
             FROM information_schema.STATISTICS WHERE {where_table} ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX"
        ))
        .await?;
    let (primary_key, indexes) = mysql_indexes(&stats);
    let fk_rows = conn
        .rows(&format!(
            "SELECT k.CONSTRAINT_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_SCHEMA, k.REFERENCED_TABLE_NAME, \
                    k.REFERENCED_COLUMN_NAME, r.UPDATE_RULE, r.DELETE_RULE \
             FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
               ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME AND r.TABLE_NAME = k.TABLE_NAME \
             WHERE k.TABLE_SCHEMA = {schema} AND k.TABLE_NAME = {name} AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION"
        ))
        .await?;
    let foreign_keys = mysql_foreign_keys(&fk_rows, table.schema.as_deref());
    Ok(TableDesign {
        schema: table.schema.clone(),
        name: table.name.clone(),
        columns,
        primary_key,
        primary_key_name: None,
        indexes,
        foreign_keys,
        comment,
    })
}

fn mysql_column(r: &[Cell], mariadb: bool, table_collation: &str) -> ColumnDef {
    let extra = text(r, 4);
    let extra_lower = extra.to_ascii_lowercase();
    let data_type = text(r, 8).to_ascii_lowercase();
    let default = match opt(r, 3) {
        // MariaDB already reports defaults as SQL (quoted strings, NULL for none).
        Some(v) if mariadb => if v == "NULL" { String::new() } else { v },
        Some(v) if extra_lower.contains("default_generated") => {
            if v.to_ascii_uppercase().starts_with("CURRENT_TIMESTAMP") { v } else { format!("({v})") }
        }
        Some(v) if is_numeric_type(&data_type) || data_type == "bit" => v,
        Some(v) => literal(Dialect::MySql, &Some(v), false),
        None => String::new(),
    };
    // Keep only the part of EXTRA that belongs in a column definition.
    let kept_extra = extra_lower.find("on update").map(|i| extra[i..].to_owned()).unwrap_or_default();
    ColumnDef {
        original: None,
        name: text(r, 0),
        type_name: text(r, 1),
        nullable: text(r, 2) == "YES",
        default,
        auto_increment: extra_lower.contains("auto_increment"),
        comment: text(r, 5),
        extra: kept_extra,
        collation: opt(r, 6).filter(|c| c != table_collation),
        generated: opt(r, 7),
    }
}

/// Primary key columns and the other indexes from information_schema.STATISTICS rows.
fn mysql_indexes(stats: &[Vec<Cell>]) -> (Vec<String>, Vec<IndexDef>) {
    let mut primary_key = Vec::new();
    let mut indexes: Vec<IndexDef> = Vec::new();
    for r in stats {
        let name = text(r, 0);
        let column = opt(r, 2);
        if name == "PRIMARY" {
            primary_key.extend(column);
            continue;
        }
        let simple = column.is_some() && opt(r, 3).is_none() && text(r, 4) == "BTREE" && text(r, 5) != "D";
        let kind = if text(r, 1) == "0" { IndexKind::Unique } else { IndexKind::Index };
        let part = column.clone().unwrap_or_else(|| "（式）".to_owned());
        match indexes.last_mut().filter(|i| i.name == name) {
            Some(index) => {
                index.columns.push(part);
                if !simple && index.definition.is_none() {
                    index.definition = Some(text(r, 4));
                }
            }
            None => indexes.push(IndexDef {
                original: None,
                name,
                kind,
                columns: vec![part],
                is_constraint: false,
                definition: (!simple).then(|| text(r, 4)),
            }),
        }
    }
    // Describe the read-only ones by their type and parts.
    for index in indexes.iter_mut() {
        if let Some(kind) = &index.definition {
            index.definition = Some(format!("{kind} ({})", index.columns.join(", ")));
        }
    }
    (primary_key, indexes)
}

/// Foreign keys from KEY_COLUMN_USAGE rows (one per column, in key order). A referenced
/// table in the same database is written without the database name.
fn mysql_foreign_keys(rows: &[Vec<Cell>], schema: Option<&str>) -> Vec<ForeignKeyDef> {
    let mut keys: Vec<ForeignKeyDef> = Vec::new();
    for r in rows {
        let name = text(r, 0);
        if keys.last().is_none_or(|k| k.name != name) {
            let ref_schema = opt(r, 2).filter(|s| Some(s.as_str()) != schema);
            keys.push(ForeignKeyDef {
                name,
                ref_table: TableRef { schema: ref_schema, name: text(r, 3) },
                on_update: FkAction::from_rule(&text(r, 5)),
                on_delete: FkAction::from_rule(&text(r, 6)),
                ..Default::default()
            });
        }
        if let Some(key) = keys.last_mut() {
            key.columns.push(text(r, 1));
            key.ref_columns.push(text(r, 4));
        }
    }
    keys
}

async fn load_postgres(conn: &mut DbConn, table: &TableRef) -> DbResult<TableDesign> {
    let d = Dialect::Postgres;
    let schema = literal(d, &Some(table.schema.clone().unwrap_or_else(|| "public".to_owned())), false);
    let name = literal(d, &Some(table.name.clone()), false);
    let info = conn
        .rows(&format!(
            "SELECT c.oid, obj_description(c.oid, 'pg_class') FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = {schema} AND c.relname = {name}"
        ))
        .await?;
    let Some(info) = info.first() else { return Err(DbError::new(format!("テーブル {} が見つかりません", table.label()))) };
    let oid = text(info, 0);
    let columns = conn
        .rows(&format!(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, pg_get_expr(d.adbin, d.adrelid), \
                    a.attidentity, a.attgenerated, col_description(a.attrelid, a.attnum), \
                    (SELECT quote_ident(cn.nspname) || '.' || quote_ident(co.collname) FROM pg_collation co \
                     JOIN pg_namespace cn ON cn.oid = co.collnamespace JOIN pg_type ty ON ty.oid = a.atttypid \
                     WHERE co.oid = a.attcollation AND a.attcollation <> ty.typcollation) \
             FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = {oid} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
        ))
        .await?
        .iter()
        .map(|r| pg_column(r))
        .collect();
    let sep = u32::from(NAME_SEPARATOR);
    let names_of = |keys: &str, rel: &str| {
        format!(
            "array_to_string(ARRAY(SELECT a.attname FROM unnest({keys}) WITH ORDINALITY k(n, ord) \
             JOIN pg_attribute a ON a.attrelid = {rel} AND a.attnum = k.n ORDER BY k.ord), chr({sep}))"
        )
    };
    let constraints = conn
        .rows(&format!(
            "SELECT c.conname, c.contype, {} FROM pg_constraint c WHERE c.conrelid = {oid} AND c.contype IN ('p', 'u') ORDER BY c.conname",
            names_of("c.conkey", "c.conrelid")
        ))
        .await?;
    let plain = conn
        .rows(&format!(
            "SELECT ic.relname, ix.indisunique, pg_get_indexdef(ix.indexrelid), \
                    (ix.indexprs IS NULL AND ix.indpred IS NULL AND am.amname = 'btree' AND 0 <> ALL (ix.indkey::int2[]) \
                     AND 0 = ALL (ix.indoption::int2[])), {} \
             FROM pg_index ix JOIN pg_class ic ON ic.oid = ix.indexrelid JOIN pg_am am ON am.oid = ic.relam \
             WHERE ix.indrelid = {oid} AND NOT EXISTS \
                   (SELECT 1 FROM pg_constraint c WHERE c.conindid = ix.indexrelid AND c.conrelid = ix.indrelid) \
             ORDER BY ic.relname",
            names_of("ix.indkey::int2[]", "ix.indrelid")
        ))
        .await?;

    let fk_rows = conn
        .rows(&format!(
            "SELECT c.conname, {}, rn.nspname, rc.relname, {}, c.confupdtype, c.confdeltype, \
                    (c.condeferrable OR c.confmatchtype <> 's'), pg_get_constraintdef(c.oid) \
             FROM pg_constraint c JOIN pg_class rc ON rc.oid = c.confrelid JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
             WHERE c.conrelid = {oid} AND c.contype = 'f' ORDER BY c.conname",
            names_of("c.conkey", "c.conrelid"),
            names_of("c.confkey", "c.confrelid")
        ))
        .await?;

    let mut design = TableDesign {
        schema: Some(table.schema.clone().unwrap_or_else(|| "public".to_owned())),
        name: table.name.clone(),
        columns,
        comment: text(info, 1),
        ..Default::default()
    };
    for r in &constraints {
        if text(r, 1) == "p" {
            design.primary_key = names(&text(r, 2));
            design.primary_key_name = Some(text(r, 0));
        } else {
            design.indexes.push(IndexDef { is_constraint: true, ..IndexDef::new(IndexKind::Unique, text(r, 0), names(&text(r, 2))) });
        }
    }
    for r in &plain {
        let kind = if text(r, 1) == "t" { IndexKind::Unique } else { IndexKind::Index };
        let definition = (text(r, 3) != "t").then(|| text(r, 2));
        design.indexes.push(IndexDef { is_constraint: false, definition, ..IndexDef::new(kind, text(r, 0), names(&text(r, 4))) });
    }
    let own_schema = design.schema.clone();
    design.foreign_keys = fk_rows
        .iter()
        .map(|r| {
            let ref_schema = opt(r, 2).filter(|s| Some(s) != own_schema.as_ref());
            ForeignKeyDef {
                original: None,
                name: text(r, 0),
                columns: names(&text(r, 1)),
                ref_table: TableRef { schema: ref_schema, name: text(r, 3) },
                ref_columns: names(&text(r, 4)),
                on_update: FkAction::from_pg_code(&text(r, 5)),
                on_delete: FkAction::from_pg_code(&text(r, 6)),
                definition: (text(r, 7) == "t").then(|| text(r, 8)),
            }
        })
        .collect();
    Ok(design)
}

fn pg_column(r: &[Cell]) -> ColumnDef {
    let generated = matches!(text(r, 5).as_str(), "s" | "v").then(|| text(r, 3));
    let identity = !text(r, 4).is_empty();
    ColumnDef {
        original: None,
        name: text(r, 0),
        type_name: text(r, 1),
        nullable: text(r, 2) == "t",
        default: if identity || generated.is_some() { String::new() } else { text(r, 3) },
        auto_increment: identity,
        comment: text(r, 6),
        extra: String::new(),
        collation: opt(r, 7),
        generated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(v: &[Option<&str>]) -> Vec<Cell> {
        v.iter().map(|c| c.map(str::to_owned)).collect()
    }

    #[test]
    fn mysql_defaults_become_sql_expressions() {
        let c = |default: Option<&str>, extra: &str, ty: &str, mariadb: bool| {
            mysql_column(&row(&[Some("c"), Some(ty), Some("YES"), default, Some(extra), Some(""), None, None, Some(ty)]), mariadb, "")
        };
        assert_eq!(c(Some("abc"), "", "varchar", false).default, "'abc'");
        assert_eq!(c(Some("5"), "", "int", false).default, "5");
        assert_eq!(c(Some("CURRENT_TIMESTAMP"), "DEFAULT_GENERATED on update CURRENT_TIMESTAMP", "datetime", false).default, "CURRENT_TIMESTAMP");
        assert_eq!(c(Some("CURRENT_TIMESTAMP"), "DEFAULT_GENERATED on update CURRENT_TIMESTAMP", "datetime", false).extra, "on update CURRENT_TIMESTAMP");
        assert_eq!(c(Some("rand()"), "DEFAULT_GENERATED", "double", false).default, "(rand())");
        assert_eq!(c(None, "", "text", false).default, "");
        assert_eq!(c(Some("'abc'"), "", "varchar", true).default, "'abc'");
        assert_eq!(c(Some("NULL"), "", "varchar", true).default, "");
        assert!(c(None, "auto_increment", "int", false).auto_increment);
    }

    #[test]
    fn mysql_indexes_group_columns_and_mark_unsupported() {
        let stats = vec![
            row(&[Some("PRIMARY"), Some("0"), Some("a"), None, Some("BTREE"), Some("A")]),
            row(&[Some("PRIMARY"), Some("0"), Some("b"), None, Some("BTREE"), Some("A")]),
            row(&[Some("ix"), Some("1"), Some("b"), None, Some("BTREE"), Some("A")]),
            row(&[Some("ix"), Some("1"), Some("c"), None, Some("BTREE"), Some("A")]),
            row(&[Some("ft"), Some("1"), Some("c"), None, Some("FULLTEXT"), None]),
            row(&[Some("pre"), Some("0"), Some("d"), Some("10"), Some("BTREE"), Some("A")]),
        ];
        let (pk, idx) = mysql_indexes(&stats);
        assert_eq!(pk, ["a", "b"]);
        assert_eq!(idx.len(), 3);
        assert_eq!(idx[0].columns, ["b", "c"]);
        assert!(idx[0].is_editable());
        assert_eq!(idx[1].definition.as_deref(), Some("FULLTEXT (c)"));
        assert_eq!(idx[2].kind, IndexKind::Unique);
        assert!(!idx[2].is_editable(), "prefix indexes are read-only");
    }

    #[test]
    fn mysql_foreign_keys_group_columns() {
        let rows = vec![
            row(&[Some("fk_a"), Some("x"), Some("db"), Some("t"), Some("id1"), Some("CASCADE"), Some("NO ACTION")]),
            row(&[Some("fk_a"), Some("y"), Some("db"), Some("t"), Some("id2"), Some("CASCADE"), Some("NO ACTION")]),
            row(&[Some("fk_b"), Some("z"), Some("other"), Some("u"), Some("id"), Some("RESTRICT"), Some("SET NULL")]),
        ];
        let keys = mysql_foreign_keys(&rows, Some("db"));
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].columns, ["x", "y"]);
        assert_eq!(keys[0].ref_columns, ["id1", "id2"]);
        assert_eq!(keys[0].ref_table, TableRef::new(None, "t"));
        assert_eq!(keys[0].on_update, FkAction::Cascade);
        assert_eq!(keys[1].ref_table, TableRef::new(Some("other"), "u"));
        assert_eq!(keys[1].on_delete, FkAction::SetNull);
    }
}
