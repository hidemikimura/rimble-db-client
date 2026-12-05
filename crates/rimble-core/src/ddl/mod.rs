//! Table designer: a table's columns, primary key, unique constraints, indexes and foreign keys,
//! and the DDL that creates, changes (as a diff against the loaded original) or drops it.
//!
//! Only what the user changed is touched: columns and indexes keep their original
//! name (`original`) so renames become RENAME / CHANGE instead of drop + add, and
//! anything unchanged produces no SQL at all (so details this model does not know,
//! like index sort order or prefix lengths, are never lost).

mod foreign_key;
mod load;
mod mysql;
mod postgres;

use crate::db::{DbConn, DbError, DbResult};
use crate::sql::{Dialect, TableRef};

pub use foreign_key::{FkAction, ForeignKeyDef};
pub use load::load_design;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnDef {
    /// Name in the database; `None` for a column added in the designer.
    pub original: Option<String>,
    pub name: String,
    /// Full type as written in SQL, e.g. `varchar(100)`, `int unsigned`, `numeric(10,2)`.
    pub type_name: String,
    pub nullable: bool,
    /// Default as an SQL expression (`'abc'`, `0`, `CURRENT_TIMESTAMP`); empty for none.
    pub default: String,
    /// MySQL AUTO_INCREMENT / PostgreSQL identity column.
    pub auto_increment: bool,
    pub comment: String,
    /// Kept as loaded and written back unchanged (MySQL `on update CURRENT_TIMESTAMP`, ...).
    pub extra: String,
    /// Explicit collation, kept as loaded.
    pub collation: Option<String>,
    /// Generation expression of a generated column. Such columns are shown but not edited.
    pub generated: Option<String>,
}

impl ColumnDef {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self { name: name.into(), type_name: type_name.into(), nullable: true, ..Default::default() }
    }

    fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("列名が空の列があります".to_owned());
        }
        if self.generated.is_none() && self.type_name.trim().is_empty() {
            return Err(format!("列 {} の型を入力してください", self.name));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    Index,
    Unique,
}

