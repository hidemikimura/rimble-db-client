//! SQL text generation: identifier/literal quoting, SELECT for table views and
//! INSERT/UPDATE/DELETE statements for edits and exports.

use crate::result::Cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    MySql,
    Postgres,
}

/// A table, optionally qualified by schema (PostgreSQL) or database (MySQL).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub schema: Option<String>,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: Option<&str>, name: &str) -> Self {
        Self { schema: schema.map(str::to_owned), name: name.to_owned() }
    }

    /// Short label for tabs and the tree (PostgreSQL `public` is omitted).
    pub fn label(&self) -> String {
        match self.schema.as_deref() {
            Some(s) if s != "public" => format!("{s}.{}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// A column name with its value, as used in SET / WHERE / VALUES lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColValue {
    pub column: String,
    pub value: Cell,
    pub numeric: bool,
}

impl ColValue {
    pub fn new(column: impl Into<String>, value: Cell, numeric: bool) -> Self {
        Self { column: column.into(), value, numeric }
    }
}

/// One pending change to a table row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowChange {
    Update { key: Vec<ColValue>, set: Vec<ColValue> },
    Insert { values: Vec<ColValue> },
    Delete { key: Vec<ColValue> },
}

/// A statement with `?` (MySQL) or `$n` (PostgreSQL) placeholders and its parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameterized {
    pub sql: String,
    pub params: Vec<Cell>,
}

