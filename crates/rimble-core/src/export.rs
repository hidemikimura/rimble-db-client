//! Exporting result sets as CSV, TSV, JSON, INSERT or UPDATE statements.

use crate::result::{Cell, Column, ResultSet};
use crate::sql::{ColValue, Dialect, RowChange, TableRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Tsv,
    Json,
    SqlInsert,
    SqlUpdate,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 5] =
        [ExportFormat::Csv, ExportFormat::Tsv, ExportFormat::Json, ExportFormat::SqlInsert, ExportFormat::SqlUpdate];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Csv => "CSV",
            ExportFormat::Tsv => "TSV",
            ExportFormat::Json => "JSON",
            ExportFormat::SqlInsert => "SQL INSERT文",
            ExportFormat::SqlUpdate => "SQL UPDATE文",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Tsv => "tsv",
            ExportFormat::Json => "json",
            ExportFormat::SqlInsert | ExportFormat::SqlUpdate => "sql",
        }
    }

    pub fn needs_table(self) -> bool {
        matches!(self, ExportFormat::SqlInsert | ExportFormat::SqlUpdate)
    }
}

/// Settings used by the SQL formats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlTarget {
    pub dialect: Dialect,
    pub table: TableRef,
    /// Columns identifying a row in UPDATE's WHERE clause.
    pub key_columns: Vec<String>,
}

pub fn export(rs: &ResultSet, format: ExportFormat, target: &SqlTarget) -> Result<String, String> {
    match format {
        ExportFormat::Csv => delimited(rs, b','),
        ExportFormat::Tsv => delimited(rs, b'\t'),
        ExportFormat::Json => json(rs),
        ExportFormat::SqlInsert => Ok(inserts(rs, target)),
        ExportFormat::SqlUpdate => updates(rs, target),
    }
}

/// Rows as tab-separated text, used when copying rows to the clipboard.
pub fn rows_as_tsv(columns: &[Column], rows: &[&Vec<Cell>], with_header: bool) -> String {
    let mut out = String::new();
    if with_header {
        out.push_str(&columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join("\t"));
        out.push('\n');
    }
    for row in rows {
        let line: Vec<&str> = row.iter().map(|c| c.as_deref().unwrap_or("NULL")).collect();
        out.push_str(&line.join("\t"));
        out.push('\n');
    }
    out
}

