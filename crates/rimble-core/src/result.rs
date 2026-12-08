//! Query results. Every value is carried as text (or NULL), as received from the
//! server's text protocol, which keeps memory low and avoids lossy type mapping.

use std::time::Duration;

/// One cell: `None` is SQL NULL.
pub type Cell = Option<String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Server type name when known (e.g. `int`, `varchar(255)`), otherwise empty.
    pub type_name: String,
    /// True when values of this column are numbers and may be written unquoted.
    pub numeric: bool,
}

impl Column {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        let type_name = type_name.into();
        let numeric = is_numeric_type(&type_name);
        Self { name: name.into(), type_name, numeric }
    }

    pub fn untyped(name: impl Into<String>) -> Self {
        Self { name: name.into(), type_name: String::new(), numeric: false }
    }
}

/// True for SQL type names whose values are plain numbers.
pub fn is_numeric_type(type_name: &str) -> bool {
    const NUMERIC_PREFIXES: [&str; 18] = [
        "tinyint", "smallint", "mediumint", "int", "bigint", "integer", "decimal", "numeric",
        "float", "double", "real", "serial", "smallserial", "bigserial", "int2", "int4", "int8",
        "float",
    ];
    let lower = type_name.trim().to_ascii_lowercase();
    if lower.starts_with("interval") || lower.starts_with("int4range") || lower.starts_with("int8range") {
        return false;
    }
    NUMERIC_PREFIXES.iter().any(|p| lower.starts_with(p)) || lower == "float4" || lower == "float8"
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResultSet {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    /// True when more rows existed than were fetched.
    pub truncated: bool,
}

impl ResultSet {
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    /// Returns a copy whose column types are filled from `typed` (matched by name).
    pub fn with_column_types(&self, typed: &[Column]) -> Self {
        let columns = self
            .columns
            .iter()
            .map(|c| typed.iter().find(|t| t.name == c.name).cloned().unwrap_or_else(|| c.clone()))
            .collect();
        Self { columns, ..self.clone() }
    }

    /// A copy holding only the rows at `indices`, in that order (unknown indices are skipped).
    pub fn with_rows(&self, indices: &[usize]) -> Self {
        let rows = indices.iter().filter_map(|&i| self.rows.get(i).cloned()).collect();
        Self { columns: self.columns.clone(), rows, truncated: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryOutcome {
    Rows(ResultSet),
    Affected(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryReport {
    pub outcome: QueryOutcome,
    pub elapsed: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_rows_keeps_the_given_rows_in_order() {
        let rs = ResultSet {
            columns: Vec::new(),
            rows: (0..4).map(|i| vec![Some(i.to_string())]).collect(),
            truncated: true,
        };
        let picked = rs.with_rows(&[3, 1, 9]);
        assert_eq!(picked.rows, [vec![Some("3".to_owned())], vec![Some("1".to_owned())]]);
        assert!(!picked.truncated);
    }

    #[test]
    fn numeric_type_detection() {
        for t in ["int", "INT(11)", "bigint unsigned", "decimal(10,2)", "numeric", "double precision", "float8", "int4"] {
            assert!(is_numeric_type(t), "{t} should be numeric");
        }
        for t in ["varchar(10)", "text", "interval", "date", "json", "", "point"] {
            assert!(!is_numeric_type(t), "{t} should not be numeric");
        }
    }

    #[test]
    fn with_column_types_matches_by_name() {
        let rs = ResultSet { columns: vec![Column::untyped("id"), Column::untyped("x")], ..Default::default() };
        let typed = rs.with_column_types(&[Column::new("id", "int")]);
        assert!(typed.columns[0].numeric);
        assert!(!typed.columns[1].numeric);
        assert!(!rs.columns[0].numeric, "original must not change");
    }
}