pub fn quote_ident(dialect: Dialect, name: &str) -> String {
    match dialect {
        Dialect::MySql => format!("`{}`", name.replace('`', "``")),
        Dialect::Postgres => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

pub fn quote_table(dialect: Dialect, table: &TableRef) -> String {
    match &table.schema {
        Some(schema) => format!("{}.{}", quote_ident(dialect, schema), quote_ident(dialect, &table.name)),
        None => quote_ident(dialect, &table.name),
    }
}

/// True when `s` is a plain decimal number literal that is safe to emit unquoted.
pub fn is_number_literal(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let mut parts = mantissa.splitn(2, '.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let mantissa_ok = match frac_part {
        Some(f) => (digits(int_part) || int_part.is_empty()) && (digits(f) || (f.is_empty() && digits(int_part))),
        None => digits(int_part),
    };
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    mantissa_ok && exponent_ok
}

/// Renders a value as an SQL literal.
pub fn literal(dialect: Dialect, value: &Cell, numeric: bool) -> String {
    let Some(v) = value else { return "NULL".to_owned() };
    if numeric && is_number_literal(v) {
        return v.clone();
    }
    match dialect {
        Dialect::MySql => format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
        Dialect::Postgres => postgres_protocol::escape::escape_literal(v).trim_start().to_owned(),
    }
}

/// `SELECT <what> FROM table [WHERE ...]`; `where_clause` is user SQL, inserted as-is.
fn select_from(dialect: Dialect, what: &str, table: &TableRef, where_clause: &str) -> String {
    let mut sql = format!("SELECT {what} FROM {}", quote_table(dialect, table));
    let where_clause = where_clause.trim();
    if !where_clause.is_empty() {
        sql.push_str(&format!(" WHERE {where_clause}"));
    }
    sql
}

/// Builds the SELECT used by a table view, for one page of `limit` rows starting
/// at row `offset`. `where_clause` and `order_by` are SQL written by the user and
/// are inserted as-is (without the keywords).
pub fn build_select(dialect: Dialect, table: &TableRef, where_clause: &str, order_by: &str, limit: usize, offset: usize) -> String {
    let mut sql = select_from(dialect, "*", table, where_clause);
    let order_by = order_by.trim();
    if !order_by.is_empty() {
        sql.push_str(&format!(" ORDER BY {order_by}"));
    }
    sql.push_str(&format!(" LIMIT {limit}"));
    if offset > 0 {
        sql.push_str(&format!(" OFFSET {offset}"));
    }
    sql
}

/// Counts the rows a table view's WHERE matches.
pub fn build_count(dialect: Dialect, table: &TableRef, where_clause: &str) -> String {
    select_from(dialect, "COUNT(*)", table, where_clause)
}

/// ORDER BY text for sorting by one column.
pub fn order_by_column(dialect: Dialect, column: &str, descending: bool) -> String {
    format!("{} {}", quote_ident(dialect, column), if descending { "DESC" } else { "ASC" })
}

impl RowChange {
    /// Statement with literal values, for exports and PostgreSQL commits.
    pub fn to_sql(&self, dialect: Dialect, table: &TableRef) -> String {
        let lit = |cv: &ColValue| literal(dialect, &cv.value, cv.numeric);
        self.render(dialect, table, &mut |cv| lit(cv)).sql
    }

    /// Statement with placeholders, for MySQL commits through prepared statements.
    pub fn to_parameterized(&self, dialect: Dialect, table: &TableRef) -> Parameterized {
        let mut n = 0;
        self.render(dialect, table, &mut |_| {
            n += 1;
            match dialect {
                Dialect::MySql => "?".to_owned(),
                Dialect::Postgres => format!("${n}"),
            }
        })
    }

    fn render(&self, dialect: Dialect, table: &TableRef, value_sql: &mut dyn FnMut(&ColValue) -> String) -> Parameterized {
        let t = quote_table(dialect, table);
        let q = |c: &str| quote_ident(dialect, c);
        let mut params = Vec::new();
        let mut take = |cv: &ColValue, params: &mut Vec<Cell>| {
            params.push(cv.value.clone());
            value_sql(cv)
        };
        let sql = match self {
            RowChange::Update { key, set } => {
                let sets: Vec<String> = set.iter().map(|cv| format!("{} = {}", q(&cv.column), take(cv, &mut params))).collect();
                let wheres = where_list(key, &q, &mut |cv| take(cv, &mut params));
                format!("UPDATE {t} SET {} WHERE {wheres}", sets.join(", "))
            }
            RowChange::Insert { values } if values.is_empty() => match dialect {
                Dialect::MySql => format!("INSERT INTO {t} () VALUES ()"),
                Dialect::Postgres => format!("INSERT INTO {t} DEFAULT VALUES"),
            },
            RowChange::Insert { values } => {
                let cols: Vec<String> = values.iter().map(|cv| q(&cv.column)).collect();
                let vals: Vec<String> = values.iter().map(|cv| take(cv, &mut params)).collect();
                format!("INSERT INTO {t} ({}) VALUES ({})", cols.join(", "), vals.join(", "))
            }
            RowChange::Delete { key } => {
                let wheres = where_list(key, &q, &mut |cv| take(cv, &mut params));
                format!("DELETE FROM {t} WHERE {wheres}")
            }
        };
        Parameterized { sql, params }
    }
}

/// `a = v AND b IS NULL ...`. NULL keys are rendered without a value or parameter.
fn where_list(key: &[ColValue], q: &dyn Fn(&str) -> String, value_sql: &mut dyn FnMut(&ColValue) -> String) -> String {
    key.iter()
        .map(|cv| match cv.value {
            None => format!("{} IS NULL", q(&cv.column)),
            Some(_) => format!("{} = {}", q(&cv.column), value_sql(cv)),
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Cell {
        Some(v.to_owned())
    }

    #[test]
    fn quotes_identifiers_per_dialect() {
        assert_eq!(quote_ident(Dialect::MySql, "a`b"), "`a``b`");
        assert_eq!(quote_ident(Dialect::Postgres, "a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_table(Dialect::Postgres, &TableRef::new(Some("s"), "t")), "\"s\".\"t\"");
    }

    #[test]
    fn number_literal_detection() {
        for ok in ["0", "-12", "3.14", "1e10", "-2.5E-3", ".5", "5."] {
            assert!(is_number_literal(ok), "{ok}");
        }
        for bad in ["", "-", "1;drop", "0x10", "1 OR 1=1", "e5", "1e", "NaN", "."] {
            assert!(!is_number_literal(bad), "{bad}");
        }
    }

    #[test]
    fn literals_escape_quotes_and_backslashes() {
        assert_eq!(literal(Dialect::MySql, &s("it's \\ ok"), false), "'it''s \\\\ ok'");
        assert_eq!(literal(Dialect::Postgres, &s("it's"), false), "'it''s'");
        assert_eq!(literal(Dialect::Postgres, &s("a\\b"), false), "E'a\\\\b'");
        assert_eq!(literal(Dialect::MySql, &None, true), "NULL");
        assert_eq!(literal(Dialect::MySql, &s("42"), true), "42");
        assert_eq!(literal(Dialect::MySql, &s("4 2"), true), "'4 2'");
    }

    #[test]
    fn build_select_includes_optional_clauses() {
        let t = TableRef::new(None, "users");
        assert_eq!(build_select(Dialect::MySql, &t, "", " ", 100, 0), "SELECT * FROM `users` LIMIT 100");
        assert_eq!(
            build_select(Dialect::MySql, &t, "id > 3", "`id` DESC", 10, 20),
            "SELECT * FROM `users` WHERE id > 3 ORDER BY `id` DESC LIMIT 10 OFFSET 20"
        );
        assert_eq!(build_count(Dialect::Postgres, &t, " id > 3 "), "SELECT COUNT(*) FROM \"users\" WHERE id > 3");
    }

    #[test]
    fn update_to_sql_and_parameterized() {
        let t = TableRef::new(None, "t");
        let change = RowChange::Update {
            key: vec![ColValue::new("id", s("1"), true)],
            set: vec![ColValue::new("name", s("x'y"), false), ColValue::new("n", None, true)],
        };
        assert_eq!(change.to_sql(Dialect::MySql, &t), "UPDATE `t` SET `name` = 'x''y', `n` = NULL WHERE `id` = 1");
        let p = change.to_parameterized(Dialect::Postgres, &t);
        assert_eq!(p.sql, "UPDATE \"t\" SET \"name\" = $1, \"n\" = $2 WHERE \"id\" = $3");
        assert_eq!(p.params, vec![s("x'y"), None, s("1")]);
    }

    #[test]
    fn null_key_uses_is_null_without_parameter() {
        let t = TableRef::new(None, "t");
        let change = RowChange::Delete { key: vec![ColValue::new("a", None, false), ColValue::new("b", s("2"), true)] };
        let p = change.to_parameterized(Dialect::MySql, &t);
        assert_eq!(p.sql, "DELETE FROM `t` WHERE `a` IS NULL AND `b` = ?");
        assert_eq!(p.params, vec![s("2")]);
    }

    #[test]
    fn insert_statements() {
        let t = TableRef::new(Some("public"), "t");
        let change = RowChange::Insert { values: vec![ColValue::new("a", s("1"), true), ColValue::new("b", s("x"), false)] };
        assert_eq!(change.to_sql(Dialect::Postgres, &t), "INSERT INTO \"public\".\"t\" (\"a\", \"b\") VALUES (1, 'x')");
        let empty = RowChange::Insert { values: vec![] };
        assert_eq!(empty.to_sql(Dialect::Postgres, &t), "INSERT INTO \"public\".\"t\" DEFAULT VALUES");
        assert_eq!(empty.to_sql(Dialect::MySql, &TableRef::new(None, "t")), "INSERT INTO `t` () VALUES ()");
    }

    #[test]
    fn table_label_hides_public_schema() {
        assert_eq!(TableRef::new(Some("public"), "t").label(), "t");
        assert_eq!(TableRef::new(Some("app"), "t").label(), "app.t");
    }
}
