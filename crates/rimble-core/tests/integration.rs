//! Runs against real servers started by `scripts/test-dbs.sh up`.
//! Skipped unless `RIMBLE_IT=1` is set.

use rimble_core::db::DbConn;
use rimble_core::model::{ConnectionConfig, DbKind, SslMode};
use rimble_core::result::QueryOutcome;
use rimble_core::sql::{ColValue, RowChange, TableRef};

const PASSWORD: &str = "rimble";

fn enabled() -> bool {
    std::env::var("RIMBLE_IT").is_ok_and(|v| v == "1")
}

fn config(kind: DbKind, port: u16) -> ConnectionConfig {
    ConnectionConfig {
        port,
        database: if kind == DbKind::Postgres { "postgres".into() } else { String::new() },
        ssl_mode: SslMode::Prefer,
        ..ConnectionConfig::new(kind)
    }
}

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

async fn exercise(kind: DbKind, port: u16) {
    let cfg = config(kind, port);
    let mut conn = DbConn::open(&cfg, PASSWORD, None).await.expect("connect");
    let (db, setup, table) = match kind {
        DbKind::Postgres => (
            "postgres",
            "DROP TABLE IF EXISTS rimble_it; CREATE TABLE rimble_it (id int PRIMARY KEY, name text, price numeric(10,2), note text)",
            TableRef::new(Some("public"), "rimble_it"),
        ),
        _ => (
            "rimble_test",
            "CREATE DATABASE IF NOT EXISTS rimble_test; DROP TABLE IF EXISTS rimble_test.rimble_it; \
             CREATE TABLE rimble_test.rimble_it (id int PRIMARY KEY, name varchar(50), price decimal(10,2), note text)",
            TableRef::new(Some("rimble_test"), "rimble_it"),
        ),
    };
    conn.query(setup, 0).await.expect("setup");

    assert!(conn.list_databases().await.unwrap().iter().any(|d| d == db));
    assert!(conn.list_tables(db).await.unwrap().contains(&table));

    let catalog = conn.catalog(Some(db)).await.unwrap();
    let it = catalog.tables.iter().find(|t| t.name == "rimble_it").expect("catalog lists the table");
    assert_eq!(it.columns, ["id", "name", "price", "note"]);
    assert_eq!(it.schema.as_deref(), table.schema.as_deref());

    let schema = conn.table_schema(&table).await.unwrap();
    assert_eq!(schema.primary_key, vec!["id".to_string()]);
    assert_eq!(schema.columns.len(), 4);
    assert!(schema.columns[2].numeric, "price should be numeric: {:?}", schema.columns[2]);

    let insert = |id: &str, name: &str| RowChange::Insert {
        values: vec![ColValue::new("id", s(id), true), ColValue::new("name", s(name), false)],
    };
    let inserted = conn.apply_changes(&table, &[insert("1", "it's \\ 日本"), insert("2", "b")]).await.unwrap();
    assert_eq!(inserted, 2);

    let update = RowChange::Update {
        key: vec![ColValue::new("id", s("2"), true)],
        set: vec![ColValue::new("price", s("12.50"), true), ColValue::new("note", None, false)],
    };
    conn.apply_changes(&table, &[update]).await.unwrap();

    let sql = format!("SELECT id, name, price, note FROM {} ORDER BY id", rimble_core::sql::quote_table(kind.dialect(), &table));
    let QueryOutcome::Rows(rs) = conn.query(&sql, 100).await.unwrap().outcome else { panic!("expected rows") };
    assert_eq!(rs.rows[0][1], s("it's \\ 日本"), "escaping must round-trip");
    assert_eq!(rs.rows[1][2], s("12.50"));
    assert_eq!(rs.rows[1][3], None);

    let QueryOutcome::Rows(limited) = conn.query(&sql, 1).await.unwrap().outcome else { panic!() };
    assert_eq!(limited.rows.len(), 1);
    assert!(limited.truncated);

    // An UPDATE whose key matches several rows must roll back everything.
    let broad = RowChange::Update { key: vec![], set: vec![ColValue::new("note", s("x"), false)] };
    let broad = match broad {
        RowChange::Update { set, .. } => RowChange::Update { key: vec![ColValue::new("note", None, false)], set },
        other => other,
    };
    assert!(conn.apply_changes(&table, &[broad]).await.is_err());
    let QueryOutcome::Rows(after) = conn.query(&sql, 100).await.unwrap().outcome else { panic!() };
    assert_eq!(after.rows[0][3], None, "rolled back");

    // Setting a value to what it already is still matches one row (MySQL CLIENT_FOUND_ROWS).
    let same = RowChange::Update {
        key: vec![ColValue::new("id", s("2"), true)],
        set: vec![ColValue::new("price", s("12.50"), true)],
    };
    assert_eq!(conn.apply_changes(&table, &[same]).await.unwrap(), 1);

    // A key that matches nothing (row deleted elsewhere) must fail, not report success.
    let missing = RowChange::Update {
        key: vec![ColValue::new("id", s("999"), true)],
        set: vec![ColValue::new("note", s("x"), false)],
    };
    assert!(conn.apply_changes(&table, &[missing]).await.is_err());

    let delete = RowChange::Delete { key: vec![ColValue::new("id", s("1"), true)] };
    assert_eq!(conn.apply_changes(&table, &[delete]).await.unwrap(), 1);

    match conn.query("UPDATE rimble_nonexistent SET a = 1", 0).await {
        Err(e) => assert!(!e.connection_lost, "a SQL error must not mark the connection lost"),
        Ok(_) => panic!("expected error"),
    }
    conn.close().await;
}

#[tokio::test]
async fn mysql() {
    if enabled() {
        exercise(DbKind::MySql, 33306).await;
    }
}

#[tokio::test]
async fn mariadb() {
    if enabled() {
        exercise(DbKind::MariaDb, 33307).await;
    }
}

#[tokio::test]
async fn postgres() {
    if enabled() {
        exercise(DbKind::Postgres, 35432).await;
    }
}

#[tokio::test]
async fn wrong_password_is_reported() {
    if !enabled() {
        return;
    }
    for (kind, port) in [(DbKind::MySql, 33306), (DbKind::Postgres, 35432)] {
        let result = DbConn::open(&config(kind, port), "wrong", None).await;
        assert!(result.is_err(), "{kind:?} accepted a wrong password");
    }
}
