//! Code completion for the query editor: keywords, functions, tables and columns.
//!
//! Works on the statement around the cursor: finds the word being typed, the
//! tables the statement names (`FROM t [AS] a`, `JOIN`, `UPDATE`, `INTO`) and
//! whether a table or a column is expected there.

mod keywords;
mod lexer;

use std::ops::Range;

pub use keywords::{FUNCTIONS, KEYWORDS, is_keyword};
use lexer::{Kind, Token};

use crate::sql::{Dialect, quote_ident};

/// Most candidates returned for one completion.
const MAX_CANDIDATES: usize = 100;
const DEFAULT_PG_SCHEMA: &str = "public";
/// Keywords after which a table name comes.
const TABLE_KEYWORDS: &[&str] = &["FROM", "JOIN", "UPDATE", "INTO", "TABLE", "DESCRIBE"];
/// Keywords that start a clause; the last one before the cursor sets the context.
const CLAUSE_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "JOIN", "ON", "WHERE", "GROUP", "ORDER", "BY", "HAVING", "SET", "UPDATE", "INTO", "VALUES",
    "TABLE", "DESCRIBE", "AND", "OR", "LIMIT", "RETURNING", "USING",
];

/// Tables and their columns of one database, for completion.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub tables: Vec<CatalogTable>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogTable {
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
}

impl Catalog {
    /// Builds a catalog from (schema, table, column) rows in table order.
    pub fn from_rows(rows: impl IntoIterator<Item = (Option<String>, String, String)>) -> Self {
        let mut tables: Vec<CatalogTable> = Vec::new();
        for (schema, name, column) in rows {
            match tables.last_mut() {
                Some(t) if t.schema == schema && t.name == name => t.columns.push(column),
                _ => tables.push(CatalogTable { schema, name, columns: vec![column] }),
            }
        }
        Self { tables }
    }

