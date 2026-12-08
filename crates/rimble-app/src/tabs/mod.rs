//! Right-panel tabs.

mod design_fk;
pub mod design_tab;
mod query_completion;
mod query_history;
pub mod query_tab;
pub mod table_tab;

use std::cmp::Ordering;

use rimble_core::result::{Cell, ResultSet};
use uuid::Uuid;

pub use design_tab::DesignTab;
pub use query_tab::QueryTab;
pub use table_tab::TableTab;

pub enum Tab {
    Table(TableTab),
    Query(QueryTab),
    Design(DesignTab),
}

impl Tab {
    pub fn id(&self) -> u64 {
        match self {
            Tab::Table(t) => t.id,
            Tab::Query(t) => t.id,
            Tab::Design(t) => t.id,
        }
    }

    pub fn connection(&self) -> Uuid {
        match self {
            Tab::Table(t) => t.connection,
            Tab::Query(t) => t.connection,
            Tab::Design(t) => t.connection,
        }
    }

    pub fn title(&self) -> String {
        match self {
            Tab::Table(t) => t.table.label(),
            Tab::Query(t) => t.title.clone(),
            Tab::Design(t) => t.title(),
        }
    }

    /// True when closing the tab would lose uncommitted edits.
    pub fn has_unsaved_changes(&self) -> bool {
        match self {
            Tab::Table(t) => !t.edits.is_empty(),
            Tab::Query(_) => false,
            Tab::Design(t) => t.has_unsaved_changes(),
        }
    }
}

/// Hover text of the export button: says when only the picked rows are written.
pub fn export_tip(selected_rows: usize) -> String {
    if selected_rows == 0 { "出力…".to_owned() } else { format!("選択した {selected_rows} 行を出力…") }
}

/// Toggles ascending → descending for the same column, else starts ascending.
pub fn next_sort(current: Option<(usize, bool)>, column: usize) -> (usize, bool) {
    match current {
        Some((c, descending)) if c == column => (column, !descending),
        _ => (column, false),
    }
}

/// Row order for sorting a result set on the client. NULLs sort first;
/// values that both parse as numbers compare numerically.
pub fn sorted_order(data: &ResultSet, column: usize, descending: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..data.rows.len()).collect();
    let cell = |r: usize| data.rows[r].get(column).and_then(Cell::as_deref);
    order.sort_by(|&a, &b| {
        let ord = compare_cells(cell(a), cell(b));
        if descending { ord.reverse() } else { ord }
    });
    order
}

fn compare_cells(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        // Numbers before text keeps this a total order, which `sort_by` requires.
        (Some(x), Some(y)) => match (x.parse::<f64>(), y.parse::<f64>()) {
            (Ok(nx), Ok(ny)) => nx.total_cmp(&ny),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimble_core::result::Column;

    #[test]
    fn next_sort_toggles_direction() {
        assert_eq!(next_sort(None, 2), (2, false));
        assert_eq!(next_sort(Some((2, false)), 2), (2, true));
        assert_eq!(next_sort(Some((2, true)), 1), (1, false));
    }

    #[test]
    fn sorted_order_is_numeric_aware_with_nulls_first() {
        let data = ResultSet {
            columns: vec![Column::untyped("a")],
            rows: vec![vec![Some("10".into())], vec![None], vec![Some("9".into())], vec![Some("b".into())]],
            truncated: false,
        };
        assert_eq!(sorted_order(&data, 0, false), vec![1, 2, 0, 3]);
        assert_eq!(sorted_order(&data, 0, true), vec![3, 0, 2, 1]);
    }
}
