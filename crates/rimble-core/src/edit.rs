//! Uncommitted edits to a table view, turned into statements on commit.

use std::collections::{BTreeMap, BTreeSet};

use crate::result::{Cell, ResultSet};
use crate::sql::{ColValue, RowChange};

/// A row shown in a table view: one loaded from the server, or one added locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowId {
    Existing(usize),
    New(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditBuffer {
    /// (row, column) → new value, for loaded rows.
    updates: BTreeMap<(usize, usize), Cell>,
    deletes: BTreeSet<usize>,
    /// Added rows: column → value. Columns left out get their DEFAULT.
    inserts: Vec<BTreeMap<usize, Cell>>,
}

impl EditBuffer {
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deletes.is_empty() && self.inserts.is_empty()
    }

    /// Number of rows that will change.
    pub fn pending_rows(&self) -> usize {
        let updated: BTreeSet<usize> =
            self.updates.keys().map(|(r, _)| *r).filter(|r| !self.deletes.contains(r)).collect();
        updated.len() + self.deletes.len() + self.inserts.len()
    }

    pub fn new_row_count(&self) -> usize {
        self.inserts.len()
    }

    /// Records a value. Setting a loaded cell back to its original value drops the edit.
    pub fn with_cell(&self, rs: &ResultSet, row: RowId, col: usize, value: Cell) -> Self {
        let mut next = self.clone();
        match row {
            RowId::Existing(r) => {
                let original = rs.rows.get(r).and_then(|cells| cells.get(col));
                if original == Some(&value) {
                    next.updates.remove(&(r, col));
                } else {
                    next.updates.insert((r, col), value);
                }
            }
            RowId::New(i) => {
                if let Some(cells) = next.inserts.get_mut(i) {
                    cells.insert(col, value);
                }
            }
        }
        next
    }

    pub fn with_new_row(&self) -> Self {
        let mut next = self.clone();
        next.inserts.push(BTreeMap::new());
        next
    }

    /// Marks a loaded row for deletion, or removes an added row.
    pub fn with_row_deleted(&self, row: RowId) -> Self {
        let mut next = self.clone();
        match row {
            RowId::Existing(r) => {
                next.deletes.insert(r);
            }
            RowId::New(i) if i < next.inserts.len() => {
                next.inserts.remove(i);
            }
            RowId::New(_) => {}
        }
        next
    }

    pub fn with_row_restored(&self, row: usize) -> Self {
        let mut next = self.clone();
        next.deletes.remove(&row);
        next
    }

    pub fn is_deleted(&self, row: usize) -> bool {
        self.deletes.contains(&row)
    }

    pub fn is_modified(&self, row: RowId, col: usize) -> bool {
        match row {
            RowId::Existing(r) => self.updates.contains_key(&(r, col)),
            RowId::New(i) => self.inserts.get(i).is_some_and(|c| c.contains_key(&col)),
        }
    }

    /// The value to display: the edit if any, else the loaded value.
    /// For added rows, `None` means "not set" (the column's DEFAULT).
    pub fn value<'a>(&'a self, rs: &'a ResultSet, row: RowId, col: usize) -> Option<&'a Cell> {
        match row {
            RowId::Existing(r) => self.updates.get(&(r, col)).or_else(|| rs.rows.get(r).and_then(|c| c.get(col))),
            RowId::New(i) => self.inserts.get(i).and_then(|c| c.get(&col)),
        }
    }

    /// Builds the statements for this buffer: deletes, then updates, then inserts
    /// (so a key freed by a delete can be reused by an update in the same commit).
    pub fn to_changes(&self, rs: &ResultSet, primary_key: &[String]) -> Result<Vec<RowChange>, String> {
        let needs_key = !self.updates.is_empty() || !self.deletes.is_empty();
        let key_indexes: Vec<usize> = primary_key.iter().filter_map(|k| rs.column_index(k)).collect();
        if needs_key && (primary_key.is_empty() || key_indexes.len() != primary_key.len()) {
            return Err("主キーが無い（または結果に含まれない）テーブルは、行の更新・削除ができません".to_owned());
        }
        let col_value = |col: usize, value: Cell| {
            let c = &rs.columns[col];
            ColValue::new(c.name.clone(), value, c.numeric)
        };
        let key_of = |row: usize| -> Result<Vec<ColValue>, String> {
            let cells = rs.rows.get(row).ok_or_else(|| format!("{}行目が見つかりません", row + 1))?;
            Ok(key_indexes.iter().map(|&k| col_value(k, cells[k].clone())).collect())
        };

        let mut by_row: BTreeMap<usize, Vec<ColValue>> = BTreeMap::new();
        for (&(row, col), value) in &self.updates {
            if !self.deletes.contains(&row) && col < rs.columns.len() {
                by_row.entry(row).or_default().push(col_value(col, value.clone()));
            }
        }
        let mut changes = Vec::new();
        for &row in &self.deletes {
            changes.push(RowChange::Delete { key: key_of(row)? });
        }
        for (row, set) in by_row {
            changes.push(RowChange::Update { key: key_of(row)?, set });
        }
        for cells in &self.inserts {
            let values = cells.iter().filter(|(c, _)| **c < rs.columns.len()).map(|(&c, v)| col_value(c, v.clone())).collect();
            changes.push(RowChange::Insert { values });
        }
        Ok(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::result::Column;

    fn s(v: &str) -> Cell {
        Some(v.to_owned())
    }

    fn rs() -> ResultSet {
        ResultSet {
            columns: vec![Column::new("id", "int"), Column::new("name", "text")],
            rows: vec![vec![s("1"), s("a")], vec![s("2"), s("b")]],
            truncated: false,
        }
    }

    fn pk() -> Vec<String> {
        vec!["id".to_owned()]
    }

    #[test]
    fn edit_back_to_original_value_is_dropped() {
        let data = rs();
        let edited = EditBuffer::default().with_cell(&data, RowId::Existing(0), 1, s("x"));
        assert!(edited.is_modified(RowId::Existing(0), 1));
        assert!(edited.with_cell(&data, RowId::Existing(0), 1, s("a")).is_empty());
    }

    #[test]
    fn update_uses_original_key_even_when_key_is_edited() {
        let data = rs();
        let buf = EditBuffer::default().with_cell(&data, RowId::Existing(1), 0, s("9"));
        let changes = buf.to_changes(&data, &pk()).unwrap();
        assert_eq!(
            changes,
            vec![RowChange::Update {
                key: vec![ColValue::new("id", s("2"), true)],
                set: vec![ColValue::new("id", s("9"), true)],
            }]
        );
    }

    #[test]
    fn deleted_rows_skip_their_updates() {
        let data = rs();
        let buf = EditBuffer::default()
            .with_cell(&data, RowId::Existing(0), 1, s("x"))
            .with_row_deleted(RowId::Existing(0));
        let changes = buf.to_changes(&data, &pk()).unwrap();
        assert_eq!(changes, vec![RowChange::Delete { key: vec![ColValue::new("id", s("1"), true)] }]);
        assert_eq!(buf.pending_rows(), 1);
    }

    #[test]
    fn new_rows_insert_only_set_columns() {
        let data = rs();
        let buf = EditBuffer::default().with_new_row().with_new_row();
        let buf = buf.with_cell(&data, RowId::New(1), 1, None);
        let changes = buf.to_changes(&data, &[]).unwrap();
        assert_eq!(
            changes,
            vec![
                RowChange::Insert { values: vec![] },
                RowChange::Insert { values: vec![ColValue::new("name", None, false)] },
            ]
        );
        assert_eq!(buf.value(&data, RowId::New(0), 1), None, "unset column");
        assert_eq!(buf.value(&data, RowId::New(1), 1), Some(&None), "explicit NULL");
    }

    #[test]
    fn removing_a_new_row_shifts_later_ones() {
        let data = rs();
        let buf = EditBuffer::default().with_new_row().with_new_row().with_cell(&data, RowId::New(1), 1, s("z"));
        let buf = buf.with_row_deleted(RowId::New(0));
        assert_eq!(buf.new_row_count(), 1);
        assert_eq!(buf.value(&data, RowId::New(0), 1), Some(&s("z")));
    }

    #[test]
    fn updates_without_primary_key_are_rejected() {
        let data = rs();
        let buf = EditBuffer::default().with_cell(&data, RowId::Existing(0), 1, s("x"));
        assert!(buf.to_changes(&data, &[]).is_err());
        assert!(buf.to_changes(&data, &["missing".to_owned()]).is_err());
    }

    #[test]
    fn restore_undoes_delete() {
        let buf = EditBuffer::default().with_row_deleted(RowId::Existing(1)).with_row_restored(1);
        assert!(buf.is_empty());
    }
}