    fn find(&self, schema: Option<&str>, name: &str) -> Option<&CatalogTable> {
        let matches = |t: &&CatalogTable| {
            t.name.eq_ignore_ascii_case(name)
                && schema.is_none_or(|s| t.schema.as_deref().is_some_and(|ts| ts.eq_ignore_ascii_case(s)))
        };
        // Prefer an exact-case match, then any.
        self.tables.iter().filter(matches).find(|t| t.name == name).or_else(|| self.tables.iter().find(matches))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CandidateKind {
    Column,
    Table,
    Keyword,
    Function,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// What the list shows.
    pub label: String,
    /// What replaces the typed word (quoted when needed).
    pub insert: String,
    pub kind: CandidateKind,
    /// Extra text shown dimmed (the column's table).
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// Character range of the typed word that an accepted candidate replaces.
    pub replace: Range<usize>,
    pub candidates: Vec<Candidate>,
}

/// A table the statement names, with its alias.
#[derive(Debug, Clone, PartialEq, Eq)]
struct QueryTable {
    schema: Option<String>,
    name: String,
    alias: Option<String>,
}

/// Completes at character index `cursor`. `explicit` (⌃Space) also completes
/// when nothing is typed yet; otherwise an empty word gives no completion
/// unless it follows `name.`.
pub fn complete(sql: &str, cursor: usize, catalog: &Catalog, dialect: Dialect, explicit: bool) -> Option<Completion> {
    let chars: Vec<char> = sql.chars().collect();
    let cursor = cursor.min(chars.len());
    let tokens = lexer::tokenize(&chars);
    if tokens.iter().any(|t| inside_literal(t, cursor)) {
        return None;
    }
    let word = tokens.iter().find(|t| t.kind == Kind::Word && t.start < cursor && cursor <= t.end);
    let replace = word.map_or(cursor..cursor, |t| t.start..cursor);
    let prefix: String = chars[replace.clone()].iter().collect();
    if prefix.starts_with(|c: char| c.is_ascii_digit() || c == '$') {
        return None;
    }

    let statement = statement_tokens(&tokens, cursor);
    let before: Vec<&Token> = statement.iter().copied().filter(|t| t.end <= replace.start).collect();
    let others: Vec<&Token> = statement.iter().copied().filter(|t| t.start != replace.start || replace.is_empty()).collect();
    let tables = query_tables(&others);
    let qualifier = qualifier(&before);
    if prefix.is_empty() && qualifier.is_none() && !explicit {
        return None;
    }

    let candidates = match &qualifier {
        Some(q) => qualified(q, &tables, catalog, dialect),
        None if expects_table(&before) => table_candidates(catalog, dialect),
        None => general(&tables, catalog, dialect, &prefix),
    };
    let candidates = rank(candidates, &prefix);
    (!candidates.is_empty()).then_some(Completion { replace, candidates })
}

fn inside_literal(t: &Token, cursor: usize) -> bool {
    let literal = matches!(t.kind, Kind::String | Kind::Comment | Kind::Quoted);
    literal && t.start < cursor && (cursor < t.end || (cursor == t.end && !t.closed))
}

/// Tokens of the statement around the cursor (between semicolons), without comments.
fn statement_tokens(tokens: &[Token], cursor: usize) -> Vec<&Token> {
    let is_semi = |t: &Token| t.kind == Kind::Punct(';');
    let start = tokens.iter().rposition(|t| is_semi(t) && t.end <= cursor).map_or(0, |i| i + 1);
    let end = tokens[start..].iter().position(is_semi).map_or(tokens.len(), |i| start + i);
    tokens[start..end].iter().filter(|t| t.kind != Kind::Comment).collect()
}

/// The name before a trailing `.` (`alias.` or `schema.`).
fn qualifier(before: &[&Token]) -> Option<String> {
    match before {
        [.., name, dot] if dot.kind == Kind::Punct('.') && name.is_name() => Some(name.text.clone()),
        _ => None,
    }
}

/// True right after a table keyword, or after a comma in a FROM list.
fn expects_table(before: &[&Token]) -> bool {
    let Some(pos) = before.iter().rposition(|t| CLAUSE_KEYWORDS.iter().any(|k| t.is_word(k))) else { return false };
    let keyword = before[pos];
    if !TABLE_KEYWORDS.iter().any(|k| keyword.is_word(k)) {
        return false;
    }
    let after = &before[pos + 1..];
    after.is_empty() || (keyword.is_word("FROM") && after.last().is_some_and(|t| t.kind == Kind::Punct(',')))
}

/// Tables named by `FROM a [AS] x, b`, `JOIN`, `UPDATE` and `INTO`.
fn query_tables(tokens: &[&Token]) -> Vec<QueryTable> {
    let mut tables = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let keyword = tokens[i];
        i += 1;
        if !["FROM", "JOIN", "UPDATE", "INTO"].iter().any(|k| keyword.is_word(k)) {
            continue;
        }
        while let Some((table, next)) = table_at(tokens, i) {
            tables.push(table);
            i = next;
            let more = keyword.is_word("FROM") && tokens.get(i).is_some_and(|t| t.kind == Kind::Punct(','));
            if !more {
                break;
            }
            i += 1;
        }
    }
    tables
}

/// Reads `[schema.]name [[AS] alias]` at `i`; returns it and the index after it.
fn table_at(tokens: &[&Token], mut i: usize) -> Option<(QueryTable, usize)> {
    let plain_name = |t: &Token| t.kind == Kind::Quoted || (t.kind == Kind::Word && !is_keyword(&t.text));
    let first = tokens.get(i).filter(|t| plain_name(t))?;
    i += 1;
    let (schema, name) = match (tokens.get(i), tokens.get(i + 1)) {
        (Some(dot), Some(second)) if dot.kind == Kind::Punct('.') && second.is_name() => {
            i += 2;
            (Some(first.text.clone()), second.text.clone())
        }
        _ => (None, first.text.clone()),
    };
    if tokens.get(i).is_some_and(|t| t.is_word("AS")) {
        i += 1;
    }
    let alias = tokens.get(i).filter(|t| plain_name(t)).map(|t| t.text.clone());
    if alias.is_some() {
        i += 1;
    }
    Some((QueryTable { schema, name, alias }, i))
}

/// After `q.`: columns of the table aliased or named `q`, or tables of schema `q`.
fn qualified(q: &str, tables: &[QueryTable], catalog: &Catalog, dialect: Dialect) -> Vec<Candidate> {
    let named = tables
        .iter()
        .find(|t| t.alias.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(q)))
        .or_else(|| tables.iter().find(|t| t.alias.is_none() && t.name.eq_ignore_ascii_case(q)));
    let table = match named {
        Some(t) => catalog.find(t.schema.as_deref(), &t.name),
        None => catalog.find(None, q),
    };
    let mut out: Vec<Candidate> = table.map(|t| column_candidates(t, dialect)).unwrap_or_default();
    out.extend(
        catalog
            .tables
            .iter()
            .filter(|t| t.schema.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(q)))
            .map(|t| table_candidate(t, dialect, false)),
    );
    out
}

