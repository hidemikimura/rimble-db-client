//! History of SQL run in query tabs, saved next to the projects file.
//!
//! Newest first. Running the same SQL again on the same connection moves it to
//! the top instead of adding a duplicate.

use std::fs;
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Oldest entries beyond this are dropped.
pub const MAX_ENTRIES: usize = 1000;
const FILE_NAME: &str = "history.json";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub sql: String,
    pub connection: Uuid,
    pub database: Option<String>,
    /// Unix time in milliseconds.
    pub executed_at: i64,
    pub elapsed_ms: u64,
    /// The error message when the query failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl HistoryEntry {
    pub fn new(sql: impl Into<String>, connection: Uuid, database: Option<String>, elapsed_ms: u64, error: Option<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            sql: sql.into(),
            connection,
            database,
            executed_at: Timestamp::now().as_millisecond(),
            elapsed_ms,
            error,
        }
    }

    /// The SQL on one line, for lists.
    pub fn one_line(&self) -> String {
        self.sql.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryHistory {
    pub version: u32,
    /// Newest first.
    pub entries: Vec<HistoryEntry>,
}

impl Default for QueryHistory {
    fn default() -> Self {
        Self { version: FORMAT_VERSION, entries: Vec::new() }
    }
}

impl QueryHistory {
    /// Adds `entry` on top, replacing an older run of the same SQL on the same connection.
    pub fn with_entry(&self, entry: HistoryEntry) -> Self {
        let rest: Vec<HistoryEntry> = self
            .entries
            .iter()
            .filter(|e| !(e.connection == entry.connection && e.sql.trim() == entry.sql.trim()))
            .cloned()
            .collect();
        let entries = std::iter::once(entry).chain(rest).take(MAX_ENTRIES).collect();
        Self { entries, ..self.clone() }
    }

    pub fn without(&self, id: Uuid) -> Self {
        Self { entries: self.entries.iter().filter(|e| e.id != id).cloned().collect(), ..self.clone() }
    }

    pub fn cleared(&self) -> Self {
        Self { entries: Vec::new(), ..self.clone() }
    }

    /// Entries whose SQL or database contains every word of `query` (any case),
    /// optionally only those of one connection.
    pub fn search<'a>(&'a self, query: &str, connection: Option<Uuid>) -> impl Iterator<Item = &'a HistoryEntry> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.entries.iter().filter(move |e| {
            let text = format!("{} {}", e.sql, e.database.as_deref().unwrap_or_default()).to_lowercase();
            connection.is_none_or(|c| e.connection == c) && words.iter().all(|w| text.contains(w.as_str()))
        })
    }
}

/// The history file in the same folder as the projects file.
pub fn path_next_to(projects_file: &Path) -> PathBuf {
    projects_file.with_file_name(FILE_NAME)
}

/// Loads the history. A missing file is an empty history.
pub fn load(path: &Path) -> Result<QueryHistory, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(QueryHistory::default()),
        Err(e) => return Err(format!("{} を読み込めません: {e}", path.display())),
    };
    serde_json::from_str(&text).map_err(|e| format!("{} の形式が不正です: {e}", path.display()))
}

pub fn save(path: &Path, history: &QueryHistory) -> Result<(), String> {
    crate::storage::write_json(path, history)
}

/// When an entry ran, short: the time today, the date and time otherwise
/// (with the year when it is not this year).
pub fn format_time(executed_at_ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    let zoned = |ms: i64| Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH).to_zoned_datetime(tz.clone());
    let (at, now) = (zoned(executed_at_ms), zoned(now_ms));
    let pattern = if at.date() == now.date() {
        "%H:%M:%S"
    } else if at.year() == now.year() {
        "%m/%d %H:%M"
    } else {
        "%Y/%m/%d %H:%M"
    };
    at.strftime(pattern).to_string()
}

/// `format_time` in the Mac's time zone, relative to now.
pub fn format_local_time(executed_at_ms: i64) -> String {
    format_time(executed_at_ms, Timestamp::now().as_millisecond(), &TimeZone::system())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sql: &str, connection: Uuid) -> HistoryEntry {
        HistoryEntry::new(sql, connection, Some("shop".into()), 3, None)
    }

    #[test]
    fn newest_first_and_rerun_moves_to_top() {
        let c = Uuid::new_v4();
        let h = QueryHistory::default().with_entry(entry("select 1", c)).with_entry(entry("select 2", c));
        let h = h.with_entry(entry("  select 1\n", c));
        let sqls: Vec<&str> = h.entries.iter().map(|e| e.sql.trim()).collect();
        assert_eq!(sqls, ["select 1", "select 2"]);
    }

    #[test]
    fn same_sql_on_another_connection_is_kept_apart() {
        let h = QueryHistory::default().with_entry(entry("select 1", Uuid::new_v4())).with_entry(entry("select 1", Uuid::new_v4()));
        assert_eq!(h.entries.len(), 2);
    }

    #[test]
    fn keeps_at_most_max_entries() {
        let c = Uuid::new_v4();
        let h = (0..MAX_ENTRIES + 5).fold(QueryHistory::default(), |h, i| h.with_entry(entry(&format!("select {i}"), c)));
        assert_eq!(h.entries.len(), MAX_ENTRIES);
        assert_eq!(h.entries[0].sql, format!("select {}", MAX_ENTRIES + 4));
    }

    #[test]
    fn search_matches_all_words_and_connection() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let h = QueryHistory::default()
            .with_entry(entry("SELECT * FROM orders WHERE id = 1", a))
            .with_entry(entry("select * from users", b));
        assert_eq!(h.search("orders id", None).count(), 1);
        assert_eq!(h.search("SELECT", None).count(), 2);
        assert_eq!(h.search("", Some(b)).count(), 1);
        assert_eq!(h.search("shop", Some(a)).count(), 1);
    }

    #[test]
    fn without_and_cleared() {
        let c = Uuid::new_v4();
        let h = QueryHistory::default().with_entry(entry("select 1", c)).with_entry(entry("select 2", c));
        let id = h.entries[0].id;
        assert_eq!(h.without(id).entries.len(), 1);
        assert!(h.cleared().entries.is_empty());
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_next_to(&dir.path().join("projects.json"));
        let h = QueryHistory::default().with_entry(entry("select 1", Uuid::new_v4()));
        save(&path, &h).unwrap();
        assert_eq!(load(&path).unwrap(), h);
        assert_eq!(load(&dir.path().join("missing.json")).unwrap(), QueryHistory::default());
    }

    #[test]
    fn formats_time_relative_to_today() {
        let utc = TimeZone::UTC;
        let now = 1796457600000_i64; // 2026-12-05 08:00:00 UTC
        assert_eq!(format_time(now - 60_000, now, &utc), "07:59:00");
        assert_eq!(format_time(now - 86_400_000, now, &utc), "12/04 08:00");
        assert_eq!(format_time(now - 400 * 86_400_000, now, &utc), "2025/10/31 08:00");
    }

    #[test]
    fn one_line_collapses_whitespace() {
        assert_eq!(entry("select\n  a,\n  b\nfrom t", Uuid::new_v4()).one_line(), "select a, b from t");
    }
}
