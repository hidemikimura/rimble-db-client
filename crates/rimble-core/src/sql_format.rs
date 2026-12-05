//! SQL formatting for the query editor.

use sqlformat::{FormatOptions, Indent, QueryParams};

use crate::sql::Dialect;

const INDENT_SPACES: u8 = 2;
/// Argument lists shorter than this stay on one line (`SELECT a, b, c`).
const MAX_INLINE_ARGUMENTS: usize = 60;

/// Re-indents `sql` with one clause per line.
///
/// Keeps the letter case as written: uppercasing keywords would also change
/// identifiers that happen to be keywords (a table named `events`), and MySQL
/// table names can be case-sensitive.
pub fn format_sql(dialect: Dialect, sql: &str) -> String {
    let options = FormatOptions {
        indent: Indent::Spaces(INDENT_SPACES),
        uppercase: None,
        lines_between_queries: 2,
        joins_as_top_level: true,
        max_inline_arguments: Some(MAX_INLINE_ARGUMENTS),
        dialect: match dialect {
            Dialect::Postgres => sqlformat::Dialect::PostgreSql,
            Dialect::MySql => sqlformat::Dialect::Generic,
        },
        ..FormatOptions::default()
    };
    sqlformat::format(sql, &QueryParams::None, &options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_each_clause_on_its_own_line() {
        let out = format_sql(Dialect::MySql, "select id, name from users where id = 1 order by name");
        assert_eq!(out, "select\n  id, name\nfrom\n  users\nwhere\n  id = 1\norder by\n  name");
    }

    #[test]
    fn keeps_identifier_case_and_literals() {
        let out = format_sql(Dialect::MySql, "SELECT * FROM events WHERE note = 'a  b' AND `Order` = 1");
        assert!(out.contains("events"), "{out}");
        assert!(out.contains("'a  b'"), "{out}");
        assert!(out.contains("`Order`"), "{out}");
    }

    #[test]
    fn separates_statements() {
        let out = format_sql(Dialect::Postgres, "select 1; select '{1}'::int[]");
        assert_eq!(out, "select\n  1;\n\nselect\n  '{1}'::int[]");
    }
}