/// Columns of the statement's tables (or of every table when it names none yet),
/// then tables, keywords and functions.
fn general(tables: &[QueryTable], catalog: &Catalog, dialect: Dialect, prefix: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    let found: Vec<&CatalogTable> = tables.iter().filter_map(|t| catalog.find(t.schema.as_deref(), &t.name)).collect();
    let column_sources: Vec<&CatalogTable> = if found.is_empty() && !prefix.is_empty() { catalog.tables.iter().collect() } else { found };
    for t in column_sources {
        out.extend(column_candidates(t, dialect));
    }
    out.extend(table_candidates(catalog, dialect));
    let lower = !prefix.is_empty() && prefix.chars().all(|c| !c.is_uppercase());
    let word = |w: &str, kind| {
        let text = if lower { w.to_lowercase() } else { w.to_owned() };
        Candidate { label: text.clone(), insert: text, kind, detail: String::new() }
    };
    out.extend(KEYWORDS.iter().map(|k| word(k, CandidateKind::Keyword)));
    out.extend(FUNCTIONS.iter().map(|f| word(f, CandidateKind::Function)));
    out
}

fn column_candidates(table: &CatalogTable, dialect: Dialect) -> Vec<Candidate> {
    table
        .columns
        .iter()
        .map(|c| Candidate { label: c.clone(), insert: identifier(dialect, c), kind: CandidateKind::Column, detail: table.name.clone() })
        .collect()
}

fn table_candidates(catalog: &Catalog, dialect: Dialect) -> Vec<Candidate> {
    catalog.tables.iter().map(|t| table_candidate(t, dialect, true)).collect()
}

/// PostgreSQL tables outside `public` are written `schema.table` unless the
/// schema was already typed.
fn table_candidate(t: &CatalogTable, dialect: Dialect, with_schema: bool) -> Candidate {
    let schema = t.schema.as_deref().filter(|s| with_schema && dialect == Dialect::Postgres && *s != DEFAULT_PG_SCHEMA);
    let (label, insert) = match schema {
        Some(s) => (format!("{s}.{}", t.name), format!("{}.{}", identifier(dialect, s), identifier(dialect, &t.name))),
        None => (t.name.clone(), identifier(dialect, &t.name)),
    };
    Candidate { label, insert, kind: CandidateKind::Table, detail: String::new() }
}

/// `name` as written in SQL: bare when it is a plain identifier, else quoted.
fn identifier(dialect: Dialect, name: &str) -> String {
    let mut chars = name.chars();
    let plain_start = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let plain_rest = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    // PostgreSQL folds unquoted names to lower case.
    let case_ok = dialect != Dialect::Postgres || !name.chars().any(|c| c.is_ascii_uppercase());
    if plain_start && plain_rest && case_ok && !is_keyword(name) { name.to_owned() } else { quote_ident(dialect, name) }
}