impl IndexKind {
    pub fn label(self) -> &'static str {
        match self {
            IndexKind::Index => "インデックス",
            IndexKind::Unique => "ユニーク",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDef {
    /// Name in the database; `None` for one added in the designer.
    pub original: Option<String>,
    pub name: String,
    pub kind: IndexKind,
    pub columns: Vec<String>,
    /// PostgreSQL: a UNIQUE constraint (dropped with DROP CONSTRAINT) rather than a plain index.
    pub is_constraint: bool,
    /// Full definition of an index this model cannot express (expressions, partial,
    /// non-btree); shown read-only and never changed.
    pub definition: Option<String>,
}

impl IndexDef {
    pub fn new(kind: IndexKind, name: impl Into<String>, columns: Vec<String>) -> Self {
        Self { original: None, name: name.into(), kind, columns, is_constraint: kind == IndexKind::Unique, definition: None }
    }

    pub fn is_editable(&self) -> bool {
        self.definition.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableDesign {
    /// Schema (PostgreSQL) or database (MySQL) of the table.
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<ColumnDef>,
    /// Primary key columns in key order (empty = none).
    pub primary_key: Vec<String>,
    /// PostgreSQL primary key constraint name, needed to drop it.
    pub primary_key_name: Option<String>,
    pub indexes: Vec<IndexDef>,
    pub foreign_keys: Vec<ForeignKeyDef>,
    pub comment: String,
}

impl TableDesign {
    pub fn table_ref(&self) -> TableRef {
        TableRef::new(self.schema.as_deref(), &self.name)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("テーブル名を入力してください".to_owned());
        }
        if self.columns.is_empty() {
            return Err("列を1つ以上追加してください".to_owned());
        }
        let mut names = std::collections::HashSet::new();
        for c in &self.columns {
            c.validate()?;
            if !names.insert(c.name.as_str()) {
                return Err(format!("列名 {} が重複しています", c.name));
            }
        }
        let known = |col: &String| self.columns.iter().any(|c| &c.name == col);
        if let Some(missing) = self.primary_key.iter().find(|c| !known(c)) {
            return Err(format!("主キーの列 {missing} がありません"));
        }
        let mut index_names = std::collections::HashSet::new();
        for i in self.indexes.iter().filter(|i| i.is_editable()) {
            if i.name.trim().is_empty() {
                return Err("名前が空のインデックスがあります".to_owned());
            }
            if !index_names.insert(i.name.as_str()) {
                return Err(format!("インデックス名 {} が重複しています", i.name));
            }
            if i.columns.is_empty() {
                return Err(format!("インデックス {} の列を選んでください", i.name));
            }
            if let Some(missing) = i.columns.iter().find(|c| !known(c)) {
                return Err(format!("インデックス {} の列 {missing} がありません", i.name));
            }
        }
        let mut fk_names = std::collections::HashSet::new();
        for fk in self.foreign_keys.iter().filter(|f| f.is_editable()) {
            fk.validate(|c| known(&c.to_owned()))?;
            if !fk_names.insert(fk.name.as_str()) {
                return Err(format!("外部キー名 {} が重複しています", fk.name));
            }
        }
        Ok(())
    }

    /// The column by its database name, in the loaded original.
    fn original_column(&self, name: &str) -> Option<&ColumnDef> {
        self.columns.iter().find(|c| c.name == name)
    }

    fn original_index(&self, name: &str) -> Option<&IndexDef> {
        self.indexes.iter().find(|i| i.name == name)
    }

    fn original_foreign_key(&self, name: &str) -> Option<&ForeignKeyDef> {
        self.foreign_keys.iter().find(|f| f.name == name)
    }

    /// The table `fk` references, as statements should write it: the schema filled in
    /// from this table, and a reference to this table itself pointed at `current`, the
    /// name the table has while the statement runs (it is renamed last).
    fn fk_target(&self, fk: &ForeignKeyDef, current: &TableRef) -> TableRef {
        let mut target = fk.ref_table.clone();
        if target.schema.is_none() {
            target.schema = self.schema.clone();
        }
        if target == self.table_ref() { current.clone() } else { target }
    }
}

/// Statements creating `design` as a new table.
pub fn create_table(dialect: Dialect, design: &TableDesign) -> Result<Vec<String>, String> {
    design.validate()?;
    Ok(match dialect {
        Dialect::MySql => mysql::create_table(design),
        Dialect::Postgres => postgres::create_table(design),
    })
}

/// Statements turning `original` (as loaded) into `edited`. Empty when nothing changed.
pub fn alter_table(dialect: Dialect, original: &TableDesign, edited: &TableDesign) -> Result<Vec<String>, String> {
    edited.validate()?;
    let diff = Diff::new(original, edited);
    Ok(match dialect {
        Dialect::MySql => mysql::alter_table(original, edited, &diff),
        Dialect::Postgres => postgres::alter_table(original, edited, &diff),
    })
}

pub fn drop_table(dialect: Dialect, table: &TableRef) -> String {
    format!("DROP TABLE {}", crate::sql::quote_table(dialect, table))
}

/// Runs DDL statements. PostgreSQL runs them in one transaction (all or nothing).
/// MySQL commits each DDL statement by itself, so a failure says what was already applied.
pub async fn apply(conn: &mut DbConn, statements: &[String]) -> DbResult<()> {
    match conn.dialect() {
        Dialect::Postgres => {
            conn.execute("BEGIN").await?;
            for sql in statements {
                if let Err(e) = conn.execute(sql).await {
                    // The original error matters; a failed rollback means the session is gone anyway.
                    let _ = conn.execute("ROLLBACK").await;
                    return Err(DbError { message: format!("{}（変更はすべて取り消しました）", e.message), ..e });
                }
            }
            conn.execute("COMMIT").await
        }
        Dialect::MySql => {
            for (i, sql) in statements.iter().enumerate() {
                if let Err(e) = conn.execute(sql).await {
                    let note = if i == 0 { String::new() } else { format!("（それより前の{i}文は反映済みです）") };
                    return Err(DbError { message: format!("{}文目で失敗しました: {}{note}", i + 1, e.message), ..e });
                }
            }
            Ok(())
        }
    }
}

/// What changed between the loaded table and the edited one.
struct Diff<'a> {
    dropped_columns: Vec<&'a ColumnDef>,
    /// (original, edited) pairs whose definition or name changed.
    changed_columns: Vec<(&'a ColumnDef, &'a ColumnDef)>,
    added_columns: Vec<&'a ColumnDef>,
    primary_key_changed: bool,
    dropped_indexes: Vec<&'a IndexDef>,
    added_indexes: Vec<&'a IndexDef>,
    dropped_foreign_keys: Vec<&'a ForeignKeyDef>,
    added_foreign_keys: Vec<&'a ForeignKeyDef>,
    renamed: bool,
    comment_changed: bool,
}

impl<'a> Diff<'a> {
    fn new(original: &'a TableDesign, edited: &'a TableDesign) -> Self {
        let kept = |orig: &str| edited.columns.iter().any(|c| c.original.as_deref() == Some(orig));
        let dropped_columns = original.columns.iter().filter(|c| !kept(&c.name)).collect();
        let changed_columns = edited
            .columns
            .iter()
            .filter_map(|c| c.original.as_deref().and_then(|o| original.original_column(o)).map(|o| (o, c)))
            .filter(|(o, c)| column_changed(o, c))
            .collect();
        let added_columns = edited.columns.iter().filter(|c| c.original.is_none()).collect();
        // Original column names as they are called after this edit (renames applied).
        let renamed = |cols: &[String]| -> Vec<String> {
            cols.iter()
                .map(|k| edited.columns.iter().find(|c| c.original.as_deref() == Some(k)).map_or_else(|| k.clone(), |c| c.name.clone()))
                .collect()
        };

        // A changed index is dropped and created again; renamed-only ones too (portable).
        // Renaming one of its columns does not count as a change: the database follows renames.
        let unchanged = |i: &IndexDef| {
            i.original
                .as_deref()
                .and_then(|o| original.original_index(o))
                .is_some_and(|o| o.name == i.name && o.kind == i.kind && renamed(&o.columns) == i.columns)
        };
        let surviving: Vec<&str> = edited.indexes.iter().filter(|i| unchanged(i)).filter_map(|i| i.original.as_deref()).collect();
        let dropped_indexes = original.indexes.iter().filter(|i| !surviving.contains(&i.name.as_str())).collect();
        let added_indexes = edited.indexes.iter().filter(|i| !unchanged(i)).collect();

        // Foreign keys likewise: compared with their columns (and, for a reference to
        // this table itself, the referenced columns) under their new names.
        let current = original.table_ref();
        let same_key = |o: &ForeignKeyDef, f: &ForeignKeyDef| {
            let target = original.fk_target(o, &current);
            let ref_columns = if target == current { renamed(&o.ref_columns) } else { o.ref_columns.clone() };
            o.name == f.name
                && renamed(&o.columns) == f.columns
                && target == edited.fk_target(f, &current)
                && ref_columns == f.ref_columns
                && o.on_update == f.on_update
                && o.on_delete == f.on_delete
        };
        let fk_unchanged = |f: &ForeignKeyDef| {
            f.original.as_deref().and_then(|o| original.original_foreign_key(o)).is_some_and(|o| same_key(o, f))
        };
        let kept_fks: Vec<&str> =
            edited.foreign_keys.iter().filter(|f| fk_unchanged(f)).filter_map(|f| f.original.as_deref()).collect();
        let dropped_foreign_keys = original.foreign_keys.iter().filter(|f| !kept_fks.contains(&f.name.as_str())).collect();
        let added_foreign_keys = edited.foreign_keys.iter().filter(|f| !fk_unchanged(f) && f.is_editable()).collect();

        Self {
            dropped_columns,
            changed_columns,
            added_columns,
            primary_key_changed: renamed(&original.primary_key) != edited.primary_key,
            dropped_indexes,
            added_indexes,
            dropped_foreign_keys,
            added_foreign_keys,
            renamed: original.name != edited.name,
            comment_changed: original.comment != edited.comment,
        }
    }
}

fn column_changed(o: &ColumnDef, c: &ColumnDef) -> bool {
    o.name != c.name
        || o.type_name != c.type_name
        || o.nullable != c.nullable
        || o.default != c.default
        || o.auto_increment != c.auto_increment
        || o.comment != c.comment
}

/// Common types offered in the designer's type picker.
pub fn common_types(dialect: Dialect) -> &'static [&'static str] {
    match dialect {
        Dialect::MySql => &[
            "int", "bigint", "smallint", "tinyint(1)", "decimal(10,2)", "double", "varchar(255)", "char(10)", "text",
            "mediumtext", "longtext", "date", "datetime", "timestamp", "time", "json", "blob", "binary(16)",
        ],
        Dialect::Postgres => &[
            "integer", "bigint", "smallint", "numeric(10,2)", "double precision", "boolean", "varchar(255)", "text",
            "date", "timestamp", "timestamptz", "time", "interval", "uuid", "jsonb", "json", "bytea", "text[]",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn sample() -> TableDesign {
        let mut id = ColumnDef::new("id", "int");
        id.nullable = false;
        id.auto_increment = true;
        TableDesign {
            schema: Some("app".into()),
            name: "users".into(),
            columns: vec![id, ColumnDef::new("email", "varchar(100)"), ColumnDef { default: "0".into(), ..ColumnDef::new("age", "int") }],
            primary_key: vec!["id".into()],
            indexes: vec![IndexDef::new(IndexKind::Unique, "users_email_uq", vec!["email".into()])],
            ..Default::default()
        }
    }

    /// The design as if just loaded: every column and index has its original name.
    pub(super) fn loaded(mut d: TableDesign) -> TableDesign {
        for c in &mut d.columns {
            c.original = Some(c.name.clone());
        }
        for i in &mut d.indexes {
            i.original = Some(i.name.clone());
        }
        for f in &mut d.foreign_keys {
            f.original = Some(f.name.clone());
        }
        d
    }

    #[test]
    fn validation_catches_common_mistakes() {
        assert!(sample().validate().is_ok());
        let mut d = sample();
        d.columns.push(ColumnDef::new("email", "text"));
        assert!(d.validate().unwrap_err().contains("重複"));
        let mut d = sample();
        d.primary_key = vec!["nope".into()];
        assert!(d.validate().is_err());
        let mut d = sample();
        d.indexes[0].columns.clear();
        assert!(d.validate().is_err());
        assert!(TableDesign { name: "t".into(), ..Default::default() }.validate().is_err());
    }

    #[test]
    fn unchanged_design_produces_no_sql() {
        let d = loaded(sample());
        for dialect in [Dialect::MySql, Dialect::Postgres] {
            assert_eq!(alter_table(dialect, &d, &d).unwrap(), Vec::<String>::new());
        }
    }

    #[test]
    fn renaming_a_key_column_keeps_the_key() {
        let original = loaded(sample());
        let mut edited = original.clone();
        edited.columns[0].name = "user_id".into();
        edited.primary_key = vec!["user_id".into()];
        let diff = Diff::new(&original, &edited);
        assert!(!diff.primary_key_changed);
        assert_eq!(diff.changed_columns.len(), 1);
    }

    pub(super) fn with_fk(mut d: TableDesign) -> TableDesign {
        d.columns.push(ColumnDef::new("team_id", "int"));
        d.foreign_keys.push(ForeignKeyDef {
            name: "users_team_fk".into(),
            columns: vec!["team_id".into()],
            ref_table: TableRef::new(None, "teams"),
            ref_columns: vec!["id".into()],
            on_delete: FkAction::Cascade,
            ..Default::default()
        });
        d
    }

    #[test]
    fn foreign_key_validation() {
        assert!(with_fk(sample()).validate().is_ok());
        let mut d = with_fk(sample());
        d.foreign_keys[0].ref_columns.push("x".into());
        assert!(d.validate().unwrap_err().contains("同じ数"));
        let mut d = with_fk(sample());
        d.foreign_keys[0].columns = vec!["nope".into()];
        assert!(d.validate().is_err());
        let mut d = with_fk(sample());
        d.foreign_keys[0].ref_table.name.clear();
        assert!(d.validate().is_err());
    }

    #[test]
    fn foreign_keys_follow_column_renames_and_table_renames() {
        let mut original = with_fk(sample());
        // A self-reference, written without schema, must survive a table rename unchanged.
        original.columns.push(ColumnDef::new("boss_id", "int"));
        original.foreign_keys.push(ForeignKeyDef {
            name: "users_boss_fk".into(),
            columns: vec!["boss_id".into()],
            ref_table: TableRef::new(Some("app"), "users"),
            ref_columns: vec!["id".into()],
            ..Default::default()
        });
        let original = loaded(original);
        let mut edited = original.clone();
        edited.columns[3].name = "group_id".into();
        edited.foreign_keys[0].columns = vec!["group_id".into()];
        edited.columns[0].name = "uid".into();
        edited.primary_key = vec!["uid".into()];
        edited.foreign_keys[1].ref_columns = vec!["uid".into()];
        edited.foreign_keys[1].ref_table = TableRef::new(Some("app"), "people");
        edited.name = "people".into();
        let diff = Diff::new(&original, &edited);
        assert!(diff.dropped_foreign_keys.is_empty() && diff.added_foreign_keys.is_empty());

        edited.foreign_keys[0].on_delete = FkAction::SetNull;
        let diff = Diff::new(&original, &edited);
        assert_eq!(diff.dropped_foreign_keys.len(), 1);
        assert_eq!(diff.added_foreign_keys.len(), 1);
    }
}
