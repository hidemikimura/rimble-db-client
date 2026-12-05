//! Foreign keys of a designed table. The syntax is the same in MySQL and
//! PostgreSQL apart from identifier quoting.

use crate::sql::{Dialect, TableRef, quote_ident, quote_table};

/// What happens to referencing rows when the referenced row is updated or deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FkAction {
    #[default]
    NoAction,
    Restrict,
    Cascade,
    SetNull,
    SetDefault,
}

impl FkAction {
    pub const ALL: [FkAction; 5] = [Self::NoAction, Self::Restrict, Self::Cascade, Self::SetNull, Self::SetDefault];

    pub fn sql(self) -> &'static str {
        match self {
            Self::NoAction => "NO ACTION",
            Self::Restrict => "RESTRICT",
            Self::Cascade => "CASCADE",
            Self::SetNull => "SET NULL",
            Self::SetDefault => "SET DEFAULT",
        }
    }

    /// From MySQL's `UPDATE_RULE` / `DELETE_RULE` text.
    pub fn from_rule(rule: &str) -> Self {
        Self::ALL.into_iter().find(|a| a.sql().eq_ignore_ascii_case(rule)).unwrap_or_default()
    }

    /// From PostgreSQL's `confupdtype` / `confdeltype` code.
    pub fn from_pg_code(code: &str) -> Self {
        match code {
            "r" => Self::Restrict,
            "c" => Self::Cascade,
            "n" => Self::SetNull,
            "d" => Self::SetDefault,
            _ => Self::NoAction,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForeignKeyDef {
    /// Name in the database; `None` for one added in the designer.
    pub original: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    /// Referenced table. Without a schema it is looked up next to this table.
    pub ref_table: TableRef,
    pub ref_columns: Vec<String>,
    pub on_update: FkAction,
    pub on_delete: FkAction,
    /// Full definition of a key this model cannot express (PostgreSQL DEFERRABLE,
    /// MATCH FULL, ...); shown read-only and never changed.
    pub definition: Option<String>,
}

impl ForeignKeyDef {
    pub fn is_editable(&self) -> bool {
        self.definition.is_none()
    }

    pub(super) fn validate(&self, has_column: impl Fn(&str) -> bool) -> Result<(), String> {
        let name = &self.name;
        if name.trim().is_empty() {
            return Err("名前が空の外部キーがあります".to_owned());
        }
        if self.columns.is_empty() {
            return Err(format!("外部キー {name} の列を選んでください"));
        }
        if let Some(missing) = self.columns.iter().find(|c| !has_column(c)) {
            return Err(format!("外部キー {name} の列 {missing} がありません"));
        }
        if self.ref_table.name.trim().is_empty() {
            return Err(format!("外部キー {name} の参照先テーブルを入力してください"));
        }
        if self.ref_columns.iter().any(|c| c.trim().is_empty()) || self.ref_columns.len() != self.columns.len() {
            return Err(format!("外部キー {name} の参照先の列は、列と同じ数だけ指定してください"));
        }
        Ok(())
    }

    /// `CONSTRAINT name FOREIGN KEY (...) REFERENCES table (...) [ON DELETE] [ON UPDATE]`.
    /// `ref_table` is the referenced table as it should be written (schema filled in).
    pub(super) fn constraint_sql(&self, dialect: Dialect, ref_table: &TableRef) -> String {
        let list = |cols: &[String]| cols.iter().map(|c| quote_ident(dialect, c.trim())).collect::<Vec<_>>().join(", ");
        let mut s = format!(
            "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {} ({})",
            quote_ident(dialect, &self.name),
            list(&self.columns),
            quote_table(dialect, ref_table),
            list(&self.ref_columns)
        );
        if self.on_delete != FkAction::NoAction {
            s.push_str(&format!(" ON DELETE {}", self.on_delete.sql()));
        }
        if self.on_update != FkAction::NoAction {
            s.push_str(&format!(" ON UPDATE {}", self.on_update.sql()));
        }
        s
    }
}