fn delimited(rs: &ResultSet, delimiter: u8) -> Result<String, String> {
    let mut writer = csv::WriterBuilder::new().delimiter(delimiter).from_writer(Vec::new());
    let write_err = |e: csv::Error| format!("出力に失敗しました: {e}");
    writer.write_record(rs.columns.iter().map(|c| c.name.as_str())).map_err(write_err)?;
    for row in &rs.rows {
        writer.write_record(row.iter().map(|c| c.as_deref().unwrap_or(""))).map_err(write_err)?;
    }
    let bytes = writer.into_inner().map_err(|e| format!("出力に失敗しました: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("出力に失敗しました: {e}"))
}

fn json(rs: &ResultSet) -> Result<String, String> {
    let rows: Vec<serde_json::Value> = rs
        .rows
        .iter()
        .map(|row| {
            let obj = rs.columns.iter().zip(row).map(|(col, cell)| (col.name.clone(), json_value(col, cell))).collect();
            serde_json::Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&rows).map_err(|e| format!("JSONの生成に失敗しました: {e}"))
}

/// Numbers become JSON numbers only when they survive the round trip unchanged.
fn json_value(col: &Column, cell: &Cell) -> serde_json::Value {
    let Some(v) = cell else { return serde_json::Value::Null };
    if col.numeric {
        if let Ok(i) = v.parse::<i64>() {
            return i.into();
        }
        if let Ok(u) = v.parse::<u64>() {
            return u.into();
        }
        if let Some(n) = v.parse::<f64>().ok().filter(|f| f.to_string() == *v).and_then(serde_json::Number::from_f64) {
            return serde_json::Value::Number(n);
        }
    }
    serde_json::Value::String(v.clone())
}

fn row_values(columns: &[Column], row: &[Cell]) -> Vec<ColValue> {
    columns.iter().zip(row).map(|(c, v)| ColValue::new(c.name.clone(), v.clone(), c.numeric)).collect()
}

fn inserts(rs: &ResultSet, target: &SqlTarget) -> String {
    rs.rows
        .iter()
        .map(|row| {
            let change = RowChange::Insert { values: row_values(&rs.columns, row) };
            format!("{};\n", change.to_sql(target.dialect, &target.table))
        })
        .collect()
}

fn updates(rs: &ResultSet, target: &SqlTarget) -> Result<String, String> {
    if target.key_columns.is_empty() {
        return Err("UPDATE文にはキー列（WHERE条件に使う列）の指定が必要です".to_owned());
    }
    if let Some(missing) = target.key_columns.iter().find(|k| rs.column_index(k).is_none()) {
        return Err(format!("キー列 {missing} が結果に含まれていません"));
    }
    let is_key = |c: &ColValue| target.key_columns.contains(&c.column);
    Ok(rs
        .rows
        .iter()
        .map(|row| {
            let (key, set): (Vec<ColValue>, Vec<ColValue>) = row_values(&rs.columns, row).into_iter().partition(is_key);
            format!("{};\n", RowChange::Update { key, set }.to_sql(target.dialect, &target.table))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ResultSet {
        ResultSet {
            columns: vec![Column::new("id", "int"), Column::new("name", "varchar(20)")],
            rows: vec![vec![Some("1".into()), Some("a,\"b\"".into())], vec![Some("2".into()), None]],
            truncated: false,
        }
    }

    fn target(keys: &[&str]) -> SqlTarget {
        SqlTarget {
            dialect: Dialect::MySql,
            table: TableRef::new(None, "t"),
            key_columns: keys.iter().map(|k| k.to_string()).collect(),
        }
    }

    #[test]
    fn csv_quotes_fields_and_writes_null_as_empty() {
        let out = export(&sample(), ExportFormat::Csv, &target(&[])).unwrap();
        assert_eq!(out, "id,name\n1,\"a,\"\"b\"\"\"\n2,\n");
    }

    #[test]
    fn tsv_uses_tabs() {
        let out = export(&sample(), ExportFormat::Tsv, &target(&[])).unwrap();
        assert_eq!(out.lines().next(), Some("id\tname"));
    }

    #[test]
    fn json_keeps_column_order_and_types() {
        let out = export(&sample(), ExportFormat::Json, &target(&[])).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v[0]["id"], 1);
        assert_eq!(v[1]["name"], serde_json::Value::Null);
        assert!(out.find("\"id\"").unwrap() < out.find("\"name\"").unwrap());
    }

    #[test]
    fn json_keeps_large_decimals_as_strings() {
        let col = Column::new("d", "decimal(30,10)");
        assert_eq!(json_value(&col, &Some("12345678901234567890.1234567891".into())), "12345678901234567890.1234567891");
        assert_eq!(json_value(&col, &Some("1.5".into())), 1.5);
    }

    #[test]
    fn insert_statements_per_row() {
        let out = export(&sample(), ExportFormat::SqlInsert, &target(&[])).unwrap();
        assert_eq!(
            out,
            "INSERT INTO `t` (`id`, `name`) VALUES (1, 'a,\"b\"');\nINSERT INTO `t` (`id`, `name`) VALUES (2, NULL);\n"
        );
    }

    #[test]
    fn update_statements_use_key_columns() {
        let out = export(&sample(), ExportFormat::SqlUpdate, &target(&["id"])).unwrap();
        assert_eq!(out.lines().nth(1), Some("UPDATE `t` SET `name` = NULL WHERE `id` = 2;"));
    }

    #[test]
    fn update_without_key_is_an_error() {
        assert!(export(&sample(), ExportFormat::SqlUpdate, &target(&[])).is_err());
        assert!(export(&sample(), ExportFormat::SqlUpdate, &target(&["nope"])).is_err());
    }

    #[test]
    fn rows_as_tsv_writes_null_marker() {
        let rs = sample();
        let rows: Vec<&Vec<Cell>> = rs.rows.iter().collect();
        assert_eq!(rows_as_tsv(&rs.columns, &rows, true), "id\tname\n1\ta,\"b\"\n2\tNULL\n");
    }
}