/// Keeps candidates starting with `prefix` (any case), best first, without duplicates.
fn rank(candidates: Vec<Candidate>, prefix: &str) -> Vec<Candidate> {
    let lower_prefix = prefix.to_lowercase();
    let mut kept: Vec<Candidate> = candidates
        .into_iter()
        .filter(|c| {
            let label = c.label.to_lowercase();
            // `schema.table` also matches on the table name.
            let name = label.rsplit('.').next().unwrap_or(&label);
            (label.starts_with(&lower_prefix) || name.starts_with(&lower_prefix)) && name != lower_prefix
        })
        .collect();
    // Stable sort: case-exact matches first, then by kind; the original order
    // (column order within a table) is kept inside each group.
    kept.sort_by_key(|c| (!c.label.starts_with(prefix), c.kind));
    let mut seen = std::collections::HashSet::new();
    kept.retain(|c| seen.insert((c.insert.clone(), c.kind)));
    kept.truncate(MAX_CANDIDATES);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let rows = [
            (Some("shop"), "orders", "id"),
            (Some("shop"), "orders", "user_id"),
            (Some("shop"), "orders", "total"),
            (Some("shop"), "users", "id"),
            (Some("shop"), "users", "name"),
            (Some("shop"), "users", "Order"),
        ];
        Catalog::from_rows(rows.map(|(s, t, c)| (s.map(str::to_owned), t.to_owned(), c.to_owned())))
    }

    /// Completes where `|` is.
    fn at(sql: &str, explicit: bool) -> Option<Completion> {
        let cursor = sql.chars().position(|c| c == '|').expect("cursor mark");
        complete(&sql.replace('|', ""), cursor, &catalog(), Dialect::MySql, explicit)
    }

    fn labels(sql: &str) -> Vec<String> {
        at(sql, false).map(|c| c.candidates.into_iter().map(|c| c.label).collect()).unwrap_or_default()
    }

    #[test]
    fn tables_after_from_and_join() {
        assert_eq!(labels("select * from o|"), ["orders"]);
        assert_eq!(labels("select * from orders o join u|"), ["users"]);
        assert_eq!(labels("select * from orders, u|"), ["users"]);
    }

    #[test]
    fn columns_through_an_alias() {
        assert_eq!(labels("select o.| from orders o"), ["id", "user_id", "total"]);
        assert_eq!(labels("select u.n| from orders o join users as u on u.id = o.user_id"), ["name"]);
        assert_eq!(labels("select orders.t| from orders"), ["total"]);
    }

    #[test]
    fn columns_of_the_statement_come_before_keywords() {
        let got = labels("select * from users where na|");
        assert_eq!(got.first().map(String::as_str), Some("name"));
        let got = labels("select u| from orders");
        assert_eq!(got[0], "user_id");
        assert!(got.contains(&"UPDATE".to_owned()) || got.contains(&"update".to_owned()));
    }

    #[test]
    fn keywords_follow_the_typed_case() {
        assert!(labels("sel|").contains(&"select".to_owned()));
        assert!(labels("SEL|").contains(&"SELECT".to_owned()));
    }

    #[test]
    fn quotes_names_that_need_it() {
        let c = at("select o| from users", false).expect("completion");
        let order = c.candidates.iter().find(|c| c.label == "Order").expect("Order column");
        assert_eq!(order.insert, "`Order`");
        let pg = Catalog::from_rows([(Some("sales".into()), "Items".into(), "id".into())]);
        let c = complete("select * from it", 16, &pg, Dialect::Postgres, false).expect("completion");
        assert_eq!(c.candidates[0].insert, "sales.\"Items\"");
    }

    #[test]
    fn nothing_inside_strings_comments_or_without_a_word() {
        assert!(at("select 'or|", false).is_none());
        assert!(at("select 1 -- fr|", false).is_none());
        assert!(at("select * from |", false).is_none());
        assert!(at("select * from |", true).is_some());
    }

    #[test]
    fn replaces_only_the_typed_part() {
        let c = at("select * from ord|ers", false);
        assert!(c.is_none() || c.is_some_and(|c| c.replace == (14..17)));
        let c = at("select 1; select * from us|", false).expect("completion");
        assert_eq!(c.replace, 24..26);
    }

    #[test]
    fn uses_only_the_current_statement() {
        assert_eq!(labels("select * from users; select o.| from orders o"), ["id", "user_id", "total"]);
    }
}
